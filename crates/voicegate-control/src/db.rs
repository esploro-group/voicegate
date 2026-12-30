//! SQLite database for operational data

use std::sync::Mutex;

use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

/// SQLite database wrapper
pub struct Database {
    conn: Mutex<Connection>,
}

impl Database {
    /// Open or create database
    pub fn new(path: &str) -> anyhow::Result<Self> {
        let conn = Connection::open(path)?;

        // Enable WAL mode for better concurrency
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")?;

        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// The underlying connection, for tests that inspect the schema
    #[cfg(test)]
    pub(crate) fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap()
    }

    /// Run database migrations
    ///
    /// Migrations are forward-only and numbered; `PRAGMA user_version` holds the
    /// last one applied. Each runs in its own transaction. Never edit a migration
    /// that has shipped: add a new one.
    pub fn migrate(&self) -> anyhow::Result<()> {
        let mut conn = self.conn.lock().unwrap();
        run_migrations(&mut conn)?;
        tracing::info!("Database migrations completed");
        Ok(())
    }

    /// Create a new tenant
    pub fn create_tenant(&self, email: &str) -> anyhow::Result<(String, String)> {
        let conn = self.conn.lock().unwrap();

        let tenant_id = format!("tenant_{}", uuid::Uuid::new_v4().simple());
        let api_key = generate_api_key(&tenant_id);
        let api_key_hash = hash_api_key(&api_key);
        let now = chrono::Utc::now().timestamp();

        conn.execute(
            "INSERT INTO tenants (id, email, api_key_hash, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![tenant_id, email, api_key_hash, now, now],
        )?;

        // Also insert into api_keys table
        let key_id = format!("key_{}", uuid::Uuid::new_v4().simple());
        conn.execute(
            "INSERT INTO api_keys (id, tenant_id, key_hash, name, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![key_id, tenant_id, api_key_hash, "Default", now],
        )?;

        // Set default rate limits
        conn.execute(
            "INSERT INTO rate_limits (tenant_id) VALUES (?1)",
            params![tenant_id],
        )?;

        tracing::info!(tenant_id = %tenant_id, email = %email, "Tenant created");

        Ok((tenant_id, api_key))
    }

    /// Get tenant by ID
    pub fn get_tenant_by_id(&self, tenant_id: &str) -> anyhow::Result<Option<TenantRow>> {
        let conn = self.conn.lock().unwrap();

        let mut stmt = conn.prepare(
            "SELECT id, email, monthly_limit_minutes, is_active, created_at, updated_at
             FROM tenants WHERE id = ?1",
        )?;

        let tenant = stmt
            .query_row(params![tenant_id], |row| {
                Ok(TenantRow {
                    id: row.get(0)?,
                    email: row.get(1)?,
                    monthly_limit_minutes: row.get(2)?,
                    is_active: row.get(3)?,
                    created_at: row.get(4)?,
                    updated_at: row.get(5)?,
                })
            })
            .optional()?;

        Ok(tenant)
    }

    /// Get tenant by API key
    pub fn get_tenant_by_api_key(&self, api_key: &str) -> anyhow::Result<Option<TenantRow>> {
        let conn = self.conn.lock().unwrap();
        let api_key_hash = hash_api_key(api_key);

        let mut stmt = conn.prepare(
            "SELECT t.id, t.email, t.monthly_limit_minutes, t.is_active, t.created_at, t.updated_at
             FROM tenants t
             JOIN api_keys k ON t.id = k.tenant_id
             WHERE k.key_hash = ?1 AND k.revoked_at IS NULL AND t.is_active = 1",
        )?;

        let tenant = stmt
            .query_row(params![api_key_hash], |row| {
                Ok(TenantRow {
                    id: row.get(0)?,
                    email: row.get(1)?,
                    monthly_limit_minutes: row.get(2)?,
                    is_active: row.get(3)?,
                    created_at: row.get(4)?,
                    updated_at: row.get(5)?,
                })
            })
            .optional()?;

        // Update last_used_at
        if tenant.is_some() {
            let now = chrono::Utc::now().timestamp();
            conn.execute(
                "UPDATE api_keys SET last_used_at = ?1 WHERE key_hash = ?2",
                params![now, api_key_hash],
            )?;
        }

        Ok(tenant)
    }

    /// Record the audio a completed job processed, and the engine and model used
    pub fn record_usage(&self, usage: &NewUsage<'_>) -> anyhow::Result<()> {
        let conn = self.conn.lock().unwrap();
        let now = chrono::Utc::now().timestamp();

        conn.execute(
            "INSERT INTO usage_records
                 (tenant_id, job_id, duration_seconds, engine, model_id, model_revision, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                usage.tenant_id,
                usage.job_id,
                usage.duration_seconds,
                usage.engine,
                usage.model_id,
                usage.model_revision,
                now
            ],
        )?;

        Ok(())
    }

    /// Get rate limits for tenant
    pub fn get_rate_limits(&self, tenant_id: &str) -> anyhow::Result<Option<RateLimits>> {
        let conn = self.conn.lock().unwrap();

        let mut stmt = conn.prepare(
            "SELECT requests_per_minute, concurrent_streams, max_audio_duration_seconds
             FROM rate_limits WHERE tenant_id = ?1",
        )?;

        let limits = stmt
            .query_row(params![tenant_id], |row| {
                Ok(RateLimits {
                    requests_per_minute: row.get(0)?,
                    concurrent_streams: row.get(1)?,
                    max_audio_duration_seconds: row.get(2)?,
                })
            })
            .optional()?;

        Ok(limits)
    }

    /// Check if feature is enabled for tenant
    pub fn is_feature_enabled(&self, tenant_id: &str, feature: &str) -> anyhow::Result<bool> {
        let conn = self.conn.lock().unwrap();

        let enabled: Option<i32> = conn
            .query_row(
                "SELECT enabled FROM feature_flags WHERE tenant_id = ?1 AND feature = ?2",
                params![tenant_id, feature],
                |row| row.get(0),
            )
            .optional()?;

        Ok(enabled.unwrap_or(0) == 1)
    }

    /// Update service health status
    pub fn update_service_health(
        &self,
        service: &str,
        status: &str,
        details: Option<&str>,
    ) -> anyhow::Result<()> {
        let conn = self.conn.lock().unwrap();
        let now = chrono::Utc::now().timestamp();

        conn.execute(
            "INSERT OR REPLACE INTO service_health (service, status, last_check_at, details)
             VALUES (?1, ?2, ?3, ?4)",
            params![service, status, now, details],
        )?;

        Ok(())
    }

    /// Get usage records for rollup to DuckDB
    pub fn get_usage_records_for_rollup(&self, limit: i64) -> anyhow::Result<Vec<UsageRecord>> {
        let conn = self.conn.lock().unwrap();

        let mut stmt = conn.prepare(
            "SELECT id, tenant_id, job_id, duration_seconds, engine, model_id, model_revision, created_at
             FROM usage_records ORDER BY id LIMIT ?1",
        )?;

        let records = stmt
            .query_map(params![limit], usage_record_from_row)?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(records)
    }

    /// Usage records for one tenant that the analytics loop has not rolled up yet
    pub fn get_pending_usage_for_tenant(
        &self,
        tenant_id: &str,
    ) -> anyhow::Result<Vec<UsageRecord>> {
        let conn = self.conn.lock().unwrap();

        let mut stmt = conn.prepare(
            "SELECT id, tenant_id, job_id, duration_seconds, engine, model_id, model_revision, created_at
             FROM usage_records WHERE tenant_id = ?1 ORDER BY id",
        )?;

        let records = stmt
            .query_map(params![tenant_id], usage_record_from_row)?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(records)
    }

    /// Delete usage records once they are rolled up into the analytics database
    pub fn delete_usage_records(&self, up_to_id: i64) -> anyhow::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM usage_records WHERE id <= ?1",
            params![up_to_id],
        )?;
        Ok(())
    }
}

/// SQLite migrations, in order. `MIGRATIONS[i]` takes the schema to version `i + 1`.
const MIGRATIONS: &[&str] = &[MIGRATION_0001_INITIAL, MIGRATION_0002_USAGE_ACCOUNTING];

/// The original schema. Databases created before migrations were numbered have
/// these tables and `user_version` 0; every statement is `IF NOT EXISTS`, so
/// running it again on them changes nothing.
const MIGRATION_0001_INITIAL: &str = r#"
            -- Tenants table
            CREATE TABLE IF NOT EXISTS tenants (
                id TEXT PRIMARY KEY,
                email TEXT UNIQUE NOT NULL,
                api_key_hash TEXT NOT NULL,
                plan TEXT NOT NULL DEFAULT 'free',
                balance_seconds INTEGER NOT NULL DEFAULT 0,
                free_balance_seconds INTEGER NOT NULL DEFAULT 3600,
                monthly_limit_minutes INTEGER,
                is_active INTEGER NOT NULL DEFAULT 1,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );

            -- API keys table (for multiple keys per tenant)
            CREATE TABLE IF NOT EXISTS api_keys (
                id TEXT PRIMARY KEY,
                tenant_id TEXT NOT NULL REFERENCES tenants(id),
                key_hash TEXT NOT NULL,
                name TEXT,
                last_used_at INTEGER,
                created_at INTEGER NOT NULL,
                revoked_at INTEGER,
                UNIQUE(key_hash)
            );

            -- Usage records (raw data, rolled up to DuckDB)
            CREATE TABLE IF NOT EXISTS usage_records (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                tenant_id TEXT NOT NULL,
                job_id TEXT NOT NULL,
                duration_seconds REAL NOT NULL,
                model_tier TEXT NOT NULL,
                cost_microdollars INTEGER NOT NULL,
                created_at INTEGER NOT NULL
            );

            -- Rate limiting
            CREATE TABLE IF NOT EXISTS rate_limits (
                tenant_id TEXT PRIMARY KEY,
                requests_per_minute INTEGER NOT NULL DEFAULT 60,
                concurrent_streams INTEGER NOT NULL DEFAULT 10,
                max_audio_duration_seconds INTEGER NOT NULL DEFAULT 14400
            );

            -- Feature flags
            CREATE TABLE IF NOT EXISTS feature_flags (
                tenant_id TEXT NOT NULL,
                feature TEXT NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (tenant_id, feature)
            );

            -- Service health
            CREATE TABLE IF NOT EXISTS service_health (
                service TEXT PRIMARY KEY,
                status TEXT NOT NULL,
                last_check_at INTEGER NOT NULL,
                details TEXT
            );

            -- Indexes
            CREATE INDEX IF NOT EXISTS idx_usage_tenant ON usage_records(tenant_id);
            CREATE INDEX IF NOT EXISTS idx_usage_created ON usage_records(created_at);
            CREATE INDEX IF NOT EXISTS idx_api_keys_tenant ON api_keys(tenant_id);
            "#;

/// Usage accounting rework (#23).
///
/// `usage_records` gains the engine, model id and model revision that produced
/// each transcript and loses `cost_microdollars` (always zero) and `model_tier`.
/// Rows written before this migration keep their tenant, job, duration and
/// timestamp; their engine is `unknown` and their model id is `legacy:` followed
/// by the old tier label, so no recorded value is lost.
///
/// `tenants` loses `plan`, `balance_seconds` and `free_balance_seconds`: a
/// deployment inside the firm's own tenancy has nothing to draw down.
/// `rate_limits` is unchanged.
const MIGRATION_0002_USAGE_ACCOUNTING: &str = r#"
ALTER TABLE usage_records ADD COLUMN engine TEXT NOT NULL DEFAULT 'unknown';
ALTER TABLE usage_records ADD COLUMN model_id TEXT NOT NULL DEFAULT 'unknown';
ALTER TABLE usage_records ADD COLUMN model_revision TEXT;
UPDATE usage_records SET model_id = 'legacy:' || model_tier;
ALTER TABLE usage_records DROP COLUMN cost_microdollars;
ALTER TABLE usage_records DROP COLUMN model_tier;

ALTER TABLE tenants DROP COLUMN plan;
ALTER TABLE tenants DROP COLUMN balance_seconds;
ALTER TABLE tenants DROP COLUMN free_balance_seconds;
"#;

/// Apply every migration newer than the database's `user_version`
fn run_migrations(conn: &mut Connection) -> anyhow::Result<()> {
    let current: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;

    for (index, sql) in MIGRATIONS.iter().enumerate() {
        let version = index as i64 + 1;
        if version <= current {
            continue;
        }
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", version)?;
        tx.commit()?;
        tracing::info!(version, "Applied SQLite migration");
    }

    Ok(())
}

/// Map a `SELECT id, tenant_id, job_id, duration_seconds, engine, model_id,
/// model_revision, created_at FROM usage_records` row
fn usage_record_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<UsageRecord> {
    Ok(UsageRecord {
        id: row.get(0)?,
        tenant_id: row.get(1)?,
        job_id: row.get(2)?,
        duration_seconds: row.get(3)?,
        engine: row.get(4)?,
        model_id: row.get(5)?,
        model_revision: row.get(6)?,
        created_at: row.get(7)?,
    })
}

/// Generate a new API key
fn generate_api_key(tenant_id: &str) -> String {
    use rand::Rng;
    let random: String = rand::thread_rng()
        .sample_iter(&rand::distributions::Alphanumeric)
        .take(24)
        .map(char::from)
        .collect();

    format!(
        "voicegate_{}_{}",
        tenant_id.strip_prefix("tenant_").unwrap_or(tenant_id),
        random
    )
}

/// Hash API key for storage
fn hash_api_key(api_key: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(api_key.as_bytes());
    let result = hasher.finalize();
    base64::Engine::encode(&base64::engine::general_purpose::STANDARD, result)
}

/// Tenant row from database
#[derive(Debug, Clone)]
pub struct TenantRow {
    pub id: String,
    pub email: String,
    pub monthly_limit_minutes: Option<i64>,
    pub is_active: i32,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Rate limits
#[derive(Debug, Clone)]
pub struct RateLimits {
    pub requests_per_minute: i32,
    pub concurrent_streams: i32,
    pub max_audio_duration_seconds: i32,
}

/// A usage record to store: one completed job
#[derive(Debug, Clone)]
pub struct NewUsage<'a> {
    pub tenant_id: &'a str,
    pub job_id: &'a str,
    pub duration_seconds: f64,
    pub engine: &'a str,
    pub model_id: &'a str,
    pub model_revision: Option<&'a str>,
}

/// A stored usage record, waiting to be rolled up into the analytics database
#[derive(Debug, Clone)]
pub struct UsageRecord {
    pub id: i64,
    pub tenant_id: String,
    pub job_id: String,
    pub duration_seconds: f64,
    pub engine: String,
    pub model_id: String,
    pub model_revision: Option<String>,
    pub created_at: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn columns(conn: &Connection, table: &str) -> Vec<String> {
        let mut stmt = conn
            .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))
            .unwrap();
        stmt.query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<Vec<String>, _>>()
            .unwrap()
    }

    fn user_version(conn: &Connection) -> i64 {
        conn.query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap()
    }

    const REMOVED_TENANT_COLUMNS: [&str; 3] = ["plan", "balance_seconds", "free_balance_seconds"];

    #[test]
    fn fresh_database_has_no_cost_plan_or_balance_columns() {
        let db = Database::new(":memory:").unwrap();
        db.migrate().unwrap();
        // Running again is a no-op
        db.migrate().unwrap();

        let conn = db.conn();
        assert_eq!(user_version(&conn), MIGRATIONS.len() as i64);

        let usage = columns(&conn, "usage_records");
        for expected in [
            "tenant_id",
            "job_id",
            "duration_seconds",
            "engine",
            "model_id",
            "model_revision",
            "created_at",
        ] {
            assert!(usage.contains(&expected.to_string()), "missing {expected}");
        }
        assert!(!usage.contains(&"cost_microdollars".to_string()));
        assert!(!usage.contains(&"model_tier".to_string()));

        let tenants = columns(&conn, "tenants");
        for removed in REMOVED_TENANT_COLUMNS {
            assert!(
                !tenants.contains(&removed.to_string()),
                "{removed} still there"
            );
        }
        // Rate limits stay: they protect the deployment
        assert_eq!(
            columns(&conn, "rate_limits"),
            [
                "tenant_id",
                "requests_per_minute",
                "concurrent_streams",
                "max_audio_duration_seconds"
            ]
        );
    }

    #[test]
    fn migration_from_old_schema_keeps_durations_and_drops_cost() {
        let db = Database::new(":memory:").unwrap();
        {
            // A database written by a release before migrations were numbered:
            // the original schema, user_version 0, cost and balance columns in use.
            let conn = db.conn();
            conn.execute_batch(MIGRATION_0001_INITIAL).unwrap();
            assert_eq!(user_version(&conn), 0);
            conn.execute_batch(
                "INSERT INTO tenants (id, email, api_key_hash, plan, balance_seconds,
                                      free_balance_seconds, created_at, updated_at)
                     VALUES ('tenant_fx', 'fx-desk@example.com', 'hash-fx', 'enterprise', 120, 0, 10, 20);
                 INSERT INTO api_keys (id, tenant_id, key_hash, name, created_at)
                     VALUES ('key_fx', 'tenant_fx', 'hash-fx', 'Default', 10);
                 INSERT INTO rate_limits (tenant_id, requests_per_minute) VALUES ('tenant_fx', 30);
                 INSERT INTO usage_records (tenant_id, job_id, duration_seconds, model_tier,
                                            cost_microdollars, created_at)
                     VALUES ('tenant_fx', 'job_1', 61.5, 'standard', 0, 1767225600),
                            ('tenant_fx', 'job_2', 1800.25, 'fast', 0, 1767312000);",
            )
            .unwrap();
        }

        db.migrate().unwrap();

        let conn = db.conn();
        assert_eq!(user_version(&conn), 2);
        assert!(!columns(&conn, "usage_records").contains(&"cost_microdollars".to_string()));
        for removed in REMOVED_TENANT_COLUMNS {
            assert!(!columns(&conn, "tenants").contains(&removed.to_string()));
        }

        let rows: Vec<(String, f64, String, String, Option<String>, i64)> = conn
            .prepare(
                "SELECT job_id, duration_seconds, engine, model_id, model_revision, created_at
                 FROM usage_records ORDER BY id",
            )
            .unwrap()
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            rows,
            vec![
                (
                    "job_1".to_string(),
                    61.5,
                    "unknown".to_string(),
                    "legacy:standard".to_string(),
                    None,
                    1767225600
                ),
                (
                    "job_2".to_string(),
                    1800.25,
                    "unknown".to_string(),
                    "legacy:fast".to_string(),
                    None,
                    1767312000
                ),
            ]
        );
        drop(conn);

        // The tenant, its key and its rate limits are untouched
        let tenant = db.get_tenant_by_id("tenant_fx").unwrap().unwrap();
        assert_eq!(tenant.email, "fx-desk@example.com");
        assert_eq!((tenant.created_at, tenant.updated_at), (10, 20));
        assert_eq!(
            db.get_rate_limits("tenant_fx")
                .unwrap()
                .unwrap()
                .requests_per_minute,
            30
        );
        let key_count: i64 = db
            .conn()
            .query_row(
                "SELECT count(*) FROM api_keys WHERE tenant_id = 'tenant_fx'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(key_count, 1);
    }

    #[test]
    fn recording_usage_stores_engine_and_model() {
        let db = Database::new(":memory:").unwrap();
        db.migrate().unwrap();
        let (tenant_id, _key) = db.create_tenant("rates-desk@example.com").unwrap();

        db.record_usage(&NewUsage {
            tenant_id: &tenant_id,
            job_id: "job_a",
            duration_seconds: 90.0,
            engine: "tinyasr",
            model_id: "en-ru-uk",
            model_revision: Some("abc123"),
        })
        .unwrap();

        let pending = db.get_pending_usage_for_tenant(&tenant_id).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].engine, "tinyasr");
        assert_eq!(pending[0].model_id, "en-ru-uk");
        assert_eq!(pending[0].model_revision.as_deref(), Some("abc123"));
        assert_eq!(pending[0].duration_seconds, 90.0);
    }
}

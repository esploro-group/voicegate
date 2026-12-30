//! Usage analytics in DuckDB
//!
//! The control plane keeps raw usage records in SQLite and rolls them up here
//! every minute: seconds of audio and job counts per tenant (desk or team), per
//! engine, model id and model revision, per day (`daily_usage_by_model`) and
//! per month (`monthly_usage`). The numbers are for capacity planning and
//! internal reporting.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use duckdb::{Connection, params};
use voicegate_common::{AccountUsage, ModelUsage};

use crate::db::{Database, UsageRecord};

/// DuckDB migrations, in order. `MIGRATIONS[i]` takes the schema to version `i + 1`.
const MIGRATIONS: &[&str] = &[MIGRATION_0001_INITIAL, MIGRATION_0002_USAGE_BY_MODEL];

/// The original schema. Databases created before migrations were numbered have
/// these tables and no `schema_migrations` table; every statement is
/// `IF NOT EXISTS`, so running it again on them changes nothing.
const MIGRATION_0001_INITIAL: &str = r#"
            -- Daily usage aggregations
            CREATE TABLE IF NOT EXISTS daily_usage (
                date DATE NOT NULL,
                tenant_id VARCHAR NOT NULL,
                model_tier VARCHAR NOT NULL,
                total_duration_seconds DOUBLE NOT NULL,
                total_cost_microdollars BIGINT NOT NULL,
                job_count INTEGER NOT NULL,
                PRIMARY KEY (date, tenant_id, model_tier)
            );

            -- Monthly billing summaries
            CREATE TABLE IF NOT EXISTS monthly_billing (
                month VARCHAR NOT NULL,
                tenant_id VARCHAR NOT NULL,
                total_duration_seconds DOUBLE NOT NULL,
                total_cost_microdollars BIGINT NOT NULL,
                job_count INTEGER NOT NULL,
                PRIMARY KEY (month, tenant_id)
            );

            -- Model performance metrics
            CREATE TABLE IF NOT EXISTS model_metrics (
                date DATE NOT NULL,
                model_tier VARCHAR NOT NULL,
                avg_processing_time_seconds DOUBLE,
                p50_processing_time_seconds DOUBLE,
                p95_processing_time_seconds DOUBLE,
                p99_processing_time_seconds DOUBLE,
                error_count INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (date, model_tier)
            );
            "#;

/// Usage accounting rework (#23).
///
/// `daily_usage` becomes `daily_usage_by_model` and `monthly_billing` becomes
/// `monthly_usage`, both keyed by tenant, engine, model id and model revision,
/// without the cost totals (always zero). Durations and job counts are copied
/// across before the old tables are dropped. Old daily rows have engine
/// `unknown` and model id `legacy:` followed by their tier label; old monthly
/// rows were per tenant only, so their engine and model id are `unknown` until
/// that month's summary is generated again. A missing model revision is stored
/// as `''` so it can be part of the primary key.
const MIGRATION_0002_USAGE_BY_MODEL: &str = r#"
CREATE TABLE daily_usage_by_model (
    date DATE NOT NULL,
    tenant_id VARCHAR NOT NULL,
    engine VARCHAR NOT NULL,
    model_id VARCHAR NOT NULL,
    model_revision VARCHAR NOT NULL DEFAULT '',
    total_duration_seconds DOUBLE NOT NULL,
    job_count BIGINT NOT NULL,
    PRIMARY KEY (date, tenant_id, engine, model_id, model_revision)
);

INSERT INTO daily_usage_by_model
    (date, tenant_id, engine, model_id, model_revision, total_duration_seconds, job_count)
SELECT date, tenant_id, 'unknown', 'legacy:' || model_tier, '', total_duration_seconds, job_count
FROM daily_usage;

DROP TABLE daily_usage;

CREATE TABLE monthly_usage (
    month VARCHAR NOT NULL,
    tenant_id VARCHAR NOT NULL,
    engine VARCHAR NOT NULL,
    model_id VARCHAR NOT NULL,
    model_revision VARCHAR NOT NULL DEFAULT '',
    total_duration_seconds DOUBLE NOT NULL,
    job_count BIGINT NOT NULL,
    PRIMARY KEY (month, tenant_id, engine, model_id, model_revision)
);

INSERT INTO monthly_usage
    (month, tenant_id, engine, model_id, model_revision, total_duration_seconds, job_count)
SELECT month, tenant_id, 'unknown', 'unknown', '', total_duration_seconds, job_count
FROM monthly_billing;

DROP TABLE monthly_billing;
"#;

/// Apply every migration newer than the database's recorded version
fn run_migrations(conn: &mut Connection) -> anyhow::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
             version INTEGER PRIMARY KEY,
             applied_at TIMESTAMP NOT NULL DEFAULT current_timestamp
         );",
    )?;
    let current: i64 = conn.query_row(
        "SELECT coalesce(max(version), 0) FROM schema_migrations",
        [],
        |row| row.get(0),
    )?;

    for (index, sql) in MIGRATIONS.iter().enumerate() {
        let version = index as i64 + 1;
        if version <= current {
            continue;
        }
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.execute(
            "INSERT INTO schema_migrations (version) VALUES (?)",
            params![version],
        )?;
        tx.commit()?;
        tracing::info!(version, "Applied DuckDB migration");
    }

    Ok(())
}

/// DuckDB analytics engine
pub struct Analytics {
    conn: Connection,
}

impl Analytics {
    /// Open or create the analytics database and bring its schema up to date
    pub fn new(path: &str) -> anyhow::Result<Self> {
        Self::from_connection(Connection::open(path)?)
    }

    /// An in-memory analytics database, for tests
    #[cfg(test)]
    pub fn open_in_memory() -> anyhow::Result<Self> {
        Self::from_connection(Connection::open_in_memory()?)
    }

    fn from_connection(mut conn: Connection) -> anyhow::Result<Self> {
        run_migrations(&mut conn)?;
        Ok(Self { conn })
    }

    /// Roll up usage records from SQLite into the daily table
    pub fn rollup_usage(&mut self, records: &[UsageRecord]) -> anyhow::Result<()> {
        if records.is_empty() {
            return Ok(());
        }

        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO daily_usage_by_model
                     (date, tenant_id, engine, model_id, model_revision, total_duration_seconds, job_count)
                 VALUES (?, ?, ?, ?, ?, ?, 1)
                 ON CONFLICT (date, tenant_id, engine, model_id, model_revision)
                 DO UPDATE SET
                    total_duration_seconds = total_duration_seconds + excluded.total_duration_seconds,
                    job_count = job_count + 1",
            )?;

            for record in records {
                let date = chrono::DateTime::from_timestamp(record.created_at, 0)
                    .map(|dt| dt.format("%Y-%m-%d").to_string())
                    .unwrap_or_else(|| "1970-01-01".to_string());

                stmt.execute(params![
                    date,
                    record.tenant_id,
                    record.engine,
                    record.model_id,
                    record.model_revision.as_deref().unwrap_or(""),
                    record.duration_seconds,
                ])?;
            }
        }
        tx.commit()?;

        tracing::debug!(count = records.len(), "Rolled up usage records");
        Ok(())
    }

    /// Generate (or regenerate) the monthly usage rows for `month` (`YYYY-MM`)
    /// from the daily table
    pub fn generate_monthly_summary(&mut self, month: &str) -> anyhow::Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM monthly_usage WHERE month = ?", params![month])?;
        tx.execute(
            r#"
            INSERT INTO monthly_usage
                (month, tenant_id, engine, model_id, model_revision, total_duration_seconds, job_count)
            SELECT
                ? AS month,
                tenant_id,
                engine,
                model_id,
                model_revision,
                SUM(total_duration_seconds),
                SUM(job_count)
            FROM daily_usage_by_model
            WHERE strftime(date, '%Y-%m') = ?
            GROUP BY tenant_id, engine, model_id, model_revision
            "#,
            params![month, month],
        )?;
        tx.commit()?;

        tracing::info!(month = %month, "Generated monthly usage summary");
        Ok(())
    }

    /// All rolled-up usage for one tenant, by engine and model
    pub fn tenant_usage_by_model(&self, tenant_id: &str) -> anyhow::Result<Vec<ModelUsage>> {
        let mut stmt = self.conn.prepare(
            r#"
            SELECT engine, model_id, model_revision,
                   SUM(total_duration_seconds), CAST(SUM(job_count) AS BIGINT)
            FROM daily_usage_by_model
            WHERE tenant_id = ?
            GROUP BY engine, model_id, model_revision
            ORDER BY engine, model_id, model_revision
            "#,
        )?;

        let usage = stmt
            .query_map(params![tenant_id], |row| {
                let revision: String = row.get(2)?;
                Ok(ModelUsage {
                    engine: row.get(0)?,
                    model_id: row.get(1)?,
                    model_revision: (!revision.is_empty()).then_some(revision),
                    duration_seconds: row.get(3)?,
                    job_count: row.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(usage)
    }

    /// Usage for one tenant in one month (`YYYY-MM`), from the monthly table
    pub fn get_tenant_usage(&self, tenant_id: &str, month: &str) -> anyhow::Result<TenantUsage> {
        let mut stmt = self.conn.prepare(
            "SELECT coalesce(SUM(total_duration_seconds), 0), CAST(coalesce(SUM(job_count), 0) AS BIGINT)
             FROM monthly_usage
             WHERE tenant_id = ? AND month = ?",
        )?;

        let usage = stmt.query_row(params![tenant_id, month], |row| {
            Ok(TenantUsage {
                tenant_id: tenant_id.to_string(),
                month: month.to_string(),
                total_duration_seconds: row.get(0)?,
                job_count: row.get(1)?,
            })
        })?;

        Ok(usage)
    }

    /// Usage by engine and model over all tenants, between two dates (inclusive)
    pub fn get_usage_by_model(
        &self,
        start_date: &str,
        end_date: &str,
    ) -> anyhow::Result<Vec<ModelUsage>> {
        let mut stmt = self.conn.prepare(
            r#"
            SELECT
                engine,
                model_id,
                model_revision,
                SUM(total_duration_seconds) AS duration,
                CAST(SUM(job_count) AS BIGINT) AS jobs
            FROM daily_usage_by_model
            WHERE date >= CAST(? AS DATE) AND date <= CAST(? AS DATE)
            GROUP BY engine, model_id, model_revision
            ORDER BY duration DESC
            "#,
        )?;

        let usage = stmt
            .query_map(params![start_date, end_date], |row| {
                let revision: String = row.get(2)?;
                Ok(ModelUsage {
                    engine: row.get(0)?,
                    model_id: row.get(1)?,
                    model_revision: (!revision.is_empty()).then_some(revision),
                    duration_seconds: row.get(3)?,
                    job_count: row.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(usage)
    }

    /// Tenants with the most audio in one month (`YYYY-MM`)
    pub fn get_top_tenants(&self, limit: i32, month: &str) -> anyhow::Result<Vec<TenantUsage>> {
        let mut stmt = self.conn.prepare(
            r#"
            SELECT tenant_id, month, SUM(total_duration_seconds) AS duration,
                   CAST(SUM(job_count) AS BIGINT)
            FROM monthly_usage
            WHERE month = ?
            GROUP BY tenant_id, month
            ORDER BY duration DESC
            LIMIT ?
            "#,
        )?;

        let tenants = stmt
            .query_map(params![month, limit], |row| {
                Ok(TenantUsage {
                    tenant_id: row.get(0)?,
                    month: row.get(1)?,
                    total_duration_seconds: row.get(2)?,
                    job_count: row.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(tenants)
    }

    /// Usage totals for one tenant: everything rolled up here plus the records
    /// still waiting in SQLite. Hold the same lock the aggregation loop holds,
    /// so a batch is not counted twice while it moves between the two.
    pub fn account_usage(&self, db: &Database, tenant_id: &str) -> anyhow::Result<AccountUsage> {
        let mut totals: BTreeMap<(String, String, Option<String>), (f64, i64)> = BTreeMap::new();

        for m in self.tenant_usage_by_model(tenant_id)? {
            let entry = totals
                .entry((m.engine, m.model_id, m.model_revision))
                .or_default();
            entry.0 += m.duration_seconds;
            entry.1 += m.job_count;
        }
        for r in db.get_pending_usage_for_tenant(tenant_id)? {
            let entry = totals
                .entry((r.engine, r.model_id, r.model_revision))
                .or_default();
            entry.0 += r.duration_seconds;
            entry.1 += 1;
        }

        let by_model = totals
            .into_iter()
            .map(
                |((engine, model_id, model_revision), (duration_seconds, job_count))| ModelUsage {
                    engine,
                    model_id,
                    model_revision,
                    duration_seconds,
                    job_count,
                },
            )
            .collect();

        Ok(AccountUsage::from_models(by_model))
    }
}

/// Usage for one tenant in one month
#[derive(Debug, Clone, PartialEq)]
pub struct TenantUsage {
    pub tenant_id: String,
    pub month: String,
    pub total_duration_seconds: f64,
    pub job_count: i64,
}

/// Move one batch of usage records from SQLite into the analytics database
pub fn rollup_batch(analytics: &Mutex<Analytics>, db: &Database) -> anyhow::Result<usize> {
    let mut analytics = analytics.lock().unwrap();

    let records = db.get_usage_records_for_rollup(1000)?;
    if records.is_empty() {
        return Ok(0);
    }
    let max_id = records.iter().map(|r| r.id).max().unwrap_or(0);

    analytics.rollup_usage(&records)?;
    db.delete_usage_records(max_id)?;

    Ok(records.len())
}

/// Run the analytics aggregation loop
pub async fn run_aggregation_loop(db: Arc<Database>, analytics: Arc<Mutex<Analytics>>) {
    tracing::info!("Analytics aggregation loop started");

    loop {
        // Roll up usage records every minute
        tokio::time::sleep(Duration::from_secs(60)).await;

        if let Err(e) = rollup_batch(&analytics, &db) {
            tracing::error!(error = %e, "Failed to roll up usage");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::NewUsage;

    // 2026-01-05 and 2026-01-06, 12:00 UTC; 2026-02-02 12:00 UTC
    const JAN_5: i64 = 1_767_614_400;
    const JAN_6: i64 = 1_767_700_800;
    const FEB_2: i64 = 1_770_033_600;

    fn record(
        id: i64,
        tenant: &str,
        engine: &str,
        model: &str,
        revision: Option<&str>,
        seconds: f64,
        at: i64,
    ) -> UsageRecord {
        UsageRecord {
            id,
            tenant_id: tenant.to_string(),
            job_id: format!("job_{id}"),
            duration_seconds: seconds,
            engine: engine.to_string(),
            model_id: model.to_string(),
            model_revision: revision.map(str::to_string),
            created_at: at,
        }
    }

    fn synthetic_jobs() -> Vec<UsageRecord> {
        vec![
            record(
                1,
                "tenant_rates",
                "tinyasr",
                "en-ru-uk",
                Some("rev1"),
                3600.0,
                JAN_5,
            ),
            record(
                2,
                "tenant_rates",
                "tinyasr",
                "en-ru-uk",
                Some("rev1"),
                1800.0,
                JAN_5,
            ),
            record(
                3,
                "tenant_rates",
                "tinyasr",
                "en-ru-uk",
                Some("rev1"),
                1800.0,
                JAN_6,
            ),
            record(
                4,
                "tenant_rates",
                "whisper",
                "large-v3-turbo",
                None,
                900.0,
                JAN_6,
            ),
            record(
                5,
                "tenant_fx",
                "tinyasr",
                "en-ru-uk",
                Some("rev1"),
                7200.0,
                JAN_6,
            ),
            record(
                6,
                "tenant_fx",
                "tinyasr",
                "en-ru-uk",
                Some("rev1"),
                3600.0,
                FEB_2,
            ),
        ]
    }

    fn hours(seconds: f64) -> f64 {
        seconds / 3600.0
    }

    #[test]
    fn rollups_give_hours_per_tenant_and_model() {
        let mut analytics = Analytics::open_in_memory().unwrap();
        let jobs = synthetic_jobs();
        // Two batches, so the upsert path is used across calls too
        analytics.rollup_usage(&jobs[..2]).unwrap();
        analytics.rollup_usage(&jobs[2..]).unwrap();

        let rates = analytics.tenant_usage_by_model("tenant_rates").unwrap();
        assert_eq!(rates.len(), 2);
        assert_eq!(
            rates[0],
            ModelUsage {
                engine: "tinyasr".to_string(),
                model_id: "en-ru-uk".to_string(),
                model_revision: Some("rev1".to_string()),
                duration_seconds: 7200.0,
                job_count: 3,
            }
        );
        assert_eq!(hours(rates[0].duration_seconds), 2.0);
        assert_eq!(rates[1].engine, "whisper");
        assert_eq!(rates[1].model_revision, None);
        assert_eq!(hours(rates[1].duration_seconds), 0.25);
        assert_eq!(rates[1].job_count, 1);

        let fx = analytics.tenant_usage_by_model("tenant_fx").unwrap();
        assert_eq!(fx.len(), 1);
        assert_eq!(hours(fx[0].duration_seconds), 3.0);
        assert_eq!(fx[0].job_count, 2);

        // Per day: 2026-01-06 only, all tenants
        let jan_6 = analytics
            .get_usage_by_model("2026-01-06", "2026-01-06")
            .unwrap();
        let tiny = jan_6.iter().find(|m| m.engine == "tinyasr").unwrap();
        assert_eq!(hours(tiny.duration_seconds), 2.5);
        assert_eq!(tiny.job_count, 2);

        // Per month
        analytics.generate_monthly_summary("2026-01").unwrap();
        analytics.generate_monthly_summary("2026-02").unwrap();
        let rates_jan = analytics
            .get_tenant_usage("tenant_rates", "2026-01")
            .unwrap();
        assert_eq!(hours(rates_jan.total_duration_seconds), 2.25);
        assert_eq!(rates_jan.job_count, 4);
        let fx_feb = analytics.get_tenant_usage("tenant_fx", "2026-02").unwrap();
        assert_eq!(hours(fx_feb.total_duration_seconds), 1.0);
        assert_eq!(fx_feb.job_count, 1);

        let top = analytics.get_top_tenants(10, "2026-01").unwrap();
        assert_eq!(top[0].tenant_id, "tenant_rates");
        assert_eq!(top[1].tenant_id, "tenant_fx");
        assert_eq!(hours(top[1].total_duration_seconds), 2.0);

        // Regenerating a month replaces it rather than adding to it
        analytics.generate_monthly_summary("2026-01").unwrap();
        let again = analytics
            .get_tenant_usage("tenant_rates", "2026-01")
            .unwrap();
        assert_eq!(again, rates_jan);
    }

    #[test]
    fn account_usage_counts_rolled_up_and_pending_records_once() {
        let db = Database::new(":memory:").unwrap();
        db.migrate().unwrap();
        let analytics = Mutex::new(Analytics::open_in_memory().unwrap());

        let usage = |job: &'static str, seconds: f64| NewUsage {
            tenant_id: "tenant_rates",
            job_id: job,
            duration_seconds: seconds,
            engine: "tinyasr",
            model_id: "en-ru-uk",
            model_revision: Some("rev1"),
        };
        db.record_usage(&usage("job_1", 3600.0)).unwrap();
        db.record_usage(&usage("job_2", 1800.0)).unwrap();
        assert_eq!(rollup_batch(&analytics, &db).unwrap(), 2);
        db.record_usage(&usage("job_3", 900.0)).unwrap();

        let totals = analytics
            .lock()
            .unwrap()
            .account_usage(&db, "tenant_rates")
            .unwrap();
        assert_eq!(totals.total_duration_seconds, 6300.0);
        assert_eq!(totals.job_count, 3);
        assert_eq!(totals.by_model.len(), 1);

        // After the next rollup the totals are the same
        assert_eq!(rollup_batch(&analytics, &db).unwrap(), 1);
        let after = analytics
            .lock()
            .unwrap()
            .account_usage(&db, "tenant_rates")
            .unwrap();
        assert_eq!(after, totals);

        let other = analytics
            .lock()
            .unwrap()
            .account_usage(&db, "tenant_fx")
            .unwrap();
        assert_eq!(other, AccountUsage::default());
    }

    fn table_exists(conn: &Connection, name: &str) -> bool {
        conn.query_row(
            "SELECT count(*) FROM information_schema.tables WHERE table_name = ?",
            params![name],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
            > 0
    }

    fn columns(conn: &Connection, table: &str) -> Vec<String> {
        let mut stmt = conn
            .prepare("SELECT column_name FROM information_schema.columns WHERE table_name = ?")
            .unwrap();
        stmt.query_map(params![table], |r| r.get(0))
            .unwrap()
            .collect::<Result<Vec<String>, _>>()
            .unwrap()
    }

    #[test]
    fn migration_from_old_schema_keeps_durations_and_drops_cost() {
        // An analytics database written before migrations were numbered
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(MIGRATION_0001_INITIAL).unwrap();
        conn.execute_batch(
            "INSERT INTO daily_usage VALUES
                 ('2026-01-05', 'tenant_rates', 'standard', 5400.0, 0, 2),
                 ('2026-01-06', 'tenant_rates', 'fast', 900.5, 0, 1),
                 ('2026-01-06', 'tenant_fx', 'standard', 7200.0, 0, 1);
             INSERT INTO monthly_billing VALUES
                 ('2026-01', 'tenant_rates', 6300.5, 0, 3),
                 ('2026-01', 'tenant_fx', 7200.0, 0, 1);",
        )
        .unwrap();

        let mut analytics = Analytics::from_connection(conn).unwrap();

        assert!(!table_exists(&analytics.conn, "daily_usage"));
        assert!(!table_exists(&analytics.conn, "monthly_billing"));
        for table in ["daily_usage_by_model", "monthly_usage"] {
            let cols = columns(&analytics.conn, table);
            assert!(
                !cols.iter().any(|c| c.contains("cost")),
                "{table}: {cols:?}"
            );
            assert!(cols.contains(&"total_duration_seconds".to_string()));
        }

        // Daily durations and job counts are kept, under the old tier label
        let rates = analytics.tenant_usage_by_model("tenant_rates").unwrap();
        assert_eq!(
            rates
                .iter()
                .map(|m| (m.model_id.as_str(), m.duration_seconds, m.job_count))
                .collect::<Vec<_>>(),
            vec![("legacy:fast", 900.5, 1), ("legacy:standard", 5400.0, 2)]
        );
        assert!(rates.iter().all(|m| m.engine == "unknown"));

        // Monthly totals are kept
        let jan = analytics
            .get_tenant_usage("tenant_rates", "2026-01")
            .unwrap();
        assert_eq!((jan.total_duration_seconds, jan.job_count), (6300.5, 3));
        let fx = analytics.get_tenant_usage("tenant_fx", "2026-01").unwrap();
        assert_eq!((fx.total_duration_seconds, fx.job_count), (7200.0, 1));

        // Regenerating the month from the migrated daily rows gives the same totals
        analytics.generate_monthly_summary("2026-01").unwrap();
        assert_eq!(
            analytics
                .get_tenant_usage("tenant_rates", "2026-01")
                .unwrap(),
            jan
        );

        // New usage rolls up next to the migrated rows; migrating again is a no-op
        analytics
            .rollup_usage(&[record(
                9,
                "tenant_rates",
                "tinyasr",
                "en-ru-uk",
                None,
                60.0,
                JAN_6,
            )])
            .unwrap();
        run_migrations(&mut analytics.conn).unwrap();
        assert_eq!(
            analytics
                .tenant_usage_by_model("tenant_rates")
                .unwrap()
                .len(),
            3
        );
    }
}

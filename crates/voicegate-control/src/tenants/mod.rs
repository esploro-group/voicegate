//! Tenant management

use std::sync::{Arc, Mutex};

use crate::analytics::Analytics;
use crate::db::{Database, RateLimits, TenantRow};
use voicegate_common::{Account, Tenant};

/// Tenant service
pub struct TenantService {
    db: Arc<Database>,
    analytics: Arc<Mutex<Analytics>>,
}

impl TenantService {
    pub fn new(db: Arc<Database>, analytics: Arc<Mutex<Analytics>>) -> Self {
        Self { db, analytics }
    }

    /// Create a new tenant (a desk or team)
    pub fn create_tenant(&self, email: &str) -> anyhow::Result<(Tenant, String)> {
        let (tenant_id, api_key) = self.db.create_tenant(email)?;

        let tenant = Tenant {
            id: tenant_id,
            email: email.to_string(),
            api_key_hash: String::new(), // Don't expose hash
            monthly_limit_minutes: None,
            is_active: true,
            created_at: chrono::Utc::now().timestamp(),
            updated_at: chrono::Utc::now().timestamp(),
        };

        Ok((tenant, api_key))
    }

    /// Authenticate by API key
    pub fn authenticate(&self, api_key: &str) -> anyhow::Result<Option<Tenant>> {
        let row = self.db.get_tenant_by_api_key(api_key)?;

        Ok(row.map(|r| self.row_to_tenant(r)))
    }

    /// Account for the API response: contact email and usage totals.
    /// `None` if there is no such tenant.
    pub fn get_account(&self, tenant_id: &str) -> anyhow::Result<Option<Account>> {
        let Some(row) = self.db.get_tenant_by_id(tenant_id)? else {
            return Ok(None);
        };
        let usage = self
            .analytics
            .lock()
            .unwrap()
            .account_usage(&self.db, tenant_id)?;

        Ok(Some(self.row_to_tenant(row).to_account(usage)))
    }

    /// Check rate limits
    pub fn check_rate_limits(&self, tenant_id: &str) -> anyhow::Result<RateLimits> {
        let limits = self.db.get_rate_limits(tenant_id)?;
        Ok(limits.unwrap_or(RateLimits {
            requests_per_minute: 60,
            concurrent_streams: 10,
            max_audio_duration_seconds: 14400,
        }))
    }

    fn row_to_tenant(&self, row: TenantRow) -> Tenant {
        Tenant {
            id: row.id,
            email: row.email,
            api_key_hash: String::new(),
            monthly_limit_minutes: row.monthly_limit_minutes,
            is_active: row.is_active == 1,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

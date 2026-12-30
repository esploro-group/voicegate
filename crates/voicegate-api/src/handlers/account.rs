//! Account handlers

use crate::state::AppState;
use voicegate_common::{Account, ControlPlaneError, VoicegateError};

/// Get the caller's account: contact email and usage totals from the control plane
pub async fn get_account(state: &AppState, tenant_id: &str) -> Result<Account, VoicegateError> {
    state
        .control
        .get_account(tenant_id)
        .await
        .map_err(|e| match e {
            ControlPlaneError::NotFound(msg) => VoicegateError::NotFound(msg),
            other => VoicegateError::Internal(format!("Failed to read account usage: {other}")),
        })
}

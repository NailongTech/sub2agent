//! `GET /v1/quota` and `POST /v1/quota/refresh`: the allowance windows of the
//! pool's accounts.

use serde::{Deserialize, Serialize};

use super::empty;

pub const QUOTA_PATH: &str = "/v1/quota";
pub const QUOTA_REFRESH_PATH: &str = "/v1/quota/refresh";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct QuotaWindow {
    /// The models a window covers, where an account has more than one set.
    #[serde(skip_serializing_if = "empty")]
    pub group: String,
    /// "5h", "weekly", or the CLI's own name ("weekly_opus").
    pub name: String,
    pub used_percent: f64,
    /// Unix seconds; 0 unknown.
    #[serde(skip_serializing_if = "empty")]
    pub resets_at: i64,
}

/// The last reading of one account.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AccountQuota {
    pub agent: String,
    /// The account's name for an admin; "#1", "#2" for others.
    pub account: String,
    /// The last good reading; 0 never.
    #[serde(skip_serializing_if = "empty")]
    pub read_at: i64,
    #[serde(skip_serializing_if = "empty")]
    pub tried_at: i64,
    /// Why the last attempt failed.
    #[serde(skip_serializing_if = "empty")]
    pub error: String,
    pub windows: Vec<QuotaWindow>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct QuotaResponse {
    pub accounts: Vec<AccountQuota>,
}

/// Asks for fresh readings (an admin's key only) of one account, of one
/// agent's accounts or, both empty, of all.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct QuotaRefreshRequest {
    #[serde(skip_serializing_if = "empty")]
    pub agent: String,
    #[serde(skip_serializing_if = "empty")]
    pub account: String,
}

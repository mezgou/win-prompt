//! Codex app-server 0.180.0 wire contract. Unknown fields are never forwarded.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;
use serde_json::{Value, json};

pub(super) enum Call<'a> {
    Initialize,
    Gateway,
    Account,
    Limits,
    Activity,
    SignIn,
    Cancel(&'a str),
}

impl Call<'_> {
    pub(super) fn message(&self, id: u32) -> Value {
        let (method, params) = match self {
            Self::Initialize => (
                "initialize",
                json!({
                    "clientInfo": {
                        "name": "winprompt",
                        "title": "WinPrompt",
                        "version": env!("CARGO_PKG_VERSION"),
                    },
                    "capabilities": { "explicitGatewayOauth": true },
                }),
            ),
            Self::Gateway => ("account/gatewayOAuth/read", json!({})),
            Self::Account => ("account/read", json!({"refreshToken": false})),
            Self::Limits => (
                "account/rateLimits/read",
                json!({"excludeResetCreditDetails": true}),
            ),
            Self::Activity => ("account/usage/read", json!({})),
            Self::SignIn => ("account/login/start", json!({"type": "chatgpt"})),
            Self::Cancel(login_id) => ("account/login/cancel", json!({"loginId": login_id})),
        };

        json!({"id": id, "method": method, "params": params})
    }
}

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
pub(super) enum RequestId {
    Number(i64),
    Text(String),
}

#[derive(Deserialize)]
pub(super) struct Envelope<'a> {
    #[serde(default, borrow, deserialize_with = "present")]
    pub(super) jsonrpc: Option<&'a RawValue>,
    #[serde(default, borrow, deserialize_with = "present")]
    pub(super) id: Option<&'a RawValue>,
    #[serde(default, borrow, deserialize_with = "present")]
    pub(super) method: Option<&'a RawValue>,
    #[serde(default, borrow, deserialize_with = "present")]
    pub(super) params: Option<&'a RawValue>,
    #[serde(default, borrow, deserialize_with = "present")]
    pub(super) result: Option<&'a RawValue>,
    #[serde(default, borrow, deserialize_with = "present")]
    pub(super) error: Option<&'a RawValue>,
}

/// Keep explicit null distinct from an absent envelope member.
fn present<'de, D: Deserializer<'de>>(field: D) -> Result<Option<&'de RawValue>, D::Error> {
    <&RawValue>::deserialize(field).map(Some)
}

#[derive(Deserialize)]
pub(super) struct RpcError<'a> {
    pub(super) code: i64,
    #[serde(borrow)]
    pub(super) message: &'a RawValue,
    #[serde(borrow)]
    pub(super) data: Option<&'a RawValue>,
}

/// Optional data must not prevent recovery of a sibling field such as the valid
/// login ID to cancel or the other unit of a server retry interval.
fn independent<'de, D, T>(field: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    let raw = <&RawValue>::deserialize(field)?;
    Ok(serde_json::from_str(raw.get()).ok())
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Retry {
    #[serde(default, deserialize_with = "independent")]
    pub(super) retry_after_ms: Option<u64>,
    #[serde(default, deserialize_with = "independent")]
    pub(super) retry_after_seconds: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Initialized {
    pub(super) codex_home: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Gateway {
    pub(super) provider_id: String,
    pub(super) required: bool,
    pub(super) error: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AccountRead<'a> {
    pub(super) requires_openai_auth: bool,
    pub(super) user_id: Option<String>,
    #[serde(borrow)]
    pub(super) workspace_routing: Option<&'a RawValue>,
    // A missing member must not deserialize as an explicit signed-out null.
    #[serde(borrow)]
    pub(super) account: &'a RawValue,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Routing {
    pub(super) chatgpt_account_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Account {
    #[serde(rename = "type")]
    pub(super) kind: String,
    #[serde(default, deserialize_with = "independent")]
    pub(super) plan_type: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Login {
    #[serde(rename = "type", default, deserialize_with = "independent")]
    pub(super) kind: Option<String>,
    pub(super) login_id: Option<String>,
    #[serde(default, deserialize_with = "independent")]
    pub(super) auth_url: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Completed {
    pub(super) login_id: Option<String>,
    pub(super) success: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AccountUpdate {
    pub(super) reason: Option<String>,
    pub(super) auth_mode: Option<String>,
    pub(super) account_id: Option<String>,
    pub(super) user_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct QuotaOwner {
    pub(super) account_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Limits<'a> {
    #[serde(borrow)]
    pub(super) account_id: Option<&'a RawValue>,
    #[serde(borrow)]
    pub(super) rate_limits_by_limit_id: Option<&'a RawValue>,
    #[serde(borrow)]
    pub(super) rate_limits: Option<&'a RawValue>,
    #[serde(borrow)]
    pub(super) ordinary_usage_allowed: Option<&'a RawValue>,
    #[serde(borrow)]
    pub(super) rate_limit_reset_credits: Option<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Bucket<'a> {
    #[serde(borrow)]
    pub(super) limit_id: Option<&'a RawValue>,
    #[serde(borrow)]
    pub(super) limit_name: Option<&'a RawValue>,
    #[serde(borrow)]
    pub(super) primary: Option<&'a RawValue>,
    #[serde(borrow)]
    pub(super) secondary: Option<&'a RawValue>,
    #[serde(borrow)]
    pub(super) credits: Option<&'a RawValue>,
    #[serde(borrow)]
    pub(super) individual_limit: Option<&'a RawValue>,
    #[serde(borrow)]
    pub(super) spend_control_reached: Option<&'a RawValue>,
    #[serde(borrow)]
    pub(super) rate_limit_reached_type: Option<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Window<'a> {
    #[serde(borrow)]
    pub(super) used_percent: Option<&'a RawValue>,
    #[serde(borrow)]
    pub(super) window_duration_mins: Option<&'a RawValue>,
    #[serde(borrow)]
    pub(super) resets_at: Option<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Credits<'a> {
    #[serde(borrow)]
    pub(super) balance: Option<&'a RawValue>,
    #[serde(borrow)]
    pub(super) has_credits: Option<&'a RawValue>,
    #[serde(borrow)]
    pub(super) unlimited: Option<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ResetCredits {
    pub(super) available_count: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Spend<'a> {
    #[serde(borrow)]
    pub(super) limit: Option<&'a RawValue>,
    #[serde(borrow)]
    pub(super) used: Option<&'a RawValue>,
    #[serde(default, borrow, deserialize_with = "present")]
    pub(super) unit: Option<&'a RawValue>,
    #[serde(borrow)]
    pub(super) remaining_percent: Option<&'a RawValue>,
    #[serde(borrow)]
    pub(super) resets_at: Option<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Usage<'a> {
    #[serde(borrow)]
    pub(super) summary: Option<&'a RawValue>,
    #[serde(borrow)]
    pub(super) daily_usage_buckets: Option<&'a RawValue>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Summary<'a> {
    #[serde(borrow)]
    pub(super) lifetime_tokens: Option<&'a RawValue>,
    #[serde(borrow)]
    pub(super) peak_daily_tokens: Option<&'a RawValue>,
    #[serde(borrow)]
    pub(super) current_streak_days: Option<&'a RawValue>,
    #[serde(borrow)]
    pub(super) longest_streak_days: Option<&'a RawValue>,
    #[serde(borrow)]
    pub(super) longest_running_turn_sec: Option<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Day {
    pub(super) start_date: String,
    pub(super) tokens: i64,
}

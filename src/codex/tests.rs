//! Synthetic 0.180.0 profiles. This peer cannot start a real CLI or browser.

use std::collections::VecDeque;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use super::{Transport, read, supports_cli};
use crate::domain::account::{AccountKind, AccountSnapshot, Action, Cap, Failure, Slot};

const HOME: &str = r"C:\Synthetic\Codex";
const SENTINEL: &str = "SECRET-NEVER-FORWARD";

#[test]
fn cli_profile_requires_a_stable_release_and_an_exact_version_line() {
    assert!(supports_cli(b"codex-cli 0.180.0+build.2"));
    assert!(supports_cli(b"codex-cli 0.1000.0"));

    for line in [
        "codex-cli 0.99.99",
        "codex-cli 0.181.0-alpha.1",
        "codex-cli 1.0.0",
        "codex-cli 0.180",
        "codex-cli 0.0180.0",
        "codex-cli 0.180.0 extra",
        "other-cli 0.180.0",
    ] {
        assert!(!supports_cli(line.as_bytes()), "{line}");
    }
    assert!(!supports_cli(b"codex-cli 0.180.0\xff"));
}

#[derive(Default)]
struct Peer {
    frames: VecDeque<Result<Vec<u8>, Failure>>,
    sent: Vec<Value>,
}

impl Transport for Peer {
    fn send(&mut self, message: Value) -> Result<(), Failure> {
        self.sent.push(message);
        Ok(())
    }

    fn receive(&mut self) -> Result<Vec<u8>, Failure> {
        self.frames.pop_front().unwrap_or(Err(Failure::Transport))
    }

    fn cancel(&mut self, message: Value) {
        self.sent.push(message);
    }
}

impl Peer {
    fn push(&mut self, message: Value) {
        self.frames
            .push_back(Ok(serde_json::to_vec(&message).unwrap()));
    }

    fn reply(&mut self, id: u32, result: Value) {
        self.push(json!({"id": id, "result": result}));
    }

    fn failure(&mut self, id: u32, code: i64, data: Value) {
        self.push(json!({"id": id, "error":{"code":code, "message":SENTINEL, "data":data}}));
    }

    fn connected() -> Self {
        let mut peer = Self::default();
        peer.reply(1, json!({"codexHome":HOME}));
        peer.reply(2, json!({"providerId":"openai","required":false}));
        peer
    }

    fn authenticated() -> Self {
        let mut peer = Self::connected();
        peer.reply(3, account("one"));
        peer
    }

    fn refresh(&mut self) -> Result<AccountSnapshot, Failure> {
        read(self, Path::new(HOME), Action::Refresh, |_| {
            panic!("unexpected handoff")
        })
        .result
    }
}

fn account(user: &str) -> Value {
    json!({
        "account": {
            "type":"chatgpt", "planType":"pro", "email":SENTINEL, "workspaceName":SENTINEL,
        },
        "requiresOpenaiAuth":true, "userId":user,
    })
}

fn with_limits(value: Value) -> AccountSnapshot {
    let mut peer = Peer::authenticated();
    peer.reply(4, value);
    peer.reply(5, account("one"));
    peer.refresh().unwrap()
}

#[test]
fn refresh_uses_only_read_methods_and_rejects_unsolicited_requests() {
    let mut peer = Peer::authenticated();
    peer.push(json!({"method":"unrelated/event","params":{"text":SENTINEL}}));
    peer.push(json!({"id":"server","method":"item/commandExecution/requestApproval"}));
    peer.push(json!({"method":"account/updated","params":{"reason":"workspaceRoutingReady"}}));
    peer.push(json!({"method":"account/rateLimits/updated","params":{"rateLimits":{}}}));
    peer.reply(4, json!({"rateLimits":{}, "accountId":SENTINEL}));
    peer.reply(5, account("one"));

    let snapshot = peer.refresh().unwrap();

    assert!(!format!("{snapshot:?}").contains(SENTINEL));
    assert!(!format!("{:?}", peer.sent).contains(SENTINEL));
    assert!(
        peer.sent
            .iter()
            .all(|message| message.get("jsonrpc").is_none())
    );
    assert_eq!(peer.sent.len(), 7);
    assert_eq!(peer.sent[0]["method"], "initialize");
    assert_eq!(peer.sent[0]["params"]["clientInfo"]["name"], "winprompt");
    assert_eq!(
        peer.sent[0]["params"]["capabilities"],
        json!({"explicitGatewayOauth":true})
    );
    assert_eq!(peer.sent[1], json!({"method":"initialized"}));
    assert_eq!(
        peer.sent[2],
        json!({"method":"account/gatewayOAuth/read","id":2,"params":{}})
    );
    assert_eq!(peer.sent[3]["params"], json!({"refreshToken":false}));
    assert_eq!(
        peer.sent[4],
        json!({
            "method":"account/rateLimits/read","id":4,"params":{"excludeResetCreditDetails":true}
        })
    );
    assert_eq!(peer.sent[5]["id"], "server");
    assert_eq!(peer.sent[5]["error"]["code"], -32601);
    assert_eq!(peer.sent[6]["method"], "account/read");
    assert!(snapshot.activity.is_none());
}

#[test]
fn home_and_provider_must_be_verified_before_reading_the_account() {
    let mut peer = Peer::default();
    peer.reply(1, json!({"codexHome":r"C:\Other"}));

    assert_eq!(peer.refresh(), Err(Failure::HomeChanged));
    assert_eq!(peer.sent.len(), 1);

    for gateway in [
        json!({"providerId":"openai", "required":true}),
        json!({"providerId":"custom", "required":false}),
        json!({"providerId":"openai","required":false,"error":SENTINEL}),
    ] {
        let mut peer = Peer::default();
        peer.reply(1, json!({"codexHome":r"\\?\C:\Synthetic\Codex"}));
        peer.reply(2, gateway);

        assert_eq!(peer.refresh(), Err(Failure::UnsupportedProvider));
        assert_eq!(peer.sent.len(), 3);
    }

    let mut peer = Peer::default();
    peer.reply(1, json!({"codexHome":HOME}));
    peer.failure(2, -32601, Value::Null);

    assert_eq!(peer.refresh(), Err(Failure::UnsupportedVersion));
    assert_eq!(peer.sent.len(), 3);
}

#[test]
fn non_subscription_modes_never_read_limits_or_launch_login() {
    for (account, required, expected) in [
        (Value::Null, true, AccountKind::SignedOut),
        (Value::Null, false, AccountKind::Unsupported),
        (json!({"type":"apiKey"}), true, AccountKind::ApiKey),
        (
            json!({"type":"amazonBedrock"}),
            false,
            AccountKind::Unsupported,
        ),
        (
            json!({"type":"unrecognized"}),
            true,
            AccountKind::Unsupported,
        ),
    ] {
        let mut peer = Peer::connected();
        peer.reply(3, json!({"account":account,"requiresOpenaiAuth":required}));

        let snapshot = peer.refresh().unwrap();

        assert_eq!(snapshot.kind, expected);
        assert!(snapshot.limits.is_err());
        assert_eq!(peer.sent.len(), 4);
    }
}

#[test]
fn a_missing_account_is_not_a_signed_out_session() {
    for required in [true, false] {
        let mut peer = Peer::connected();
        peer.reply(3, json!({"requiresOpenaiAuth":required}));

        assert_eq!(peer.refresh(), Err(Failure::Protocol));
        assert_eq!(peer.sent.len(), 4);
    }
}

#[test]
fn a_missing_account_never_authorizes_a_login_request() {
    let mut peer = Peer::connected();
    peer.reply(3, json!({"requiresOpenaiAuth":true}));

    let result = read(&mut peer, Path::new(HOME), Action::SignIn, |_| {
        panic!("unexpected handoff")
    });

    assert_eq!(peer.sent.last().unwrap()["method"], "account/read");
    assert_eq!(result.result, Err(Failure::Protocol));
}

fn contradictory_accounts() -> [Value; 4] {
    [
        json!({"account":null,"requiresOpenaiAuth":true,"workspaceRouting":["alpha"]}),
        json!({"account":null,"requiresOpenaiAuth":true,"userId":" "}),
        json!({"account":null,"requiresOpenaiAuth":true,"userId":"one"}),
        json!({
            "account":null, "requiresOpenaiAuth":true,
            "workspaceRouting":{"chatgptAccountId":"alpha"},
        }),
    ]
}

#[test]
fn missing_or_contradictory_accounts_invalidate_quota_and_login_rechecks() {
    let missing = json!({"requiresOpenaiAuth":true});
    for incomplete in std::iter::once(missing).chain(contradictory_accounts()) {
        let mut peer = Peer::authenticated();
        peer.reply(4, json!({"rateLimits":{"primary":{"usedPercent":26}}}));
        peer.reply(5, incomplete.clone());

        assert_eq!(peer.refresh(), Err(Failure::Protocol));

        let mut peer = signing_in();
        peer.push(json!({
            "method":"account/login/completed","params":{"loginId":"pending","success":true}
        }));
        peer.reply(5, incomplete);

        let result = read(&mut peer, Path::new(HOME), Action::SignIn, |_| Ok(()));

        assert_eq!(result.result, Err(Failure::Protocol));
        assert_eq!(peer.sent.len(), 6);
    }
}

#[test]
fn a_conflicting_owner_never_authorizes_a_login_request() {
    for invalid in contradictory_accounts() {
        let mut peer = Peer::connected();
        peer.reply(3, invalid);

        let result = read(&mut peer, Path::new(HOME), Action::SignIn, |_| {
            panic!("unexpected handoff")
        });

        assert_eq!(peer.sent.last().unwrap()["method"], "account/read");
        assert_eq!(result.result, Err(Failure::Protocol));
    }
}

#[test]
fn empty_and_weekly_only_pro_never_fabricate_another_limit() {
    let empty =
        with_limits(json!({"rateLimitsByLimitId":{}, "rateLimits":{"primary":{"usedPercent":40}}}));
    let weekly = with_limits(json!({
        "rateLimits": {"secondary":{"windowDurationMins":10080,"usedPercent":62,"resetsAt":1700000000}}
    }));

    assert!(empty.limits.unwrap().buckets.is_empty());
    assert_eq!(weekly.plan.as_deref(), Some("pro"));
    let limits = weekly.limits.unwrap();
    let windows = &limits.buckets[0].windows;
    assert_eq!(windows.len(), 1);
    assert_eq!(windows[0].slot, Slot::Secondary);
    assert_eq!(windows[0].remaining, Some(38));
    assert_eq!(windows[0].resets_at, Some(1700000000));
}

#[test]
fn keyed_limits_keep_bucket_slot_and_duration_without_counting_the_mirror() {
    let snapshot = with_limits(json!({
        "rateLimits":{"primary":{"usedPercent":99}},
        "rateLimitsByLimitId":{
            "alpha":{"primary":{"usedPercent":100}},
            "omega":{"primary":{"usedPercent":0},"secondary":{"usedPercent":17,"windowDurationMins":90}},
            "codex":{"limitName":"Main", "primary":{"usedPercent":62,"windowDurationMins":10080},
                     "secondary":{"usedPercent":26,"windowDurationMins":300}},
        },
        "ordinaryUsageAllowed":false,
        "rateLimitResetCredits":{"availableCount":4,"credits":[{}]},
    }));

    let limits = snapshot.limits.unwrap();
    let buckets = &limits.buckets;
    assert_eq!(
        buckets.iter().map(|b| b.id.as_str()).collect::<Vec<_>>(),
        ["codex", "alpha", "omega"]
    );
    assert_eq!(buckets[0].windows[0].slot, Slot::Secondary);
    assert_eq!(buckets[0].windows[0].remaining, Some(74));
    assert_eq!(buckets[0].windows[1].remaining, Some(38));
    assert_eq!(buckets[1].windows[0].remaining, Some(0));
    assert_eq!(buckets[2].windows[1].duration_mins, None);
    assert_eq!(buckets[2].windows[1].remaining, Some(100));
    assert_eq!(limits.ordinary_usage_allowed, Some(false));
    assert_eq!(limits.available_resets, Some(4));
}

#[test]
fn malformed_fields_do_not_erase_other_evidence_or_overflow() {
    let snapshot = with_limits(json!({
        "rateLimits":{
            "primary":{"usedPercent":i32::MIN, "windowDurationMins":-1, "resetsAt":i64::MAX},
            "secondary":{"usedPercent":i32::MAX, "windowDurationMins":"none", "resetsAt":-1},
            "credits":{"unlimited":true,"balance":"not a number","hasCredits":"yes"},
        }
    }));
    let unknown = with_limits(json!({
        "rateLimits":{"primary":{"usedPercent":null,"windowDurationMins":300}}
    }));

    let limits = snapshot.limits.unwrap();
    let bucket = &limits.buckets[0];
    assert_eq!(bucket.windows[0].remaining, Some(100));
    assert_eq!(bucket.windows[1].remaining, Some(0));
    assert!(
        bucket
            .windows
            .iter()
            .all(|w| w.duration_mins.is_none() && w.resets_at.is_none())
    );
    let credits = bucket.credits.as_ref().unwrap();
    assert_eq!(credits.unlimited, Some(true));
    assert_eq!(credits.balance, None);
    assert_eq!(credits.available, None);
    let unknown = unknown.limits.unwrap();
    assert_eq!(unknown.buckets[0].windows[0].remaining, None);
    assert_eq!(unknown.buckets[0].windows[0].duration_mins, Some(300));
    assert_eq!(unknown.ordinary_usage_allowed, None);
}

#[test]
fn credit_balances_and_spending_caps_keep_exact_units_and_independent_decisions() {
    let snapshot = with_limits(json!({
        "rateLimitsByLimitId":{
            "a":{"credits":{"hasCredits":true, "balance":"0.000000000001","unlimited":false}},
            "b":{"individualLimit":{"limit":"100.00","used":"24.50","unit":"usd","remainingPercent":75},
                 "spendControlReached":true,"rateLimitReachedType":"workspace_owner_credits_depleted"},
            "c":{"individualLimit":{"limit":"unlimited","used":"73.40","remainingPercent":100}},
        }
    }));

    let limits = snapshot.limits.unwrap();
    let buckets = &limits.buckets;
    assert!(buckets.iter().all(|bucket| bucket.windows.is_empty()));
    let credits = buckets[0].credits.as_ref().unwrap();
    assert_eq!(credits.balance.as_deref(), Some("0.000000000001"));
    assert_eq!(credits.available, Some(true));
    let spend = buckets[1].spend.as_ref().unwrap();
    assert_eq!(spend.used.as_deref(), Some("24.50"));
    assert_eq!(spend.unit.as_deref(), Some("usd"));
    assert_eq!(spend.remaining, Some(75));
    assert!(matches!(&spend.cap,Some(Cap::Finite(value)) if value=="100.00"));
    assert_eq!(buckets[1].spend_control_reached, Some(true));
    assert_eq!(
        buckets[1].reached_type.as_deref(),
        Some("workspace_owner_credits_depleted")
    );
    let unlimited = buckets[2].spend.as_ref().unwrap();
    assert!(matches!(unlimited.cap, Some(Cap::Unlimited)));
    assert_eq!(unlimited.unit.as_deref(), Some("credit"));
    assert_eq!(unlimited.remaining, None);
}

#[test]
fn changed_user_workspace_or_sign_out_discards_the_in_flight_limits() {
    let mut user = Peer::authenticated();
    user.reply(4, json!({"rateLimits":{}}));
    user.reply(5, account("two"));
    assert_eq!(user.refresh(), Err(Failure::IdentityChanged));

    let mut workspace = Peer::authenticated();
    workspace.reply(4, json!({"rateLimits":{}, "accountId":"first"}));
    let mut changed = account("one");
    changed["workspaceRouting"] = json!({"chatgptAccountId":"second"});
    workspace.reply(5, changed);
    assert_eq!(workspace.refresh(), Err(Failure::IdentityChanged));

    let mut conflicting = Peer::authenticated();
    conflicting.push(json!({"method":"account/rateLimits/updated","params":{"accountId":"two"}}));
    conflicting.reply(4, json!({"rateLimits":{},"accountId":"one"}));
    conflicting.reply(5, account("one"));
    assert_eq!(conflicting.refresh(), Err(Failure::IdentityChanged));

    let mut logout = Peer::authenticated();
    logout.reply(4, json!({"rateLimits":{"primary":{"usedPercent":1}}}));
    logout.reply(5, json!({"account":null,"requiresOpenaiAuth":true}));
    let cleared = logout.refresh().unwrap();
    assert_eq!(cleared.kind, AccountKind::SignedOut);
    assert!(cleared.limits.is_err());
    assert!(cleared.identity.user.is_none());
}

#[test]
fn independently_requested_activity_preserves_dates_and_unfamiliar_plans() {
    let mut peer = Peer::authenticated();
    peer.reply(4, json!({"rateLimits":{}}));
    peer.reply(
        5,
        json!({
            "summary":{"lifetimeTokens":9001,"currentStreakDays":-1},
            "dailyUsageBuckets":[{"startDate":"2024-02-29","tokens":3}],
        }),
    );
    let mut observed = account("one");
    observed["account"]["planType"] = json!("New Edition");
    peer.reply(6, observed);

    let snapshot = read(
        &mut peer,
        Path::new(HOME),
        Action::Activity,
        |_| unreachable!(),
    )
    .result
    .unwrap();

    assert_eq!(snapshot.plan.as_deref(), Some("New Edition"));
    assert_eq!(peer.sent[5]["method"], "account/usage/read");
    assert_eq!(peer.sent[5]["params"], json!({}));
    let activity = snapshot.activity.unwrap().unwrap();
    assert_eq!(activity.lifetime_tokens, Some(9001));
    assert_eq!(activity.current_streak_days, None);
    assert_eq!(activity.daily.unwrap(), [("2024-02-29".to_string(), 3)]);
}

#[test]
fn missing_activity_method_keeps_verified_limits() {
    let mut peer = Peer::authenticated();
    peer.reply(4, json!({"rateLimits":{"primary":{"usedPercent":26}}}));
    peer.failure(5, -32601, Value::Null);
    peer.reply(6, account("one"));

    let snapshot = read(
        &mut peer,
        Path::new(HOME),
        Action::Activity,
        |_| unreachable!(),
    )
    .result
    .unwrap();

    assert!(matches!(
        snapshot.activity,
        Some(Err(Failure::UnsupportedVersion))
    ));
    let limits = snapshot.limits.unwrap();
    assert_eq!(limits.buckets[0].windows[0].remaining, Some(74));
}

#[test]
fn missing_limits_method_keeps_activity_without_reusing_an_old_quota() {
    use crate::account_fixture::{USER, snapshot};
    use crate::app::schedule::{Account, Now};

    let now = Now {
        unix: 1,
        elapsed: Duration::from_secs(1),
    };
    let mut state = Account::default();
    state.connect(now);
    state.visible(true, now);
    let initial = state.due(now).unwrap();
    state.started(initial, now);
    let previous = snapshot("alpha");
    assert!(state.finish(initial, Ok(previous.clone()), now));

    let mut owner = scoped_account("alpha");
    owner["userId"] = json!(USER);
    let mut peer = Peer::connected();
    peer.reply(3, owner.clone());
    peer.failure(4, -32601, Value::Null);
    peer.reply(5, json!({"summary":{"lifetimeTokens":81234}}));
    peer.reply(6, owner);
    state.manual(Action::Activity, now);
    let request = state.due(now).unwrap();
    state.started(request, now);
    let reply = read(
        &mut peer,
        Path::new(HOME),
        request.action,
        |_| unreachable!(),
    );
    assert!(state.finish(request, reply, now));

    let current = state.snapshot().unwrap();
    assert!(current.identity.same_scope(&previous.identity));
    assert_eq!(
        current.limits.as_ref().err(),
        Some(&Failure::UnsupportedVersion)
    );
    assert!(!state.stale());
    assert_eq!(state.last_success(), None);
    let activity = current.activity.as_ref().unwrap().as_ref().unwrap();
    assert_eq!(activity.lifetime_tokens, Some(81234));
    assert_eq!(state.activity_success(), Some(now.unix));
}

#[test]
fn optional_errors_are_distinct_and_the_delay_covers_the_burst() {
    let mut peer = Peer::authenticated();
    peer.failure(4, -32000, json!({"retryAfterMs":45000}));
    peer.failure(5, -32601, Value::Null);
    peer.reply(6, account("one"));

    let read = read(
        &mut peer,
        Path::new(HOME),
        Action::Activity,
        |_| unreachable!(),
    );
    let snapshot = read.result.unwrap();

    assert_eq!(read.retry_after, Some(Duration::from_secs(45)));
    assert_eq!(snapshot.limits.err(), Some(Failure::Service));
    assert_eq!(
        snapshot.activity.unwrap().err(),
        Some(Failure::UnsupportedVersion)
    );
    assert!(!snapshot.identity.same_scope(&snapshot.identity));
}

#[test]
fn malformed_frames_and_unmatched_replies_end_the_burst() {
    for frame in [
        b"{".as_slice(),
        b"{\"id\":1,\"id\":1,\"result\":{}}",
        b"{\"id\":1,\"result\":{},\"error\":null}",
        b"{\"id\":2,\"result\":{}}",
        b"{\"id\":1,\"error\":{\"code\":1,\"message\":true}}",
        b"{\"id\":1,\"method\":42}",
        b"{\"method\":null}",
        b"{\"method\":\"\"}",
        b"{\"method\":\"abc\",\"extra\":\"\xff\"}",
        b"{\"jsonrpc\":true, \"method\":\"abc\"}",
        b"{\"id\":1,\"result\":{},\"params\":null}",
        b"{}",
        b"\xff",
    ] {
        let mut peer = Peer::default();
        peer.frames.push_back(Ok(frame.to_vec()));

        assert_eq!(peer.refresh(), Err(Failure::Protocol));
        assert_eq!(peer.sent.len(), 1);
    }
}

fn signing_in() -> Peer {
    let mut peer = Peer::connected();
    peer.reply(
        3,
        json!({"account":null,"requiresOpenaiAuth":true,"userId":null,"workspaceRouting":null}),
    );
    let mut url = url::Url::parse("https://auth.openai.com/oauth/authorize").unwrap();
    url.query_pairs_mut()
        .append_pair("redirect_uri", "http://127.0.0.1:41234/auth/callback");
    peer.reply(
        4,
        json!({"type":"chatgpt","loginId":"pending","authUrl":url.as_str()}),
    );
    peer
}

#[test]
fn explicit_login_matches_the_current_attempt_and_rereads_the_account() {
    let mut peer = signing_in();
    peer.push(
        json!({"method":"account/login/completed","params":{"loginId":"previous","success":false}}),
    );
    peer.push(
        json!({"method":"account/login/completed","params":{"loginId":"pending","success":true}}),
    );
    peer.reply(5, account("one"));
    peer.reply(6, json!({"rateLimits":{}}));
    peer.reply(7, account("one"));
    let mut opened = false;

    let snapshot = read(&mut peer, Path::new(HOME), Action::SignIn, |_| {
        opened = true;
        Ok(())
    })
    .result
    .unwrap();

    assert!(opened);
    assert_eq!(snapshot.kind, AccountKind::ChatGpt);
    assert_eq!(peer.sent[4]["method"], "account/login/start");
    assert_eq!(peer.sent[4]["params"], json!({"type":"chatgpt"}));
    assert_eq!(peer.sent[5]["method"], "account/read");
}

#[test]
fn browser_failure_cancellation_and_timeout_request_remote_cancellation_once() {
    for failure in [Failure::SignInFailed, Failure::Cancelled, Failure::TimedOut] {
        let mut peer = signing_in();
        peer.frames.push_back(Err(failure));
        peer.push(json!({"method":"account/login/completed","params":{"loginId":"pending","success":true}}));

        let result = read(&mut peer, Path::new(HOME), Action::SignIn, |_| {
            if failure == Failure::SignInFailed {
                Err(failure)
            } else {
                Ok(())
            }
        });

        assert_eq!(result.result, Err(failure));
        assert_eq!(peer.sent.len(), 6);
        assert_eq!(
            peer.sent[5],
            json!({
                "id":5, "method":"account/login/cancel", "params":{"loginId":"pending"}
            })
        );
    }
}

fn scoped_account(workspace: &str) -> Value {
    let mut scoped = account("one");
    scoped["workspaceRouting"] = json!({"chatgptAccountId":workspace});
    scoped
}

#[test]
fn supplied_identifiers_are_never_silently_discarded_or_shortened() {
    for invalid in [String::new(), "alpha\0".into(), "x".repeat(1025)] {
        let mut peer = Peer::connected();
        peer.reply(3, scoped_account("alpha"));
        peer.reply(4, json!({"rateLimits":{}, "accountId":invalid}));
        peer.reply(5, scoped_account("alpha"));

        assert_eq!(peer.refresh(), Err(Failure::IdentityChanged));

        let mut user = Peer::connected();
        user.reply(3, account(&invalid));
        assert_eq!(user.refresh(), Err(Failure::IdentityChanged));
    }

    let prefix = "x".repeat(900);
    let mut conflict = Peer::connected();
    conflict.reply(3, scoped_account(&format!("{prefix}A")));
    conflict.reply(
        4,
        json!({"rateLimits":{}, "accountId":format!("{prefix}B")}),
    );
    conflict.reply(5, scoped_account(&format!("{prefix}A")));

    assert_eq!(conflict.refresh(), Err(Failure::IdentityChanged));
}

#[test]
fn missing_final_workspace_does_not_confirm_a_stale_scope() {
    let mut peer = Peer::connected();
    peer.reply(3, scoped_account("alpha"));
    peer.failure(4, -32000, Value::Null);
    peer.reply(5, account("one"));

    let snapshot = peer.refresh().unwrap();

    assert!(snapshot.limits.is_err());
    assert_eq!(snapshot.identity.workspace, None);
    assert!(!snapshot.identity.same_scope(&snapshot.identity));
}

#[test]
fn bucket_ids_are_unique_and_supplied_ids_cannot_be_replaced_by_a_key() {
    let mut duplicate = Peer::authenticated();
    duplicate.frames.push_back(Ok(
        br#"{"id":4,"result":{"rateLimitsByLimitId":{"codex":{},"cod\u0065x":{}}}}"#.to_vec(),
    ));
    duplicate.reply(5, account("one"));
    let malformed = with_limits(json!({
        "rateLimitsByLimitId":{"codex":{"limitId":"codex\u{0}"}}
    }));

    assert_eq!(
        duplicate.refresh().unwrap().limits.err(),
        Some(Failure::Protocol)
    );
    assert_eq!(malformed.limits.err(), Some(Failure::Protocol));
}

#[test]
fn oversized_collections_cannot_inflate_a_small_frame_into_a_large_snapshot() {
    let buckets: serde_json::Map<_, _> = (0..257)
        .map(|index| (index.to_string(), json!({})))
        .collect();
    let snapshot = with_limits(json!({"rateLimitsByLimitId":buckets}));

    assert_eq!(snapshot.limits.err(), Some(Failure::Protocol));

    let row = r#"{"startDate":"2024-01-01","tokens":1}"#;
    let days = std::iter::repeat_n(row, 36_601)
        .collect::<Vec<_>>()
        .join(",");
    let mut peer = Peer::authenticated();
    peer.reply(4, json!({"rateLimits":{}}));
    peer.frames.push_back(Ok(format!(
        r#"{{"id":5,"result":{{"summary":{{"lifetimeTokens":7}},"dailyUsageBuckets":[{days}]}}}}"#
    )
    .into_bytes()));
    peer.reply(6, account("one"));

    let result = read(
        &mut peer,
        Path::new(HOME),
        Action::Activity,
        |_| unreachable!(),
    )
    .result
    .unwrap();

    let activity = result.activity.unwrap().unwrap();
    assert_eq!(activity.lifetime_tokens, Some(7));
    assert!(activity.daily.is_none());
}

#[test]
fn invalid_authorization_with_a_valid_login_id_requests_cancellation() {
    for invalid in [
        json!({"type":"chatgpt","loginId":"pending","authUrl":14}),
        json!({"loginId":"pending","authUrl":"bad"}),
        json!({"type":false,"loginId":"pending"}),
    ] {
        let mut peer = Peer::connected();
        peer.reply(3, json!({"account":null,"requiresOpenaiAuth":true}));
        peer.reply(4, invalid);

        let result = read(&mut peer, Path::new(HOME), Action::SignIn, |_| {
            panic!("invalid handoff")
        });

        assert_eq!(result.result, Err(Failure::SignInFailed));
        assert_eq!(peer.sent.len(), 6);
        assert_eq!(peer.sent[5]["method"], "account/login/cancel");
        assert_eq!(peer.sent[5]["params"], json!({"loginId":"pending"}));
    }
}

#[test]
fn a_malformed_duration_does_not_discard_a_valid_server_delay() {
    let mut peer = Peer::connected();
    peer.failure(
        3,
        -32000,
        json!({"retryAfterSeconds":600, "retryAfterMs":-1}),
    );

    let read = read(
        &mut peer,
        Path::new(HOME),
        Action::Refresh,
        |_| unreachable!(),
    );

    assert_eq!(read.result, Err(Failure::Service));
    assert_eq!(read.retry_after, Some(Duration::from_secs(600)));
}

#[test]
fn a_failed_identity_recheck_must_still_preserve_an_observed_server_delay() {
    let mut peer = Peer::authenticated();
    peer.failure(4, -32000, json!({"retryAfterSeconds":600}));
    peer.frames.push_back(Err(Failure::Transport));

    let read = read(
        &mut peer,
        Path::new(HOME),
        Action::Refresh,
        |_| unreachable!(),
    );

    assert_eq!(read.result, Err(Failure::Transport));
    assert_eq!(read.retry_after, Some(Duration::from_secs(600)));
}

#[test]
fn damaged_quota_fields_cannot_mask_an_identifier_conflict() {
    for invalid in [json!("beta"), json!(42)] {
        let mut peer = Peer::connected();
        peer.reply(3, scoped_account("alpha"));
        peer.reply(4, json!({"accountId":invalid,"rateLimitsByLimitId":42}));
        peer.reply(5, scoped_account("alpha"));

        assert_eq!(peer.refresh(), Err(Failure::IdentityChanged));
    }
}

#[test]
fn a_malformed_optional_plan_leaves_verified_quota_and_owner_intact() {
    let mut invalid_plan = scoped_account("alpha");
    invalid_plan["account"]["planType"] = json!(17);
    let mut peer = Peer::connected();
    peer.reply(3, invalid_plan.clone());
    peer.reply(4, json!({"accountId":"alpha","rateLimits":{}}));
    peer.reply(5, invalid_plan);

    let result = peer.refresh().unwrap();

    assert!(result.limits.is_ok());
    assert_eq!(result.identity.workspace.as_deref(), Some("alpha"));
    assert_eq!(result.plan, None);
}

#[test]
fn retry_floor_survives_a_changed_user_or_sign_out_before_revalidation() {
    use crate::app::schedule::{Account, Now};

    let at = |second: u64| Now {
        unix: second as i64,
        elapsed: Duration::from_secs(second),
    };
    for observed in [
        json!({"account":null,"requiresOpenaiAuth":true}),
        account("two"),
    ] {
        let mut peer = Peer::authenticated();
        peer.failure(4, -32000, json!({"retryAfterSeconds":600}));
        peer.reply(5, observed.clone());
        let mut state = Account::default();
        state.connect(at(0));
        state.visible(true, at(0));
        let request = state.due(at(0)).unwrap();
        state.started(request, at(0));

        let result = read(
            &mut peer,
            Path::new(HOME),
            Action::Refresh,
            |_| unreachable!(),
        );
        assert!(state.finish(request, result, at(1)));

        if observed["account"].is_null() {
            assert_eq!(state.snapshot().unwrap().kind, AccountKind::SignedOut);
        } else {
            assert_eq!(state.failure(), Some(Failure::IdentityChanged));
            assert!(state.snapshot().is_none());
        }
        assert_eq!(state.retry_deadline(), Some(at(601).elapsed));
        assert!(state.due(at(600)).is_none());
        state.manual(Action::Refresh, at(600));
        assert!(state.due(at(600)).is_none());
        assert_eq!(state.due(at(601)).unwrap().action, Action::Refresh);
    }
}

#[test]
fn only_matched_errors_can_extend_a_delay() {
    let mut peer = Peer::authenticated();
    peer.failure(4, -32000, json!({"retryAfterSeconds":30}));
    peer.failure(
        5,
        -32601,
        json!({"retryAfterMs":600001,"retryAfterSeconds":600}),
    );
    peer.failure(6, -32000, json!({"retryAfterSeconds":10}));

    let report = read(
        &mut peer,
        Path::new(HOME),
        Action::Activity,
        |_| unreachable!(),
    );

    assert_eq!(report.result, Err(Failure::Service));
    assert_eq!(report.retry_after, Some(Duration::from_millis(600001)));

    let mut peer = Peer::authenticated();
    peer.failure(4, -32000, json!({"retryAfterSeconds":30}));
    peer.failure(9, -32000, json!({"retryAfterSeconds":600}));

    let report = read(
        &mut peer,
        Path::new(HOME),
        Action::Refresh,
        |_| unreachable!(),
    );

    assert_eq!(report.result, Err(Failure::Protocol));
    assert_eq!(report.retry_after, Some(Duration::from_secs(30)));
}

#[test]
fn protocol_objects_cannot_be_substituted_with_positional_arrays() {
    let mut initialize = Peer::default();
    initialize.reply(1, json!([HOME]));
    assert_eq!(initialize.refresh(), Err(Failure::Protocol));
    assert_eq!(initialize.sent.len(), 1);

    let mut gateway = Peer::default();
    gateway.reply(1, json!({"codexHome":HOME}));
    gateway.reply(2, json!(["openai", false, null]));
    assert_eq!(gateway.refresh(), Err(Failure::Protocol));
    assert_eq!(gateway.sent.len(), 3);

    for invalid in [
        json!([true, null, null, null]),
        json!({"requiresOpenaiAuth":true,"account":["chatgpt","pro"]}),
        json!({
            "requiresOpenaiAuth":true,
            "account":{"type":"chatgpt"},
            "workspaceRouting":["alpha"],
        }),
    ] {
        let mut peer = Peer::connected();
        peer.reply(3, invalid);

        assert_eq!(peer.refresh(), Err(Failure::Protocol));
        assert_eq!(peer.sent.len(), 4);
    }
}

#[test]
fn login_requires_named_fields_before_any_handoff() {
    let mut peer = Peer::connected();
    peer.reply(3, json!({"account":null,"requiresOpenaiAuth":true}));
    let issuer = "https://auth.openai.com/oauth/authorize";
    let callback = "http://127.0.0.1:41234/auth/callback";
    let url = format!("{issuer}?redirect_uri={callback}");
    peer.reply(4, json!(["chatgpt", "pending", url]));
    let mut opened = false;

    let result = read(&mut peer, Path::new(HOME), Action::SignIn, |_| {
        opened = true;
        Ok(())
    });

    assert!(!opened);
    assert_eq!(result.result, Err(Failure::Protocol));
}

#[test]
fn positional_fault_data_never_imposes_a_retry_interval() {
    let mut peer = Peer::connected();
    peer.failure(3, -32000, json!([0, 600]));

    let result = read(
        &mut peer,
        Path::new(HOME),
        Action::Refresh,
        |_| unreachable!(),
    );

    assert_eq!(result.result, Err(Failure::Service));
    assert_eq!(result.retry_after, None);
}

#[test]
fn duplicate_quota_members_cannot_hide_a_changed_owner() {
    for frame in [
        br#"{"id":4,"result":{"accountId":"alpha","account\u0049d":"beta","rateLimits":{}}}"#
            .as_slice(),
        br#"{"id":4,"result":{"rateLimits":{},"rateLimits":{},"accountId":"beta"}}"#,
        br#"{"id":4,"result":{"rateLimits":{},"rateLimits":{},"accountId":42}}"#,
    ] {
        let mut peer = Peer::connected();
        peer.reply(3, scoped_account("alpha"));
        peer.frames.push_back(Ok(frame.to_vec()));
        peer.reply(5, scoped_account("alpha"));

        assert_eq!(peer.refresh(), Err(Failure::IdentityChanged));
    }
}

#[test]
fn duplicate_non_identity_members_only_disable_the_damaged_read() {
    let mut peer = Peer::connected();
    peer.reply(3, scoped_account("alpha"));
    peer.frames.push_back(Ok(
        br#"{"id":4,"result":{"rateLimits":{},"rateLimits":{},"accountId":"alpha"}}"#.to_vec(),
    ));
    peer.reply(5, scoped_account("alpha"));

    let snapshot = peer.refresh().unwrap();

    assert_eq!(snapshot.limits.err(), Some(Failure::Protocol));
    assert_eq!(snapshot.identity.workspace.as_deref(), Some("alpha"));
}

#[test]
fn positional_login_notifications_cannot_complete_a_pending_sign_in() {
    let mut peer = signing_in();
    peer.push(json!({"method":"account/login/completed", "params":["pending",true]}));

    let result = read(&mut peer, Path::new(HOME), Action::SignIn, |_| Ok(()));

    assert_eq!(result.result, Err(Failure::Protocol));
    assert_eq!(peer.sent[5]["method"], "account/login/cancel");
    assert_eq!(peer.sent[5]["params"], json!({"loginId":"pending"}));
}

#[test]
fn whitespace_before_named_members_is_valid_json() {
    let mut peer = Peer::default();
    let init = format!(
        "  {{ \"id\":1,\"result\":  {{\"codexHome\":{}}} }}",
        json!(HOME)
    );
    peer.frames.push_back(Ok(init.into_bytes()));
    peer.reply(2, json!({"providerId":"openai","required":false}));
    peer.reply(3, json!({"account":null, "requiresOpenaiAuth":true}));

    assert_eq!(peer.refresh().unwrap().kind, AccountKind::SignedOut);
}

#[test]
fn invalid_top_level_values_do_not_fabricate_an_empty_quota() {
    for value in [
        json!({"ordinaryUsageAllowed": "yes"}),
        json!({"rateLimitResetCredits":{"availableCount":-1}}),
        json!({"rateLimitResetCredits":{"availableCount":u64::MAX}}),
    ] {
        assert_eq!(with_limits(value).limits.err(), Some(Failure::Protocol));
    }

    let valid = with_limits(json!({
        "ordinaryUsageAllowed":false,
        "rateLimitResetCredits":{"availableCount":u64::MAX},
    }))
    .limits
    .unwrap();

    assert_eq!(valid.ordinary_usage_allowed, Some(false));
    assert_eq!(valid.available_resets, None);
}

fn with_activity(value: Value) -> crate::domain::account::Activity {
    let mut peer = Peer::authenticated();
    peer.reply(4, json!({"rateLimits":{}}));
    peer.reply(5, value);
    peer.reply(6, account("one"));

    let snapshot = read(
        &mut peer,
        Path::new(HOME),
        Action::Activity,
        |_| unreachable!(),
    )
    .result
    .unwrap();

    snapshot.activity.unwrap().unwrap()
}

#[test]
fn activity_counts_must_be_nonnegative_and_fit_the_wire_type() {
    let activity = with_activity(json!({
        "summary": {
            "lifetimeTokens":u64::MAX,
            "peakDailyTokens":i64::MAX,
            "currentStreakDays":-1,
            "longestStreakDays":0,
            "longestRunningTurnSec":1_u64 << 63,
        },
        "dailyUsageBuckets":[{"startDate":"2024-01-01","tokens":u64::MAX}],
    }));

    assert_eq!(activity.lifetime_tokens, None);
    assert_eq!(activity.peak_daily_tokens, Some(i64::MAX as u64));
    assert_eq!(activity.current_streak_days, None);
    assert_eq!(activity.longest_streak_days, Some(0));
    assert_eq!(activity.longest_running_turn_sec, None);
    assert_eq!(activity.daily, None);
}

#[test]
fn damaged_activity_summary_does_not_discard_valid_service_dates() {
    let activity = with_activity(json!({
        "summary":false,
        "dailyUsageBuckets":[{"startDate":"2024-02-29","tokens":7}],
    }));

    assert_eq!(activity.lifetime_tokens, None);
    assert_eq!(activity.daily, Some(vec![("2024-02-29".into(), 7)]));
}

#[test]
fn arrays_do_not_define_optional_quota_measurements_or_daily_rows() {
    let limits = with_limits(json!({
        "rateLimits":{
            "primary":[10,300,null],
            "secondary":{"usedPercent":20},
            "credits":["2",true,false],
            "individualLimit":["4","2","usd",50,null],
        },
        "rateLimitResetCredits":[2],
    }))
    .limits
    .unwrap();

    let bucket = &limits.buckets[0];
    assert_eq!(bucket.windows.len(), 1);
    assert_eq!(bucket.windows[0].remaining, Some(80));
    assert!(bucket.credits.is_none() && bucket.spend.is_none());
    assert_eq!(limits.available_resets, None);

    let activity = with_activity(json!({
        "summary":{"lifetimeTokens":7},
        "dailyUsageBuckets":[["2024-02-29",7]],
    }));

    assert_eq!(activity.lifetime_tokens, Some(7));
    assert_eq!(activity.daily, None);
}

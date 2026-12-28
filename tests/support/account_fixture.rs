//! Synthetic account observations shared by reducer, worker and presentation tests.

use crate::app::schedule::Request;
use crate::app::{AppState, Binding, Event};
use crate::domain::account::{
    AccountKind, AccountSnapshot, Bucket, Identity, Limits, Slot, Window,
};

pub(crate) const BINDING: Binding = Binding {
    home: [1; 32],
    cli: [2; 32],
};
pub(crate) const USER: &str = "private-user-sentinel";

pub(crate) fn begin(state: &mut AppState) -> Request {
    let request = state.connection.account.due(state.clock.now).unwrap();
    state.update(Event::Started(request), &[]);
    assert_eq!(state.connection.account.active(), Some(request));
    request
}

pub(crate) fn snapshot(workspace: &str) -> AccountSnapshot {
    let bucket = |id: &str, remaining: u8| Bucket {
        id: id.into(),
        windows: vec![Window {
            slot: Slot::Primary,
            duration_mins: Some(10_080),
            remaining: Some(remaining),
            resets_at: Some(601),
        }],
        ..Default::default()
    };
    AccountSnapshot {
        kind: AccountKind::ChatGpt,
        plan: Some("Unfamiliar plan".into()),
        identity: Identity {
            user: Some(USER.into()),
            workspace: Some(workspace.into()),
        },
        limits: Ok(Limits {
            buckets: vec![bucket("codex", 74), bucket("other", 15)],
            ..Default::default()
        }),
        activity: None,
    }
}

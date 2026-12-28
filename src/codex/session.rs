//! One short-lived, sequential app-server conversation. At most one RPC is outstanding.

use std::path::Path;
use std::time::Duration;

use serde_json::json;
use serde_json::value::RawValue;

use super::login::trusted_authorization_url;
use super::normalize::{self, object, parse};
use super::transport::Transport;
use super::wire::{self, Call};
use crate::domain::account::{
    AccountKind, AccountRead, AccountSnapshot, Action, Failure, Identity,
};

pub(crate) fn read(
    transport: &mut impl Transport,
    home: &Path,
    action: Action,
    open: impl FnOnce(String) -> Result<(), Failure>,
) -> AccountRead {
    let mut session = Session {
        transport,
        next_id: 1,
        changes: Changes::default(),
        retry_after: None,
    };

    let result = session.run(home, action, open);
    AccountRead {
        result,
        retry_after: session.retry_after,
    }
}

fn matches_home(expected: &Path, observed: &str) -> bool {
    let Some(expected) = expected.to_str() else {
        return false;
    };
    let expected = expected.strip_prefix(r"\\?\").unwrap_or(expected);
    let observed = observed.strip_prefix(r"\\?\").unwrap_or(observed);

    Path::new(expected).is_absolute() && expected == observed
}

struct Session<'a, T> {
    transport: &'a mut T,
    next_id: u32,
    changes: Changes,
    retry_after: Option<Duration>,
}

impl<T: Transport> Session<'_, T> {
    fn run(
        &mut self,
        home: &Path,
        action: Action,
        open: impl FnOnce(String) -> Result<(), Failure>,
    ) -> Result<AccountSnapshot, Failure> {
        let init: wire::Initialized = self.call(Call::Initialize, |raw| object(raw))?;
        if !matches_home(home, &init.codex_home) {
            return Err(Failure::HomeChanged);
        }
        self.transport.send(json!({"method": "initialized"}))?;

        let gateway: wire::Gateway = self.call(Call::Gateway, |raw| object(raw))?;
        if gateway.provider_id != "openai" || gateway.required || gateway.error.is_some() {
            return Err(Failure::UnsupportedProvider);
        }

        let mut account = self.call(Call::Account, normalize::account)?;
        if action == Action::SignIn && account.kind == AccountKind::SignedOut {
            self.login(open)?;
            account = self.call(Call::Account, normalize::account)?;
        }
        if account.kind != AccountKind::ChatGpt {
            return Ok(account);
        }

        self.read_usage(account, action)
    }

    fn read_usage(
        &mut self,
        initial: AccountSnapshot,
        action: Action,
    ) -> Result<AccountSnapshot, Failure> {
        // Earlier notifications precede our account observation, including a successful login.
        self.changes = Changes::default();
        let (workspace, limits) = match self.optional(Call::Limits, normalize::limits)? {
            Ok(quotas) => {
                if conflict(&initial.identity.workspace, &quotas.workspace) {
                    return Err(Failure::IdentityChanged);
                }
                (quotas.workspace, quotas.limits)
            }
            Err(Failure::IdentityChanged) => return Err(Failure::IdentityChanged),
            Err(error) => (None, Err(error)),
        };
        let activity = if action == Action::Activity {
            Some(self.optional(Call::Activity, normalize::activity)?)
        } else {
            None
        };

        // A read starts a new scope even if the display name and subscription look unchanged.
        let mut current = self.call(Call::Account, normalize::account)?;
        if current.kind != AccountKind::ChatGpt {
            return Ok(current);
        }
        if current.identity.user != initial.identity.user
            || conflict(&current.identity.workspace, &initial.identity.workspace)
            || self.changes.ambiguous && !current.identity.same_scope(&initial.identity)
        {
            return Err(Failure::IdentityChanged);
        }

        // A fresh quota can establish routing. The initial account alone cannot
        // confirm a workspace omitted from both the quota and final account.
        match_or_fill(&mut current.identity.workspace, workspace)?;
        self.changes.check(&current.identity)?;
        current.limits = limits;
        current.activity = activity;
        Ok(current)
    }

    fn login(&mut self, open: impl FnOnce(String) -> Result<(), Failure>) -> Result<(), Failure> {
        let response: wire::Login = self.call(Call::SignIn, |raw| object(raw))?;
        let id = response
            .login_id
            .filter(|id| {
                (1..=128).contains(&id.len())
                    && id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
            })
            .ok_or(Failure::SignInFailed)?;

        let result = response
            .auth_url
            .filter(|url| {
                response.kind.as_deref() == Some("chatgpt") && trusted_authorization_url(url)
            })
            .ok_or(Failure::SignInFailed)
            .and_then(open)
            .and_then(|()| self.await_login(&id));

        if result.is_err() {
            // Cancellation has to bypass the cancelled operation's deadline.
            self.transport
                .cancel(Call::Cancel(&id).message(self.next_id));
        }
        result
    }

    fn await_login(&mut self, id: &str) -> Result<(), Failure> {
        loop {
            let frame = self.transport.receive()?;
            match self.dispatch(&frame)? {
                Incoming::Completed(done) if done.login_id.as_deref() == Some(id) => {
                    return done.success.then_some(()).ok_or(Failure::SignInFailed);
                }
                Incoming::Reply { .. } => return Err(Failure::Protocol),
                _ => {}
            }
        }
    }

    fn optional<U>(
        &mut self,
        call: Call<'_>,
        decode: impl FnOnce(&RawValue) -> Result<U, Failure>,
    ) -> Result<Result<U, Failure>, Failure> {
        match self.call(call, |raw| Ok(decode(raw))) {
            Err(error @ (Failure::Service | Failure::UnsupportedVersion)) => Ok(Err(error)),
            result => result,
        }
    }

    fn call<U>(
        &mut self,
        call: Call<'_>,
        decode: impl FnOnce(&RawValue) -> Result<U, Failure>,
    ) -> Result<U, Failure> {
        let expected = self.next_id;
        self.next_id += 1;
        self.transport.send(call.message(expected))?;

        loop {
            let frame = self.transport.receive()?;
            if let Incoming::Reply { id, result } = self.dispatch(&frame)? {
                if id != expected {
                    return Err(Failure::Protocol);
                }
                let value = result.map_err(|error| self.service_error(error))?;
                return decode(value);
            }
        }
    }

    fn service_error(&mut self, error: wire::RpcError<'_>) -> Failure {
        if !error.message.get().starts_with('"') {
            return Failure::Protocol;
        }

        // Only a reply matched to the outstanding request may set a delay.
        let retry: wire::Retry = error
            .data
            .and_then(|data| object(data).ok())
            .unwrap_or_default();
        let delay = retry
            .retry_after_ms
            .map(Duration::from_millis)
            .max(retry.retry_after_seconds.map(Duration::from_secs));
        self.retry_after = self.retry_after.max(delay);

        if error.code == -32601 {
            Failure::UnsupportedVersion
        } else {
            Failure::Service
        }
    }

    fn dispatch<'a>(&mut self, frame: &'a [u8]) -> Result<Incoming<'a>, Failure> {
        let text = std::str::from_utf8(frame).map_err(|_| Failure::Protocol)?;
        if !text.trim_start().starts_with('{') {
            return Err(Failure::Protocol);
        }
        let wire::Envelope {
            jsonrpc,
            id,
            method,
            params,
            result,
            error,
        } = serde_json::from_str(text).map_err(|_| Failure::Protocol)?;
        if jsonrpc.is_some_and(|version| version.get() != "\"2.0\"") {
            return Err(Failure::Protocol);
        }

        match (id, method, result, error) {
            (Some(id), None, Some(result), None) if params.is_none() => Ok(Incoming::Reply {
                id: parse(id)?,
                result: Ok(result),
            }),
            (Some(id), None, None, Some(error)) if params.is_none() => Ok(Incoming::Reply {
                id: parse(id)?,
                result: Err(object(error)?),
            }),
            (Some(id), Some(method), None, None) => {
                if !method.get().starts_with('"')
                    || method.get().len() <= 2
                    || id.get().len() > 1024
                {
                    return Err(Failure::Protocol);
                }
                let id: wire::RequestId = parse(id)?;
                self.transport.send(json!({
                    "id": id, "error": {"code": -32601, "message": "Method not found"},
                }))?;
                Ok(Incoming::Handled)
            }
            (None, Some(method), None, None) => {
                let name = parse::<String>(method)?;
                if name.is_empty() {
                    return Err(Failure::Protocol);
                }
                match name.as_str() {
                    "account/login/completed" => {
                        let completed = object(params.ok_or(Failure::Protocol)?)?;
                        return Ok(Incoming::Completed(completed));
                    }
                    "account/updated" | "account/rateLimits/updated" => {
                        let update = object(params.ok_or(Failure::Protocol)?)?;
                        self.changes.record(update, name == "account/updated")?;
                    }
                    _ => {}
                }
                Ok(Incoming::Handled)
            }
            _ => Err(Failure::Protocol),
        }
    }
}

enum Incoming<'a> {
    Reply {
        id: u32,
        result: Result<&'a RawValue, wire::RpcError<'a>>,
    },
    Completed(wire::Completed),
    Handled,
}

fn conflict(first: &Option<String>, second: &Option<String>) -> bool {
    first.is_some() && second.is_some() && first != second
}

fn match_or_fill(known: &mut Option<String>, observed: Option<String>) -> Result<(), Failure> {
    if conflict(known, &observed) {
        return Err(Failure::IdentityChanged);
    }
    if known.is_none() {
        *known = observed;
    }
    Ok(())
}

#[derive(Default)]
struct Changes {
    ambiguous: bool,
    hints: Identity,
}

impl Changes {
    fn record(&mut self, update: wire::AccountUpdate, account: bool) -> Result<(), Failure> {
        if account
            && (update.reason.as_deref() != Some("workspaceRoutingReady")
                || update
                    .auth_mode
                    .as_deref()
                    .is_some_and(|mode| mode != "chatgpt"))
        {
            self.ambiguous = true;
        }

        match_or_fill(&mut self.hints.user, normalize::owner_id(update.user_id)?)?;
        match_or_fill(
            &mut self.hints.workspace,
            normalize::owner_id(update.account_id)?,
        )
    }

    fn check(&self, current: &Identity) -> Result<(), Failure> {
        if self.hints.user.is_some() && self.hints.user != current.user
            || self.hints.workspace.is_some() && self.hints.workspace != current.workspace
        {
            return Err(Failure::IdentityChanged);
        }
        Ok(())
    }
}

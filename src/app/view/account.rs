//! Present observations for the active account and selected bucket only.

use super::allowance::{credits, name, when};
use super::{AppState, Block, Command, Notice, Page, Service, View};
use crate::app::connection::{BUCKETS_PER_PAGE, DAYS_PER_PAGE};
use crate::app::preferences::Problem;
use crate::domain::account::{AccountKind, Action, Cap, Failure};

const SESSION: &str = "Use your installed Codex session to check your limits.";
const SIGN_IN: &str = "Signing in also updates other clients using this Codex folder.";
const CONNECT: (Command, &str) = (Command::Connect, "Connect to Codex");

impl Notice {
    pub(super) fn new(title: impl Into<String>, compact: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            compact: compact.into(),
            ..Self::default()
        }
    }

    pub(super) fn with(
        mut self,
        body: impl Into<String>,
        action: Option<(Command, &'static str)>,
    ) -> Self {
        self.body = body.into();
        self.action = action;
        self
    }
}

fn failure(error: Failure) -> &'static str {
    match error {
        Failure::MissingCli => "Codex CLI not found",
        Failure::UnsupportedVersion => "Unsupported Codex version",
        Failure::UnsupportedProvider => "ChatGPT limits unavailable",
        Failure::Protocol => "Unexpected Codex response",
        Failure::TimedOut => "Codex didn’t respond in time",
        Failure::Cancelled => "Sign-in cancelled",
        Failure::SignInFailed => "Couldn’t sign in",
        Failure::HomeChanged => "Confirm your Codex folder",
        Failure::IdentityChanged => "Account unavailable",
        Failure::Transport | Failure::Service => "Couldn’t update limits",
    }
}

fn notice(state: &AppState) -> Notice {
    let source = &state.connection;
    let account = &source.account;
    if let Some(problem) = state.persistence.problem
        && !state.persistence.writable()
    {
        if state.persistence.can_reload() {
            return Notice::new("Review settings", "Sources off")
                .with(problem.label(), Some(super::RELOAD));
        }
        let retry = (problem == Problem::Write).then_some(super::RETRY_SAVE);
        return Notice::new("Settings unavailable", "Unavailable").with(problem.label(), retry);
    }
    if state.prefs.account.is_none() {
        let title = if source.home_changed {
            "Confirm your Codex folder"
        } else {
            "Codex is disconnected"
        };
        return Notice::new(title, "Disconnected")
            .with(SESSION, state.may_connect().then_some(CONNECT));
    }
    if source.bound.is_none() {
        if let Some(problem) = state.persistence.problem {
            return Notice::new("Connection not saved", "Not saved")
                .with(problem.label(), Some(super::RETRY_SAVE));
        }
        return Notice::new("Saving permission…", "Saving…");
    }
    if source.signing_in() {
        let cancel = Some((Command::CancelSignIn, "Cancel sign-in"));
        if account.sign_in_queued() {
            return Notice::new("Preparing sign-in…", "Preparing…")
                .with("You can cancel while you wait.", cancel);
        }

        return Notice::new("Continue in your browser", "Signing in…")
            .with("Finish signing in in your browser.", cancel);
    }
    if source.signed_out() {
        let title = account.failure().map_or("Sign in required", failure);
        return Notice::new(title, "Signed out")
            .with(SIGN_IN, Some((Command::SignIn, "Sign in with ChatGPT")));
    }
    if let Some(error) = account.failure() {
        let explanation = match error {
            Failure::MissingCli => "Install the official Codex CLI for Windows and try again.",
            Failure::UnsupportedVersion => "Check for Codex CLI and WinPrompt updates.",
            Failure::IdentityChanged => "The account or workspace changed during the check.",
            _ => "Check your Codex connection and try again.",
        };
        return Notice::new(failure(error), "Unavailable")
            .with(explanation, Some((Command::Refresh, "Retry")));
    }

    if let Some(snapshot) = account.snapshot() {
        if snapshot.kind != AccountKind::ChatGpt {
            let reason = if snapshot.kind == AccountKind::ApiKey {
                "Codex is using an API key."
            } else {
                "This sign-in method does not report ChatGPT limits."
            };
            return Notice::new("ChatGPT limits unavailable", "Unavailable")
                .with(reason, Some((Command::Refresh, "Refresh")));
        }
        if let Some(bucket) = source.selected() {
            if let Some((label, value)) = credits(bucket) {
                if label == "Credits" {
                    return Notice::new(format!("Credits {}", value.to_lowercase()), value);
                }
                let compact = if value.chars().count() > 14 {
                    "Credits".to_owned()
                } else {
                    value.clone()
                };
                return Notice::new(label, compact).with(value, None);
            }
            if matches!(
                bucket.spend.as_ref().and_then(|s| s.cap.as_ref()),
                Some(Cap::Unlimited)
            ) {
                return Notice::new("No spending cap", "No cap");
            }
        }
        if let Some(count) = source.limits().and_then(|l| l.available_resets) {
            let label = resets(count);
            return Notice::new(label.clone(), label);
        }
        return Notice::new("No limits reported", "No limits");
    }

    Notice::new("Checking limits…", "Checking…")
}

fn resets(count: u64) -> String {
    if count == 1 {
        "1 reset available".into()
    } else {
        format!("{count} resets available")
    }
}

impl View {
    pub(super) fn account(&mut self, state: &AppState) {
        let source = &state.connection;
        self.notice = notice(state);
        if let Some(snapshot) = source.account.snapshot() {
            self.service = match snapshot.kind {
                AccountKind::ChatGpt => {
                    self.plan.clone_from(&snapshot.plan);
                    Service::ChatGpt
                }
                AccountKind::ApiKey => Service::ApiKey,
                _ => Service::WinPrompt,
            };
        }

        if let Some(limits) = source.limits() {
            if limits.ordinary_usage_allowed == Some(false) {
                self.restriction = Some("Ordinary usage is unavailable".into());
            }
            if let Some(bucket) = source.selected() {
                if limits.buckets.len() > 1
                    && let Some(index) = limits.buckets.iter().position(|b| b.id == bucket.id)
                {
                    self.bucket = Some((index, name(bucket).to_owned()));
                }
                if bucket.spend_control_reached == Some(true) {
                    self.restriction = Some("Spending limit reached".into());
                } else if let Some(reason) = bucket.reached_type.as_deref() {
                    let label = match reason {
                        "rate_limit_reached" => Some("Limit reached"),
                        "workspace_owner_credits_depleted" => Some("Workspace credits depleted"),
                        "workspace_member_credits_depleted" => Some("Member credits depleted"),
                        "workspace_owner_usage_limit_reached" => Some("Workspace limit reached"),
                        "workspace_member_usage_limit_reached" => Some("Member limit reached"),
                        _ => None,
                    };
                    if let Some(label) = label {
                        self.restriction = Some(label.into());
                    }
                }
                self.allowance(state, bucket);
            }
        }
        match self.page {
            Page::Consent => self.consent(state),
            Page::Account => self.details(state),
            Page::Activity => self.activity(state),
            _ => {}
        }
    }

    fn consent(&mut self, state: &AppState) {
        use Block::*;

        self.details.push(Text(SESSION.into()));
        self.details.push(Text(
            concat!(
                "WinPrompt checks the account and limits through Codex. ",
                "It keeps the results in memory and doesn’t read your conversations."
            )
            .into(),
        ));
        if let Some(problem) = state.persistence.problem
            && !state.may_connect()
        {
            self.details.push(Text(problem.label().into()));
            if state.persistence.writable() {
                self.details.push(Button(
                    Command::RetryPreferences,
                    "Retry saving settings".into(),
                ));
            }
            return;
        }

        match &state.connection.preview {
            Some(Ok(location)) => {
                self.details
                    .push(Pair("Codex folder".into(), location.path.clone()));
                self.details.push(Text(
                    "Local history stays a separate choice. Disconnecting leaves Codex signed in."
                        .into(),
                ));
                self.details.push(Button(Command::Grant, CONNECT.1.into()));
            }
            Some(Err(error)) => {
                self.details.push(Text(failure(*error).into()));
                self.details.push(Text(
                    "Check the installed CLI and local Codex folder.".into(),
                ));
                self.details.push(Button(Command::Connect, "Retry".into()));
            }
            None => self
                .details
                .push(Text("Checking the local installation…".into())),
        }
    }

    fn details(&mut self, state: &AppState) {
        use Block::*;

        let source = &state.connection;
        let account = &source.account;
        if self.service != Service::WinPrompt {
            self.details
                .push(Pair("Service".into(), self.service.label().into()));
        }
        if let Some(plan) = &self.plan {
            self.details.push(Pair("Plan".into(), plan.clone()));
        }
        if let Some(problem) = state.persistence.problem
            && self.notice.body != problem.label()
        {
            self.details.push(Text(problem.label().into()));
        }
        if source.limits().is_none() || account.failure().is_some() {
            self.details.push(Text(self.notice.title.clone()));
            if !self.notice.body.is_empty() {
                self.details.push(Text(self.notice.body.clone()));
            }
        }
        if let Some(limits) = source.limits() {
            if limits.buckets.len() > 1 {
                self.details.push(Text("Limits".into()));
                let page = source.bucket_page;
                let start = page * BUCKETS_PER_PAGE;
                let end = (start + BUCKETS_PER_PAGE).min(limits.buckets.len());
                if start != 0 {
                    self.details.push(Button(
                        Command::BucketPage(page - 1),
                        "Previous limits".into(),
                    ));
                }
                for (index, bucket) in limits.buckets.iter().enumerate().take(end).skip(start) {
                    self.details
                        .push(Button(Command::Bucket(index), name(bucket).to_owned()));
                }
                if end < limits.buckets.len() {
                    self.details
                        .push(Button(Command::BucketPage(page + 1), "Next limits".into()));
                }
                if let Some((_, name)) = &self.bucket {
                    self.details
                        .push(Pair("Selected limit".into(), name.clone()));
                }
            }
            if let Some(bucket) = source.selected() {
                self.allowance_details(state, bucket);
            }
            if let Some(count) = limits.available_resets {
                self.details.push(Text(resets(count)));
            }
            if self.limits.is_empty() && self.notice.title == "No limits reported" {
                self.details.push(Text(self.notice.title.clone()));
            }
        }
        if let Some(last) = account
            .last_success()
            .and_then(|at| when(&state.clock, at, true))
        {
            self.details.push(Pair("Last checked".into(), last));
        }
        if let Some(deadline) = account.retry_deadline()
            && deadline > state.clock.now.elapsed
        {
            self.details
                .push(Text("A retry delay is in effect.".into()));
        }
        if let Some((command, label)) = self.notice.action {
            self.details.push(Button(command, label.into()));
        } else if source.bound.is_some() {
            self.details
                .push(Button(Command::Refresh, "Refresh".into()));
        }
        if self.service == Service::ChatGpt {
            self.details
                .push(Button(Command::Activity, "Account activity".into()));
        }
        if state.prefs.account.is_some() {
            self.details
                .push(Button(Command::Disconnect, "Disconnect from Codex".into()));
        }
    }

    fn activity(&mut self, state: &AppState) {
        use Block::*;

        let account = &state.connection.account;
        self.details.push(Text(
            concat!(
                "Account activity reported by Codex. Service dates may differ from local days. ",
                "These tokens are separate from usage on this PC."
            )
            .into(),
        ));
        if account
            .active()
            .is_some_and(|request| request.action == Action::Activity)
        {
            self.details.push(Text("Checking account activity…".into()));
            return;
        }

        if let Some(Ok(data)) = account.snapshot().and_then(|s| s.activity.as_ref()) {
            for (name, value) in [
                ("Lifetime tokens", data.lifetime_tokens),
                ("Peak daily tokens", data.peak_daily_tokens),
                ("Current streak (days)", data.current_streak_days),
                ("Longest streak (days)", data.longest_streak_days),
                ("Longest turn (seconds)", data.longest_running_turn_sec),
            ] {
                if let Some(value) = value {
                    self.details.push(Pair(name.into(), value.to_string()));
                }
            }
            if let Some(days) = &data.daily
                && !days.is_empty()
            {
                let page = state
                    .connection
                    .activity_page
                    .min((days.len() - 1) / DAYS_PER_PAGE);
                let start = page * DAYS_PER_PAGE;
                let end = (start + DAYS_PER_PAGE).min(days.len());
                self.details.push(Text(format!(
                    "Daily tokens · service dates · {}–{} of {}",
                    start + 1,
                    end,
                    days.len()
                )));
                if start != 0 {
                    self.details.push(Button(
                        Command::ActivityPage(page - 1),
                        "Previous days".into(),
                    ));
                }
                for (date, value) in &days[start..end] {
                    self.details.push(Pair(date.clone(), value.to_string()));
                }
                if end < days.len() {
                    self.details
                        .push(Button(Command::ActivityPage(page + 1), "Next days".into()));
                }
            }
            if self.details.len() == 1 {
                self.details.push(Text("No activity reported".into()));
            }
            if let Some(last) = account
                .activity_success()
                .and_then(|at| when(&state.clock, at, true))
            {
                self.details.push(Pair("Last checked".into(), last));
            }
        } else {
            self.details
                .push(Text("Account activity unavailable".into()));
        }
        self.details
            .push(Button(Command::Activity, "Refresh account activity".into()));
    }
}

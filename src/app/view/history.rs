//! The local counter never infers an account, missing price or missing token count.

use super::{AppState, Block, Command, Notice, Page, Usage, View, usage};
use crate::app::preferences::Problem;
use crate::domain::usage::{HistoryError, UsageSnapshot};

const ENABLE: (Command, &str) = (Command::EnableHistory, "Enable local history");
const RETRY: (Command, &str) = (Command::Refresh, "Retry");
const CLEAR: &str = "Disable and clear local history…";

fn status(state: &AppState) -> Notice {
    let source = &state.history;
    if let Some(problem) = state.persistence.problem
        && (!state.persistence.writable() || problem == Problem::Write)
    {
        if state.persistence.can_reload() {
            return Notice::new("Local history is off", "—").with(
                "WinPrompt won’t read history or clear its index during review.",
                Some(super::RELOAD),
            );
        }

        let retry = (problem == Problem::Write).then_some(super::RETRY_SAVE);
        return Notice::new("Settings unavailable", "—").with(problem.label(), retry);
    }
    if state.prefs.pending_cleanup {
        if source.cleanup_failed {
            return Notice::new("Cleanup incomplete", "—").with(
                "History is off. WinPrompt couldn’t remove all local data.",
                Some((Command::RetryCleanup, "Retry cleanup")),
            );
        }
        return Notice::new("Clearing local history…", "—");
    }
    if source.rebuild.is_some() {
        return Notice::new("Preparing local index…", "—");
    }
    if state.prefs.history_paused {
        if source.problem == Some(HistoryError::RebuildRequired) {
            return Notice::new("Rebuild incomplete", "—").with(
                "WinPrompt couldn’t clear the previous index. Counting is paused.",
                Some((Command::EnableHistory, "Review folder")),
            );
        }
        return Notice::new("Confirm history folder", "—").with(
            "Check the local Codex folder to resume counting.",
            Some((Command::EnableHistory, "Review folder")),
        );
    }
    if state.prefs.history.is_none() {
        let body = match source.residual {
            Some(Ok(())) => {
                "A saved index or key remains on this PC. You can clear it while history is off."
            }
            Some(Err(HistoryError::NewerIndex)) => {
                "The saved index requires a newer version of WinPrompt."
            }
            Some(Err(_)) => {
                "WinPrompt couldn’t check its saved index. Check folder access and restart."
            }
            None => "Count tokens and estimate API costs on this PC.",
        };
        return Notice::new("Local history is off", "—")
            .with(body, state.may_enable_history().then_some(ENABLE));
    }
    match source.problem {
        Some(HistoryError::NewerIndex) => Notice::new("History unavailable", "—")
            .with("This index requires a newer version of WinPrompt.", None),
        Some(HistoryError::RebuildRequired) => Notice::new("History unavailable", "—").with(
            "The saved index can’t be used. Rebuild it from available history.",
            Some((Command::EnableHistory, "Rebuild index…")),
        ),
        Some(HistoryError::DiskFull) => Notice::new("History unavailable", "—")
            .with("Free up disk space to resume counting.", Some(RETRY)),
        Some(_) => Notice::new("History unavailable", "—")
            .with("Check access to the local folders.", Some(RETRY)),
        None if source.latest.is_none() => Notice::new("Indexing history…", "—"),
        None => Notice::default(),
    }
}

fn metrics(summary: &UsageSnapshot) -> Usage {
    let tokens = summary.totals.map(|t| t.tokens);
    let price = summary.totals.and_then(|t| t.trillionths);
    let incomplete = summary.partial_history();
    Usage {
        tokens: tokens.map(usage::compact).unwrap_or_else(|| "—".into()),
        exact: tokens.map(usage::exact).unwrap_or_else(|| "—".into()),
        cost: price.map(usage::cost).unwrap_or_else(|| "—".into()),
        partial: price.is_some() && (incomplete || summary.partial_pricing()),
        incomplete: tokens.is_some() && incomplete,
    }
}

impl View {
    pub(super) fn history(&mut self, state: &AppState) {
        use Block::*;

        let source = &state.history;
        self.local = status(state);
        let selected = source
            .latest
            .as_ref()
            .map(|last| &last.summaries[self.period.index()]);
        if let Some(summary) = selected {
            self.usage = Some(metrics(summary));
            if self.local.title.is_empty() {
                let message = if summary.indexing {
                    "Indexing history…"
                } else if summary.totals.is_none() {
                    "History unavailable"
                } else if !summary.gaps.is_empty() {
                    "Partial history"
                } else if summary.totals.is_some_and(|t| t.trillionths.is_none()) {
                    "Pricing unavailable"
                } else if source.latest.as_ref().is_some_and(|s| !s.watching) {
                    "Live updates unavailable"
                } else {
                    ""
                };
                self.local.title = message.to_owned();
            }
        }

        match self.page {
            Page::HistoryConsent => self.explain_history(state),
            Page::HistoryRemoval if state.prefs.history.is_none() => {
                self.details.push(Text(
                    concat!(
                        "Remove the saved WinPrompt index and key? This cannot be undone. ",
                        "Local history stays off. Codex files and your account stay unchanged."
                    )
                    .into(),
                ));
                self.details
                    .push(Button(Command::ConfirmRemoval, "Clear saved data".into()));
            }
            Page::HistoryRemoval => {
                self.details.push(Text(
                    concat!(
                        "Turn off history and remove WinPrompt’s local index and key? ",
                        "This cannot be undone. Codex files and your account stay unchanged."
                    )
                    .into(),
                ));
                self.details
                    .push(Button(Command::ConfirmRemoval, "Disable and clear".into()));
            }
            Page::Usage => {
                if let Some(summary) = selected {
                    self.details.extend(
                        usage::breakdown(summary)
                            .into_iter()
                            .map(|(k, v)| Pair(k, v)),
                    );
                    if let Some(at) = super::allowance::when(
                        &state.clock,
                        summary.cutoff_ms.div_euclid(1000),
                        true,
                    ) {
                        self.details.push(Pair("Counted through".into(), at));
                    }
                    if source.latest.as_ref().is_some_and(|s| !s.watching) {
                        self.details.push(Text(
                            concat!(
                                "Live updates are unavailable. WinPrompt checks again ",
                                "when you open the widget or choose Refresh."
                            )
                            .into(),
                        ));
                    }
                } else {
                    self.details.push(Text(self.local.title.clone()));
                    if !self.local.body.is_empty() {
                        self.details.push(Text(self.local.body.clone()));
                    }
                }
                if let Some((command, label)) = self.local.action {
                    self.details.push(Button(command, label.into()));
                } else if selected.is_some() {
                    self.details
                        .push(Button(Command::Refresh, "Refresh".into()));
                }
                if state.may_clear_history() {
                    let label = if state.prefs.history.is_some() {
                        CLEAR
                    } else {
                        "Clear saved history data…"
                    };
                    self.details
                        .push(Button(Command::DisableHistory, label.into()));
                }
            }
            _ => {}
        }
    }

    fn explain_history(&mut self, state: &AppState) {
        use Block::*;

        self.details.push(Text(
            concat!(
                "Count tokens and estimate API costs from local Codex history ",
                "across all accounts using this folder. No Codex connection is required."
            )
            .into(),
        ));
        if !state.may_enable_history() {
            if let Some(problem) = state.persistence.problem {
                self.details.push(Text(problem.label().into()));
                if state.persistence.writable() {
                    self.details.push(Button(
                        Command::RetryPreferences,
                        "Retry saving settings".into(),
                    ));
                }
            }
            return;
        }
        match &state.history.preview {
            Some(Ok(folder)) => {
                self.details
                    .push(Pair("History folder".into(), folder.path.clone()));
                self.details.push(Text(
                    concat!(
                        "WinPrompt reads session files on this PC. It keeps usage counts, ",
                        "dates and coded identifiers for up to 35 days. The local index ",
                        "is not encrypted. It contains no prompts or answers."
                    )
                    .into(),
                ));
                self.details.push(Text(
                    "Disable history at any time to clear the index and its key.".into(),
                ));
                let label = if state.replacing_history(folder.scope) {
                    self.details.push(Text(
                        concat!(
                            "This removes the previous index and key. Only usage still ",
                            "present in the selected folder can be recovered."
                        )
                        .into(),
                    ));
                    "Clear and rebuild index"
                } else {
                    ENABLE.1
                };
                self.details
                    .push(Button(Command::GrantHistory, label.into()));
            }
            Some(Err(_)) => {
                self.details
                    .push(Text("A local Codex folder could not be verified.".into()));
                self.details
                    .push(Button(Command::EnableHistory, "Retry".into()));
            }
            None => self.details.push(Text("Checking the local folder…".into())),
        }
    }
}

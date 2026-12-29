use windows::Win32::Foundation::RECT;

use super::{Form, Ui};
use crate::app::view::View;
use crate::app::{Command, Event};
use crate::platform::accessibility::{Action, Item, Role, Ticket, Tree, Viewport};
use crate::render::Layout;

fn identifier(command: Option<Command>, order: usize) -> u32 {
    match command {
        Some(Command::Open) => 1,
        Some(Command::Account) => 2,
        Some(Command::Collapse) => 3,
        Some(Command::Tokens) => 4,
        Some(Command::Cost) => 5,
        Some(Command::Back) => 6,
        Some(Command::Select(period)) => 10 + period.index() as u32,
        Some(Command::Connect) => 20,
        Some(Command::Grant) => 21,
        Some(Command::SignIn) => 22,
        Some(Command::Disconnect) => 23,
        Some(Command::Refresh) => 24,
        Some(Command::CancelSignIn) => 25,
        Some(Command::Activity) => 26,
        Some(Command::EnableHistory) => 27,
        Some(Command::GrantHistory) => 28,
        Some(Command::DisableHistory) => 29,
        Some(Command::ConfirmRemoval) => 30,
        Some(Command::RetryCleanup) => 31,
        Some(Command::RetryPreferences) => 32,
        Some(Command::TokenSection) => 33,
        Some(Command::PriceSection) => 34,
        Some(Command::ReloadPreferences) => 35,
        Some(Command::BucketPage(page)) => 1_000 + page as u32,
        Some(Command::ActivityPage(page)) => 3_000 + page as u32,
        Some(Command::Bucket(index)) => 10_000 + index as u32,
        _ => 100_000 + order as u32,
    }
}

fn projection(layout: &Layout, view: &View, bounds: RECT, scale: f32) -> Tree {
    let origin = (bounds.left, bounds.top);
    let mut tree = Tree {
        bounds,
        radius: layout.radius * scale,
        page: (view.form == Form::Expanded).then_some((view.page, view.page_index)),
        status: view.announcement(),
        viewport: layout.viewport().map(|(range, height)| Viewport {
            offset: layout.offset(),
            range,
            height,
        }),
        ..Default::default()
    };

    for (index, target) in layout.targets.iter().enumerate() {
        let bounds = layout
            .visible(target.bounds)
            .map_or_else(RECT::default, |b| b.pixels(scale, origin));
        let id = identifier(target.command, index);
        if view.focus.is_some() && target.command == view.focus {
            tree.focus = Some(id);
        }

        let role = match target.command {
            Some(Command::Select(period)) => Role::Radio(period == view.period),
            Some(Command::Bucket(i)) => {
                Role::Radio(view.bucket.as_ref().is_some_and(|(active, _)| i == *active))
            }
            Some(Command::TokenSection | Command::PriceSection) => Role::Section,
            Some(_) => Role::Button,
            None => target.remaining.map_or(Role::Text, Role::Range),
        };
        let (name, description) = if target.command == Some(Command::Open) {
            ("Open WinPrompt".into(), view.description())
        } else {
            (target.name.clone(), String::new())
        };
        tree.items.push(Item {
            id,
            bounds,
            reveal: layout.reveal_offset(target.bounds),
            name,
            description,
            role,
        });
    }

    tree
}

fn input(layout: &Layout, action: Action) -> Option<Event> {
    let command = |id| {
        layout
            .targets
            .iter()
            .enumerate()
            .find(|(i, target)| identifier(target.command, *i) == id)
            .and_then(|(_, target)| target.command)
    };

    match action {
        Action::Focus(id) => command(id).map(Event::Focus),
        Action::Invoke(id) => command(id).map(Event::Command),
        Action::ScrollBy(_) | Action::ScrollTo(_) => None,
    }
}

impl Ui {
    pub(super) fn publish(&self, view: &View) {
        let tree = projection(&self.layout, view, self.bounds, self.scale());
        self.host.access.update(tree);
    }

    pub(super) fn automation(&mut self, ticket: Ticket) {
        let Some(action) = self.host.access.action(ticket) else {
            return;
        };
        if self.view.is_none() {
            return;
        }

        if let Some(amount) = action.scroll_delta(self.layout.offset()) {
            self.scroll(amount);
        } else if let Some(event) = input(&self.layout, action) {
            self.set_keyboard_cues(true);
            self.dispatch(event);
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/support/automation.rs"]
mod external;

#[cfg(test)]
mod tests {
    use windows::core::Result;

    use super::*;
    use crate::account_fixture::{BINDING, USER, begin, snapshot};
    use crate::app::connection::Location;
    use crate::app::history::Folder;
    use crate::app::preferences::{Operation, Outcome, Registration};
    use crate::app::presentation::{Outline, pixel_size};
    use crate::app::view::Sample;
    use crate::app::{AppState, Binding, Page, Preferences, WidgetScale};
    use crate::domain::account::{AccountRead, Failure};
    use crate::platform::accessibility::desktop;
    use crate::render::Text;
    use crate::runtime::ui::{fit_view, visible_command};
    use crate::storage::settings;

    fn loaded(prefs: Preferences) -> AppState {
        let mut state = AppState::default();
        state.update(Event::Accepted(Operation::Read), &[]);
        state.update(
            Event::Completed(Outcome::Read(Ok(prefs), Registration::Absent)),
            &[],
        );
        state
    }

    #[test]
    fn scaled_pointer_and_automation_share_rounded_edges_and_scrolled_targets() -> Result<()> {
        let mut text = Text::new()?;
        for dpi in [96, 120, 144, 192] {
            for choice in [
                WidgetScale::Percent80,
                WidgetScale::Percent100,
                WidgetScale::Percent120,
            ] {
                let scale = dpi as f32 / 96.0 * choice.factor();
                let mut state = AppState::new(Some(Sample::Standard), false);
                let capsule = Layout::measure(&View::new(&state), &mut text)?;
                let size = pixel_size(368.0, 60.0, scale);
                let first = Outline::new(size, 30.0 * scale).inset(0);
                assert!(capsule.hit((first - 1, 0), scale).is_none());
                assert_eq!(
                    capsule.hit((first, 0), scale).unwrap().command,
                    Some(Command::Open)
                );

                state.update(Event::Command(Command::Open), &[]);
                let mut view = View::new(&state);
                view.focus = Some(Command::Cost);
                for (work, text_scale) in [((1920.0, 1080.0), 1.0), ((320.0, 234.0), 2.0)] {
                    let mut layout = Layout::measure_in(&view, &mut text, work, text_scale, true)?;
                    layout.fit(work.1, 0.0, view.focus);
                    assert_eq!(layout.scrollable(), text_scale == 2.0);
                    let (w, h) = pixel_size(layout.width, layout.height, scale);
                    let bounds = RECT {
                        left: -1200,
                        top: -400,
                        right: w - 1200,
                        bottom: h - 400,
                    };
                    let tree = projection(&layout, &view, bounds, scale);
                    assert_eq!(tree.focus, Some(5));
                    for (id, command) in [(3, Command::Collapse), (5, Command::Cost)] {
                        let b = tree.items.iter().find(|item| item.id == id).unwrap().bounds;
                        assert!(b.left >= bounds.left && b.right <= bounds.right);
                        assert!(b.top >= bounds.top && b.bottom <= bounds.bottom);
                        let y = (b.top + b.bottom) / 2 - bounds.top;
                        let hit = |x| {
                            layout
                                .hit((x - bounds.left, y), scale)
                                .and_then(|t| t.command)
                        };
                        assert_eq!(hit(b.left), Some(command));
                        assert_eq!(hit(b.right - 1), Some(command));
                        assert_ne!(hit(b.left - 1), Some(command));
                        assert_ne!(hit(b.right), Some(command));
                        if command == Command::Collapse {
                            let x = b.left - bounds.left;
                            assert!(layout.drag.contains_pixel((x - 1, y), scale));
                            assert!(!layout.drag.contains_pixel((x, y), scale));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn a_workspace_switch_retires_the_previous_quota_from_tray_and_automation() -> Result<()> {
        const FIRST: &str = "private-workspace-one";
        const SECOND: &str = "private-workspace-two";
        const BUCKET: &str = "First workspace allowance";

        desktop::create(|_| {
            let mut state = loaded(Preferences {
                account: Some(BINDING),
                ..Default::default()
            });
            let saved = settings::encode(&state.prefs).unwrap();
            let mut text = Text::new()?;
            let mut observe = |state: &mut AppState, read: AccountRead| -> Result<_> {
                let request = begin(state);
                let diagnostic = format!("{read:?}");
                state.update(Event::Observed(request, read), &[]);
                assert_eq!(settings::encode(&state.prefs).unwrap(), saved);
                assert!(state.pending().is_none());

                let view = View::new(state);
                let tray = view.tray_summary();
                let layout = Layout::measure(&view, &mut text)?;
                let tree = projection(&layout, &view, RECT::default(), 1.0);
                let open = identifier(Some(Command::Open), 0);
                let button = tree.items.iter().find(|item| item.id == open).unwrap();
                assert_eq!(button.description, view.description());
                for private in [USER, FIRST, SECOND] {
                    assert!(!tray.contains(private));
                    assert!(!tree_contains(&tree, private));
                    assert!(!diagnostic.contains(private));
                }
                for measurement in [BUCKET, "Unfamiliar plan", "74"] {
                    assert!(!diagnostic.contains(measurement));
                }
                Ok((tray, tree))
            };

            let mut first = snapshot(FIRST);
            let bucket = &mut first.limits.as_mut().unwrap().buckets[0];
            bucket.name = Some(BUCKET.into());
            bucket.spend_control_reached = Some(true);
            let (tray, tree) = observe(&mut state, Ok(first).into())?;
            assert!(tray.contains(BUCKET));
            assert!(tree_contains(&tree, BUCKET));
            assert!(tray.contains("Week 74% left"));
            assert!(tree_contains(&tree, "74 percent remaining"));
            assert!(tree.status.unwrap().contains("Spending limit reached"));

            // Same user and plan, but a failed read in another workspace cannot
            // borrow even a stale value from the first one.
            state.update(Event::Command(Command::Refresh), &[]);
            let mut next = snapshot(SECOND);
            next.limits = Err(Failure::Service);
            let (tray, tree) = observe(&mut state, Ok(next.clone()).into())?;
            assert_eq!(state.connection.account.snapshot(), Some(&next));
            for old in [
                BUCKET,
                "74%",
                "74 percent remaining",
                "Spending limit reached",
            ] {
                assert!(!tray.contains(old));
                assert!(!tree_contains(&tree, old));
            }
            Ok(())
        })
    }

    fn tree_contains(tree: &Tree, value: &str) -> bool {
        tree.status.as_ref().is_some_and(|s| s.contains(value))
            || tree
                .items
                .iter()
                .any(|item| item.name.contains(value) || item.description.contains(value))
    }

    #[test]
    fn dismissing_tray_removal_returns_focus_to_a_real_summary_target() -> Result<()> {
        desktop::create(|_| {
            let mut state = loaded(Preferences {
                history: Some([1; 32]),
                ..Default::default()
            });
            state.update(Event::Command(Command::DisableHistory), &[]);
            state.update(Event::Escape, &[]);
            let mut view = View::new(&state);
            let mut layout = Layout::measure(&view, &mut Text::new()?)?;
            assert!(visible_command(&layout, Some(Command::DisableHistory)).is_none());

            fit_view(&mut state, &mut view, &mut layout, 234.0, 0.0);
            let tree = projection(&layout, &view, RECT::default(), 1.0);

            assert_eq!(state.page, Page::Summary);
            assert_eq!(tree.focus, Some(2));
            assert_eq!(state.focus, Some(Command::Account));
            assert!(!state.prefs.pending_cleanup);
            Ok(())
        })
    }

    #[test]
    fn a_failed_save_retires_focus_on_both_permission_buttons() -> Result<()> {
        desktop::create(|_| {
            let folder = Folder {
                path: "Synthetic history folder".into(),
                scope: [1; 32],
            };
            let location = Location {
                path: "Synthetic Codex folder".into(),
                binding: Binding {
                    home: [2; 32],
                    cli: [3; 32],
                },
            };
            let mut text = Text::new()?;

            for (open, reply, grant) in [
                (
                    Command::EnableHistory,
                    Outcome::Folder(Ok(folder)),
                    Command::GrantHistory,
                ),
                (
                    Command::Connect,
                    Outcome::Location(Ok(location)),
                    Command::Grant,
                ),
            ] {
                let mut state = loaded(Preferences::default());
                state.update(Event::Command(open), &[]);
                let page = state.page;
                state.update(Event::Accepted(state.pending().unwrap()), &[]);
                state.update(Event::Completed(reply), &[]);
                let before = Layout::measure(&View::new(&state), &mut text)?;
                let id = identifier(Some(grant), 0);
                let focus = input(&before, Action::Focus(id)).unwrap();
                state.update(focus, &before.tabs);
                assert_eq!(state.focus, Some(grant));

                state.update(Event::Command(Command::Lock), &[]);
                let save = state.pending().unwrap();
                assert!(matches!(save, Operation::Save(_)));
                state.update(Event::Accepted(save), &[]);
                state.update(Event::Completed(Outcome::Saved(false)), &[]);
                let mut view = View::new(&state);
                let mut layout = Layout::measure(&view, &mut text)?;
                fit_view(&mut state, &mut view, &mut layout, 234.0, 0.0);
                let tree = projection(&layout, &view, RECT::default(), 1.0);

                assert_eq!(state.page, page);
                assert!(visible_command(&layout, Some(grant)).is_none());
                assert!(input(&layout, Action::Invoke(id)).is_none());
                assert_eq!(tree.focus, Some(6));
                state.update(Event::Focus(grant), &layout.tabs);
                assert_eq!(state.focus, Some(Command::Back));

                state.update(Event::Command(Command::RetryPreferences), &layout.tabs);
                state.update(Event::Accepted(state.pending().unwrap()), &layout.tabs);
                state.update(Event::Completed(Outcome::Saved(true)), &layout.tabs);
                let mut view = View::new(&state);
                let mut layout = Layout::measure(&view, &mut text)?;
                fit_view(&mut state, &mut view, &mut layout, 234.0, 0.0);
                assert!(input(&layout, Action::Invoke(id)).is_some());

                let action = visible_command(&layout, state.focus).unwrap();
                state.update(Event::Command(action), &layout.tabs);

                assert_eq!(state.page, Page::Summary);
                assert!(state.prefs.history.is_none());
                assert!(state.prefs.account.is_none());
            }
            Ok(())
        })
    }
}

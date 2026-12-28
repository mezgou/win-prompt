use windows::Win32::Foundation::RECT;

use super::Ui;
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
        Some(Command::BucketPage(page)) => 1_000 + page as u32,
        Some(Command::ActivityPage(page)) => 3_000 + page as u32,
        Some(Command::Bucket(index)) => 10_000 + index as u32,
        _ => 100_000 + order as u32,
    }
}

fn projection(layout: &Layout, view: &View, bounds: RECT, radius: i32, scale: f32) -> Tree {
    let x = |v: f32| bounds.left + (v * scale).round() as i32;
    let y = |v: f32| bounds.top + (v * scale).round() as i32;
    let mut tree = Tree {
        bounds,
        radius,
        page: (!view.compact).then_some((view.page, view.page_index)),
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
            .map_or_else(RECT::default, |b| RECT {
                left: x(b.x),
                top: y(b.y),
                right: x(b.x + b.w),
                bottom: y(b.y + b.h),
            });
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
    pub(super) fn publish(&self, view: &View, radius: i32) {
        let tree = projection(&self.layout, view, self.bounds, radius, self.scale());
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
            self.dispatch(event);
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/support/automation.rs"]
mod external;

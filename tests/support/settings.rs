//! Real widget, settings worker and modeless Windows confirmation on a
//! never-switched desktop. No startup registration or Codex location.

use std::path::PathBuf;

use super::*;
use crate::app::Preferences;
use crate::history_fixture::Fixture;
use crate::platform::accessibility::desktop;
use crate::platform::dispatcher::Dispatcher;
use crate::platform::local::Instance;
use crate::storage::settings;

pub(super) fn private_directory(folder: &Fixture) -> Directory {
    let root = PathBuf::from(folder.0.to_str().unwrap().trim_start_matches(r"\\?\"));
    Instance::at(&root.join("private"))
        .unwrap()
        .unwrap()
        .directory()
}

pub(super) fn pump(ui: &mut Ui, workers: &mut Workers, ready: impl Fn(&Ui) -> bool) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        ui.service(workers);
        assert_ne!(ui.state.persistence.problem, Some(Problem::Worker));
        ui.present()?;
        ui.review_consent();
        if ready(ui) {
            return Ok(());
        }

        let left = deadline
            .checked_duration_since(Instant::now())
            .expect("UI stalled");
        let event = ui
            .host
            .next(Some(workers.signal()), Some(left), None)
            .unwrap();
        assert_ne!(ui.handle(event), Effect::Exit);
    }
}

pub(super) fn shutdown(ui: &mut Ui, workers: &mut Workers) {
    ui.dispatch(Event::Command(Command::Exit));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !workers.shutdown() {
        ui.service(workers);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
#[ignore = "uses a private Windows desktop, native widget and modeless confirmation"]
fn settings_review_round_trip() -> Result<()> {
    desktop::create(|_| {
        let folder = Fixture::new();
        let directory = private_directory(&folder);
        let key = directory.database().unwrap().with_file_name("index.key");
        std::fs::write(&key, "private-sentinel").unwrap();
        let _dispatcher = Dispatcher::new()?;
        let mut ui = Ui::new(None, false)?;
        ui.display.contrast = false;
        ui.display.animations = false;
        ui.resample();
        let mut workers = Workers::isolated(&directory);
        pump(&mut ui, &mut workers, |ui| {
            ui.state.history.residual.is_some()
        })?;

        let next = Preferences {
            locked: true,
            animations: EffectMode::On,
            transparency: EffectMode::Off,
            widget_scale: WidgetScale::Percent110,
            ..Default::default()
        };
        let bytes = settings::encode(&next).unwrap();
        std::fs::write(directory.settings_path(), &bytes).unwrap();
        pump(&mut ui, &mut workers, |ui| {
            ui.state.persistence.problem == Some(Problem::Changed)
        })?;
        assert!(!ui.state.prefs.locked);
        assert_eq!(ui.state.prefs.animations, EffectMode::System);
        assert_eq!(ui.state.prefs.transparency, EffectMode::System);
        assert_eq!(ui.state.prefs.widget_scale, WidgetScale::Percent100);
        assert_eq!(ui.dispatch(Event::Command(Command::Open)), Effect::Activate);
        ui.present()?;
        for expected in [Command::Collapse, Command::ReloadPreferences] {
            ui.handle(window::Event::Key(Key::Tab(true)));
            ui.present()?;
            assert_eq!(ui.state.focus, Some(expected));
        }

        ui.handle(window::Event::Key(Key::Invoke));
        pump(&mut ui, &mut workers, Ui::reviewing)?;
        assert!(ui.view.is_none() && ui.layout.targets.is_empty());
        ui.handle(window::Event::Key(Key::Escape));
        assert!(ui.state.persistence.reviewed().is_some());
        ui.host.answer_test_review(false)?;
        pump(&mut ui, &mut workers, |ui| !ui.reviewing())?;
        assert!(!ui.state.prefs.locked);
        assert!(ui.state.persistence.can_reload());
        assert_eq!(ui.state.focus, Some(Command::ReloadPreferences));

        // Even a replacement with an identical disclosure retires the dialog.
        ui.handle(window::Event::Key(Key::Invoke));
        pump(&mut ui, &mut workers, Ui::reviewing)?;
        directory.write_settings(&bytes).unwrap();
        pump(&mut ui, &mut workers, |ui| !ui.reviewing())?;
        assert!(ui.state.persistence.can_reload());
        assert!(!ui.state.prefs.locked);

        ui.dispatch(Event::Command(Command::ReloadPreferences));
        pump(&mut ui, &mut workers, Ui::reviewing)?;
        ui.host.answer_test_review(true)?;
        pump(&mut ui, &mut workers, |ui| ui.state.persistence.loading())?;
        assert!(ui.view.is_none() && ui.layout.targets.is_empty());
        ui.handle(window::Event::Key(Key::Escape));
        pump(&mut ui, &mut workers, |ui| {
            ui.state.history.residual.is_some()
        })?;
        assert_eq!(ui.state.prefs, next);
        assert!(ui.animation_interval().is_some());
        assert_eq!(
            visible_command(&ui.layout, ui.state.focus),
            Some(Command::Account)
        );

        // The tray must remain usable with no rendering device.
        ui.drawing_error();
        let defaults = settings::encode(&Preferences::default()).unwrap();
        directory.write_settings(&defaults).unwrap();
        pump(&mut ui, &mut workers, |ui| {
            ui.state.persistence.can_reload()
        })?;
        assert!(
            Ui::items(&ui.state)
                .iter()
                .flat_map(MenuItem::actions)
                .any(|&(command, _, _)| command == Command::ReloadPreferences)
        );
        ui.dispatch(Event::Command(Command::ReloadPreferences));
        pump(&mut ui, &mut workers, Ui::reviewing)?;
        ui.host.answer_test_review(true)?;
        pump(&mut ui, &mut workers, |ui| ui.state.persistence.writable())?;
        assert!(!ui.reviewing());
        assert_eq!(ui.state.prefs, Preferences::default());
        assert_eq!(std::fs::read(directory.settings_path()).unwrap(), defaults);
        assert_eq!(std::fs::read_to_string(&key).unwrap(), "private-sentinel");

        shutdown(&mut ui, &mut workers);
        Ok(())
    })
}

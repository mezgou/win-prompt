use std::time::Duration;

use super::*;
use crate::app::view::{Sample, View};
use crate::app::{AppState, Command, Event};
use crate::platform::dispatcher::Dispatcher;
use crate::platform::window::Host;
use crate::render::{Layout, Motion, Text};

#[test]
#[ignore = "requires a Windows 11 compositor and a hidden desktop target"]
fn moving_clip_keeps_the_larger_surface_until_the_transition_finishes() -> Result<()> {
    let _dispatcher = Dispatcher::new()?;
    let host = Host::new()?;
    let mut device = Device::new(host.widget(), crate::platform::window::MATERIAL)?;
    let mut text = Text::new()?;
    let mut state = AppState::new(Some(Sample::Standard), false);
    let compact = Layout::measure(&View::new(&state), &mut text)?;
    state.update(Event::Command(Command::Open), &[]);
    let expanded = Layout::measure(&View::new(&state), &mut text)?;
    let large = (
        expanded.width.round() as i32,
        expanded.height.round() as i32,
    );

    let mut motion = Motion::default();
    motion.change_form(Duration::ZERO, expanded, &compact, false, (true, false));
    for elapsed in [0, 30, 60, 90, 120, 160, 180] {
        motion.sample(
            Duration::from_millis(elapsed),
            Some(Duration::from_millis(16)),
            None,
            None,
        );
        let shape = motion.shape(&compact);
        let size = (shape.width.round() as i32, shape.height.round() as i32);
        let frame = Frame {
            layout: &compact,
            size,
            scale: 1.0,
            motion: &motion,
            focus: None,
        };
        device.present(&frame, false, EffectMode::System)?;
        let clip = device.clip.Size()?;
        assert_eq!((clip.X as i32, clip.Y as i32), size);
        assert_eq!(device.clip.CornerRadius()?.Y, shape.radius);
        assert_eq!(device.size, if elapsed < 180 { large } else { size });
    }

    Ok(())
}

#[test]
#[ignore = "requires a Windows 11 compositor and a hidden desktop target"]
fn release_cached_images_on_device_recreation() -> Result<()> {
    let _dispatcher = Dispatcher::new()?;
    let host = Host::new()?;
    let mut text = Text::new()?;
    let mut state = AppState::new(Some(Sample::from_name(Some("standard"))), false);
    let compact = Layout::measure(&View::new(&state), &mut text)?;
    state.update(Event::Command(Command::Open), &[]);
    let expanded = Layout::measure(&View::new(&state), &mut text)?;
    assert!(expanded.height > compact.height);

    // Both sizes populate the cache with device-bound images. Drop immediately
    // after drawing, as on a quick exit or when replacing a lost graphics device.
    for _ in 0..32 {
        let mut device = Device::new(host.widget(), crate::platform::window::MATERIAL)?;
        for layout in [&compact, &expanded, &compact] {
            let frame = Frame {
                layout,
                size: (layout.width.ceil() as i32, layout.height.ceil() as i32),
                scale: 1.0,
                motion: &Default::default(),
                focus: None,
            };
            device.present(&frame, false, EffectMode::System)?;
        }
    }

    Ok(())
}

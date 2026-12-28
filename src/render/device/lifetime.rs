use super::*;
use crate::app::view::{Sample, View};
use crate::app::{AppState, Command, Event};
use crate::platform::dispatcher::Dispatcher;
use crate::platform::window::Host;
use crate::render::{Layout, Text};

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
                hover: None,
                pressed: None,
                focus: None,
            };
            device.present(&frame, &Theme::resolve(false))?;
        }
    }

    Ok(())
}

use std::marker::PhantomData;
use std::rc::Rc;
use std::time::{Duration, Instant};

use windows::System::DispatcherQueueController;
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
    RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE,
    PeekMessageW, QS_ALLINPUT,
};
use windows::core::Result;
use windows_future::AsyncStatus;

pub(crate) struct Dispatcher {
    controller: Option<DispatcherQueueController>,
    _sta: PhantomData<Rc<()>>,
}

impl Dispatcher {
    pub(crate) fn new() -> Result<Self> {
        // SAFETY: Called on the initial thread before any window or COM objects.
        // The !Send guard balances successful initialization on this same thread.
        unsafe { RoInitialize(RO_INIT_SINGLETHREADED)? };
        let mut dispatcher = Self {
            controller: None,
            _sta: PhantomData,
        };
        let options = DispatcherQueueOptions {
            dwSize: size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_NONE,
        };

        // SAFETY: This thread is already an STA and has no dispatcher queue yet.
        dispatcher.controller = Some(unsafe { CreateDispatcherQueueController(options)? });
        Ok(dispatcher)
    }
}

impl Drop for Dispatcher {
    fn drop(&mut self) {
        if let Some(controller) = self.controller.take()
            && let Ok(done) = controller.ShutdownQueueAsync()
        {
            // Shutdown posts work back to the owner. Never block waiting for it
            // without processing messages. Windows session teardown can interrupt it.
            let start = Instant::now();
            let mut msg = MSG::default();
            while done.Status() == Ok(AsyncStatus::Started)
                && start.elapsed() < Duration::from_secs(2)
            {
                // SAFETY: All app windows have been destroyed. This only dispatches
                // the remaining thread messages and waits briefly for queue shutdown.
                unsafe {
                    if PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&msg);
                    } else {
                        MsgWaitForMultipleObjectsEx(None, 20, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                    }
                }
            }
        }

        // SAFETY: Matches the one successful call in new, on the same thread.
        unsafe { RoUninitialize() };
    }
}

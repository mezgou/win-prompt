//! Observe system material policy without changing it or polling at idle.

use std::sync::{Arc, Mutex};

use windows::Foundation::TypedEventHandler;
use windows::UI::Composition::CompositionCapabilities;
use windows::UI::ViewManagement::UISettings;
use windows::Win32::Foundation::{E_NOTIMPL, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Graphics::Dxgi::{
    DXGI_ADAPTER_FLAG_REMOTE, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIAdapter1, IDXGIDevice,
};
use windows::Win32::System::Power::{
    GetSystemPowerStatus, HPOWERNOTIFY, RegisterPowerSettingNotification, SYSTEM_POWER_STATUS,
    UnregisterPowerSettingNotification,
};
use windows::Win32::System::SystemServices::GUID_POWER_SAVING_STATUS;
use windows::Win32::UI::WindowsAndMessaging::{
    DEVICE_NOTIFY_WINDOW_HANDLE, GWL_EXSTYLE, GetSystemMetrics, GetWindowLongPtrW, PostMessageW,
    SM_REMOTESESSION, WS_EX_LAYERED,
};
use windows::core::{Interface, Result};

use crate::render::activate;

pub(super) struct Environment {
    pub(super) hwnd: HWND,
    pub(super) refresh: Arc<Refresh>,
    settings: UISettings,
    capabilities: CompositionCapabilities,
    power: HPOWERNOTIFY,
    transparency: Option<i64>,
    effects: Option<i64>,
}

impl Environment {
    pub(super) fn new(hwnd: HWND, message: u32, device: &ID3D11Device) -> Result<Self> {
        let dxgi: IDXGIDevice = device.cast()?;
        // SAFETY: Both interfaces refer to this live D3D device. The adapter
        // is returned with its own reference and its description is copied.
        let flags = unsafe {
            dxgi.GetAdapter()?
                .cast::<IDXGIAdapter1>()?
                .GetDesc1()?
                .Flags
        };
        if flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 | DXGI_ADAPTER_FLAG_REMOTE.0) as u32 != 0 {
            return Err(E_NOTIMPL.into());
        }

        let settings = activate::<UISettings>()?;
        let capabilities = CompositionCapabilities::GetForCurrentView()?;
        // SAFETY: The widget owns hwnd through device teardown. Windows posts
        // WM_POWERBROADCAST on changes. Drop unregisters the returned handle once.
        let power = unsafe {
            RegisterPowerSettingNotification(
                HANDLE(hwnd.0),
                &GUID_POWER_SAVING_STATUS,
                DEVICE_NOTIFY_WINDOW_HANDLE,
            )?
        };

        let mut environment = Self {
            hwnd,
            refresh: Refresh::new(hwnd, message),
            settings,
            capabilities,
            power,
            transparency: None,
            effects: None,
        };
        let refresh = environment.refresh.clone();
        let token = environment
            .settings
            .AdvancedEffectsEnabledChanged(&TypedEventHandler::new(move |_, _| refresh.post()))?;
        environment.transparency = Some(token);

        let refresh = environment.refresh.clone();
        let token = environment
            .capabilities
            .Changed(&TypedEventHandler::new(move |_, _| refresh.post()))?;
        environment.effects = Some(token);
        Ok(environment)
    }

    pub(super) fn permits_glass(&self) -> bool {
        if !self.settings.AdvancedEffectsEnabled().unwrap_or(false)
            || !self.capabilities.AreEffectsSupported().unwrap_or(false)
            || !self.capabilities.AreEffectsFast().unwrap_or(false)
        {
            return false;
        }

        let mut status = SYSTEM_POWER_STATUS::default();
        // SAFETY: Only read this STA's live window style and system values.
        // GetSystemPowerStatus initializes the stack value on success.
        unsafe {
            GetSystemMetrics(SM_REMOTESESSION) == 0
                && GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE) as u32 & WS_EX_LAYERED.0 == 0
                && GetSystemPowerStatus(&mut status).is_ok()
                && status.SystemStatusFlag == 0
        }
    }
}

impl Drop for Environment {
    fn drop(&mut self) {
        self.refresh.disconnect();
        if let Some(token) = self.transparency {
            let _ = self.settings.RemoveAdvancedEffectsEnabledChanged(token);
        }
        if let Some(token) = self.effects {
            let _ = self.capabilities.RemoveChanged(token);
        }

        // SAFETY: This subscription belongs to the widget and is still registered.
        let _ = unsafe { UnregisterPowerSettingNotification(self.power) };
    }
}

// WinRT handlers may run off the UI thread after unsubscription. Serialize
// their message post with disconnection and never send a window pointer as data.
pub(super) struct Refresh {
    target: Mutex<Option<usize>>,
    message: u32,
}

impl Refresh {
    pub(super) fn new(hwnd: HWND, message: u32) -> Arc<Self> {
        Arc::new(Self {
            target: Mutex::new(Some(hwnd.0 as usize)),
            message,
        })
    }

    pub(super) fn post(&self) -> Result<()> {
        if let Ok(target) = self.target.lock()
            && let Some(raw) = *target
        {
            // SAFETY: Drop disconnects under this same guard before destroying
            // the widget. PostMessageW enqueues a value without calling into UI code.
            unsafe { PostMessageW(Some(HWND(raw as _)), self.message, WPARAM(0), LPARAM(0))? };
        }
        Ok(())
    }

    pub(super) fn disconnect(&self) {
        if let Ok(mut target) = self.target.lock() {
            *target = None;
        }
    }
}

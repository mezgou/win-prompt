//! One clipped host backdrop behind the foreground. All resources belong to
//! the widget's STA. There are no frame callbacks or desktop pixel reads.

mod blur;
mod environment;

use std::mem::DropGuard;
use std::ptr;
use std::sync::Arc;

use windows::Foundation::TypedEventHandler;
use windows::UI::Composition::{
    CompositionBatchTypes, CompositionScopedBatch, Compositor, ContainerVisual, SpriteVisual,
    VisualCollection,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::core::{BOOL, Result};
use windows_numerics::Vector2;

use super::Frame;
use crate::app::EffectMode;
use blur::Effect;
use environment::{Environment, Refresh};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Glass {
    Compact,
    Expanded,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Material {
    Opaque,
    Local,
    Live(Glass),
}

pub(super) struct Backdrop {
    environment: Option<Environment>,
    layer: Option<Layer>,
    failed: bool,
}

impl Backdrop {
    pub(super) fn new(hwnd: HWND, message: u32, device: &ID3D11Device) -> Self {
        Self {
            environment: Environment::new(hwnd, message, device).ok(),
            layer: None,
            failed: false,
        }
    }

    pub(super) fn update(
        &mut self,
        compositor: &Compositor,
        root: &ContainerVisual,
        frame: &Frame<'_>,
        contrast: bool,
        mode: EffectMode,
    ) -> Material {
        self.select(mode, contrast, |backdrop| {
            backdrop.live(compositor, root, frame)
        })
    }

    fn select(
        &mut self,
        mode: EffectMode,
        contrast: bool,
        live: impl FnOnce(&mut Self) -> Option<Glass>,
    ) -> Material {
        if contrast || mode == EffectMode::Off {
            self.clear();
            return Material::Opaque;
        }
        match live(self) {
            Some(form) => Material::Live(form),
            None if mode == EffectMode::On => Material::Local,
            None => Material::Opaque,
        }
    }

    fn live(
        &mut self,
        compositor: &Compositor,
        root: &ContainerVisual,
        frame: &Frame<'_>,
    ) -> Option<Glass> {
        let Some(environment) = self.environment.as_ref().filter(|env| env.permits_glass()) else {
            self.clear();
            return None;
        };
        if self.failed {
            return None;
        }
        let form = if frame.layout.radius * 2.0 >= frame.layout.height {
            Glass::Compact
        } else {
            Glass::Expanded
        };
        match Layer::bind(
            &mut self.layer,
            compositor,
            root,
            environment,
            frame.scale,
            form,
        ) {
            Ok(ready) => ready.then_some(form),
            Err(_) => {
                // Keep the subscriptions. Wait for a policy change or explicit
                // retry instead of compiling again on every animation frame.
                self.layer = None;
                self.failed = true;
                None
            }
        }
    }

    pub(super) fn clear(&mut self) {
        self.layer = None;
        self.retry();
    }

    pub(super) fn retry(&mut self) {
        self.failed = false;
    }
}

struct Host(HWND);

impl Host {
    fn set(hwnd: HWND, enabled: bool) -> Result<()> {
        let value = BOOL::from(enabled);

        // SAFETY: The host HWND outlives the device. DWM copies this BOOL
        // synchronously and rejects unsupported attributes with an HRESULT.
        unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_HOSTBACKDROPBRUSH,
                ptr::from_ref(&value).cast(),
                size_of_val(&value) as u32,
            )
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = Self::set(self.0, false);
    }
}

struct Layer {
    _host: Host,
    children: VisualCollection,
    sprite: SpriteVisual,
    compact: Effect,
    expanded: Effect,
    batch: CompositionScopedBatch,
    completed: i64,
    scale: f32,
    current: Option<Glass>,
}

impl Layer {
    fn bind(
        slot: &mut Option<Self>,
        compositor: &Compositor,
        root: &ContainerVisual,
        environment: &Environment,
        scale: f32,
        form: Glass,
    ) -> Result<bool> {
        if slot.as_ref().is_some_and(|layer| layer.scale != scale) {
            *slot = None;
        }
        let layer = match slot {
            Some(layer) => layer,
            None => slot.insert(Self::new(
                environment.hwnd,
                compositor,
                root,
                scale,
                environment.refresh.clone(),
            )?),
        };

        layer.apply(form)
    }

    fn new(
        hwnd: HWND,
        compositor: &Compositor,
        root: &ContainerVisual,
        scale: f32,
        refresh: Arc<Refresh>,
    ) -> Result<Self> {
        Host::set(hwnd, true)?;
        let host = Host(hwnd);
        let source = compositor.CreateHostBackdropBrush()?;

        // Effect compilation can outlive a commit. Wait for the scoped effect
        // completion event without blocking the STA or running a retry timer.
        let batch = compositor.CreateScopedBatch(CompositionBatchTypes::Effect)?;
        let batch = DropGuard::new(batch, |batch| {
            let _ = batch.End();
        });
        let compact = Effect::new(compositor, &source, 13.0 * scale)?;
        let expanded = Effect::new(compositor, &source, 17.0 * scale)?;
        let completed = batch.Completed(&TypedEventHandler::new(move |_, _| refresh.post()))?;
        let batch = DropGuard::dismiss(batch);
        batch.End()?;

        let sprite = compositor.CreateSpriteVisual()?;
        sprite.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        let children = root.Children()?;
        children.InsertAtBottom(&sprite)?;

        Ok(Self {
            _host: host,
            children,
            sprite,
            compact,
            expanded,
            batch,
            completed,
            scale,
            current: None,
        })
    }

    fn apply(&mut self, form: Glass) -> Result<bool> {
        if self.current == Some(form) {
            return Ok(true);
        }

        let effect = match form {
            Glass::Compact => &self.compact,
            Glass::Expanded => &self.expanded,
        };
        if !effect.ready()? {
            return Ok(false);
        }

        self.sprite.SetBrush(&effect.brush)?;
        self.current = Some(form);
        Ok(true)
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        let _ = self.batch.RemoveCompleted(self.completed);
        let _ = self.children.Remove(&self.sprite);
        let _ = self.sprite.Close();
    }
}

#[cfg(test)]
mod tests;

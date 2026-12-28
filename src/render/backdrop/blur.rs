//! Fixed Direct2D effect description consumed by Windows.UI.Composition.

use windows::Foundation::{IPropertyValue, PropertyValue};
use windows::Graphics::Effects::{
    IGraphicsEffect, IGraphicsEffect_Impl, IGraphicsEffectSource, IGraphicsEffectSource_Impl,
};
use windows::UI::Composition::{
    CompositionBackdropBrush, CompositionEffectBrush, CompositionEffectFactory,
    CompositionEffectFactoryLoadStatus, CompositionEffectSourceParameter, Compositor,
};
use windows::Win32::Foundation::{E_BOUNDS, E_FAIL, E_NOTIMPL};
use windows::Win32::Graphics::Direct2D::Common::D2D1_BORDER_MODE_HARD;
use windows::Win32::Graphics::Direct2D::{
    CLSID_D2D1GaussianBlur, D2D1_GAUSSIANBLUR_OPTIMIZATION_BALANCED,
};
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    GRAPHICS_EFFECT_PROPERTY_MAPPING, IGraphicsEffectD2D1Interop, IGraphicsEffectD2D1Interop_Impl,
};
use windows::core::{GUID, HSTRING, Interface, PCWSTR, Result, h, implement};

pub(super) struct Effect {
    pub(super) brush: CompositionEffectBrush,
    factory: CompositionEffectFactory,
}

impl Effect {
    pub(super) fn new(
        compositor: &Compositor,
        source: &CompositionBackdropBrush,
        deviation: f32,
    ) -> Result<Self> {
        let effect: IGraphicsEffect = Blur {
            source: CompositionEffectSourceParameter::Create(h!("Backdrop"))?,
            deviation,
        }
        .into();

        let factory = compositor.CreateEffectFactory(&effect)?;
        let brush = factory.CreateBrush()?;
        brush.SetSourceParameter(h!("Backdrop"), source)?;
        Ok(Self { brush, factory })
    }

    pub(super) fn ready(&self) -> Result<bool> {
        self.factory.ExtendedError()?.ok()?;
        match self.factory.LoadStatus()? {
            CompositionEffectFactoryLoadStatus::Success => Ok(true),
            CompositionEffectFactoryLoadStatus::Pending => Ok(false),
            _ => Err(E_FAIL.into()),
        }
    }
}

// Composition can retain the immutable graph. It owns the agile source
// parameter and never calls into the widget or its drawing context.
#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct Blur {
    source: CompositionEffectSourceParameter,
    deviation: f32,
}

impl IGraphicsEffectSource_Impl for Blur_Impl {}

impl IGraphicsEffect_Impl for Blur_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(h!("Blur").clone())
    }

    fn SetName(&self, _: &HSTRING) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

impl IGraphicsEffectD2D1Interop_Impl for Blur_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(CLSID_D2D1GaussianBlur)
    }

    fn GetNamedPropertyMapping(
        &self,
        _: &PCWSTR,
        _: *mut u32,
        _: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> Result<()> {
        // This static graph exposes no named animation properties.
        Err(E_NOTIMPL.into())
    }

    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(3)
    }

    fn GetProperty(&self, index: u32) -> Result<IPropertyValue> {
        match index {
            0 => PropertyValue::CreateSingle(self.deviation)?.cast(),
            1 => PropertyValue::CreateUInt32(D2D1_GAUSSIANBLUR_OPTIMIZATION_BALANCED.0 as u32)?
                .cast(),
            2 => PropertyValue::CreateUInt32(D2D1_BORDER_MODE_HARD.0 as u32)?.cast(),
            _ => Err(E_BOUNDS.into()),
        }
    }

    fn GetSourceCount(&self) -> Result<u32> {
        Ok(1)
    }

    fn GetSource(&self, index: u32) -> Result<IGraphicsEffectSource> {
        if index != 0 {
            return Err(E_BOUNDS.into());
        }

        self.source.cast()
    }
}

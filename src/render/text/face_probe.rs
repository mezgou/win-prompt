//! Capture the glyph runs DirectWrite actually resolves, including fallback.

use std::ffi::c_void;
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{E_FAIL, E_NOTIMPL, E_POINTER};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_AXIS_TAG_OPTICAL_SIZE, DWRITE_FONT_AXIS_TAG_WEIGHT, DWRITE_FONT_AXIS_VALUE,
    DWRITE_GLYPH_RUN, DWRITE_GLYPH_RUN_DESCRIPTION, DWRITE_MATRIX, DWRITE_MEASURING_MODE,
    DWRITE_STRIKETHROUGH, DWRITE_UNDERLINE, IDWriteFontFace5, IDWriteInlineObject,
    IDWriteLocalizedStrings, IDWritePixelSnapping_Impl, IDWriteTextRenderer,
    IDWriteTextRenderer_Impl,
};
use windows::core::{BOOL, IUnknown, Interface, Ref, Result, implement, w};

use super::{Style, Text};

#[derive(Debug)]
struct Run {
    family: String,
    weight: Option<f32>,
    optical: Option<f32>,
    size: f32,
    baseline: f32,
}

fn family_name(names: IDWriteLocalizedStrings) -> Result<String> {
    let mut index = 0;
    let mut found = BOOL(0);
    // SAFETY: Names is a live DirectWrite string table. The name buffer
    // includes the terminating NUL. The table validates the locale index.
    unsafe {
        names.FindLocaleName(w!("en-US"), &mut index, &mut found)?;
        if !found.as_bool() {
            index = 0;
        }
        let length = names.GetStringLength(index)? as usize;
        let mut name = vec![0; length + 1];
        names.GetString(index, &mut name)?;
        Ok(String::from_utf16_lossy(&name[..length]))
    }
}

#[implement(IDWriteTextRenderer)]
struct Recorder(Arc<Mutex<Vec<Run>>>);

impl IDWritePixelSnapping_Impl for Recorder_Impl {
    fn IsPixelSnappingDisabled(&self, _: *const c_void) -> Result<BOOL> {
        Ok(true.into())
    }

    fn GetCurrentTransform(&self, _: *const c_void, transform: *mut DWRITE_MATRIX) -> Result<()> {
        if transform.is_null() {
            return Err(E_POINTER.into());
        }

        let value = DWRITE_MATRIX {
            m11: 1.0,
            m22: 1.0,
            ..Default::default()
        };
        // SAFETY: DirectWrite passes a writable output slot for one transform.
        unsafe { transform.write(value) };
        Ok(())
    }

    fn GetPixelsPerDip(&self, _: *const c_void) -> Result<f32> {
        Ok(1.0)
    }
}

impl IDWriteTextRenderer_Impl for Recorder_Impl {
    fn DrawGlyphRun(
        &self,
        _: *const c_void,
        _: f32,
        y: f32,
        _: DWRITE_MEASURING_MODE,
        glyphs: *const DWRITE_GLYPH_RUN,
        _: *const DWRITE_GLYPH_RUN_DESCRIPTION,
        _: Ref<IUnknown>,
    ) -> Result<()> {
        // SAFETY: The layout holds the incoming run and face through this call.
        // Axis values are written to the buffer sized from that same face.
        let run = unsafe {
            let glyphs = glyphs.as_ref().ok_or(E_POINTER)?;
            let face: IDWriteFontFace5 = glyphs.fontFace.as_ref().ok_or(E_POINTER)?.cast()?;
            let mut axes =
                vec![DWRITE_FONT_AXIS_VALUE::default(); face.GetFontAxisValueCount() as usize];
            face.GetFontAxisValues(&mut axes)?;
            let value = |tag| {
                axes.iter()
                    .find(|axis| axis.axisTag == tag)
                    .map(|a| a.value)
            };
            Run {
                family: family_name(face.GetFamilyNames()?)?,
                weight: value(DWRITE_FONT_AXIS_TAG_WEIGHT),
                optical: value(DWRITE_FONT_AXIS_TAG_OPTICAL_SIZE),
                size: glyphs.fontEmSize,
                baseline: y,
            }
        };

        self.0.lock().map_err(|_| E_FAIL)?.push(run);
        Ok(())
    }

    fn DrawUnderline(
        &self,
        _: *const c_void,
        _: f32,
        _: f32,
        _: *const DWRITE_UNDERLINE,
        _: Ref<IUnknown>,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn DrawStrikethrough(
        &self,
        _: *const c_void,
        _: f32,
        _: f32,
        _: *const DWRITE_STRIKETHROUGH,
        _: Ref<IUnknown>,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn DrawInlineObject(
        &self,
        _: *const c_void,
        _: f32,
        _: f32,
        _: Ref<IDWriteInlineObject>,
        _: BOOL,
        _: BOOL,
        _: Ref<IUnknown>,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

#[test]
fn glyphs_use_the_selected_family_weight_and_shared_baseline() {
    let mut text = Text::new().unwrap();
    let runs = Arc::new(Mutex::new(Vec::new()));
    let renderer: IDWriteTextRenderer = Recorder(Arc::clone(&runs)).into();

    for fallback in [false, true] {
        if fallback {
            text.use_fallback();
        }
        for (sample, style, em, unit, weight) in [
            ("74%", Style::Number, 52.0, Some(29.0), 550.0),
            ("100%", Style::Single, 64.0, Some(35.0), 550.0),
            ("≈ $12.84", Style::Value, 24.0, Some(19.0), 550.0),
            ("Weekly limit", Style::Label, 15.0, None, 600.0),
            ("7 days", Style::Period, 12.0, None, 500.0),
            ("This month", Style::Selected, 12.0, None, 650.0),
            ("Resets in 2h 43m", Style::Caption, 12.0, None, 400.0),
            ("WinPrompt", Style::Header, 16.0, None, 600.0),
        ] {
            let label = text.measure(sample, style, None).unwrap();
            let family = style.font().0;
            let expected = if text.variable[family] {
                [
                    "Segoe UI Variable Small",
                    "Segoe UI Variable Text",
                    "Segoe UI Variable Display",
                ][family]
            } else {
                "Segoe UI"
            };

            // SAFETY: The renderer and its capture storage outlive the synchronous Draw call.
            unsafe { label.layout.Draw(None, &renderer, 0.0, 0.0) }.unwrap();

            let mut observed = runs.lock().unwrap();
            assert!(observed.iter().any(|run| run.size == em));
            if let Some(size) = unit {
                assert!(observed.iter().any(|run| run.size == size));
            }
            let baseline = observed[0].baseline;
            for run in observed.drain(..) {
                assert_eq!(run.family, expected);
                assert_eq!(run.baseline, baseline);
                let mut expected_weight = if run.size == em { weight } else { 400.0 };
                if text.variable[family] {
                    assert_eq!(run.optical, Some([8.0, 10.5, 36.0][family]));
                } else {
                    expected_weight = match expected_weight {
                        500.0 => 400.0,
                        550.0 => 600.0,
                        650.0 => 700.0,
                        other => other,
                    };
                }
                assert_eq!(run.weight, Some(expected_weight), "{sample} {run:?}");
            }
        }
    }
}

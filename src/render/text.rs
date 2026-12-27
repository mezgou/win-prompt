//! Retain a small set of immutable DirectWrite layouts. Measurements and drawing
//! always use the same object, including the smaller unit on the digit baseline.

use std::collections::VecDeque;

use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteTextLayout,
    IDWriteTextLayout1,
};
use windows::core::{BOOL, Interface, PCWSTR, Result, w};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Style {
    Number,
    Single,
    Label,
    Caption,
    Period,
    Selected,
    Value,
    Header,
    Button,
    Body,
    Heading,
}

impl Style {
    fn font(self) -> (usize, f32, i32, f32) {
        // Family, em size in DIP, weight and tracking.
        match self {
            Self::Number => (2, 52.0, 550, -1.56),
            Self::Single => (2, 64.0, 550, -1.92),
            Self::Label => (1, 15.0, 600, -0.25),
            Self::Caption => (0, 12.0, 400, 0.0),
            Self::Period => (0, 12.0, 500, 0.0),
            Self::Selected => (0, 12.0, 650, 0.0),
            Self::Value => (2, 24.0, 550, -0.75),
            Self::Header => (1, 16.0, 600, -0.4),
            Self::Button => (1, 14.0, 600, 0.0),
            Self::Body => (1, 14.0, 400, 0.0),
            Self::Heading => (1, 22.0, 600, -0.5),
        }
    }
}

#[derive(Clone)]
pub(super) struct Label {
    pub(super) layout: IDWriteTextLayout,
    pub(super) width: f32,
    pub(super) height: f32,
}

struct Entry {
    text: String,
    style: Style,
    wrap: Option<f32>,
    label: Label,
}

pub(crate) struct Text {
    factory: IDWriteFactory,
    families: [PCWSTR; 3],
    cache: VecDeque<Entry>,
}

impl Text {
    pub(crate) fn new() -> Result<Self> {
        let mut families = [
            w!("Segoe UI Variable Small"),
            w!("Segoe UI Variable Text"),
            w!("Segoe UI Variable Display"),
        ];

        // SAFETY: All names are static NUL-terminated strings. DirectWrite returns
        // owned COM references and writes to local, properly aligned out parameters.
        unsafe {
            let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let mut fonts = None;
            factory.GetSystemFontCollection(&mut fonts, false)?;
            if let Some(fonts) = fonts {
                for family in &mut families {
                    let mut exists = BOOL(0);
                    fonts.FindFamilyName(*family, &mut 0, &mut exists)?;
                    if !exists.as_bool() {
                        *family = w!("Segoe UI");
                    }
                }
            }

            Ok(Self {
                factory,
                families,
                cache: VecDeque::new(),
            })
        }
    }

    pub(crate) fn clear(&mut self) {
        self.cache.clear();
    }

    pub(super) fn measure(&mut self, text: &str, style: Style, wrap: Option<f32>) -> Result<Label> {
        if let Some(entry) = self
            .cache
            .iter()
            .find(|e| e.style == style && e.wrap == wrap && e.text == text)
        {
            return Ok(entry.label.clone());
        }

        let label = self.create(text, style, wrap)?;
        if self.cache.len() == 128 {
            self.cache.pop_front();
        }
        self.cache.push_back(Entry {
            text: text.into(),
            style,
            wrap,
            label: label.clone(),
        });
        Ok(label)
    }

    fn create(&self, text: &str, style: Style, wrap: Option<f32>) -> Result<Label> {
        let units: Vec<_> = text.encode_utf16().collect();
        let (family, size, weight, tracking) = style.font();
        let unit = match style {
            Style::Number if text.ends_with('%') => Some((units.len() - 1, 29.0)),
            Style::Single if text.ends_with('%') => Some((units.len() - 1, 35.0)),
            Style::Value if text.starts_with('≈') => Some((0, 19.0)),
            _ => None,
        };

        // SAFETY: The names are static, units live through CreateTextLayout and
        // all ranges are measured in UTF-16 units from this exact buffer.
        unsafe {
            let format = self.factory.CreateTextFormat(
                self.families[family],
                None,
                DWRITE_FONT_WEIGHT(weight),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("en-US"),
            )?;
            if wrap.is_none() {
                format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            }

            let layout =
                self.factory
                    .CreateTextLayout(&units, &format, wrap.unwrap_or(16384.0), 16384.0)?;
            if tracking != 0.0 {
                let extended: IDWriteTextLayout1 = layout.cast()?;
                extended.SetCharacterSpacing(
                    0.0,
                    tracking,
                    0.0,
                    DWRITE_TEXT_RANGE {
                        startPosition: 0,
                        length: units.len() as u32,
                    },
                )?;
                if let Some((index, size)) = unit {
                    let range = DWRITE_TEXT_RANGE {
                        startPosition: index as u32,
                        length: 1,
                    };
                    layout.SetFontSize(size, range)?;
                    layout.SetFontWeight(DWRITE_FONT_WEIGHT_NORMAL, range)?;
                    extended.SetCharacterSpacing(
                        if index == 0 { 0.0 } else { 2.0 },
                        0.0,
                        0.0,
                        range,
                    )?;
                }
            }

            let mut metrics = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut metrics)?;
            Ok(Label {
                layout,
                width: metrics.width,
                height: metrics.height,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reuses_exact_layout_and_bounds_cached_entries() {
        let mut text = Text::new().unwrap();
        let label = text.measure("100%", Style::Single, None).unwrap();

        let again = text.measure("100%", Style::Single, None).unwrap();
        assert_eq!(label.layout, again.layout);
        assert!(label.width > 90.0 && label.width < 160.0);

        for n in 0..200 {
            text.measure(&n.to_string(), Style::Body, None).unwrap();
        }
        assert_eq!(text.cache.len(), 128);
        text.clear();
        assert!(text.cache.is_empty());
    }
}

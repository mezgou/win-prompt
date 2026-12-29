//! Retain a small set of immutable DirectWrite layouts. Measurements and drawing
//! always use the same object, including the smaller unit on the digit baseline.

use std::collections::VecDeque;

use windows::Win32::Graphics::DirectWrite::{
    DWRITE_CLUSTER_METRICS, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_AXIS_TAG_WEIGHT,
    DWRITE_FONT_AXIS_VALUE, DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_HIT_TEST_METRICS, DWRITE_LINE_METRICS,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory,
    IDWriteFactory, IDWriteTextLayout, IDWriteTextLayout4, IDWriteTypography,
};
use windows::core::{BOOL, Interface, PCWSTR, Result, w};

const VARIABLE: [PCWSTR; 3] = [
    w!("Segoe UI Variable Small"),
    w!("Segoe UI Variable Text"),
    w!("Segoe UI Variable Display"),
];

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
    Source,
    SourceCaption,
    Action,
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
            Self::Caption | Self::SourceCaption => (0, 12.0, 400, 0.0),
            Self::Period => (0, 12.0, 500, 0.0),
            Self::Selected => (0, 12.0, 650, 0.0),
            Self::Value => (2, 24.0, 550, -0.75),
            Self::Header => (1, 16.0, 600, -0.4),
            Self::Button | Self::Action | Self::Source => (1, 14.0, 600, 0.0),
            Self::Body => (1, 14.0, 400, 0.0),
            Self::Heading => (1, 22.0, 600, -0.5),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Unit {
    Percent { left: f32 },
    Approximation { right: f32, bottom: f32 },
}

impl Unit {
    fn measure(
        layout: &IDWriteTextLayout,
        index: usize,
        metrics: &DWRITE_TEXT_METRICS,
    ) -> Result<Self> {
        let mut edge = 0.0;
        // SAFETY: Each unit is one UTF-16 code unit within this exact layout.
        // The shaped edge and metrics are copied to local storage.
        unsafe {
            layout.HitTestTextPosition(
                index as u32,
                index == 0,
                &mut edge,
                &mut 0.0,
                &mut DWRITE_HIT_TEST_METRICS::default(),
            )?;
        }
        if index != 0 {
            return Ok(Self::Percent { left: edge });
        }

        // The smaller sign's own hit box does not span the whole line.
        let mut bottom = metrics.height;
        if metrics.lineCount > 1 {
            let mut lines = vec![DWRITE_LINE_METRICS::default(); metrics.lineCount as usize];
            // SAFETY: The buffer has one slot per line in this immutable layout.
            unsafe { layout.GetLineMetrics(Some(&mut lines), &mut 0)? };
            bottom = lines[0].height;
        }
        Ok(Self::Approximation {
            right: edge,
            bottom,
        })
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct Label {
    pub(super) layout: IDWriteTextLayout,
    pub(super) width: f32,
    pub(super) height: f32,
    pub(super) lines: u32,
    pub(super) unit: Option<Unit>,
}

struct Entry {
    text: String,
    style: Style,
    wrap: Option<f32>,
    label: Label,
}

pub(crate) struct Text {
    factory: IDWriteFactory,
    tabular: IDWriteTypography,
    variable: [bool; 3],
    scale: f32,
    advances: Vec<(Style, f32)>,
    cache: VecDeque<Entry>,
}

impl Text {
    pub(crate) fn new() -> Result<Self> {
        let mut variable = [false; 3];

        // SAFETY: All names are static NUL-terminated strings. DirectWrite returns
        // owned COM references and writes to local, properly aligned out parameters.
        unsafe {
            let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let mut fonts = None;
            factory.GetSystemFontCollection(&mut fonts, false)?;
            if let Some(fonts) = fonts {
                for (family, available) in VARIABLE.into_iter().zip(&mut variable) {
                    let mut exists = BOOL(0);
                    fonts.FindFamilyName(family, &mut 0, &mut exists)?;
                    *available = exists.as_bool();
                }
            }

            let tabular = factory.CreateTypography()?;
            tabular.AddFontFeature(DWRITE_FONT_FEATURE {
                nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                parameter: 1,
            })?;
            Ok(Self {
                factory,
                tabular,
                variable,
                scale: 1.0,
                advances: Vec::new(),
                cache: VecDeque::new(),
            })
        }
    }

    pub(crate) fn clear(&mut self) {
        self.cache.clear();
    }

    pub(super) fn set_scale(&mut self, scale: f32) {
        if self.scale != scale {
            self.clear();
            self.advances.clear();
            self.scale = scale;
        }
    }

    pub(super) fn scale(&self) -> f32 {
        self.scale
    }

    #[cfg(test)]
    pub(super) fn use_fallback(&mut self) {
        self.clear();
        self.advances.clear();
        self.variable = [false; 3];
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

    fn layout(&self, units: &[u16], style: Style, wrap: Option<f32>) -> Result<IDWriteTextLayout4> {
        let (family, size, weight, tracking) = style.font();
        let (name, weight) = if self.variable[family] {
            (VARIABLE[family], weight)
        } else {
            let nearest = match weight {
                500 => 400,
                550 => 600,
                650 => 700,
                _ => weight,
            };
            (w!("Segoe UI"), nearest)
        };

        // SAFETY: The names are static, units live through CreateTextLayout and
        // all ranges are measured in UTF-16 units from this exact buffer.
        unsafe {
            let format = self.factory.CreateTextFormat(
                name,
                None,
                DWRITE_FONT_WEIGHT(weight),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size * self.scale,
                w!("en-US"),
            )?;
            if wrap.is_none() {
                format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            } else if matches!(style, Style::Source | Style::SourceCaption) {
                format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                let ellipsis = self.factory.CreateEllipsisTrimmingSign(&format)?;
                let trim = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    ..Default::default()
                };
                format.SetTrimming(&trim, &ellipsis)?;
            } else if style == Style::Action {
                format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            }

            let layout =
                self.factory
                    .CreateTextLayout(units, &format, wrap.unwrap_or(16384.0), 16384.0)?;
            let all = DWRITE_TEXT_RANGE {
                startPosition: 0,
                length: units.len() as u32,
            };
            if units.iter().any(is_digit) {
                layout.SetTypography(&self.tabular, all)?;
            }

            // Legacy weight selection snaps to a nearby named instance.
            let extended: IDWriteTextLayout4 = layout.cast()?;
            if self.variable[family] {
                extended.SetFontAxisValues(&[axis(weight as f32)], all)?;
            }
            if tracking != 0.0 {
                extended.SetCharacterSpacing(0.0, tracking * self.scale, 0.0, all)?;
            }
            Ok(extended)
        }
    }

    // Some faces keep a narrower seven even with tabular figures enabled.
    // Probe each style once and only correct those with differing advances.
    fn digit_advance(&mut self, style: Style) -> Result<f32> {
        if let Some((_, width)) = self.advances.iter().find(|(kind, _)| *kind == style) {
            return Ok(*width);
        }

        let digits = (*b"0123456789").map(u16::from);
        let layout = self.layout(&digits, style, None)?;
        let mut metrics = [DWRITE_CLUSTER_METRICS::default(); 10];
        let mut count = 0;
        // SAFETY: The buffer has one slot for each UTF-16 unit in the layout.
        unsafe { layout.GetClusterMetrics(Some(&mut metrics), &mut count)? };

        let mut width = 0.0_f32;
        if count == 10 && metrics.iter().any(|m| m.width != metrics[0].width) {
            width = metrics.iter().map(|m| m.width).fold(0.0, f32::max);
        }
        self.advances.push((style, width));
        Ok(width)
    }

    fn align_digits(
        &mut self,
        layout: &IDWriteTextLayout4,
        units: &[u16],
        style: Style,
    ) -> Result<()> {
        if !units.iter().any(is_digit) {
            return Ok(());
        }
        let min = self.digit_advance(style)?;
        if min == 0.0 {
            return Ok(());
        }

        let mut index = 0;
        for run in units.chunk_by(|a, b| is_digit(a) == is_digit(b)) {
            let range = DWRITE_TEXT_RANGE {
                startPosition: index,
                length: run.len() as u32,
            };
            if is_digit(&run[0]) {
                // SAFETY: Each run contains only consecutive ASCII digits from this layout.
                unsafe {
                    layout.SetCharacterSpacing(0.0, style.font().3 * self.scale, min, range)?
                };
            }
            index += range.length;
        }
        Ok(())
    }

    fn create(&mut self, text: &str, style: Style, wrap: Option<f32>) -> Result<Label> {
        let units: Vec<_> = text.encode_utf16().collect();
        let layout = self.layout(&units, style, wrap)?;
        self.align_digits(&layout, &units, style)?;

        let unit = match style {
            Style::Number if text.ends_with('%') => Some((units.len() - 1, 29.0)),
            Style::Single if text.ends_with('%') => Some((units.len() - 1, 35.0)),
            Style::Value if text.starts_with('≈') => Some((0, 19.0)),
            _ => None,
        };

        if let Some((index, size)) = unit {
            let range = DWRITE_TEXT_RANGE {
                startPosition: index as u32,
                length: 1,
            };
            let (leading, trailing) = if index == 0 { (0.0, 0.0) } else { (2.0, -1.0) };

            // SAFETY: Both units are single UTF-16 code units within the measured string.
            unsafe {
                layout.SetFontSize(size * self.scale, range)?;
                layout.SetFontWeight(DWRITE_FONT_WEIGHT_NORMAL, range)?;
                if self.variable[style.font().0] {
                    layout.SetFontAxisValues(&[axis(400.0)], range)?;
                }
                layout.SetCharacterSpacing(
                    leading * self.scale,
                    trailing * self.scale,
                    0.0,
                    range,
                )?;
            }
        }

        let layout: IDWriteTextLayout = layout.into();
        let mut metrics = DWRITE_TEXT_METRICS::default();
        // SAFETY: DirectWrite writes metrics to one correctly sized output value.
        unsafe { layout.GetMetrics(&mut metrics)? };
        let unit = unit
            .map(|(index, _)| Unit::measure(&layout, index, &metrics))
            .transpose()?;
        Ok(Label {
            layout,
            width: if style == Style::Action {
                wrap.unwrap_or(metrics.width)
            } else {
                metrics.width
            },
            height: metrics.height,
            lines: metrics.lineCount,
            unit,
        })
    }
}

fn axis(value: f32) -> DWRITE_FONT_AXIS_VALUE {
    DWRITE_FONT_AXIS_VALUE {
        axisTag: DWRITE_FONT_AXIS_TAG_WEIGHT,
        value,
    }
}

fn is_digit(unit: &u16) -> bool {
    (u16::from(b'0')..=u16::from(b'9')).contains(unit)
}

#[cfg(test)]
mod face_probe;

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

    #[test]
    fn unit_boundaries_follow_the_shaped_first_line() {
        let mut text = Text::new().unwrap();
        for scale in [1.0, 1.25, 1.5, 2.0, 2.25] {
            text.set_scale(scale);
            let digits = text.measure("100", Style::Single, None).unwrap();
            let percent = text.measure("100%", Style::Single, None).unwrap();
            let value = text.measure("≈ $89.23", Style::Value, None).unwrap();
            let amount = text
                .measure("≈ $89.23 456.78", Style::Value, Some(value.width + 2.0))
                .unwrap();

            let Some(Unit::Percent { left }) = percent.unit else {
                panic!("missing percent")
            };
            assert!((digits.width - left).abs() < 0.01);
            assert!(percent.width > left + 10.0 * scale);
            let Some(Unit::Approximation { right, bottom }) = amount.unit else {
                panic!("missing sign")
            };
            assert!(right > 0.0 && right < value.width / 2.0);
            assert!(
                (bottom - value.height).abs() < 0.01,
                "line {bottom}, value {} at {scale}",
                value.height
            );
            assert!(amount.height > bottom);
        }
    }

    #[test]
    fn text_scaling_remeasures_digits_units_and_mixed_runs() {
        let mut text = Text::new().unwrap();
        for fallback in [false, true] {
            if fallback {
                text.use_fallback();
            }
            for (name, style) in [
                ("100%", Style::Number),
                ("77%", Style::Single),
                ("≈ $71.07", Style::Value),
                ("Resets in 7h 17m", Style::Caption),
            ] {
                text.set_scale(1.0);
                let base = text.measure(name, style, None).unwrap();
                for scale in [1.25, 1.5, 2.0, 2.25] {
                    text.set_scale(scale);
                    let large = text.measure(name, style, None).unwrap();

                    assert_ne!(base.layout, large.layout);
                    assert!((large.width - base.width * scale).abs() < 0.01);
                    assert!((large.height - base.height * scale).abs() < 0.01);

                    text.set_scale(scale);
                    assert_eq!(
                        text.measure(name, style, None).unwrap().layout,
                        large.layout
                    );
                }
            }
        }
    }

    #[test]
    fn decimal_digits_keep_their_advance_in_both_typefaces() {
        let mut text = Text::new().unwrap();
        for fallback in [false, true] {
            if fallback {
                text.use_fallback();
            }
            for style in [
                Style::Number,
                Style::Single,
                Style::Value,
                Style::Label,
                Style::Button,
                Style::Caption,
                Style::Body,
                Style::Period,
                Style::Selected,
            ] {
                let expected = text.measure("000", style, None).unwrap().width;

                for n in 1..=9 {
                    let value = format!("{n}{n}{n}");
                    let label = text.measure(&value, style, None).unwrap();

                    assert!((label.width - expected).abs() < 0.001);
                }
            }
        }
    }
}

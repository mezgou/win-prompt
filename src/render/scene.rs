mod controls;
mod images;

use std::f32::consts::TAU;
use std::mem::DropGuard;

use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_F, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN,
    D2D1_GRADIENT_STOP,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_ALIASED, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL,
    D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2,
    D2D1_LAYER_PARAMETERS1, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT,
    D2D1_SWEEP_DIRECTION_CLOCKWISE, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, ID2D1DeviceContext,
    ID2D1LinearGradientBrush, ID2D1RenderTarget, ID2D1SolidColorBrush,
};
use windows::core::Result;
use windows_numerics::{Matrix3x2, Vector2};

use super::backdrop::{Glass, Material};
use super::layout::{Box2, Ink, Paint, Symbol};
use super::text::{Label, Unit};
use super::{Frame, Layout, Motion, Theme};
use crate::app::Command;
pub(super) use images::Images;

fn point(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn color(rgb: u32, alpha: f32) -> D2D1_COLOR_F {
    let channel = |shift| ((rgb >> shift) & 0xff_u32) as f32 / 255.0;
    D2D1_COLOR_F {
        r: channel(16),
        g: channel(8),
        b: channel(0),
        a: alpha,
    }
}

impl Glass {
    fn body_opacity(self) -> f32 {
        match self {
            Self::Compact => 0.98,
            Self::Expanded => 0.99,
        }
    }
}

impl Box2 {
    fn rect(self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.x,
            top: self.y,
            right: self.x + self.w,
            bottom: self.y + self.h,
        }
    }

    fn rounded(self, radius: f32) -> D2D1_ROUNDED_RECT {
        let radius = radius.min(self.h / 2.0).min(self.w / 2.0);
        D2D1_ROUNDED_RECT {
            rect: self.rect(),
            radiusX: radius,
            radiusY: radius,
        }
    }
}

// A 2 DIP stroke extends one DIP toward the control from its centerline.
// The outer capsule is the clip itself, so its focus outline goes inside.
fn focus_outline(command: Command, bounds: Box2, radius: f32) -> D2D1_ROUNDED_RECT {
    let (face, corner) = match command {
        Command::Open => return bounds.inset(3.0).rounded(radius - 3.0),
        Command::Collapse => (bounds.inset(2.0), 16.0),
        Command::Tokens | Command::Cost | Command::TokenSection | Command::PriceSection => {
            (bounds, 6.0)
        }
        Command::Account | Command::Back => (bounds, 12.0),
        Command::Select(_) => (bounds, 19.0),
        _ => (bounds, 16.0),
    };
    face.inset(-3.0).rounded(corner + 3.0)
}

// Apply the same position, scrolling and clipping to a control and its ink.
// Header elements precede the scrollable body.
fn elements(
    dc: &ID2D1RenderTarget,
    layout: &Layout,
    motion: &Motion,
    mut draw: impl FnMut(Box2, &Paint) -> Result<()>,
) -> Result<()> {
    let mut guard = None;
    for element in &layout.elements {
        let mut b = element.bounds;
        if matches!(element.paint, Paint::Period(_)) {
            b = motion.period(b);
        }
        if let Some(clip) = layout.clip()
            && b.y >= clip.y
        {
            if guard.is_none() {
                // SAFETY: The clip is copied by this live drawing context.
                unsafe { dc.PushAxisAlignedClip(&clip.rect(), D2D1_ANTIALIAS_MODE_ALIASED) };
                guard = Some(DropGuard::new(dc, |dc| {
                    // SAFETY: This guard owns exactly one matching PushAxisAlignedClip.
                    unsafe { dc.PopAxisAlignedClip() };
                }));
            }
            if layout.visible(b).is_none() {
                continue;
            }
            b.y -= layout.offset();
        }
        draw(b, &element.paint)?;
    }
    Ok(())
}

pub(super) struct Canvas<'a> {
    dc: &'a ID2D1RenderTarget,
    context: &'a ID2D1DeviceContext,
    brush: ID2D1SolidColorBrush,
    theme: &'a Theme,
    images: &'a mut Images,
}

impl<'a> Canvas<'a> {
    pub(super) fn new(
        dc: &'a ID2D1DeviceContext,
        offset: POINT,
        scale: f32,
        theme: &'a Theme,
        images: &'a mut Images,
    ) -> Result<Self> {
        let transform = Matrix3x2 {
            M11: scale,
            M22: scale,
            M31: offset.x as f32,
            M32: offset.y as f32,
            ..Default::default()
        };

        // SAFETY: This surface is inside BeginDraw. Direct2D copies all values
        // synchronously and returns an owned brush tied to the same graphics device.
        unsafe {
            dc.SetDpi(96.0, 96.0);
            dc.SetTransform(&transform);
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = dc.CreateSolidColorBrush(&color(theme.text, 1.0), None)?;
            Ok(Self {
                dc,
                context: dc,
                brush,
                theme,
                images,
            })
        }
    }

    fn solid(&self, rgb: u32, alpha: f32) -> &ID2D1SolidColorBrush {
        // SAFETY: The device's brush copies the temporary color synchronously.
        unsafe { self.brush.SetColor(&color(rgb, alpha)) };
        &self.brush
    }

    fn gradient<const N: usize>(
        &self,
        bounds: Box2,
        stops: [(f32, u32); N],
    ) -> Result<ID2D1LinearGradientBrush> {
        let stops = stops.map(|(position, rgb)| D2D1_GRADIENT_STOP {
            position,
            color: color(rgb, 1.0),
        });
        self.gradient_brush(bounds, &stops)
    }

    fn gradient_brush(
        &self,
        bounds: Box2,
        stops: &[D2D1_GRADIENT_STOP],
    ) -> Result<ID2D1LinearGradientBrush> {
        let properties = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
            startPoint: point(bounds.x, bounds.y),
            endPoint: point(bounds.x + bounds.w, bounds.y + bounds.h),
        };

        // SAFETY: The render target copies stops and properties. Its brush retains
        // a reference to the created collection independent of the local value.
        unsafe {
            let collection = self.dc.CreateGradientStopCollection(
                stops,
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            )?;
            self.dc
                .CreateLinearGradientBrush(&properties, None, &collection)
        }
    }

    fn live_tint(&self, form: Glass, bounds: Box2, radius: f32) {
        // Black source-over bands follow the rounded clip. Each stop describes
        // the accumulated opacity, so only the rim reveals appreciable color.
        let (mut opacity, stops) = match form {
            Glass::Compact => (
                0.84,
                [
                    (1.0, 0.87),
                    (2.0, 0.90),
                    (4.0, 0.93),
                    (7.0, 0.95),
                    (10.0, 0.97),
                    (14.0, form.body_opacity()),
                ],
            ),
            Glass::Expanded => (
                0.87,
                [
                    (1.0, 0.90),
                    (2.0, 0.92),
                    (4.0, 0.95),
                    (7.0, 0.97),
                    (11.0, 0.98),
                    (16.0, form.body_opacity()),
                ],
            ),
        };

        // SAFETY: The active render target copies the temporary color.
        unsafe { self.dc.Clear(Some(&color(0, opacity))) };
        for (inset, target) in stops {
            let alpha = (target - opacity) / (1.0 - opacity);
            self.fill(bounds.inset(inset), radius - inset, 0, alpha);
            opacity = target;
        }
    }

    fn reflections(
        &self,
        bounds: Box2,
        radius: f32,
        glass: bool,
    ) -> Result<ID2D1LinearGradientBrush> {
        // Project onto a 45° axis even on a wide capsule. Along that axis
        // the top-left curve runs from x + y ≈ 0.59r to r at either tangent.
        // Fade to zero there and mirror a softer glint at the opposite corner.
        let span = bounds.w + bounds.h;
        let axis = Box2::new(bounds.x, bounds.y, span * 0.5, span * 0.5);
        let arc = radius / span;
        let peak = if glass { 0.16 } else { 0.12 };
        let reflections = [
            (0.0, peak),
            (0.60 * arc, peak),
            (0.80 * arc, 0.35 * peak),
            (arc, 0.0),
            (1.0 - arc, 0.0),
            (1.0 - 0.80 * arc, 0.28 * peak),
            (1.0 - 0.60 * arc, 0.80 * peak),
            (1.0, 0.80 * peak),
        ]
        .map(|(position, alpha)| D2D1_GRADIENT_STOP {
            position,
            color: color(0xffffff, alpha),
        });
        self.gradient_brush(axis, &reflections)
    }

    // Keep device brushes out of retained DirectWrite layouts. Both sides
    // draw the same shaped text through complementary, pixel-aligned clips.
    fn text(&self, label: &Label, bounds: Box2, rgb: u32) {
        let draw = |color, clip: Option<D2D_RECT_F>| {
            let brush = self.solid(color, 1.0);
            // SAFETY: The layout and brush outlive DrawTextLayout. The target
            // copies the optional clip and each push has one matching pop.
            unsafe {
                if let Some(rect) = &clip {
                    self.dc
                        .PushAxisAlignedClip(rect, D2D1_ANTIALIAS_MODE_ALIASED);
                }
                self.dc.DrawTextLayout(
                    point(bounds.x, bounds.y),
                    &label.layout,
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
                if clip.is_some() {
                    self.dc.PopAxisAlignedClip();
                }
            }
        };
        let Some(unit) = label.unit.filter(|_| !self.theme.contrast) else {
            draw(rgb, None);
            return;
        };

        const UNIT: u32 = 0xdcdee5;
        let mut row = bounds.inset(-2.0).rect();
        let (edge, left, right) = match unit {
            Unit::Percent { left } => (bounds.x + left, rgb, UNIT),
            Unit::Approximation { right, bottom } => {
                if label.lines > 1 {
                    let top = bounds.y + bottom;
                    draw(rgb, Some(D2D_RECT_F { top, ..row }));
                    row.bottom = top;
                }
                (bounds.x + right, UNIT, rgb)
            }
        };
        draw(left, Some(D2D_RECT_F { right: edge, ..row }));
        draw(right, Some(D2D_RECT_F { left: edge, ..row }));
    }

    pub(super) fn paint(&mut self, frame: &Frame<'_>) -> Result<()> {
        let theme = self.theme;
        let glass = theme.material != Material::Opaque && !theme.contrast;
        // Match the physical Composition clip, including during a resize. Center
        // the stroke on its boundary: only the inner 1 DIP is visible. This lets
        // the clip antialias the outer edge once instead of multiplying coverage.
        let bounds = Box2::new(
            0.0,
            0.0,
            frame.size.0 as f32 / frame.scale,
            frame.size.1 as f32 / frame.scale,
        );
        let radius = frame.pixel_radius() / frame.scale;
        let rim = bounds.rounded(radius);

        // SAFETY: All drawing uses the active target on its STA. Every input
        // geometry and brush remains valid for the duration of its draw call.
        unsafe {
            if theme.contrast {
                self.dc.Clear(Some(&color(theme.base, 1.0)));
                self.dc
                    .DrawRoundedRectangle(&rim, self.solid(theme.text, 1.0), 2.0, None);
            } else {
                if let Material::Live(form) = theme.material {
                    self.live_tint(form, bounds, radius);
                } else {
                    self.dc.Clear(Some(&color(theme.base, 1.0)));
                }
                let edge = self.reflections(bounds, radius, glass)?;
                self.dc.DrawRoundedRectangle(&rim, &edge, 2.0, None);
            }
        }

        let (layout, opacity, (x, y)) = frame.motion.content(frame.layout);
        if opacity <= 0.0 {
            return Ok(());
        }
        let translation = frame.motion.moving().then(|| {
            let mut original = Matrix3x2::default();
            // SAFETY: Clip before the integral translation so both the glass
            // and its labels stay off the moving rim. The STA owns this target.
            unsafe {
                self.dc.GetTransform(&mut original);
                self.dc
                    .PushAxisAlignedClip(&bounds.inset(2.0).rect(), D2D1_ANTIALIAS_MODE_ALIASED);
                self.dc.SetTransform(&Matrix3x2 {
                    M31: original.M31 + (x * frame.scale).round(),
                    M32: original.M32 + (y * frame.scale).round(),
                    ..original
                });
            }
            DropGuard::new(self.dc, move |dc| {
                // SAFETY: Restore the transform and the matching outer clip.
                unsafe {
                    dc.SetTransform(&original);
                    dc.PopAxisAlignedClip();
                }
            })
        });

        // Only a form fade needs a separate pass. Replacing the tint inside
        // a source-over layer would hide the backdrop until the fade ends.
        let fading = opacity < 1.0;
        let separate_tint =
            fading && !theme.contrast && matches!(theme.material, Material::Live(_));
        if separate_tint {
            elements(self.dc, layout, frame.motion, |b, paint| {
                self.glass_control(paint, b, frame.motion, opacity)
            })?;
        }

        let layer = fading.then(|| {
            let parameters = D2D1_LAYER_PARAMETERS1 {
                contentBounds: Box2::new(0.0, 0.0, layout.width, layout.height).rect(),
                opacity,
                ..Default::default()
            };
            // SAFETY: The STA-owned context copies the parameters on push.
            unsafe { self.context.PushLayer(&parameters, None) };
            DropGuard::new(self.dc, |dc| {
                // SAFETY: Pop the foreground layer after all nested clips.
                unsafe { dc.PopLayer() };
            })
        });
        elements(self.dc, layout, frame.motion, |b, paint| {
            match paint {
                Paint::Text(label, ink) => {
                    let rgb = match ink {
                        Ink::Primary => theme.text,
                        Ink::Unselected(period) if glass => {
                            // A stationary pointer can leave its wash over the
                            // moving reflection. Lift the ink with the wash.
                            let wash = frame.motion.highlight(Command::Select(*period));
                            let lift = (255.0 * wash).round() as u8;
                            let [_, r, g, b] = theme.secondary.to_be_bytes();
                            let [r, g, b] = [r, g, b].map(|c| c.saturating_add(lift));
                            u32::from_be_bytes([0, r, g, b])
                        }
                        Ink::Secondary | Ink::Unselected(_) => theme.secondary,
                        Ink::Selection => theme.selected,
                    };
                    self.text(label, b, rgb);
                }
                Paint::Symbol(symbol) => self.symbol(*symbol, b)?,
                Paint::Ring(meter) => self.ring(b, meter.percent, frame.motion.fraction(meter))?,
                Paint::Track(meter, stale) => {
                    self.track(b, meter.percent, *stale, frame.motion.fraction(meter))?
                }
                Paint::Collapse | Paint::Period(_) | Paint::Selector if glass => {
                    if !separate_tint {
                        self.glass_control(paint, b, frame.motion, 1.0)?;
                    }
                }
                Paint::Collapse | Paint::Period(_) | Paint::Action { selected: true } => {
                    self.raised(b)?
                }
                Paint::Divider => {
                    self.fill(b, 0.0, theme.text, if theme.contrast { 1.0 } else { 0.10 })
                }
                Paint::Selector | Paint::Action { selected: false } => {
                    self.fill(b, 19.0, theme.text, if theme.contrast { 0.0 } else { 0.08 })
                }
            }
            Ok(())
        })?;

        if let Some(thumb) = layout.thumb() {
            self.fill(
                thumb,
                1.5,
                theme.text,
                if theme.contrast { 1.0 } else { 0.5 },
            );
        }

        for target in &layout.targets {
            let Some(command) = target.command else {
                continue;
            };
            let Some(b) = layout.visible(target.bounds) else {
                continue;
            };
            if b.h < 6.0 {
                continue;
            }
            let radius = if command == Command::Open {
                layout.radius
            } else if b.h <= 38.0 {
                18.0
            } else {
                8.0
            };
            let alpha = frame.motion.highlight(command);
            if !theme.contrast && alpha > 0.0 {
                self.fill(b.inset(2.0), radius, theme.text, alpha);
            }
            if !frame.motion.moving() && frame.focus == Some(command) {
                let outline = focus_outline(command, b, layout.radius);
                // SAFETY: The local outline and STA-owned brush are valid for this call.
                unsafe {
                    self.dc
                        .DrawRoundedRectangle(&outline, self.solid(theme.focus, 1.0), 2.0, None)
                };
            }
        }
        drop(layer);
        drop(translation);
        Ok(())
    }

    fn fill(&self, b: Box2, radius: f32, rgb: u32, alpha: f32) {
        // SAFETY: Direct2D reads the rectangle and brush synchronously.
        unsafe {
            self.dc
                .FillRoundedRectangle(&b.rounded(radius), self.solid(rgb, alpha))
        };
    }

    fn raised(&self, b: Box2) -> Result<()> {
        if self.theme.contrast {
            self.fill(b, 16.0, self.theme.selection, 1.0);
            return Ok(());
        }
        let wash = self.gradient(b, [(0.0, 0x444446), (0.7, 0x2d2d30), (1.0, 0x222225)])?;
        let edge = self.gradient(b, [(0.0, 0x68686b), (0.65, 0x454549), (1.0, 0x505054)])?;

        // SAFETY: Both brushes were created by dc. Geometry is copied during each call.
        unsafe {
            self.dc.FillRoundedRectangle(&b.rounded(16.0), &wash);
            self.dc
                .DrawRoundedRectangle(&b.inset(0.5).rounded(15.5), &edge, 1.0, None);
        }
        Ok(())
    }

    fn meter_color(&self, percent: u8, stale: bool) -> u32 {
        if self.theme.contrast {
            return self.theme.text;
        }
        if stale {
            return 0xadb1bd;
        }

        match percent {
            0..=5 => 0xff9b9b,
            6..=20 => 0xffcf89,
            _ => 0xe2e8f7,
        }
    }

    fn track(&self, b: Box2, percent: u8, stale: bool, fraction: f32) -> Result<()> {
        let rgb = self.meter_color(percent, stale);
        let end = Box2 {
            w: b.w * fraction,
            ..b
        };
        if self.theme.contrast {
            // SAFETY: Geometry and brush are valid until DrawRoundedRectangle returns.
            unsafe {
                self.dc
                    .DrawRoundedRectangle(&b.rounded(4.0), self.solid(rgb, 1.0), 1.0, None)
            };
            if fraction > 0.0 {
                self.fill(end, 4.0, rgb, 1.0);
            }
            return Ok(());
        }

        self.fill(b, 4.0, 0x262629, 1.0);
        if fraction == 0.0 {
            return Ok(());
        }
        for step in (1..=5).rev() {
            self.fill(end.inset(-(step as f32)), 10.0, rgb, 0.017);
        }

        let highlight = self.gradient(end, [(0.0, rgb), (0.86, rgb), (1.0, 0xffffff)])?;
        // SAFETY: The gradient and geometry are held through this call.
        unsafe { self.dc.FillRoundedRectangle(&end.rounded(4.0), &highlight) };
        Ok(())
    }

    fn ring(&self, b: Box2, percent: u8, fraction: f32) -> Result<()> {
        let center = point(b.x + 10.0, b.y + 10.0);
        let circle = D2D1_ELLIPSE {
            point: center,
            radiusX: 8.3,
            radiusY: 8.3,
        };
        let rgb = self.meter_color(percent, false);
        let track = if self.theme.contrast {
            self.theme.base
        } else {
            0x262629
        };

        // SAFETY: The two ellipses use stack geometry and this target's brush.
        unsafe {
            self.dc
                .DrawEllipse(&circle, self.solid(track, 1.0), 2.4, None);
            if fraction == 1.0 {
                self.dc
                    .DrawEllipse(&circle, self.solid(rgb, 1.0), 2.4, None);
            }
        }
        if fraction > 0.0 && fraction < 1.0 {
            self.arc(center, 8.3, 0.0, TAU * fraction, rgb, 2.4)?;
        }
        Ok(())
    }

    fn arc(
        &self,
        center: Vector2,
        radius: f32,
        start: f32,
        sweep: f32,
        rgb: u32,
        width: f32,
    ) -> Result<()> {
        let at = |angle: f32| {
            point(
                center.X + radius * angle.sin(),
                center.Y - radius * angle.cos(),
            )
        };
        let segment = D2D1_ARC_SEGMENT {
            point: at(start + sweep),
            size: D2D_SIZE_F {
                width: radius,
                height: radius,
            },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: if sweep > TAU / 2.0 {
                D2D1_ARC_SIZE_LARGE
            } else {
                D2D1_ARC_SIZE_SMALL
            },
        };

        // SAFETY: The geometry belongs to the target factory. Its sink is opened
        // once and closed before drawing. Flat caps preserve the percentage.
        unsafe {
            let path = self.dc.GetFactory()?.CreatePathGeometry()?;
            let sink = path.Open()?;
            sink.BeginFigure(at(start), D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddArc(&segment);
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close()?;
            self.dc
                .DrawGeometry(&path, self.solid(rgb, 1.0), width, None);
        }
        Ok(())
    }

    fn symbol(&mut self, symbol: Symbol, b: Box2) -> Result<()> {
        let (rgb, segments): (u32, &[[f32; 4]]) = match symbol {
            Symbol::Collapse => (
                self.theme.selected,
                &[
                    [2.2, 2.2, 6.0, 6.0],
                    [2.5, 6.0, 6.0, 6.0],
                    [6.0, 6.0, 6.0, 2.5],
                    [13.8, 13.8, 10.0, 10.0],
                    [13.5, 10.0, 10.0, 10.0],
                    [10.0, 10.0, 10.0, 13.5],
                ],
            ),
            Symbol::Open => (
                self.theme.text,
                &[
                    [2.5, 2.5, 6.1, 6.1],
                    [6.0, 2.5, 2.5, 2.5],
                    [2.5, 2.5, 2.5, 6.0],
                    [13.5, 13.5, 9.9, 9.9],
                    [10.0, 13.5, 13.5, 13.5],
                    [13.5, 13.5, 13.5, 10.0],
                ],
            ),
            Symbol::Back => (
                self.theme.secondary,
                &[[10.0, 3.0, 5.0, 8.0], [5.0, 8.0, 10.0, 13.0]],
            ),
            Symbol::Clock => {
                self.arc(
                    point(b.x + 6.0, b.y + 6.0),
                    4.6,
                    -1.45,
                    5.32,
                    self.theme.secondary,
                    1.1,
                )?;
                (
                    self.theme.secondary,
                    &[
                        [1.8, 3.7, 1.8, 7.0],
                        [1.8, 7.0, 5.0, 7.0],
                        [8.0, 4.5, 8.0, 8.0],
                        [8.0, 8.0, 10.2, 9.5],
                    ],
                )
            }
            Symbol::Icon => {
                self.images.draw(self.dc, symbol, b)?;
                if !self.theme.contrast {
                    // Reinforce the existing silver edge on the black widget.
                    // Keep the entire stroke inside the original icon bounds.
                    let rim = b.inset(0.65).rounded(b.w * 0.19);
                    // SAFETY: Direct2D copies the geometry and uses this target's brush.
                    unsafe {
                        self.dc
                            .DrawRoundedRectangle(&rim, self.solid(0xdce3ee, 0.28), 0.9, None)
                    };
                }
                return Ok(());
            }
            Symbol::Lockup | Symbol::Blossom => {
                return self.images.draw(self.dc, symbol, b);
            }
        };

        let k = b.w / 16.0;
        for &[x, y, x2, y2] in segments {
            let from = point(b.x + x * k, b.y + y * k);
            let to = point(b.x + x2 * k, b.y + y2 * k);
            // SAFETY: Coordinates are copied and the target owns the brush.
            unsafe {
                self.dc
                    .DrawLine(from, to, self.solid(rgb, 1.0), 1.4 * k, None)
            };
        }
        Ok(())
    }
}

#[cfg(test)]
mod focus_tests {
    use super::{Box2, Command, focus_outline};
    use crate::domain::period::Period;

    #[test]
    fn outlines_leave_two_dip_on_every_side_of_the_control_or_clip() {
        for (command, bounds) in [
            (Command::Open, Box2::new(0.0, 0.0, 368.0, 60.0)),
            (Command::Collapse, Box2::new(320.0, 20.0, 36.0, 36.0)),
            (Command::Account, Box2::new(20.0, 20.0, 117.5, 36.0)),
            (
                Command::Select(Period::Today),
                Box2::new(29.0, 266.0, 106.0, 38.0),
            ),
            (Command::Cost, Box2::new(188.0, 324.0, 162.0, 52.0)),
            (Command::PriceSection, Box2::new(26.0, 124.0, 268.0, 82.0)),
        ] {
            let face = if command == Command::Collapse {
                bounds.inset(2.0)
            } else {
                bounds
            };
            let sign = if command == Command::Open { -1.0 } else { 1.0 };

            let outline = focus_outline(command, bounds, 30.0);
            let edge = outline.rect;

            assert_eq!(sign * (face.x - edge.left) - 1.0, 2.0);
            assert_eq!(sign * (face.y - edge.top) - 1.0, 2.0);
            assert_eq!(sign * (edge.right - face.x - face.w) - 1.0, 2.0);
            assert_eq!(sign * (edge.bottom - face.y - face.h) - 1.0, 2.0);
            if matches!(command, Command::Open | Command::Collapse) {
                assert_eq!(outline.radiusX, (edge.bottom - edge.top) / 2.0);
            }
        }
    }
}

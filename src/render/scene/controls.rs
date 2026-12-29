//! Glass controls over black or the one blurred backdrop. Coordinates follow the
//! control on the current frame, including a retargeted period transition.

use windows::Win32::Graphics::Direct2D::D2D1_PRIMITIVE_BLEND_COPY;

use super::{Box2, Canvas, Command, D2D1_GRADIENT_STOP, Material, Motion, Paint, Result, color};

impl Canvas<'_> {
    pub(super) fn glass_control(
        &self,
        paint: &Paint,
        bounds: Box2,
        motion: &Motion,
        opacity: f32,
    ) -> Result<()> {
        let command = match paint {
            Paint::Selector => return self.smoked_track(bounds, opacity),
            Paint::Collapse => Command::Collapse,
            Paint::Period(period) => Command::Select(*period),
            _ => return Ok(()),
        };
        self.raised_glass(bounds, motion.pressure(command), opacity)
    }

    fn tint<const N: usize>(
        &self,
        b: Box2,
        radius: f32,
        opacity: f32,
        stops: [(f32, u32, f32); N],
    ) -> Result<()> {
        let Material::Live(form) = self.theme.material else {
            // Source-over keeps the local black base opaque, even inside a form fade.
            let stops = stops.map(|(position, rgb, alpha)| D2D1_GRADIENT_STOP {
                position,
                color: color(rgb, alpha),
            });
            let wash = self.gradient_brush(Box2 { w: 0.0, ..b }, &stops)?;
            // SAFETY: The active STA target owns the brush and copies the geometry.
            unsafe { self.dc.FillRoundedRectangle(&b.rounded(radius), &wash) };
            return Ok(());
        };
        let body = form.body_opacity();
        let stops = stops.map(|(position, rgb, alpha)| {
            // Fade toward the black body in premultiplied space. The brush
            // itself takes straight RGBA, so undo premultiplication once.
            let a = alpha * opacity + body * (1.0 - opacity);
            let mut tint = color(rgb, a);
            let weight = alpha * opacity / a;
            tint.r *= weight;
            tint.g *= weight;
            tint.b *= weight;
            D2D1_GRADIENT_STOP {
                position,
                color: tint,
            }
        });
        let wash = self.gradient_brush(Box2 { w: 0.0, ..b }, &stops)?;
        // Replace the nearly opaque black tint only under the rounded fill.
        // COPY retains the previous pixel in proportion to uncovered area.
        // SAFETY: The STA owns the active context and brush. Restore the blend
        // immediately, before any fallible work or drawing the foreground.
        unsafe {
            let previous = self.context.GetPrimitiveBlend();
            self.context.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_COPY);
            self.dc.FillRoundedRectangle(&b.rounded(radius), &wash);
            self.context.SetPrimitiveBlend(previous);
        }
        Ok(())
    }

    fn smoked_track(&self, b: Box2, opacity: f32) -> Result<()> {
        self.tint(
            b,
            19.0,
            opacity,
            [
                (0.0, 0x070709, 0.96),
                (0.13, 0x111114, 0.91),
                (0.55, 0x0e0e10, 0.88),
                (0.93, 0x161619, 0.91),
                (1.0, 0x303034, 0.93),
            ],
        )
    }

    fn raised_glass(&self, b: Box2, pressure: f32, opacity: f32) -> Result<()> {
        let shadow = Box2 { y: b.y + 1.0, ..b };
        self.fill(shadow.inset(-0.75), 16.75, 0, 0.32 * opacity);
        self.tint(
            b,
            16.0,
            opacity,
            [
                (0.0, 0x46464a, 0.99),
                (0.12, 0x3c3c40, 0.95),
                (0.36, 0x29292c, 0.87),
                (0.68, 0x1e1e21, 0.87),
                (0.90, 0x353539, 0.93),
                (1.0, 0x424246, 0.98),
            ],
        )?;

        // Project both curved ends onto a unit diagonal. The disc has room
        // for longer arcs. The pill's sides pass beneath stationary text.
        let (x, y, spread) = if b.w == b.h {
            (0.6, 0.8, 10.0)
        } else {
            (0.28, 0.96, 5.0)
        };
        let length = 32.0 + x * (b.w - 32.0) + y * (b.h - 32.0);
        let axis = Box2::new(
            b.x + 16.0 * (1.0 - x),
            b.y + 16.0 * (1.0 - y),
            x * length,
            y * length,
        );
        let arc = spread / length;
        let stops = [
            (0.0, 0.76),
            (0.45 * arc, 0.35),
            (arc, 0.025),
            (1.0 - arc, 0.025),
            (1.0 - 0.45 * arc, 0.28),
            (1.0, 0.62),
        ]
        .map(|(position, alpha)| D2D1_GRADIENT_STOP {
            position,
            color: color(0xffffff, alpha * opacity),
        });
        let reflection = self.gradient_brush(axis, &stops)?;
        let width = 0.9 - 0.3 * pressure;
        let inset = width * 0.5;
        // SAFETY: The active render target owns both brushes. The two inset
        // strokes share the same center of curvature as the tint.
        unsafe {
            self.dc.DrawRoundedRectangle(
                &b.inset(1.75).rounded(14.25),
                self.solid(0, (0.34 + 0.24 * pressure) * opacity),
                2.25,
                None,
            );
            self.dc.DrawRoundedRectangle(
                &b.inset(inset).rounded(16.0 - inset),
                &reflection,
                width,
                None,
            );
        }
        Ok(())
    }
}

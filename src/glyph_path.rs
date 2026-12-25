//! Glyphs read with ab_glyph from Segoe UI (Segoe UI Symbol for the marks
//! it lacks), for text drawn turned (`turned_text`).

use ab_glyph::{Font, FontVec, GlyphId, OutlineCurve};
use resvg::tiny_skia;
use std::sync::OnceLock;

/// Segoe UI and Segoe UI Symbol, as the views' text uses them.
fn fonts() -> &'static [FontVec] {
    static FONTS: OnceLock<Vec<FontVec>> = OnceLock::new();
    FONTS.get_or_init(|| {
        let Some(dir) = std::env::var_os("WINDIR") else {
            return Vec::new();
        };
        let dir = std::path::PathBuf::from(dir).join("Fonts");
        ["segoeui.ttf", "seguisym.ttf"]
            .iter()
            .filter_map(|name| FontVec::try_from_vec(std::fs::read(dir.join(name)).ok()?).ok())
            .collect()
    })
}

/// The font that has `c`, and its glyph there.
pub(crate) fn glyph(c: char) -> Option<(&'static FontVec, GlyphId)> {
    let fonts = fonts();
    fonts
        .iter()
        .find_map(|f| {
            let id = f.glyph_id(c);
            (id.0 != 0).then_some((f, id))
        })
        .or_else(|| fonts.first().map(|f| (f, f.glyph_id(c))))
}

/// Px per font unit at `size` px (the em, as CSS sizes text).
fn scale(font: &FontVec, size: f32) -> f32 {
    size / font.units_per_em().unwrap_or(2048.0)
}

/// How long `text` runs at `size` px.
pub fn advance(text: &str, size: f32) -> f32 {
    let mut pen = 0.0;
    let mut prev: Option<(&FontVec, GlyphId)> = None;
    for c in text.chars() {
        let Some((font, id)) = glyph(c) else { continue };
        let k = scale(font, size);
        if let Some((pf, pid)) = prev
            && std::ptr::eq(pf, font)
        {
            pen += font.kern_unscaled(pid, id) * k;
        }
        pen += font.h_advance_unscaled(id) * k;
        prev = Some((font, id));
    }
    pen
}

/// The middle of `c`'s ink from its pen's place, px down, at `size` px,
/// and how far its box reaches from there.
pub(crate) fn middle(c: char, size: f32) -> Option<((f32, f32), f32)> {
    let (font, id) = glyph(c)?;
    let k = scale(font, size);
    let b = font.outline(id)?.bounds;
    let (w, h) = ((b.max.x - b.min.x) * k, (b.max.y - b.min.y) * k);
    let at = (
        (b.min.x + b.max.x) / 2.0 * k,
        -(b.min.y + b.max.y) / 2.0 * k,
    );
    Some((at, w.hypot(h).abs() / 2.0))
}

/// `c`'s outline at `size` px, from its pen's place, y down.
pub(crate) fn path(c: char, size: f32) -> Option<tiny_skia::Path> {
    let (font, id) = glyph(c)?;
    let k = scale(font, size);
    let at = |p: ab_glyph::Point| (p.x * k, -p.y * k);
    let mut path = tiny_skia::PathBuilder::new();
    let mut end = None;
    for curve in font.outline(id)?.curves {
        let (from, to) = match curve {
            OutlineCurve::Line(a, b)
            | OutlineCurve::Quad(a, _, b)
            | OutlineCurve::Cubic(a, _, _, b) => (at(a), at(b)),
        };
        if end != Some(from) {
            if end.is_some() {
                path.close();
            }
            path.move_to(from.0, from.1);
        }
        match curve {
            OutlineCurve::Line(..) => path.line_to(to.0, to.1),
            OutlineCurve::Quad(_, m, _) => {
                let m = at(m);
                path.quad_to(m.0, m.1, to.0, to.1);
            }
            OutlineCurve::Cubic(_, m, n, _) => {
                let (m, n) = (at(m), at(n));
                path.cubic_to(m.0, m.1, n.0, n.1, to.0, to.1);
            }
        }
        end = Some(to);
    }
    path.close();
    path.finish()
}

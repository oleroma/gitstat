//! The painters of the parts that aren't words: filled and rounded
//! boxes, the health bar and the day's bars, on the whole device px their layout gives.

use super::day;
use crate::layout::Rect;
use gpui::{Bounds, Hsla, Pixels, Window, point, px, size};

/// `r`, device px from a view's corner, as GPUI's bounds in a window
/// whose scale is `s`, the view's corner at device px `at`.
pub fn bounds(r: Rect, at: (i32, i32), s: f32) -> Bounds<Pixels> {
    Bounds::new(
        point(
            px((r.left + at.0) as f32 / s),
            px((r.top + at.1) as f32 / s),
        ),
        size(
            px(r.width().max(0) as f32 / s),
            px(r.height().max(0) as f32 / s),
        ),
    )
}

/// How far past its whole device px a slot is put: a slot lays its own
/// insides out in whole logical px, which at a scale like 1.25 land
/// exactly on quarter px, where GPUI picks one of four pictures of each
/// glyph. A hair past, the pick no longer hangs on the last bit of a
/// sum, which differs with where the view's corner is: the big window
/// drawn in the panel's window would pick otherwise than in its own. Too
/// small to tint an edge.
const SLOT_HAIR: f32 = 1.0 / 128.0;

/// Where a slot at `r` goes: its corner, as [`bounds`] has it, a hair on.
pub fn slot_origin(r: Rect, at: (i32, i32), s: f32) -> gpui::Point<Pixels> {
    point(
        px(((r.left + at.0) as f32 + SLOT_HAIR) / s),
        px(((r.top + at.1) as f32 + SLOT_HAIR) / s),
    )
}

/// Fills `b` with `color`.
pub fn fill(window: &mut Window, b: Bounds<Pixels>, color: Hsla) {
    if color.a > 0.0 && b.size.width > px(0.0) && b.size.height > px(0.0) {
        window.paint_quad(gpui::fill(b, color));
    }
}

/// Fills `b` with `color`, its corners rounded by `radii`, logical px.
pub fn round(window: &mut Window, b: Bounds<Pixels>, radii: gpui::Corners<Pixels>, color: Hsla) {
    if color.a > 0.0 && b.size.width > px(0.0) && b.size.height > px(0.0) {
        window.paint_quad(gpui::fill(b, color).corner_radii(radii));
    }
}

/// The health bar in `bar` (device px from the corner at `at`): a track,
/// and over it the repos' tones, each as wide as its share of `counts`,
/// their edges on whole device px, or where they are `shown` on their way
/// there. Dimmed while a check runs.
pub fn health(
    window: &mut Window,
    bar: Rect,
    at: (i32, i32),
    (counts, shown): ([usize; 3], Option<[f32; 2]>),
    colors: [Hsla; 3],
    track: Hsla,
    checking: bool,
) {
    if bar.width() <= 0 || bar.height() <= 0 {
        return;
    }
    let s = window.scale_factor();
    let dim = |c: Hsla| if checking { c.opacity(0.6) } else { c };
    let all = bounds(bar, at, s);
    round(
        window,
        all,
        gpui::Corners::all(all.size.height / 2.0),
        dim(track),
    );
    let total: usize = counts.iter().sum();
    if total == 0 {
        return;
    }
    let share = |n: usize| n as f32 / total as f32;
    let [a, b] = shown.unwrap_or([share(counts[0]), share(counts[0] + counts[1])]);
    let edge = |k: f32| bar.left + (bar.width() as f32 * k).round() as i32;
    for ((from, to), color) in [(0.0, a), (a, b), (b, 1.0)].into_iter().zip(colors) {
        let part = Rect::new(edge(from), bar.top, edge(to), bar.bottom);
        fill(window, bounds(part, at, s), dim(color));
    }
}

/// The day's bars across `strip`, device px: agents' commits at the bottom
/// of each bar, others' over them, a tick where there were none, and a line
/// before the bar `look`.
pub fn day(
    window: &mut Window,
    strip: Rect,
    bars: &[(u32, u32)],
    look: Option<usize>,
    [agents, others, none, line]: [Hsla; 4],
) {
    let s = window.scale_factor();
    let most = bars.iter().map(|b| b.0 + b.1).max().unwrap_or(0);
    let tick = super::px(1.0, s).max(1);
    let mut part = |left, top, right, bottom, color| {
        let r = Rect::new(left, top, right, bottom);
        fill(window, bounds(r, (0, 0), s), color);
    };
    for (i, &bar) in bars.iter().enumerate() {
        let (left, right) = day::across(strip, i, bars.len(), s);
        let bottom = strip.bottom;
        match day::heights(bar, most, strip.height()) {
            (_, 0) => part(left, bottom - tick, right, bottom, none),
            (by_agents, whole) => {
                part(left, bottom - whole, right, bottom - by_agents, others);
                part(left, bottom - by_agents, right, bottom, agents);
            }
        }
        if look == Some(i) && i > 0 {
            part(left - day::gap(s), strip.top, left, bottom, line);
        }
    }
}

/// gitstat's own icon, as the exe carries it.
const APP_ICON: &str = include_str!("../../assets/gitstat.svg");

thread_local! {
    /// The app's icon, by its side in device px.
    static APP_ICONS: std::cell::RefCell<std::collections::HashMap<u32, Option<std::sync::Arc<gpui::RenderImage>>>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

thread_local! {
    /// Pictures at part strength, by the picture's own id and the strength
    /// in 32nds: made as a part fades, let go when the fading is over.
    static FADED: std::cell::RefCell<
        std::collections::HashMap<(gpui::ImageId, u8), std::sync::Arc<gpui::RenderImage>>,
    > = std::cell::RefCell::new(std::collections::HashMap::new());
}

/// Paints `image` in `b` at `alpha` of its strength. GPUI paints a picture
/// whole or not at all, so one part way is a copy made at that strength.
pub fn image(
    window: &mut Window,
    b: Bounds<Pixels>,
    image: std::sync::Arc<gpui::RenderImage>,
    alpha: f32,
) {
    let step = (alpha.clamp(0.0, 1.0) * 32.0).round() as u8;
    if step == 0 {
        return;
    }
    let shown = if step >= 32 {
        Some(image)
    } else {
        let key = (image.id, step);
        FADED.with(|faded| {
            if let Some(kept) = faded.borrow().get(&key) {
                return Some(kept.clone());
            }
            let size = image.size(0);
            let (w, h) = (size.width.0 as u32, size.height.0 as u32);
            let mut data = image.as_bytes(0)?.to_vec();
            for px in data.as_chunks_mut::<4>().0 {
                px[3] = (u16::from(px[3]) * u16::from(step) / 32) as u8;
            }
            let buffer = image::RgbaImage::from_raw(w, h, data)?;
            let made = std::sync::Arc::new(gpui::RenderImage::new([image::Frame::new(buffer)]));
            faded.borrow_mut().insert(key, made.clone());
            Some(made)
        })
    };
    if let Some(shown) = shown {
        window
            .paint_image(b, Default::default(), shown, 0, false)
            .ok();
    }
}

/// The fading is over: lets go of the pictures made for it.
pub fn forget_faded(window: &mut Window) {
    let faded = FADED.with(|faded| std::mem::take(&mut *faded.borrow_mut()));
    for (_, picture) in faded {
        window.drop_image(picture).ok();
    }
}

/// Paints the app's icon in the square `r` (device px from the corner at
/// `at`), drawn at exactly that many px, at `alpha` of its strength.
pub fn app_icon(window: &mut Window, r: Rect, at: (i32, i32), alpha: f32) {
    let n = r.width().min(r.height());
    if n <= 0 {
        return;
    }
    let n = n as u32;
    let image = APP_ICONS.with(|icons| {
        icons
            .borrow_mut()
            .entry(n)
            .or_insert_with(|| {
                use resvg::{tiny_skia, usvg};
                let tree = usvg::Tree::from_str(APP_ICON, &usvg::Options::default()).ok()?;
                let mut pixmap = tiny_skia::Pixmap::new(n, n)?;
                let k = n as f32 / tree.size().width().max(1.0);
                resvg::render(
                    &tree,
                    tiny_skia::Transform::from_scale(k, k),
                    &mut pixmap.as_mut(),
                );
                // GPUI wants BGRA.
                let mut rgba = pixmap.take_demultiplied();
                for px in rgba.as_chunks_mut::<4>().0 {
                    px.swap(0, 2);
                }
                let buffer = image::RgbaImage::from_raw(n, n, rgba)?;
                Some(std::sync::Arc::new(gpui::RenderImage::new([
                    image::Frame::new(buffer),
                ])))
            })
            .clone()
    });
    if let Some(picture) = image {
        let s = window.scale_factor();
        self::image(window, bounds(r, at, s), picture, alpha);
    }
}

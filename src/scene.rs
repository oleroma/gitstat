//! One scene for every view.
//!
//! A view is a layout: a pure function from what it shows, its size, its
//! scroll and the screen's scale to where each part goes, in whole device
//! px. The panel, the big window and the flip between them lay out and
//! paint the same parts with the same code, so a part looks the same
//! wherever it is drawn, to the pixel.
//!
//! - [`panel`]: where the panel's parts go.
//! - [`float`]: where the floating view's parts go.
//! - [`window`]: where the big window's parts go.
//! - [`day`]: the last 24 hours' strip in either's top bar.
//! - [`text`]: words on whole device px, the same in every window.
//! - [`paint`]: the other parts' painters.
//! - [`parts`]: a view as a list of parts, and the list part way between
//!   two views.

pub mod day;
pub mod float;
pub mod lists;
pub mod panel;
pub mod window;

#[cfg(windows)]
pub mod paint;
#[cfg(windows)]
pub mod parts;
#[cfg(windows)]
pub mod text;

/// A length in logical px as whole device px at `scale`.
pub fn px(v: f32, scale: f32) -> i32 {
    (v * scale).round() as i32
}

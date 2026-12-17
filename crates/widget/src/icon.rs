//! The menu-bar bulb icon, drawn in code: no image assets.
//!
//! Shapes are signed-distance functions in a unit square (y pointing down),
//! sampled 4×4 per pixel for antialiasing. Output is straight (not
//! premultiplied) RGBA, as `tray_icon::Icon::from_rgba` expects.

use lifx_status::Hsbk;
use lifx_status::color::display_rgb;

pub type Rgb = (u8, u8, u8);

/// What the icon should look like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BulbStyle {
    /// Glass filled with this colour: the bulb is on.
    Filled(Rgb),
    /// Empty glass: the bulb is off (or we don't know yet).
    Outline,
    /// Empty glass with a slash: the bulb can't be reached, or isn't set up.
    Unreachable,
}

/// What the widget currently believes about the bulb.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WidgetState {
    /// No reading yet.
    Starting,
    /// On, showing `color`; `status` is the matching configured status, if any
    /// (`None` means Custom).
    Lit {
        status: Option<usize>,
        color: Hsbk,
    },
    Off,
    Unreachable,
    NotSetUp,
}

pub fn icon_for(state: &WidgetState) -> BulbStyle {
    match state {
        WidgetState::Lit { color, .. } => BulbStyle::Filled(display_rgb(color)),
        WidgetState::Starting | WidgetState::Off => BulbStyle::Outline,
        WidgetState::Unreachable | WidgetState::NotSetUp => BulbStyle::Unreachable,
    }
}

/// Mid-grey that reads on both light and dark menu bars.
const GREY: Rgb = (142, 142, 147);

const SUPERSAMPLE: u32 = 4;
/// Stroke width for outlines, in unit-square coordinates.
const STROKE: f32 = 0.075;
/// Width of the darker rim drawn around a filled bulb.
const RIM: f32 = 0.045;

// Glass: a circle unioned with a tapering neck.
const GLASS_CENTRE: (f32, f32) = (0.5, 0.36);
const GLASS_RADIUS: f32 = 0.31;
const NECK_TOP: f32 = 0.5;
const NECK_BOTTOM: f32 = 0.70;
const NECK_TOP_HALF: f32 = 0.22;
const NECK_BOTTOM_HALF: f32 = 0.13;
/// Screw base: (top, bottom, half-width) bars below the glass.
const BASE_BARS: [(f32, f32, f32); 3] =
    [(0.74, 0.79, 0.13), (0.82, 0.87, 0.13), (0.90, 0.95, 0.07)];

/// Render the bulb as `size × size` straight RGBA.
pub fn render_bulb(size: u32, style: BulbStyle) -> Vec<u8> {
    render(size, size, |x, y| shade_bulb(x, y, style))
}

/// Width of the tray icon, in units of its height, with a clock beside the bulb.
const TIMED_WIDTH: f32 = 1.28;
/// Tucked in below the widest part of the glass, to keep the icon narrow.
const CLOCK_CENTRE: (f32, f32) = (1.02, 0.69);
const CLOCK_RADIUS: f32 = 0.24;

/// The menu-bar icon: the bulb, with a small clock to its right when `timed`.
/// Returns the width (the clock makes it wider) and the RGBA.
pub fn render_tray(height: u32, style: BulbStyle, timed: bool) -> (u32, Vec<u8>) {
    if !timed {
        return (height, render_bulb(height, style));
    }
    let width = (height as f32 * TIMED_WIDTH).round() as u32;
    let rgba = render(width, height, |x, y| {
        on_clock(x, y)
            .then_some(GREY)
            .or_else(|| shade_bulb(x, y, style))
    });
    (width, rgba)
}

/// A clock face outline, with hands at three o'clock.
fn on_clock(x: f32, y: f32) -> bool {
    let (cx, cy) = CLOCK_CENTRE;
    let d = circle(x, y, CLOCK_CENTRE, CLOCK_RADIUS);
    (d <= 0.0 && d > -0.065)
        || on_segment(x, y, (cx, cy), (cx, cy - 0.13), 0.06)
        || on_segment(x, y, (cx, cy), (cx + 0.10, cy), 0.06)
}

/// A menu item's dot: a status colour, or hollow for Off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dot {
    Colour(Rgb),
    Hollow,
}

/// A menu-item dot, with a tick drawn inside it when `checked` (muda can't
/// combine a checkmark with an icon, and a "✓ " text prefix misaligns labels).
pub fn render_dot(size: u32, dot: Dot, checked: bool) -> Vec<u8> {
    let tick_colour = match dot {
        Dot::Colour(rgb) if luminance(rgb) > 0.5 => (40, 40, 40),
        Dot::Colour(_) => (255, 255, 255),
        Dot::Hollow => GREY,
    };
    render(size, size, |x, y| {
        if checked && on_tick(x, y) {
            return Some(tick_colour);
        }
        let d = circle(x, y, (0.5, 0.5), 0.4);
        match dot {
            Dot::Colour(rgb) => {
                if d > 0.0 {
                    None
                } else if d > -0.08 {
                    Some(darken(rgb))
                } else {
                    Some(rgb)
                }
            }
            Dot::Hollow => (d <= 0.0 && d > -0.1).then_some(GREY),
        }
    })
}

/// A tick mark centred in the unit square: two strokes.
fn on_tick(x: f32, y: f32) -> bool {
    let w = 0.11;
    on_segment(x, y, (0.30, 0.52), (0.45, 0.66), w)
        || on_segment(x, y, (0.45, 0.66), (0.72, 0.36), w)
}

fn on_segment(x: f32, y: f32, a: (f32, f32), b: (f32, f32), width: f32) -> bool {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let t = (((x - a.0) * dx + (y - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    let (cx, cy) = (a.0 + t * dx, a.1 + t * dy);
    ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() <= width / 2.0
}

/// Perceived brightness, 0-1.
fn luminance(c: Rgb) -> f32 {
    (0.299 * f32::from(c.0) + 0.587 * f32::from(c.1) + 0.114 * f32::from(c.2)) / 255.0
}

/// Supersample `shade` (which returns the colour at a point, or `None` for
/// transparent) into straight RGBA. `y` runs 0-1 and `x` uses the same scale,
/// so it goes past 1 when the image is wider than it is high.
fn render(width: u32, height: u32, shade: impl Fn(f32, f32) -> Option<Rgb>) -> Vec<u8> {
    let mut out = Vec::with_capacity((width * height * 4) as usize);
    let n = SUPERSAMPLE * SUPERSAMPLE;
    for py in 0..height {
        for px in 0..width {
            let (mut r, mut g, mut b, mut hits) = (0u32, 0u32, 0u32, 0u32);
            for sy in 0..SUPERSAMPLE {
                for sx in 0..SUPERSAMPLE {
                    let x = (px as f32 + (sx as f32 + 0.5) / SUPERSAMPLE as f32) / height as f32;
                    let y = (py as f32 + (sy as f32 + 0.5) / SUPERSAMPLE as f32) / height as f32;
                    if let Some(c) = shade(x, y) {
                        r += u32::from(c.0);
                        g += u32::from(c.1);
                        b += u32::from(c.2);
                        hits += 1;
                    }
                }
            }
            if hits == 0 {
                out.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                // Average colour of the covered samples; alpha is coverage.
                let avg = |v: u32| ((v + hits / 2) / hits) as u8;
                let alpha = ((hits * 255 + n / 2) / n) as u8;
                out.extend_from_slice(&[avg(r), avg(g), avg(b), alpha]);
            }
        }
    }
    out
}

fn shade_bulb(x: f32, y: f32, style: BulbStyle) -> Option<Rgb> {
    if BASE_BARS
        .iter()
        .any(|&(top, bottom, half)| y >= top && y <= bottom && (x - 0.5).abs() <= half)
    {
        return Some(GREY);
    }
    let d = glass(x, y);
    match style {
        BulbStyle::Filled(rgb) => {
            if d > 0.0 {
                None
            } else if d > -RIM {
                Some(darken(rgb))
            } else {
                Some(rgb)
            }
        }
        BulbStyle::Outline => (d <= 0.0 && d > -STROKE).then_some(GREY),
        BulbStyle::Unreachable => {
            let on_glass = d <= 0.0 && d > -STROKE;
            (on_glass || on_slash(x, y)).then_some(GREY)
        }
    }
}

/// Signed distance to the glass outline (negative inside).
fn glass(x: f32, y: f32) -> f32 {
    circle(x, y, GLASS_CENTRE, GLASS_RADIUS).min(neck(x, y))
}

fn circle(x: f32, y: f32, centre: (f32, f32), r: f32) -> f32 {
    ((x - centre.0).powi(2) + (y - centre.1).powi(2)).sqrt() - r
}

/// The neck: a trapezoid, as the max of its edges' half-plane distances
/// (exact inside, which is all the stroke needs).
fn neck(x: f32, y: f32) -> f32 {
    let dx = (x - 0.5).abs();
    let top = NECK_TOP - y;
    let bottom = y - NECK_BOTTOM;
    // Slanted side: passes through (top_half, NECK_TOP) and (bottom_half, NECK_BOTTOM).
    let (ex, ey) = (NECK_BOTTOM_HALF - NECK_TOP_HALF, NECK_BOTTOM - NECK_TOP);
    let len = (ex * ex + ey * ey).sqrt();
    // Outward normal of the right-hand side.
    let (nx, ny) = (ey / len, -ex / len);
    let side = (dx - NECK_TOP_HALF) * nx + (y - NECK_TOP) * ny;
    top.max(bottom).max(side)
}

/// A diagonal bar from top-left to bottom-right across the glass.
fn on_slash(x: f32, y: f32) -> bool {
    on_segment(x, y, (0.16, 0.06), (0.84, 0.70), STROKE)
}

fn darken(c: Rgb) -> Rgb {
    let f = |v: u8| (f32::from(v) * 0.6).round() as u8;
    (f(c.0), f(c.1), f(c.2))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: u32 = 36;

    fn pixel(buf: &[u8], x: u32, y: u32) -> [u8; 4] {
        let i = ((y * SIZE + x) * 4) as usize;
        buf[i..i + 4].try_into().unwrap()
    }

    /// The middle of the glass.
    fn glass_centre() -> (u32, u32) {
        (
            (GLASS_CENTRE.0 * SIZE as f32) as u32,
            (GLASS_CENTRE.1 * SIZE as f32) as u32,
        )
    }

    #[test]
    fn buffer_is_size_squared_rgba() {
        for style in [
            BulbStyle::Filled((1, 2, 3)),
            BulbStyle::Outline,
            BulbStyle::Unreachable,
        ] {
            assert_eq!(render_bulb(SIZE, style).len(), (SIZE * SIZE * 4) as usize);
        }
    }

    #[test]
    fn timed_tray_icon_adds_a_clock_beside_an_unchanged_bulb() {
        let style = BulbStyle::Filled((0, 217, 217));
        let bulb = render_bulb(SIZE, style);
        assert_eq!(render_tray(SIZE, style, false), (SIZE, bulb.clone()));

        let (width, timed) = render_tray(SIZE, style, true);
        assert!(width > SIZE);
        assert_eq!(timed.len(), (width * SIZE * 4) as usize);
        let at = |x: u32, y: u32| &timed[((y * width + x) * 4) as usize..][..4];
        let (x, y) = glass_centre();
        assert_eq!(at(x, y), pixel(&bulb, x, y));
        let (cx, cy) = CLOCK_CENTRE;
        let px = |v: f32| (v * SIZE as f32) as u32;
        assert_eq!(at(px(cx), px(cy)), [GREY.0, GREY.1, GREY.2, 255]);
    }

    #[test]
    fn corners_are_transparent() {
        let buf = render_bulb(SIZE, BulbStyle::Filled((0, 217, 217)));
        for (x, y) in [(0, 0), (SIZE - 1, 0), (0, SIZE - 1), (SIZE - 1, SIZE - 1)] {
            assert_eq!(pixel(&buf, x, y)[3], 0, "corner {x},{y}");
        }
    }

    #[test]
    fn filled_centre_is_the_colour() {
        let buf = render_bulb(SIZE, BulbStyle::Filled((0, 217, 217)));
        let (x, y) = glass_centre();
        assert_eq!(pixel(&buf, x, y), [0, 217, 217, 255]);
    }

    #[test]
    fn outline_centre_is_transparent_but_edge_is_drawn() {
        let buf = render_bulb(SIZE, BulbStyle::Outline);
        let (x, y) = glass_centre();
        assert_eq!(pixel(&buf, x, y)[3], 0);
        let top = ((GLASS_CENTRE.1 - GLASS_RADIUS + STROKE / 2.0) * SIZE as f32) as u32;
        assert!(pixel(&buf, x, top)[3] > 128, "top edge of glass is drawn");
    }

    #[test]
    fn unreachable_slash_crosses_the_centre() {
        let buf = render_bulb(SIZE, BulbStyle::Unreachable);
        let x = (0.5 * SIZE as f32) as u32;
        let y = (0.38 * SIZE as f32) as u32;
        assert!(pixel(&buf, x, y)[3] > 128);
    }

    fn dot_pixel(buf: &[u8], x: u32, y: u32) -> [u8; 4] {
        let i = ((y * 36 + x) * 4) as usize;
        buf[i..i + 4].try_into().unwrap()
    }

    #[test]
    fn dot_is_the_colour_with_clear_corners() {
        let buf = render_dot(36, Dot::Colour((255, 0, 0)), false);
        assert_eq!(dot_pixel(&buf, 18, 12), [255, 0, 0, 255]);
        assert_eq!(dot_pixel(&buf, 0, 0)[3], 0);
    }

    #[test]
    fn checked_dot_draws_a_tick_with_contrasting_colour() {
        // A point on the tick's long stroke.
        let (x, y) = ((0.58 * 36.0) as u32, (0.51 * 36.0) as u32);
        let dark = render_dot(36, Dot::Colour((200, 0, 0)), true);
        assert_eq!(dot_pixel(&dark, x, y), [255, 255, 255, 255]);
        let light = render_dot(36, Dot::Colour((0, 217, 217)), true);
        assert_eq!(dot_pixel(&light, x, y), [40, 40, 40, 255]);
        let unchecked = render_dot(36, Dot::Colour((200, 0, 0)), false);
        assert_eq!(dot_pixel(&unchecked, x, y), [200, 0, 0, 255]);
    }

    #[test]
    fn hollow_dot_has_empty_centre() {
        let buf = render_dot(36, Dot::Hollow, false);
        assert_eq!(dot_pixel(&buf, 18, 18)[3], 0);
        assert!(dot_pixel(&buf, 18, 5)[3] > 128);
    }

    #[test]
    fn icon_for_each_state() {
        let cyan = Hsbk {
            hue_deg: 180.0,
            sat: 1.0,
            bri: 0.5,
            kelvin: 3500,
        };
        assert_eq!(
            icon_for(&WidgetState::Lit {
                status: Some(0),
                color: cyan
            }),
            BulbStyle::Filled((0, 217, 217))
        );
        assert_eq!(
            icon_for(&WidgetState::Lit {
                status: None,
                color: cyan
            }),
            BulbStyle::Filled((0, 217, 217))
        );
        assert_eq!(icon_for(&WidgetState::Off), BulbStyle::Outline);
        assert_eq!(icon_for(&WidgetState::Starting), BulbStyle::Outline);
        assert_eq!(icon_for(&WidgetState::Unreachable), BulbStyle::Unreachable);
        assert_eq!(icon_for(&WidgetState::NotSetUp), BulbStyle::Unreachable);
    }
}

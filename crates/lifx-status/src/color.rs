//! Colour values: the friendly floating-point form used in config, the
//! bulb's 16-bit HSBK, and RGB for drawing icons.

use lifx_core::HSBK;

/// Hue in degrees (0-360), saturation and brightness 0.0-1.0, kelvin as-is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hsbk {
    pub hue_deg: f32,
    pub sat: f32,
    pub bri: f32,
    pub kelvin: u16,
}

/// Saturation at or below this is treated as "white": the hue is meaningless
/// and the colour temperature (kelvin) matters instead.
pub const WHITE_SATURATION: f32 = 0.1;

fn unit_to_u16(x: f32) -> u16 {
    (x.clamp(0.0, 1.0) * 65535.0).round() as u16
}

fn u16_to_unit(x: u16) -> f32 {
    f32::from(x) / 65535.0
}

impl From<Hsbk> for HSBK {
    /// The LIFX docs scale hue as `round(0x10000 * deg / 360) % 0x10000`, so
    /// 360° wraps to 0.
    fn from(c: Hsbk) -> HSBK {
        let hue = (c.hue_deg.rem_euclid(360.0) / 360.0 * 65536.0).round() as u32 % 65536;
        HSBK {
            hue: hue as u16,
            saturation: unit_to_u16(c.sat),
            brightness: unit_to_u16(c.bri),
            kelvin: c.kelvin,
        }
    }
}

impl From<HSBK> for Hsbk {
    fn from(c: HSBK) -> Hsbk {
        Hsbk {
            hue_deg: f32::from(c.hue) * 360.0 / 65536.0,
            sat: u16_to_unit(c.saturation),
            bri: u16_to_unit(c.brightness),
            kelvin: c.kelvin,
        }
    }
}

/// The warm white used to draw low-saturation colours.
const WARM_WHITE: (u8, u8, u8) = (255, 236, 205);

/// RGB for drawing this colour in the menu bar. Brightness is raised to at
/// least 0.85 so a dim bulb still shows a recognisable hue; near-white
/// colours are drawn as warm white.
pub fn display_rgb(c: &Hsbk) -> (u8, u8, u8) {
    let v = c.bri.max(0.85);
    if c.sat <= WHITE_SATURATION {
        let scale = |x: u8| (f32::from(x) * v).round() as u8;
        return (
            scale(WARM_WHITE.0),
            scale(WARM_WHITE.1),
            scale(WARM_WHITE.2),
        );
    }
    hsv_to_rgb(c.hue_deg, c.sat, v)
}

fn hsv_to_rgb(hue_deg: f32, s: f32, v: f32) -> (u8, u8, u8) {
    let h = hue_deg.rem_euclid(360.0) / 60.0;
    let c = v * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    let to_u8 = |f: f32| ((f + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    (to_u8(r), to_u8(g), to_u8(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hsbk(hue_deg: f32, sat: f32, bri: f32) -> Hsbk {
        Hsbk {
            hue_deg,
            sat,
            bri,
            kelvin: 3500,
        }
    }

    #[test]
    fn u16_round_trip_stays_within_one_step() {
        for &(h, s, b) in &[
            (0.0, 0.0, 0.0),
            (36.0, 1.0, 0.5),
            (180.0, 0.33, 0.77),
            (359.9, 1.0, 1.0),
        ] {
            let back = Hsbk::from(HSBK::from(hsbk(h, s, b)));
            let hue_diff = (back.hue_deg - h).abs();
            assert!(
                hue_diff.min(360.0 - hue_diff) <= 360.0 / 65536.0,
                "hue {h} -> {}",
                back.hue_deg
            );
            assert!((back.sat - s).abs() <= 1.0 / 65535.0);
            assert!((back.bri - b).abs() <= 1.0 / 65535.0);
            assert_eq!(back.kelvin, 3500);
        }
    }

    #[test]
    fn hue_scaling_matches_lifx_docs() {
        assert_eq!(HSBK::from(hsbk(0.0, 1.0, 1.0)).hue, 0);
        assert_eq!(HSBK::from(hsbk(180.0, 1.0, 1.0)).hue, 32768);
        assert_eq!(HSBK::from(hsbk(360.0, 1.0, 1.0)).hue, 0);
        assert_eq!(HSBK::from(hsbk(1.0, 0.5, 0.5)).saturation, 32768);
    }

    #[test]
    fn display_rgb_brightens_dim_colours() {
        assert_eq!(display_rgb(&hsbk(180.0, 1.0, 0.5)), (0, 217, 217));
        assert_eq!(display_rgb(&hsbk(0.0, 1.0, 1.0)), (255, 0, 0));
        assert_eq!(display_rgb(&hsbk(120.0, 1.0, 0.1)), (0, 217, 0));
    }

    #[test]
    fn display_rgb_white_is_warm_white() {
        assert_eq!(display_rgb(&hsbk(200.0, 0.0, 1.0)), WARM_WHITE);
    }
}

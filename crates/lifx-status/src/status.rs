//! Status names and lookup.

use crate::color::{Hsbk, WHITE_SATURATION};
use crate::config::{Config, StatusDef};

/// A status the bulb can be set to: one of the configured ones, or the
/// built-in Off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusRef {
    /// Index into [`Config::statuses`].
    Configured(usize),
    Off,
}

/// Normalise a status name for comparison: trimmed, lowercase, with runs of
/// spaces, hyphens and underscores collapsed to a single `-`.
/// So `Do Not Disturb`, `do-not-disturb` and `DO_NOT_DISTURB` are all equal.
pub fn normalise(name: &str) -> String {
    name.split([' ', '-', '_'])
        .filter(|part| !part.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join("-")
}

impl Config {
    /// Find a status by name or alias, using [`normalise`]. `off` is always
    /// recognised.
    pub fn find_status(&self, name: &str) -> Option<StatusRef> {
        let key = normalise(name);
        if key == "off" {
            return Some(StatusRef::Off);
        }
        self.statuses
            .iter()
            .position(|s| {
                std::iter::once(&s.name)
                    .chain(&s.aliases)
                    .any(|n| normalise(n) == key)
            })
            .map(StatusRef::Configured)
    }

    /// The configured status for a [`StatusRef`]; `None` for Off.
    pub fn status_def(&self, status: StatusRef) -> Option<&StatusDef> {
        match status {
            StatusRef::Configured(i) => self.statuses.get(i),
            StatusRef::Off => None,
        }
    }

    /// Display name for a [`StatusRef`].
    pub fn status_name(&self, status: StatusRef) -> &str {
        self.status_def(status).map_or("Off", |s| s.name.as_str())
    }
}

impl StatusDef {
    pub fn hsbk(&self) -> Hsbk {
        Hsbk {
            hue_deg: self.hue,
            sat: self.saturation,
            bri: self.brightness,
            kelvin: self.kelvin,
        }
    }
}

/// What the bulb's reported state corresponds to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Matched {
    /// A configured status, or Off.
    Known(StatusRef),
    /// On, but not any configured colour (e.g. set from the phone app).
    Custom,
}

// Tolerances absorb rounding through the bulb's 16-bit HSBK.
const HUE_TOLERANCE_DEG: f32 = 5.0;
const UNIT_TOLERANCE: f32 = 0.05;
const KELVIN_TOLERANCE: u16 = 100;

/// Map the bulb's power level and colour to a status. Power 0 is Off whatever
/// the colour; otherwise the first configured status within tolerance wins.
pub fn match_state(power: u16, color: &Hsbk, statuses: &[StatusDef]) -> Matched {
    if power == 0 {
        return Matched::Known(StatusRef::Off);
    }
    statuses
        .iter()
        .position(|s| colors_match(&s.hsbk(), color))
        .map_or(Matched::Custom, |i| {
            Matched::Known(StatusRef::Configured(i))
        })
}

/// Whether two colours look the same, allowing for the bulb's rounding.
pub fn colors_match(want: &Hsbk, got: &Hsbk) -> bool {
    let close = |a: f32, b: f32| (a - b).abs() <= UNIT_TOLERANCE;
    if !close(want.sat, got.sat) || !close(want.bri, got.bri) {
        return false;
    }
    if want.sat <= WHITE_SATURATION {
        // White: hue is meaningless, colour temperature is what you see.
        want.kelvin.abs_diff(got.kelvin) <= KELVIN_TOLERANCE
    } else {
        let diff = (want.hue_deg - got.hue_deg).rem_euclid(360.0);
        diff.min(360.0 - diff) <= HUE_TOLERANCE_DEG
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn color(hue_deg: f32, sat: f32, bri: f32, kelvin: u16) -> Hsbk {
        Hsbk {
            hue_deg,
            sat,
            bri,
            kelvin,
        }
    }

    fn matched(c: &Config, power: u16, col: Hsbk) -> Option<&str> {
        match match_state(power, &col, &c.statuses) {
            Matched::Known(s) => Some(c.status_name(s)),
            Matched::Custom => None,
        }
    }

    #[test]
    fn power_zero_is_off_whatever_the_colour() {
        let c = Config::default();
        assert_eq!(matched(&c, 0, color(36.0, 1.0, 0.5, 3500)), Some("Off"));
    }

    #[test]
    fn exact_colour_matches_its_status() {
        let c = Config::default();
        assert_eq!(
            matched(&c, 65535, color(36.0, 1.0, 0.5, 3500)),
            Some("Meeting")
        );
    }

    #[test]
    fn hue_wraps_around_zero() {
        let c = Config::default();
        assert_eq!(
            matched(&c, 65535, color(359.0, 1.0, 0.5, 3500)),
            Some("Do Not Disturb")
        );
        assert_eq!(
            matched(&c, 65535, color(355.0, 1.0, 0.5, 3500)),
            Some("Do Not Disturb")
        );
        assert_eq!(matched(&c, 65535, color(6.0, 1.0, 0.5, 3500)), None);
    }

    #[test]
    fn brightness_and_saturation_tolerance_edges() {
        let c = Config::default();
        assert_eq!(
            matched(&c, 65535, color(180.0, 1.0, 0.54, 3500)),
            Some("Working")
        );
        assert_eq!(matched(&c, 65535, color(180.0, 1.0, 0.56, 3500)), None);
        assert_eq!(
            matched(&c, 65535, color(180.0, 0.96, 0.5, 3500)),
            Some("Working")
        );
        assert_eq!(matched(&c, 65535, color(180.0, 0.9, 0.5, 3500)), None);
    }

    #[test]
    fn kelvin_ignored_for_colours() {
        let c = Config::default();
        assert_eq!(
            matched(&c, 65535, color(120.0, 1.0, 0.5, 9000)),
            Some("Chat")
        );
    }

    #[test]
    fn white_status_matches_on_kelvin_not_hue() {
        let mut c = Config::default();
        c.statuses[3] = StatusDef {
            name: "Lamp".into(),
            aliases: vec![],
            hue: 0.0,
            saturation: 0.0,
            brightness: 0.8,
            kelvin: 2700,
            duration_mins: None,
        };
        assert_eq!(
            matched(&c, 65535, color(200.0, 0.0, 0.8, 2750)),
            Some("Lamp")
        );
        assert_eq!(matched(&c, 65535, color(0.0, 0.0, 0.8, 4000)), None);
    }

    #[test]
    fn first_match_wins() {
        let mut c = Config::default();
        c.statuses[2].hue = c.statuses[0].hue;
        assert_eq!(
            matched(&c, 65535, color(180.0, 1.0, 0.5, 3500)),
            Some("Working")
        );
    }

    #[test]
    fn round_trip_through_bulb_u16_still_matches() {
        let c = Config::default();
        for s in &c.statuses {
            let via_bulb = Hsbk::from(lifx_core::HSBK::from(s.hsbk()));
            assert_eq!(matched(&c, 65535, via_bulb), Some(s.name.as_str()));
        }
    }

    #[test]
    fn normalise_treats_case_spaces_hyphens_underscores_alike() {
        for n in [
            "Do Not Disturb",
            "do-not-disturb",
            "DO_NOT_DISTURB",
            "  do  not--disturb ",
        ] {
            assert_eq!(normalise(n), "do-not-disturb", "{n:?}");
        }
    }

    #[test]
    fn find_status_by_any_spelling() {
        let c = Config::default();
        let dnd = c.find_status("Do Not Disturb").unwrap();
        assert_eq!(c.find_status("do-not-disturb"), Some(dnd));
        assert_eq!(c.find_status("DO_NOT_DISTURB"), Some(dnd));
        assert_eq!(c.status_name(dnd), "Do Not Disturb");
        assert_eq!(c.find_status("meeting"), Some(StatusRef::Configured(1)));
    }

    #[test]
    fn off_is_built_in() {
        let c = Config::default();
        assert_eq!(c.find_status("OFF"), Some(StatusRef::Off));
        assert_eq!(c.status_name(StatusRef::Off), "Off");
        assert_eq!(c.status_def(StatusRef::Off), None);
    }

    #[test]
    fn find_status_by_alias() {
        let mut c = Config::default();
        c.statuses[4].aliases = vec!["dnd".into()];
        assert_eq!(c.find_status("DND"), Some(StatusRef::Configured(4)));
    }

    #[test]
    fn unknown_name_is_none() {
        assert_eq!(Config::default().find_status("lunch"), None);
    }
}

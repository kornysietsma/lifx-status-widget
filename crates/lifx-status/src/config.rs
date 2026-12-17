//! The TOML config file shared by the widget and the CLI.
//!
//! The defaults live in [`DEFAULT_CONFIG_TOML`], which is also the text
//! `lifx-status setup` writes for a new file, so the documented defaults and
//! the code defaults cannot drift apart.

use std::collections::HashSet;
use std::io::ErrorKind;
use std::net::IpAddr;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::Error;
use crate::mac::Mac;
use crate::status::normalise;

/// Default config: everything except `[bulb]`, which `lifx-status setup` adds.
pub const DEFAULT_CONFIG_TOML: &str = r#"# LIFX status widget config.
# The [bulb] section is written by `lifx-status setup`; everything is safe to edit by hand.

[behaviour]
poll_interval_secs = 30
fade_ms = 500            # transition duration for colour/power changes
timeout_ms = 500         # per-attempt reply timeout
retries = 3

# Order here is menu order. `name` is what the CLI accepts (case-insensitive,
# spaces/hyphens/underscores equivalent). Optional: aliases = ["dnd"]
# hue: 0-360 degrees, saturation & brightness: 0.0-1.0, kelvin: 1500-9000
# duration_mins (optional): the widget goes back to the previous status after this long.
# "Off" is built in and always available.

[[status]]
name = "Working"
hue = 180          # cyan
saturation = 1.0
brightness = 0.5
kelvin = 3500

[[status]]
name = "Meeting"
hue = 36           # LIFX's "orange"
saturation = 1.0
brightness = 0.5
kelvin = 3500
duration_mins = 60

[[status]]
name = "Chat"
hue = 120          # green
saturation = 1.0
brightness = 0.5
kelvin = 3500

[[status]]
name = "Casual"
hue = 280          # purple
saturation = 1.0
brightness = 0.5
kelvin = 3500

[[status]]
name = "Do Not Disturb"
hue = 0            # red
saturation = 1.0
brightness = 0.5
kelvin = 3500
duration_mins = 60
"#;

/// Names the CLI already uses (`off` is the built-in status; the rest are
/// subcommands), so a status with one of these names could never be set.
const RESERVED_NAMES: &[&str] = &["off", "get", "list", "scan", "setup", "help"];

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// `None` until `lifx-status setup` (or a hand edit) says which bulb to use.
    pub bulb: Option<BulbConfig>,
    pub behaviour: Behaviour,
    /// Never empty after loading; menu order.
    pub statuses: Vec<StatusDef>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BulbConfig {
    pub mac: Mac,
    /// If absent, the bulb is found by broadcasting for `mac`.
    pub ip: Option<IpAddr>,
    /// Informational only.
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Behaviour {
    pub poll_interval_secs: u64,
    pub fade_ms: u32,
    pub timeout_ms: u64,
    pub retries: u32,
}

impl Default for Behaviour {
    fn default() -> Self {
        Behaviour {
            poll_interval_secs: 30,
            fade_ms: 500,
            timeout_ms: 500,
            retries: 3,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusDef {
    pub name: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    pub hue: f32,
    pub saturation: f32,
    pub brightness: f32,
    pub kelvin: u16,
    /// How long the widget keeps this status before going back to the
    /// previous one. `None`: until changed. The CLI ignores it.
    pub duration_mins: Option<u32>,
}

/// The file's shape: everything optional so a partial file falls back to defaults.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    bulb: Option<BulbConfig>,
    behaviour: Option<Behaviour>,
    status: Option<Vec<StatusDef>>,
}

impl Default for Config {
    fn default() -> Self {
        Config::parse(DEFAULT_CONFIG_TOML).expect("DEFAULT_CONFIG_TOML must be valid")
    }
}

impl Config {
    /// `~/.config/lifx-status/config.toml`
    pub fn default_path() -> PathBuf {
        let home = std::env::var_os("HOME").unwrap_or_else(|| ".".into());
        PathBuf::from(home).join(".config/lifx-status/config.toml")
    }

    /// Load from `path`. A missing file is not an error: it gives the
    /// defaults, with no bulb configured.
    pub fn load(path: &Path) -> Result<Config, Error> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                Config::parse(&text).map_err(|e| Error::Config(format!("{}: {e}", path.display())))
            }
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(Error::Config(format!("{}: {e}", path.display()))),
        }
    }

    /// Parse and validate config text. Missing sections are filled from
    /// [`DEFAULT_CONFIG_TOML`].
    pub fn parse(text: &str) -> Result<Config, String> {
        let raw: RawConfig = toml::from_str(text).map_err(|e| e.to_string())?;
        let statuses = match raw.status {
            Some(s) => s,
            // Recursion terminates: the default text always has statuses.
            None => Config::default().statuses,
        };
        let config = Config {
            bulb: raw.bulb,
            behaviour: raw.behaviour.unwrap_or_default(),
            statuses,
        };
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<(), String> {
        let b = &self.behaviour;
        if b.poll_interval_secs == 0 {
            return Err("behaviour.poll_interval_secs must be at least 1".into());
        }
        if !(1..=86_400).contains(&b.poll_interval_secs) {
            return Err("behaviour.poll_interval_secs must be 1-86400".into());
        }
        if !(1..=60_000).contains(&b.timeout_ms) {
            return Err("behaviour.timeout_ms must be 1-60000".into());
        }
        if b.retries > 20 {
            return Err("behaviour.retries must be at most 20".into());
        }
        if b.fade_ms > 60_000 {
            return Err("behaviour.fade_ms must be at most 60000".into());
        }
        if self.statuses.is_empty() {
            return Err("at least one [[status]] is required".into());
        }
        let mut seen = HashSet::new();
        for s in &self.statuses {
            let n = &s.name;
            if n.trim().is_empty() {
                return Err("status name must not be empty".into());
            }
            if !(0.0..=360.0).contains(&s.hue) {
                return Err(format!("status {n:?}: hue {} not in 0-360", s.hue));
            }
            if !(0.0..=1.0).contains(&s.saturation) {
                return Err(format!(
                    "status {n:?}: saturation {} not in 0.0-1.0",
                    s.saturation
                ));
            }
            if !(0.0..=1.0).contains(&s.brightness) {
                return Err(format!(
                    "status {n:?}: brightness {} not in 0.0-1.0",
                    s.brightness
                ));
            }
            if !(1500..=9000).contains(&s.kelvin) {
                return Err(format!(
                    "status {n:?}: kelvin {} not in 1500-9000",
                    s.kelvin
                ));
            }
            if s.duration_mins.is_some_and(|m| !(1..=1440).contains(&m)) {
                return Err(format!("status {n:?}: duration_mins must be 1-1440"));
            }
            for name in std::iter::once(&s.name).chain(&s.aliases) {
                let key = normalise(name);
                if key.is_empty() {
                    return Err(format!("status {n:?}: empty alias"));
                }
                if RESERVED_NAMES.contains(&key.as_str()) {
                    return Err(format!(
                        "status {n:?}: {name:?} is a built-in command and can't be used as a name or alias"
                    ));
                }
                if !seen.insert(key) {
                    return Err(format!("status name or alias {name:?} is used twice"));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(c: &Config) -> Vec<&str> {
        c.statuses.iter().map(|s| s.name.as_str()).collect()
    }

    fn parse_err(text: &str) -> String {
        Config::parse(text).expect_err("should be rejected")
    }

    const ONE_STATUS: &str = r#"
[[status]]
name = "Working"
hue = 180
saturation = 1.0
brightness = 0.5
kelvin = 3500
"#;

    #[test]
    fn defaults_have_five_statuses_in_order_and_no_bulb() {
        let c = Config::default();
        assert_eq!(
            names(&c),
            ["Working", "Meeting", "Chat", "Casual", "Do Not Disturb"]
        );
        assert_eq!(c.bulb, None);
        assert_eq!(c.behaviour, Behaviour::default());
    }

    #[test]
    fn missing_file_gives_defaults() {
        let c = Config::load(Path::new("/nonexistent/lifx-status/config.toml")).unwrap();
        assert_eq!(c, Config::default());
    }

    #[test]
    fn bulb_only_file_fills_rest_from_defaults() {
        let c = Config::parse("[bulb]\nmac = \"d073d55bc38d\"\nip = \"192.168.1.50\"\n").unwrap();
        let bulb = c.bulb.as_ref().unwrap();
        assert_eq!(bulb.mac.to_string(), "d0:73:d5:5b:c3:8d");
        assert_eq!(bulb.ip, Some("192.168.1.50".parse().unwrap()));
        assert_eq!(bulb.label, None);
        assert_eq!(c.statuses, Config::default().statuses);
        assert_eq!(c.behaviour, Behaviour::default());
    }

    #[test]
    fn partial_behaviour_keeps_other_defaults() {
        let c = Config::parse("[behaviour]\npoll_interval_secs = 10\n").unwrap();
        assert_eq!(c.behaviour.poll_interval_secs, 10);
        assert_eq!(c.behaviour.fade_ms, 500);
    }

    #[test]
    fn configured_statuses_replace_defaults() {
        let c = Config::parse(ONE_STATUS).unwrap();
        assert_eq!(names(&c), ["Working"]);
    }

    #[test]
    fn rejects_out_of_range_values() {
        for (field, value, expect) in [
            ("hue", "361", "hue"),
            ("hue", "-1", "hue"),
            ("saturation", "1.5", "saturation"),
            ("brightness", "-0.1", "brightness"),
            ("kelvin", "1000", "kelvin"),
        ] {
            let text = ONE_STATUS.replace(
                &format!("\n{field} = "),
                &format!("\n{field} = {value} # was "),
            );
            let err = parse_err(&text);
            assert!(err.contains(expect), "{field}={value}: {err}");
        }
    }

    #[test]
    fn duration_is_optional_and_range_checked() {
        assert_eq!(
            Config::parse(ONE_STATUS).unwrap().statuses[0].duration_mins,
            None
        );
        let with = |v| format!("{ONE_STATUS}duration_mins = {v}\n");
        assert_eq!(
            Config::parse(&with(90)).unwrap().statuses[0].duration_mins,
            Some(90)
        );
        assert!(parse_err(&with(0)).contains("duration_mins"));
        assert!(parse_err(&with(1441)).contains("duration_mins"));
    }

    #[test]
    fn rejects_duplicate_names_after_normalising() {
        let text = format!("{ONE_STATUS}{}", ONE_STATUS.replace("Working", "WORKING"));
        assert!(parse_err(&text).contains("used twice"));
    }

    #[test]
    fn rejects_alias_clashing_with_other_name() {
        let text = format!(
            "{ONE_STATUS}{}",
            ONE_STATUS.replace(
                "name = \"Working\"",
                "name = \"Busy\"\naliases = [\"working\"]"
            )
        );
        assert!(parse_err(&text).contains("used twice"));
    }

    #[test]
    fn rejects_reserved_names() {
        for name in ["Off", "Scan", "get", "SETUP"] {
            assert!(
                parse_err(&ONE_STATUS.replace("Working", name)).contains("built-in"),
                "{name}"
            );
        }
        let alias = ONE_STATUS.replace(
            "name = \"Working\"",
            "name = \"Busy\"\naliases = [\"list\"]",
        );
        assert!(parse_err(&alias).contains("built-in"));
    }

    #[test]
    fn rejects_huge_timeouts_and_retries() {
        assert!(
            parse_err("[behaviour]\ntimeout_ms = 18446744073709551615\n").contains("timeout_ms")
        );
        assert!(parse_err("[behaviour]\nretries = 4294967295\n").contains("retries"));
        assert!(parse_err("[behaviour]\npoll_interval_secs = 100000\n").contains("poll_interval"));
    }

    #[test]
    fn rejects_empty_name_and_empty_status_list() {
        assert!(parse_err(&ONE_STATUS.replace("Working", " ")).contains("empty"));
        assert!(parse_err("status = []").contains("at least one"));
    }

    #[test]
    fn rejects_bad_mac_with_readable_message() {
        assert!(parse_err("[bulb]\nmac = \"nope\"\n").contains("invalid MAC"));
    }

    #[test]
    fn rejects_zero_intervals() {
        assert!(parse_err("[behaviour]\npoll_interval_secs = 0\n").contains("poll_interval"));
        assert!(parse_err("[behaviour]\ntimeout_ms = 0\n").contains("timeout_ms"));
    }

    #[test]
    fn rejects_unknown_fields() {
        assert!(parse_err("[behaviour]\npoll_intervl_secs = 5\n").contains("unknown field"));
    }
}

//! The bulb's MAC address, which LIFX also uses as the device id.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Mac(pub [u8; 6]);

impl Mac {
    /// The `target` field of a LIFX frame: the six MAC bytes in order,
    /// read as a little-endian `u64` (top two bytes zero). So
    /// `d0:73:d5:5b:c3:8d` is `0x8dc35bd573d0`.
    pub fn to_target(self) -> u64 {
        let [a, b, c, d, e, f] = self.0;
        u64::from_le_bytes([a, b, c, d, e, f, 0, 0])
    }

    /// Inverse of [`Mac::to_target`]; the top two bytes are ignored.
    pub fn from_target(target: u64) -> Mac {
        let [a, b, c, d, e, f, _, _] = target.to_le_bytes();
        Mac([a, b, c, d, e, f])
    }
}

impl FromStr for Mac {
    type Err = String;

    /// Accepts `d0:73:d5:5b:c3:8d`, `d0-73-d5-5b-c3-8d` or `d073d55bc38d`,
    /// case-insensitively. The bare form is what the LIFX cloud API uses.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let hex: String = s
            .trim()
            .chars()
            .filter(|c| *c != ':' && *c != '-')
            .collect();
        let bad = || format!("invalid MAC address {s:?} (expected e.g. d0:73:d5:5b:c3:8d)");
        if hex.len() != 12 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(bad());
        }
        let mut bytes = [0u8; 6];
        for (i, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).map_err(|_| bad())?;
        }
        Ok(Mac(bytes))
    }
}

impl fmt::Display for Mac {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c, d, e, g] = self.0;
        write!(f, "{a:02x}:{b:02x}:{c:02x}:{d:02x}:{e:02x}:{g:02x}")
    }
}

impl<'de> Deserialize<'de> for Mac {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OFFICE: Mac = Mac([0xd0, 0x73, 0xd5, 0x5b, 0xc3, 0x8d]);

    #[test]
    fn parses_colon_bare_and_dash_forms() {
        assert_eq!("d0:73:d5:5b:c3:8d".parse::<Mac>().unwrap(), OFFICE);
        assert_eq!("d073d55bc38d".parse::<Mac>().unwrap(), OFFICE);
        assert_eq!("D0-73-D5-5B-C3-8D".parse::<Mac>().unwrap(), OFFICE);
    }

    #[test]
    fn displays_lowercase_colon_form() {
        assert_eq!(OFFICE.to_string(), "d0:73:d5:5b:c3:8d");
    }

    #[test]
    fn target_is_little_endian_u64() {
        assert_eq!(OFFICE.to_target(), 0x8dc3_5bd5_73d0);
        assert_eq!(Mac::from_target(0x8dc3_5bd5_73d0), OFFICE);
    }

    #[test]
    fn rejects_bad_input() {
        for bad in [
            "",
            "d073d55bc3",
            "d073d55bc38d00",
            "zz73d55bc38d",
            "d0:73:d5:5b:c3:8",
        ] {
            assert!(bad.parse::<Mac>().is_err(), "{bad:?} should be rejected");
        }
    }
}

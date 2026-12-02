//! Packet encoding and decoding: a thin, panic-free layer over `lifx-core`.
//!
//! `lifx-core` does the byte-level work, but `RawMessage::unpack` *asserts*
//! on header fields and slices by the packet's claimed size, so feeding it
//! arbitrary UDP bytes can panic. [`decode`] checks the header first.

use lifx_core::{BuildOptions, LifxString, RawMessage};
pub use lifx_core::{HSBK, Message, Service};

use crate::color::Hsbk;
use crate::mac::Mac;

/// The UDP port every LIFX device listens on.
pub const LIFX_PORT: u16 = 56700;

/// Frame header (8) + frame address (16) + protocol header (12).
const HEADER_LEN: usize = 36;
const PROTOCOL_NUMBER: u16 = 1024;
const ADDRESSABLE_BIT: u16 = 1 << 12;

/// The routing fields of a packet that we match replies on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameInfo {
    pub source: u32,
    pub sequence: u8,
    /// For replies, the sending device's MAC.
    pub target: Mac,
}

/// Encode `msg` as a packet. `target: None` addresses all devices (used for
/// discovery broadcasts).
pub fn encode(
    msg: Message,
    target: Option<Mac>,
    source: u32,
    sequence: u8,
    ack_required: bool,
    res_required: bool,
) -> Result<Vec<u8>, crate::Error> {
    let opts = BuildOptions {
        target: target.map(Mac::to_target),
        ack_required,
        res_required,
        sequence,
        source,
    };
    RawMessage::build(&opts, msg)
        .and_then(|raw| raw.pack())
        .map_err(|e| crate::Error::Protocol(e.to_string()))
}

/// Decode a received packet. Returns `None` for anything that isn't a
/// well-formed LIFX packet of a type we understand, never panicking.
pub fn decode(bytes: &[u8]) -> Option<(FrameInfo, Message)> {
    if !header_looks_valid(bytes) {
        return None;
    }
    let raw = RawMessage::unpack(bytes).ok()?;
    let msg = Message::from_raw(&raw).ok()?;
    let info = FrameInfo {
        source: raw.frame.source,
        sequence: raw.frame_addr.sequence,
        target: Mac::from_target(raw.frame_addr.target),
    };
    Some((info, msg))
}

/// The checks `RawMessage::unpack` would otherwise make with `assert!` or an
/// out-of-bounds slice.
fn header_looks_valid(bytes: &[u8]) -> bool {
    if bytes.len() < HEADER_LEN {
        return false;
    }
    let size = usize::from(u16::from_le_bytes([bytes[0], bytes[1]]));
    let flags = u16::from_le_bytes([bytes[2], bytes[3]]);
    (HEADER_LEN..=bytes.len()).contains(&size)
        && flags & 0x0fff == PROTOCOL_NUMBER
        && flags & ADDRESSABLE_BIT != 0
}

/// A label from a `StateLabel` or `LightState`, as a Rust string.
pub fn label_text(label: &LifxString) -> String {
    label.cstr().to_string_lossy().trim().to_string()
}

pub fn get_service() -> Message {
    Message::GetService
}

pub fn get_label() -> Message {
    Message::GetLabel
}

pub fn light_get() -> Message {
    Message::LightGet
}

pub fn set_color(color: Hsbk, duration_ms: u32) -> Message {
    Message::LightSetColor {
        reserved: 0,
        color: color.into(),
        duration: duration_ms,
    }
}

pub fn set_power(on: bool, duration_ms: u32) -> Message {
    Message::LightSetPower {
        level: if on { u16::MAX } else { 0 },
        duration: duration_ms,
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::CString;

    use super::*;

    const OFFICE: Mac = Mac([0xd0, 0x73, 0xd5, 0x5b, 0xc3, 0x8d]);

    fn round_trip(msg: Message) {
        let bytes = encode(msg.clone(), Some(OFFICE), 0xdead_beef, 42, true, false).unwrap();
        let (info, back) = decode(&bytes).expect("decodes");
        assert_eq!(back, msg);
        assert_eq!(
            info,
            FrameInfo {
                source: 0xdead_beef,
                sequence: 42,
                target: OFFICE
            }
        );
    }

    fn lifx_string(s: &str) -> LifxString {
        LifxString::new(&CString::new(s).unwrap())
    }

    #[test]
    fn requests_round_trip() {
        round_trip(get_service());
        round_trip(get_label());
        round_trip(light_get());
        round_trip(set_power(true, 500));
        round_trip(set_power(false, 0));
        round_trip(set_color(
            Hsbk {
                hue_deg: 36.0,
                sat: 1.0,
                bri: 0.5,
                kelvin: 3500,
            },
            500,
        ));
    }

    #[test]
    fn replies_round_trip() {
        round_trip(Message::StateService {
            service: Service::UDP,
            port: u32::from(LIFX_PORT),
        });
        round_trip(Message::StateLabel {
            label: lifx_string("Office"),
        });
        round_trip(Message::Acknowledgement { seq: 42 });
        round_trip(Message::LightState {
            color: HSBK {
                hue: 6554,
                saturation: 65535,
                brightness: 32768,
                kelvin: 3500,
            },
            reserved: 0,
            power: 65535,
            label: lifx_string("Office"),
            reserved2: 0,
        });
    }

    #[test]
    fn broadcast_has_zero_target() {
        let bytes = encode(get_service(), None, 1, 0, false, true).unwrap();
        let (info, _) = decode(&bytes).unwrap();
        assert_eq!(info.target, Mac([0; 6]));
    }

    #[test]
    fn label_text_trims() {
        assert_eq!(label_text(&lifx_string("Office ")), "Office");
    }

    #[test]
    fn decode_rejects_junk_without_panicking() {
        let good = encode(light_get(), Some(OFFICE), 7, 1, false, true).unwrap();
        let mut cases: Vec<Vec<u8>> = vec![
            vec![],
            vec![0; 10],
            vec![0; 36],
            vec![0xff; 64],
            good[..good.len() - 1].to_vec(),
        ];
        // Claimed size larger than the buffer.
        let mut too_big = good.clone();
        too_big[0] = 200;
        cases.push(too_big);
        // Wrong protocol number.
        let mut bad_proto = good.clone();
        bad_proto[3] &= !0x0f; // keep addressable bit, zero protocol bits
        cases.push(bad_proto);
        // Unknown message type.
        let mut bad_type = good.clone();
        bad_type[32] = 0xff;
        bad_type[33] = 0xff;
        cases.push(bad_type);
        // A cheap deterministic "fuzz": every prefix of a real reply.
        let state = encode(
            Message::StateLabel {
                label: lifx_string("Office"),
            },
            Some(OFFICE),
            7,
            1,
            false,
            false,
        )
        .unwrap();
        cases.extend((0..state.len()).map(|n| state[..n].to_vec()));

        for case in cases {
            assert!(decode(&case).is_none(), "{case:?} should not decode");
        }
    }
}

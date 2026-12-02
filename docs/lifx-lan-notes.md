# LIFX LAN protocol notes

What I learned talking to a LIFX bulb directly, for anyone wanting to do the
same. The official reference is <https://lan.developer.lifx.com>.

## The `lifx-core` crate

[`lifx-core`](https://docs.rs/lifx-core) 0.4.0 (released January 2023, edition
2018) is the only Rust crate I found that implements the LAN protocol, as
opposed to wrapping the cloud HTTP API like `lifx-rs` and `lifxi` do. It encodes and
decodes messages but **does no networking**, so you write the UDP layer
yourself. For one bulb that's about 400 lines, comments included, in `client.rs`. It still builds
fine on Rust 1.97.

The API in brief:

```rust
let raw = RawMessage::build(&BuildOptions { target, ack_required, res_required, sequence, source }, msg)?;
let bytes = raw.pack()?;
// ...
let raw = RawMessage::unpack(&bytes)?;
let msg = Message::from_raw(&raw)?;
```

### `RawMessage::unpack` can panic on junk

`unpack` `assert!`s that the protocol number is 1024 and the addressable bit
is set, and it slices the buffer using the size the packet *claims* to be. So any stray
or malformed UDP packet can crash your program. `protocol::decode` checks the
header first: length at least 36, a claimed size that fits the buffer, the
protocol number, and the addressable bit. Only then does it call `unpack`. A test feeds it junk,
truncated packets and every prefix of a real packet.

## Addressing

- Bulbs listen on UDP **port 56700**. Send from any local port.
- **The frame `target` is the MAC as a little-endian `u64`.** The MAC
  `d0:73:d5:5b:c3:8d` is the bytes `d0 73 d5 5b c3 8d 00 00`, which as a `u64` is
  `0x8dc35bd573d0`. Get this wrong and the bulb silently ignores you. A
  device's MAC comes from the `target` field of its replies.
- **Use a non-zero `source`** (a random per-client id). With `source = 0`, the
  bulb may broadcast its replies rather than unicast them back to you.
- **Match replies on `source` and `sequence`.** With retries, a late reply to
  attempt 1 can arrive while you're waiting on attempt 2, or after you've moved on
  to the next request. Use one sequence number per request and resend the
  same packet on retry, so any reply to any attempt counts and replies to older
  requests are ignored.

## Requests

| Purpose | Send | Wait for | Flag |
|---|---|---|---|
| Discovery | `GetService` (broadcast to `255.255.255.255`) | `StateService { service: UDP, port }` | `res_required` |
| Read state | `LightGet` | `LightState { color, power, label }` | `res_required` |
| Set colour | `LightSetColor { color, duration }` | `Acknowledgement` | `ack_required` |
| Power | `LightSetPower { level, duration }` | `Acknowledgement` | `ack_required` |

- Use `LightSetPower` (type 117, which takes a fade duration), not the device-level
  `SetPower` (type 21).
- `LightState` already includes the label, so `GetLabel` isn't needed.
- UDP is lossy. A 500 ms timeout with 3 retries has been reliable on my network.
  Discovery sends its broadcast three times within a 1 s window and
  de-duplicates replies by MAC, because a device can answer more than once.
- Replies to `GetService` can come from other LIFX devices too. Keep only
  `service == UDP` with a non-zero port.

## Colour: HSBK

Hue, saturation, brightness and kelvin, each a `u16`:

- hue: `round(deg / 360 × 65536) % 65536`, so 360° wraps to 0
- saturation and brightness: `round(x × 65535)`
- kelvin: as-is, 1500–9000. It's only meaningful when saturation is near 0 (white light).

Reading a colour back gives you the rounded values, so comparing with what you set
needs a tolerance. `match_state` uses ±5° of hue (circular, so 359° matches 0°)
and ±0.05 for saturation and brightness.

## Behaviour worth knowing

- **Set the colour before powering on.** If the bulb is off and you power it on and
  then set the colour, it briefly shows its *old* colour. `Client::set` reads the
  power first. If the bulb is off, it sets the colour with duration 0 and then fades the power up.
- **`LightGet` during a fade returns the in-between colour.** Reading the state
  straight after a 500 ms `SetColor` gives a colour partway between the two, which matches no
  status. The widget waits `fade_ms + 150 ms` before its read-back.
- **After being switched back on at the wall, a bulb takes a few seconds to
  rejoin Wi-Fi** before it answers anything.
- `power` in `LightState` is 0 or 65535 in practice, but anything other than 0
  is treated as on.

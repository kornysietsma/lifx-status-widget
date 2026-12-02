//! A small blocking UDP client for talking to LIFX bulbs on the LAN.
//!
//! One socket, one request at a time. Each request waits up to `timeout` for
//! a matching reply and is resent up to `retries` times. Replies are matched
//! on our random `source` id and the request's `sequence` number, so a late
//! reply to an earlier request can't be mistaken for the current one.

use std::collections::HashSet;
use std::hash::{BuildHasher, Hasher, RandomState};
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use log::{debug, info};

use crate::Error;
use crate::color::Hsbk;
use crate::config::Behaviour;
use crate::mac::Mac;
use crate::protocol::{self, LIFX_PORT, Message, Service};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientOptions {
    /// How long to wait for each reply before resending.
    pub timeout: Duration,
    /// How many times to resend before giving up.
    pub retries: u32,
    /// How long a discovery broadcast listens for replies.
    pub scan_time: Duration,
}

impl From<&Behaviour> for ClientOptions {
    fn from(b: &Behaviour) -> Self {
        ClientOptions {
            timeout: Duration::from_millis(b.timeout_ms),
            retries: b.retries,
            scan_time: Duration::from_secs(1),
        }
    }
}

/// The bulb we're controlling. `addr` is filled in (or corrected) by
/// discovery when the configured IP is missing or stops answering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bulb {
    pub mac: Mac,
    pub addr: Option<SocketAddr>,
}

impl Bulb {
    pub fn new(mac: Mac, ip: Option<IpAddr>) -> Bulb {
        Bulb {
            mac,
            addr: ip.map(|ip| SocketAddr::new(ip, LIFX_PORT)),
        }
    }

    pub fn ip(&self) -> Option<IpAddr> {
        self.addr.map(|a| a.ip())
    }
}

/// The bulb's reported state.
#[derive(Debug, Clone, PartialEq)]
pub struct BulbState {
    /// 0 is off, 65535 is fully on.
    pub power: u16,
    pub color: Hsbk,
    pub label: String,
}

/// A device found by [`Client::scan`].
#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    pub mac: Mac,
    pub addr: SocketAddr,
    /// `None` if the device didn't answer a state request (e.g. it isn't a light).
    pub state: Option<BulbState>,
}

/// What to set the bulb to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Target {
    On(Hsbk),
    Off,
}

/// What a request waits for.
#[derive(Debug, Clone, Copy)]
enum Expect {
    /// An `Acknowledgement` (request sent with `ack_required`).
    Ack,
    /// A `LightState` (request sent with `res_required`).
    LightState,
}

impl Expect {
    fn matches(self, msg: &Message) -> bool {
        matches!(
            (self, msg),
            (Expect::Ack, Message::Acknowledgement { .. })
                | (Expect::LightState, Message::LightState { .. })
        )
    }
}

/// Bright neutral white, used by [`Client::flash`].
const FLASH_WHITE: Hsbk = Hsbk {
    hue_deg: 0.0,
    sat: 0.0,
    bri: 1.0,
    kelvin: 4000,
};

pub struct Client {
    socket: UdpSocket,
    /// Non-zero, so bulbs reply by unicast to us rather than broadcasting.
    source: u32,
    sequence: u8,
    opts: ClientOptions,
}

impl Client {
    pub fn new(opts: ClientOptions) -> Result<Client, Error> {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).map_err(io_err)?;
        socket.set_broadcast(true).map_err(io_err)?;
        Ok(Client {
            socket,
            source: random_source(),
            sequence: 0,
            opts,
        })
    }

    pub fn options(&self) -> ClientOptions {
        self.opts
    }

    /// Read the bulb's power, colour and label.
    pub fn get_state(&mut self, bulb: &mut Bulb) -> Result<BulbState, Error> {
        self.with_refind(bulb, |client, addr, mac| client.get_state_at(addr, mac))
    }

    /// Set the bulb to `target`, fading over `fade_ms`.
    ///
    /// If the bulb is off, the colour is set instantly *before* powering on,
    /// so it doesn't briefly show its old colour.
    pub fn set(&mut self, bulb: &mut Bulb, target: Target, fade_ms: u32) -> Result<(), Error> {
        self.with_refind(bulb, |client, addr, mac| match target {
            Target::Off => client.ack(addr, mac, protocol::set_power(false, fade_ms)),
            Target::On(color) => {
                let power = client.get_state_at(addr, mac)?.power;
                if power == 0 {
                    client.ack(addr, mac, protocol::set_color(color, 0))?;
                    client.ack(addr, mac, protocol::set_power(true, fade_ms))
                } else {
                    client.ack(addr, mac, protocol::set_color(color, fade_ms))?;
                    if power != u16::MAX {
                        client.ack(addr, mac, protocol::set_power(true, fade_ms))?;
                    }
                    Ok(())
                }
            }
        })
    }

    /// Show bright white for about a second, then restore the previous
    /// colour and power, so you can see which bulb this is.
    pub fn flash(&mut self, bulb: &mut Bulb) -> Result<(), Error> {
        // Read the state *outside* the re-findable operation: if a lost ack
        // makes `with_refind` re-run the closure, it must restore the
        // original state, not the white it just set.
        let before = self.get_state(bulb)?;
        self.with_refind(bulb, |client, addr, mac| {
            client.ack(addr, mac, protocol::set_color(FLASH_WHITE, 0))?;
            client.ack(addr, mac, protocol::set_power(true, 0))?;
            std::thread::sleep(Duration::from_secs(1));
            client.ack(addr, mac, protocol::set_color(before.color, 0))?;
            client.ack(addr, mac, protocol::set_power(before.power != 0, 0))
        })
    }

    /// Ask a single address for its state, learning its MAC from the reply.
    /// Used by `setup --ip`, which has no MAC yet.
    pub fn probe(&mut self, ip: IpAddr) -> Result<Device, Error> {
        let addr = SocketAddr::new(ip, LIFX_PORT);
        let (mac, state) =
            self.request_from(addr, None, protocol::light_get(), Expect::LightState)?;
        Ok(Device {
            mac,
            addr,
            state: Some(light_state(state)?),
        })
    }

    /// Broadcast for every LIFX device on the network, then read each one's
    /// state. Sorted by IP.
    pub fn scan(&mut self) -> Result<Vec<Device>, Error> {
        let found = self.discover(None)?;
        let mut devices = Vec::with_capacity(found.len());
        for (mac, addr) in found {
            let state = match self.get_state_at(addr, mac) {
                Ok(s) => Some(s),
                Err(e) => {
                    debug!("{mac} at {addr} didn't report state: {e}");
                    None
                }
            };
            devices.push(Device { mac, addr, state });
        }
        devices.sort_by_key(|d| d.addr.ip());
        Ok(devices)
    }

    /// Broadcast for one device by MAC; returns as soon as it answers.
    pub fn find_by_mac(&mut self, mac: Mac) -> Result<Option<SocketAddr>, Error> {
        Ok(self.discover(Some(mac))?.into_iter().next().map(|(_, a)| a))
    }

    /// Run `op` against the bulb's current address. If the bulb has no
    /// address yet, or `op` finds it unreachable, look the bulb up by MAC
    /// once and (if found) retry against the new address.
    fn with_refind<T>(
        &mut self,
        bulb: &mut Bulb,
        op: impl Fn(&mut Client, SocketAddr, Mac) -> Result<T, Error>,
    ) -> Result<T, Error> {
        if let Some(addr) = bulb.addr {
            match op(self, addr, bulb.mac) {
                Err(Error::Unreachable(e)) => {
                    info!(
                        "{} not answering at {addr} ({e}); searching by MAC",
                        bulb.mac
                    )
                }
                other => return other,
            }
        }
        let Some(found) = self.find_by_mac(bulb.mac)? else {
            return Err(Error::Unreachable(format!(
                "no bulb with MAC {} found on the network",
                bulb.mac
            )));
        };
        if bulb.addr != Some(found) {
            let was = bulb.addr.map_or("unknown".to_string(), |a| a.to_string());
            info!("found {} at {found} (was {was})", bulb.mac);
            bulb.addr = Some(found);
        }
        op(self, found, bulb.mac)
    }

    fn get_state_at(&mut self, addr: SocketAddr, mac: Mac) -> Result<BulbState, Error> {
        let (_, msg) =
            self.request_from(addr, Some(mac), protocol::light_get(), Expect::LightState)?;
        light_state(msg)
    }

    fn ack(&mut self, addr: SocketAddr, mac: Mac, msg: Message) -> Result<(), Error> {
        self.request_from(addr, Some(mac), msg, Expect::Ack)
            .map(|_| ())
    }

    /// Send `msg` to `addr`, resending on timeout, until a reply matching
    /// our source, this request's sequence and `expect` arrives. Returns the
    /// replying device's MAC and the reply.
    fn request_from(
        &mut self,
        addr: SocketAddr,
        target: Option<Mac>,
        msg: Message,
        expect: Expect,
    ) -> Result<(Mac, Message), Error> {
        self.sequence = self.sequence.wrapping_add(1);
        let seq = self.sequence;
        let packet = protocol::encode(
            msg,
            target,
            self.source,
            seq,
            matches!(expect, Expect::Ack),
            matches!(expect, Expect::LightState),
        )?;
        for attempt in 0..=self.opts.retries {
            if attempt > 0 {
                debug!("retry {attempt} of {:?} seq {seq} to {addr}", expect);
            }
            if let Err(e) = self.socket.send_to(&packet, addr) {
                // macOS reports e.g. EHOSTDOWN for a host that has gone away.
                // Count it as a missed reply, so callers fall back to discovery.
                debug!("send to {addr} failed: {e}");
                std::thread::sleep(self.opts.timeout);
                continue;
            }
            let deadline = Instant::now() + self.opts.timeout;
            while let Some((from, info, reply)) = self.recv_until(deadline)? {
                if info.source == self.source && info.sequence == seq && expect.matches(&reply) {
                    debug!("{:?} seq {seq} answered by {from}", expect);
                    return Ok((info.target, reply));
                }
                debug!(
                    "ignoring unrelated packet from {from}: seq {}",
                    info.sequence
                );
            }
        }
        Err(Error::Unreachable(format!(
            "no reply from {addr} after {} attempts",
            self.opts.retries + 1
        )))
    }

    /// Broadcast `GetService` and collect UDP-service replies for
    /// `scan_time`, de-duplicated by MAC. With `only`, stop at that MAC.
    /// The broadcast is sent three times across the window, since UDP is lossy.
    fn discover(&mut self, only: Option<Mac>) -> Result<Vec<(Mac, SocketAddr)>, Error> {
        self.sequence = self.sequence.wrapping_add(1);
        let seq = self.sequence;
        let packet =
            protocol::encode(protocol::get_service(), None, self.source, seq, false, true)?;
        let broadcast = SocketAddr::from((Ipv4Addr::BROADCAST, LIFX_PORT));
        let mut seen = HashSet::new();
        let mut found = Vec::new();
        let sends = 3;
        let slice = self.opts.scan_time / sends;
        for _ in 0..sends {
            // As in `request_from`, a failed send (no network, or Local
            // Network permission denied) means "nothing found", so callers
            // report Unreachable rather than a generic I/O error.
            if let Err(e) = self.socket.send_to(&packet, broadcast) {
                debug!("broadcast failed: {e}");
                std::thread::sleep(slice);
                continue;
            }
            let deadline = Instant::now() + slice;
            while let Some((from, info, reply)) = self.recv_until(deadline)? {
                let Message::StateService { service, port } = reply else {
                    continue;
                };
                if info.source != self.source
                    || !matches!(service, Service::UDP)
                    || port == 0
                    || !seen.insert(info.target)
                {
                    continue;
                }
                let Ok(port) = u16::try_from(port) else {
                    continue;
                };
                let addr = SocketAddr::new(from.ip(), port);
                debug!("discovered {} at {addr}", info.target);
                found.push((info.target, addr));
                if only == Some(info.target) {
                    return Ok(found.split_off(found.len() - 1));
                }
            }
        }
        if only.is_some() {
            found.clear();
        }
        Ok(found)
    }

    /// Receive the next decodable packet before `deadline`; `None` on timeout.
    fn recv_until(
        &mut self,
        deadline: Instant,
    ) -> Result<Option<(SocketAddr, protocol::FrameInfo, Message)>, Error> {
        let mut buf = [0u8; 1024];
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            // A zero read timeout is an error, not "don't block".
            if remaining < Duration::from_millis(1) {
                return Ok(None);
            }
            self.socket
                .set_read_timeout(Some(remaining))
                .map_err(io_err)?;
            match self.socket.recv_from(&mut buf) {
                Ok((n, from)) => {
                    if let Some((info, msg)) = protocol::decode(&buf[..n]) {
                        return Ok(Some((from, info, msg)));
                    }
                    debug!("ignoring undecodable {n}-byte packet from {from}");
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    return Ok(None);
                }
                // e.g. queued ICMP-triggered errors: keep waiting until the
                // deadline (briefly pausing so repeated errors don't spin).
                Err(e) => {
                    debug!("recv error: {e}");
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
    }
}

fn light_state(msg: Message) -> Result<BulbState, Error> {
    match msg {
        Message::LightState {
            color,
            power,
            label,
            ..
        } => Ok(BulbState {
            power,
            color: color.into(),
            label: protocol::label_text(&label),
        }),
        // Can't happen: `request_from` only returns messages matching `Expect`.
        other => Err(Error::Protocol(format!(
            "expected LightState, got {other:?}"
        ))),
    }
}

/// A random non-zero source id, without pulling in a `rand` dependency.
fn random_source() -> u32 {
    let mut h = RandomState::new().build_hasher();
    h.write_u32(std::process::id());
    (h.finish() as u32).max(2)
}

fn io_err(e: std::io::Error) -> Error {
    Error::Io(e.to_string())
}

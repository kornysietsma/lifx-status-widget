//! The worker thread: owns the UDP client, polls the bulb, applies status
//! changes, and notices config file edits. It talks to the main thread only
//! through [`Update`]s, so the event loop never blocks on the network.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, SystemTime};

use lifx_status::config::StatusDef;
use lifx_status::{
    Bulb, BulbState, Client, ClientOptions, Config, Error, Matched, StatusRef, Target, match_state,
};
use log::{info, warn};

use crate::icon::WidgetState;

/// Requests from the main thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Set(StatusRef),
    Refresh,
}

/// Messages to the main thread.
#[derive(Debug, Clone, PartialEq)]
pub enum Update {
    State(WidgetState),
    /// The config was (re)loaded: rebuild the menu. `error` means the file
    /// is broken and the previous (or default) settings are still in use.
    Config {
        statuses: Vec<StatusDef>,
        error: bool,
    },
}

/// What the widget should show, given the result of reading the bulb.
pub fn next_state(result: Result<BulbState, Error>, config: &Config) -> WidgetState {
    match result {
        Ok(s) => match match_state(s.power, &s.color, &config.statuses) {
            Matched::Known(StatusRef::Off) => WidgetState::Off,
            Matched::Known(StatusRef::Configured(i)) => WidgetState::Lit {
                status: Some(i),
                color: s.color,
            },
            Matched::Custom => WidgetState::Lit {
                status: None,
                color: s.color,
            },
        },
        Err(_) => WidgetState::Unreachable,
    }
}

/// What to show straight after a click, before the bulb confirms it.
pub fn optimistic(status: StatusRef, statuses: &[StatusDef]) -> WidgetState {
    match status {
        StatusRef::Configured(i) => match statuses.get(i) {
            Some(def) => WidgetState::Lit {
                status: Some(i),
                color: def.hsbk(),
            },
            None => WidgetState::Starting,
        },
        StatusRef::Off => WidgetState::Off,
    }
}

/// Tracks the config file's modification time. `None` means "no file".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConfigWatch {
    last: Option<SystemTime>,
}

impl ConfigWatch {
    pub fn new(mtime: Option<SystemTime>) -> Self {
        ConfigWatch { last: mtime }
    }

    /// True (once) when `mtime` differs from the last one seen, including
    /// the file appearing or disappearing.
    pub fn changed(&mut self, mtime: Option<SystemTime>) -> bool {
        let changed = mtime != self.last;
        self.last = mtime;
        changed
    }
}

fn mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Everything the worker loop owns.
struct Worker {
    path: PathBuf,
    watch: ConfigWatch,
    config: Config,
    config_error: bool,
    client: Option<Client>,
    bulb: Option<Bulb>,
}

impl Worker {
    fn new(path: PathBuf) -> Worker {
        let watch = ConfigWatch::new(mtime(&path));
        let (config, config_error) = match Config::load(&path) {
            Ok(c) => (c, false),
            Err(e) => {
                warn!("{e}; using defaults");
                (Config::default(), true)
            }
        };
        let mut w = Worker {
            path,
            watch,
            config: Config::default(),
            config_error,
            client: None,
            bulb: None,
        };
        w.apply_config(config);
        w
    }

    /// Switch to `config`, keeping the client and any re-found bulb address
    /// where nothing relevant changed.
    fn apply_config(&mut self, config: Config) {
        let new_bulb = config.bulb.as_ref().map(|b| Bulb::new(b.mac, b.ip));
        let old_bulb = self.config.bulb.as_ref().map(|b| Bulb::new(b.mac, b.ip));
        if new_bulb != old_bulb || self.bulb.is_none() {
            self.bulb = new_bulb;
        }
        let opts = ClientOptions::from(&config.behaviour);
        if self.client.as_ref().map(Client::options) != Some(opts) {
            self.client = match Client::new(opts) {
                Ok(c) => Some(c),
                Err(e) => {
                    warn!("can't open UDP socket: {e}");
                    None
                }
            };
        }
        self.config = config;
    }

    /// Reload the config if the file changed. A broken file keeps the
    /// current settings (so a typo doesn't lose the bulb) and flags the error.
    /// Returns true if the menu needs rebuilding.
    fn reload_if_changed(&mut self) -> bool {
        if !self.watch.changed(mtime(&self.path)) {
            return false;
        }
        match Config::load(&self.path) {
            Ok(config) => {
                info!("config reloaded from {}", self.path.display());
                self.config_error = false;
                self.apply_config(config);
            }
            Err(e) => {
                warn!("{e}; keeping previous settings");
                self.config_error = true;
            }
        }
        true
    }

    fn config_update(&self) -> Update {
        Update::Config {
            statuses: self.config.statuses.clone(),
            error: self.config_error,
        }
    }

    fn poll(&mut self) -> WidgetState {
        let (Some(client), Some(bulb)) = (self.client.as_mut(), self.bulb.as_mut()) else {
            return if self.bulb.is_none() {
                WidgetState::NotSetUp
            } else {
                WidgetState::Unreachable
            };
        };
        let result = client.get_state(bulb);
        if let Err(e) = &result {
            info!("poll failed: {e}");
        }
        next_state(result, &self.config)
    }

    fn set(&mut self, status: StatusRef) {
        let (Some(client), Some(bulb)) = (self.client.as_mut(), self.bulb.as_mut()) else {
            warn!(
                "can't set {}: no bulb configured",
                self.config.status_name(status)
            );
            return;
        };
        let target = match (status, self.config.status_def(status)) {
            (StatusRef::Off, _) => Target::Off,
            (StatusRef::Configured(_), Some(def)) => Target::On(def.hsbk()),
            // A stale menu index: ignore it rather than guess (or turn off).
            (StatusRef::Configured(i), None) => {
                warn!("ignoring click on status #{i}: not in the current config");
                return;
            }
        };
        info!("setting {}", self.config.status_name(status));
        if let Err(e) = client.set(bulb, target, self.config.behaviour.fade_ms) {
            warn!("setting {} failed: {e}", self.config.status_name(status));
        }
    }
}

/// The worker thread's body. Returns when the main thread drops its sender.
pub fn run(path: PathBuf, rx: Receiver<Command>, send: impl Fn(Update)) {
    let mut w = Worker::new(path);
    send(w.config_update());
    send(Update::State(w.poll()));
    loop {
        let wait = Duration::from_secs(w.config.behaviour.poll_interval_secs);
        let command = match rx.recv_timeout(wait) {
            Ok(c) => Some(c),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        // Apply a click *before* reloading: the menu's status indices refer
        // to the config it was built from, not to a just-edited file.
        if let Some(Command::Set(status)) = command {
            w.set(status);
            // The bulb reports its *current* colour, so reading back mid-fade
            // gives an in-between colour that matches no status (shown as
            // Custom until the next poll). Wait for the fade to finish.
            std::thread::sleep(Duration::from_millis(
                u64::from(w.config.behaviour.fade_ms) + 150,
            ));
        }
        if w.reload_if_changed() {
            send(w.config_update());
        }
        send(Update::State(w.poll()));
    }
}

#[cfg(test)]
mod tests {
    use lifx_status::Hsbk;

    use super::*;

    fn state(power: u16, hue_deg: f32) -> BulbState {
        BulbState {
            power,
            color: Hsbk {
                hue_deg,
                sat: 1.0,
                bri: 0.5,
                kelvin: 3500,
            },
            label: "Office".into(),
        }
    }

    #[test]
    fn next_state_maps_bulb_readings() {
        let c = Config::default();
        assert_eq!(
            next_state(Ok(state(65535, 36.0)), &c),
            WidgetState::Lit {
                status: Some(1),
                color: state(0, 36.0).color
            }
        );
        assert_eq!(
            next_state(Ok(state(65535, 200.0)), &c),
            WidgetState::Lit {
                status: None,
                color: state(0, 200.0).color
            }
        );
        assert_eq!(next_state(Ok(state(0, 36.0)), &c), WidgetState::Off);
    }

    #[test]
    fn next_state_errors_are_unreachable() {
        let c = Config::default();
        for e in [
            Error::Unreachable("x".into()),
            Error::Io("x".into()),
            Error::Protocol("x".into()),
        ] {
            assert_eq!(next_state(Err(e), &c), WidgetState::Unreachable);
        }
    }

    #[test]
    fn optimistic_states() {
        let s = Config::default().statuses;
        assert_eq!(
            optimistic(StatusRef::Configured(0), &s),
            WidgetState::Lit {
                status: Some(0),
                color: s[0].hsbk()
            }
        );
        assert_eq!(optimistic(StatusRef::Off, &s), WidgetState::Off);
        assert_eq!(
            optimistic(StatusRef::Configured(99), &s),
            WidgetState::Starting
        );
    }

    #[test]
    fn config_watch_fires_once_per_change() {
        let t0 = SystemTime::UNIX_EPOCH;
        let t1 = t0 + Duration::from_secs(1);
        let mut w = ConfigWatch::new(Some(t0));
        assert!(!w.changed(Some(t0)));
        assert!(w.changed(Some(t1)));
        assert!(!w.changed(Some(t1)));
        assert!(w.changed(None), "file deleted");
        assert!(!w.changed(None));
        assert!(w.changed(Some(t1)), "file reappeared");
    }

    #[test]
    fn broken_config_reload_keeps_bulb_and_flags_error() {
        let dir = std::env::temp_dir().join(format!("lifx-widget-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "[bulb]\nmac = \"d073d55bc38d\"\nip = \"192.0.2.1\"\n",
        )
        .unwrap();

        let mut w = Worker::new(path.clone());
        assert!(!w.config_error);
        let bulb = w.bulb;
        assert!(bulb.is_some());

        std::fs::write(&path, "[bulb\nbroken").unwrap();
        // Force the watch to see a change even if the mtime granularity hides it.
        w.watch = ConfigWatch::new(None);
        assert!(w.reload_if_changed());
        assert!(w.config_error);
        assert_eq!(w.bulb, bulb, "bulb kept through a broken edit");
        assert!(matches!(
            w.config_update(),
            Update::Config { error: true, .. }
        ));

        std::fs::write(
            &path,
            "[bulb]\nmac = \"d073d55bc38d\"\nip = \"192.0.2.2\"\n",
        )
        .unwrap();
        w.watch = ConfigWatch::new(None);
        assert!(w.reload_if_changed());
        assert!(!w.config_error);
        assert_eq!(w.bulb.unwrap().ip(), Some("192.0.2.2".parse().unwrap()));

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_bulb_polls_as_not_set_up() {
        let dir = std::env::temp_dir().join(format!("lifx-widget-test-ns-{}", std::process::id()));
        let mut w = Worker::new(dir.join("missing.toml"));
        assert_eq!(w.poll(), WidgetState::NotSetUp);
    }
}

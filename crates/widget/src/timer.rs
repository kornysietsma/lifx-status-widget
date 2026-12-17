//! Timed statuses: what the bulb is set to, what to go back to, and when.
//!
//! Pure bookkeeping: no bulb I/O, and the current time is always passed in.
//! Statuses are held by *name*, since menu indices change when the config is
//! edited (and mean nothing across a restart).

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use lifx_status::status::colors_match;
use lifx_status::{Config, StatusRef};
use serde::{Deserialize, Serialize};

use crate::icon::WidgetState;

/// What the menu needs to know. The default means "nothing to show".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TimerInfo {
    /// When the current status ends, if it's timed.
    pub until: Option<SystemTime>,
    /// What it goes back to. Set whenever the current status *could* be timed.
    pub revert: Option<StatusRef>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Timer {
    /// Last known status; `None` for Custom, or before the first reading.
    current: Option<String>,
    /// The last untimed status before `current`.
    back: Option<String>,
    until: Option<SystemTime>,
}

/// The saved form of a running timer.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    status: String,
    revert_to: String,
    until_unix_secs: u64,
}

impl Timer {
    /// The user picked `status`: start its default timer, if it has one.
    pub fn select(&mut self, status: StatusRef, config: &Config, now: SystemTime) {
        let name = config.status_name(status);
        if self.current.as_deref() != Some(name) {
            self.move_to(Some(name.to_string()));
        }
        self.until = None;
        if let Some(mins) = config.status_def(status).and_then(|d| d.duration_mins) {
            self.end_in(Some(mins), config, now);
        }
    }

    /// End the current status `mins` from now, or never. Ignored if there's
    /// nothing to go back to.
    pub fn end_in(&mut self, mins: Option<u32>, config: &Config, now: SystemTime) {
        self.until = None;
        if let (Some(mins), Some(revert)) = (mins, self.revert(config)) {
            self.back = Some(config.status_name(revert).to_string());
            self.until = Some(end_time(now, mins));
        }
    }

    /// Make a running timer due immediately.
    pub fn end_now(&mut self, now: SystemTime) {
        if self.until.is_some() {
            self.until = Some(now);
        }
    }

    /// Compare a bulb reading with what we expect. If something else (phone
    /// app, CLI) changed the bulb, that wins and the timer is dropped.
    /// An unreachable bulb tells us nothing, so the timer keeps running.
    pub fn observe(&mut self, state: &mut WidgetState, config: &Config) {
        let expected = self.current.as_deref().and_then(|n| config.find_status(n));
        let seen = match state {
            WidgetState::Starting | WidgetState::Unreachable | WidgetState::NotSetUp => return,
            WidgetState::Off => Some(StatusRef::Off),
            WidgetState::Lit { status, color } => {
                // Statuses may share a colour: prefer the one we set over the
                // first in the list that matches.
                if let Some(StatusRef::Configured(i)) = expected
                    && colors_match(&config.statuses[i].hsbk(), color)
                {
                    *status = Some(i);
                }
                status.map(StatusRef::Configured)
            }
        };
        if seen.is_none() || seen != expected {
            self.move_to(seen.map(|s| config.status_name(s).to_string()));
        }
    }

    /// The status to set now, if the timer has run out.
    pub fn due(&self, config: &Config, now: SystemTime) -> Option<StatusRef> {
        self.until
            .filter(|t| *t <= now)
            .and_then(|_| self.revert(config))
    }

    /// The bulb has been set back.
    pub fn reverted(&mut self, to: StatusRef, config: &Config) {
        self.move_to(Some(config.status_name(to).to_string()));
    }

    /// How long to sleep: until the next poll, or the end time if sooner. An
    /// overdue timer (the bulb didn't answer) waits for the next poll.
    pub fn wait(&self, poll: Duration, now: SystemTime) -> Duration {
        self.until
            .and_then(|t| t.duration_since(now).ok())
            .filter(|d| !d.is_zero())
            .map_or(poll, |d| d.min(poll))
    }

    pub fn info(&self, config: &Config) -> TimerInfo {
        TimerInfo {
            until: self.until,
            revert: self.revert(config),
        }
    }

    /// What the current status would go back to: the last untimed status, or
    /// the first in the config if that's unknown or no longer exists.
    fn revert(&self, config: &Config) -> Option<StatusRef> {
        let current = config.find_status(self.current.as_deref()?);
        self.back
            .as_deref()
            .and_then(|n| config.find_status(n))
            .or(Some(StatusRef::Configured(0)))
            .filter(|r| Some(*r) != current)
    }

    fn move_to(&mut self, new: Option<String>) {
        // Leaving a timed status keeps `back`: it isn't somewhere to return to.
        if self.until.take().is_none() && self.current.is_some() {
            self.back = self.current.take();
        }
        if self.back == new {
            self.back = None;
        }
        self.current = new;
    }

    /// Restore a running timer saved by [`Timer::save`]. No file: no timer.
    pub fn load(path: &Path) -> Result<Timer> {
        if !path.exists() {
            return Ok(Timer::default());
        }
        let text = std::fs::read_to_string(path).context("reading saved timer")?;
        let s: Saved = toml::from_str(&text).context("parsing saved timer")?;
        let until = UNIX_EPOCH
            .checked_add(Duration::from_secs(s.until_unix_secs))
            .context("saved end time out of range")?;
        Ok(Timer {
            current: Some(s.status),
            back: Some(s.revert_to),
            until: Some(until),
        })
    }

    /// Save a running timer so it survives a restart; otherwise remove the file.
    pub fn save(&self, path: &Path) -> Result<()> {
        let (Some(status), Some(revert_to), Some(until)) = (&self.current, &self.back, self.until)
        else {
            return match std::fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    Err(e).context("removing saved timer")
                }
                _ => Ok(()),
            };
        };
        let text = toml::to_string(&Saved {
            status: status.clone(),
            revert_to: revert_to.clone(),
            until_unix_secs: until.duration_since(UNIX_EPOCH)?.as_secs(),
        })?;
        std::fs::write(path, text).context("writing saved timer")
    }
}

/// `mins` from now, to the nearest whole minute, so the time shown in the
/// menu is exactly when it happens.
fn end_time(now: SystemTime, mins: u32) -> SystemTime {
    let secs = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() + u64::from(mins) * 60;
    UNIX_EPOCH + Duration::from_secs((secs + 30) / 60 * 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORKING: StatusRef = StatusRef::Configured(0);
    const MEETING: StatusRef = StatusRef::Configured(1); // 60 minutes
    const CHAT: StatusRef = StatusRef::Configured(2);
    const CASUAL: StatusRef = StatusRef::Configured(3);

    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    fn reading(s: StatusRef, c: &Config) -> WidgetState {
        crate::worker::optimistic(s, &c.statuses)
    }

    /// A timer that has seen the bulb showing `s`.
    fn showing(s: StatusRef, c: &Config) -> Timer {
        let mut t = Timer::default();
        t.observe(&mut reading(s, c), c);
        t
    }

    #[test]
    fn timed_status_reverts_to_the_previous_one() {
        let c = Config::default();
        for before in [CHAT, StatusRef::Off] {
            let mut t = showing(before, &c);
            t.select(MEETING, &c, at(0));
            assert_eq!(t.info(&c).until, Some(at(3600)));
            assert_eq!(t.due(&c, at(3599)), None);
            assert_eq!(t.due(&c, at(3600)), Some(before));
            t.reverted(before, &c);
            assert_eq!(t.info(&c).until, None);
            assert_eq!(t.due(&c, at(9999)), None);
        }
    }

    #[test]
    fn consecutive_timed_statuses_revert_to_the_last_untimed_one() {
        let mut c = Config::default();
        c.statuses[2].duration_mins = Some(30);
        let mut t = showing(CASUAL, &c);
        t.select(MEETING, &c, at(0));
        t.select(CHAT, &c, at(600));
        assert_eq!(t.due(&c, at(600 + 1800)), Some(CASUAL));
    }

    #[test]
    fn reselecting_restarts_the_timer() {
        let c = Config::default();
        let mut t = showing(CHAT, &c);
        t.select(MEETING, &c, at(0));
        t.select(MEETING, &c, at(600));
        assert_eq!(t.info(&c).until, Some(at(4200)));
        assert_eq!(t.info(&c).revert, Some(CHAT));
    }

    #[test]
    fn untimed_status_stays_until_given_an_end() {
        let c = Config::default();
        let mut t = showing(CHAT, &c);
        t.select(CASUAL, &c, at(0));
        assert_eq!(t.info(&c).until, None);
        t.end_in(Some(15), &c, at(0));
        assert_eq!(t.due(&c, at(900)), Some(CHAT));
        t.end_in(None, &c, at(0));
        assert_eq!(t.due(&c, at(900)), None);
    }

    #[test]
    fn end_now_only_affects_a_running_timer() {
        let c = Config::default();
        let mut t = showing(CHAT, &c);
        t.end_now(at(5));
        assert_eq!(t.due(&c, at(5)), None);
        t.select(MEETING, &c, at(0));
        t.end_now(at(5));
        assert_eq!(t.due(&c, at(5)), Some(CHAT));
    }

    #[test]
    fn external_change_cancels_but_unreachable_does_not() {
        let c = Config::default();
        let mut t = showing(WORKING, &c);
        t.select(MEETING, &c, at(0));
        t.observe(&mut WidgetState::Unreachable, &c);
        t.observe(&mut reading(MEETING, &c), &c);
        assert_eq!(t.due(&c, at(3600)), Some(WORKING));
        t.observe(&mut reading(CHAT, &c), &c);
        assert_eq!(t.info(&c).until, None);
        assert_eq!(t.info(&c).revert, Some(WORKING));
    }

    #[test]
    fn unknown_previous_status_falls_back_to_the_first() {
        let c = Config::default();
        assert_eq!(showing(MEETING, &c).info(&c).revert, Some(WORKING));
        assert_eq!(showing(WORKING, &c).info(&c).revert, None);
        assert_eq!(Timer::default().info(&c), TimerInfo::default());
    }

    #[test]
    fn statuses_sharing_a_colour_keep_their_timer() {
        let mut c = Config::default();
        c.statuses[2].hue = c.statuses[1].hue;
        c.statuses[2].duration_mins = Some(30);
        let mut t = showing(WORKING, &c);
        t.select(CHAT, &c, at(0));
        let mut state = reading(MEETING, &c);
        t.observe(&mut state, &c);
        assert!(matches!(
            state,
            WidgetState::Lit {
                status: Some(2),
                ..
            }
        ));
        assert_eq!(t.due(&c, at(1800)), Some(WORKING));
    }

    #[test]
    fn end_times_are_whole_minutes() {
        assert_eq!(end_time(at(29), 1), at(60));
        assert_eq!(end_time(at(30), 1), at(120));
    }

    #[test]
    fn wait_is_the_sooner_of_poll_and_end() {
        let c = Config::default();
        let poll = Duration::from_secs(30);
        let mut t = showing(WORKING, &c);
        assert_eq!(t.wait(poll, at(0)), poll);
        t.select(MEETING, &c, at(0));
        assert_eq!(t.wait(poll, at(0)), poll);
        assert_eq!(t.wait(poll, at(3590)), Duration::from_secs(10));
        assert_eq!(t.wait(poll, at(3600)), poll, "overdue: don't spin");
        assert_eq!(t.wait(poll, at(3700)), poll);
    }

    #[test]
    fn running_timer_survives_a_restart() {
        let c = Config::default();
        let path =
            std::env::temp_dir().join(format!("lifx-widget-timer-{}.toml", std::process::id()));
        let mut t = showing(CHAT, &c);
        t.select(MEETING, &c, at(0));
        t.save(&path).unwrap();
        assert_eq!(Timer::load(&path).unwrap(), t);
        t.end_in(None, &c, at(0));
        t.save(&path).unwrap();
        assert!(!path.exists());
        assert_eq!(Timer::load(&path).unwrap(), Timer::default());
    }
}

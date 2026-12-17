//! The tray menu: a pure model (`model`, tested) plus a thin `render` that
//! turns it into `tray_icon::menu` items.
//!
//! `render` can't be unit-tested: muda panics if a `Menu` is created off the
//! main thread, and `cargo test` runs tests on worker threads. So every
//! decision belongs in `model`; `render` only constructs items.

use std::time::SystemTime;

use anyhow::{Context, Result};
use chrono::{DateTime, Local};
use lifx_status::StatusRef;
use lifx_status::color::display_rgb;
use lifx_status::config::StatusDef;
use tray_icon::menu::{Icon, IconMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};

use crate::icon::{BulbStyle, Dot, WidgetState, icon_for, render_bulb, render_dot};
use crate::timer::TimerInfo;
use crate::worker::optimistic;

/// Menu dots render at 18pt (muda's fixed menu-icon height) at @2x.
const DOT_PX: u32 = 36;

pub const REFRESH_ID: &str = "refresh";
pub const QUIT_ID: &str = "quit";
const STATUS_PREFIX: &str = "status:";
const OFF_ID: &str = "status:off";
const END_NOW_ID: &str = "end:now";
const END_NEVER_ID: &str = "end:never";
const END_PREFIX: &str = "end:";

/// Choices in the end-time submenu. Relative, because the menu can't be
/// refreshed as it opens, so clock times here would go stale.
const END_CHOICES: [(u32, &str); 5] = [
    (15, "15 minutes from now"),
    (30, "30 minutes from now"),
    (45, "45 minutes from now"),
    (60, "1 hour from now"),
    (120, "2 hours from now"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// Disabled informational text.
    Header(String),
    Separator,
    /// A status to pick, with its dot (ticked when current).
    Status {
        id: String,
        label: String,
        dot: Dot,
        checked: bool,
    },
    /// Go back to the previous status now, with a bulb in its colour.
    EndNow {
        label: String,
        bulb: BulbStyle,
    },
    /// A submenu of (id, label) choices.
    Submenu {
        label: &'static str,
        items: Vec<(String, &'static str)>,
    },
    /// A plain clickable item.
    Action {
        id: &'static str,
        label: &'static str,
    },
}

/// What a menu click means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Click {
    Status(StatusRef),
    /// End the current status this many minutes from now, or never.
    EndIn(Option<u32>),
    EndNow,
    Refresh,
    Quit,
}

/// Decode a clicked item's id.
pub fn click_for(id: &str) -> Option<Click> {
    match id {
        REFRESH_ID => Some(Click::Refresh),
        QUIT_ID => Some(Click::Quit),
        OFF_ID => Some(Click::Status(StatusRef::Off)),
        END_NOW_ID => Some(Click::EndNow),
        END_NEVER_ID => Some(Click::EndIn(None)),
        _ => {
            if let Some(mins) = id.strip_prefix(END_PREFIX) {
                return mins.parse().ok().map(|m| Click::EndIn(Some(m)));
            }
            id.strip_prefix(STATUS_PREFIX)?
                .parse()
                .ok()
                .map(|i| Click::Status(StatusRef::Configured(i)))
        }
    }
}

/// Build the menu rows for the current state. `config_error` is shown as an
/// extra header when the config file is broken (previous or default settings are in use).
pub fn model(
    state: &WidgetState,
    statuses: &[StatusDef],
    config_error: bool,
    timer: &TimerInfo,
) -> Vec<Row> {
    let current = current_status(state, statuses);
    let mut header = match state {
        WidgetState::Starting => "Status: checking…".to_string(),
        WidgetState::Lit { .. } => match current {
            Some(StatusRef::Configured(i)) => format!("Status: {}", statuses[i].name),
            _ => "Status: Custom".to_string(),
        },
        WidgetState::Off => "Status: Off".to_string(),
        WidgetState::Unreachable => "Bulb unreachable".to_string(),
        WidgetState::NotSetUp => "Not set up: run `lifx-status setup`".to_string(),
    };

    let until = end_time(state, statuses, timer);
    if let Some(t) = until {
        header = format!("{header} until {}", clock(t));
    }

    let mut rows = vec![Row::Header(header)];
    if config_error {
        rows.push(Row::Header("⚠ Config error (see log)".into()));
    }
    if current.is_some() {
        rows.extend(timer_rows(until.is_some(), timer.revert, statuses));
    }
    rows.push(Row::Separator);
    for (i, s) in statuses.iter().enumerate() {
        rows.push(Row::Status {
            id: format!("{STATUS_PREFIX}{i}"),
            label: match s.duration_mins {
                Some(m) => format!("{} ({})", s.name, duration(m)),
                None => s.name.clone(),
            },
            dot: Dot::Colour(display_rgb(&s.hsbk())),
            checked: current == Some(StatusRef::Configured(i)),
        });
    }
    rows.push(Row::Status {
        id: OFF_ID.into(),
        label: "Off".into(),
        dot: Dot::Hollow,
        checked: current == Some(StatusRef::Off),
    });
    rows.push(Row::Separator);
    rows.push(Row::Action {
        id: REFRESH_ID,
        label: "Refresh now",
    });
    rows.push(Row::Action {
        id: QUIT_ID,
        label: "Quit",
    });
    rows
}

/// When the status on show ends, if it's timed. Nothing when there's no known
/// status (e.g. unreachable): a timer only makes sense next to its status.
pub fn end_time(
    state: &WidgetState,
    statuses: &[StatusDef],
    timer: &TimerInfo,
) -> Option<SystemTime> {
    current_status(state, statuses).and(timer.until)
}

/// The rows for ending the current status, if there's something to go back to.
fn timer_rows(running: bool, revert: Option<StatusRef>, statuses: &[StatusDef]) -> Vec<Row> {
    let (name, revert) = match revert {
        Some(StatusRef::Off) => ("Off", StatusRef::Off),
        Some(StatusRef::Configured(i)) if i < statuses.len() => {
            (statuses[i].name.as_str(), StatusRef::Configured(i))
        }
        _ => return Vec::new(),
    };
    let mut items: Vec<_> = END_CHOICES
        .iter()
        .map(|(m, label)| (format!("{END_PREFIX}{m}"), *label))
        .collect();
    if !running {
        return vec![Row::Submenu {
            label: "Set end time",
            items,
        }];
    }
    items.push((END_NEVER_ID.into(), "No end time"));
    vec![
        Row::EndNow {
            label: format!("Back to {name} now"),
            bulb: icon_for(&optimistic(revert, statuses)),
        },
        Row::Submenu {
            label: "Change end time",
            items,
        },
    ]
}

/// Local time to the minute, e.g. "1:00pm".
fn clock(t: SystemTime) -> String {
    DateTime::<Local>::from(t).format("%-I:%M%P").to_string()
}

/// e.g. "45m", "1h", "1h 15m".
fn duration(mins: u32) -> String {
    match (mins / 60, mins % 60) {
        (0, m) => format!("{m}m"),
        (h, 0) => format!("{h}h"),
        (h, m) => format!("{h}h {m}m"),
    }
}

/// Which status (if any) should be ticked. A `Lit` index that no longer
/// exists (the config changed under us) counts as Custom.
fn current_status(state: &WidgetState, statuses: &[StatusDef]) -> Option<StatusRef> {
    match state {
        WidgetState::Lit {
            status: Some(i), ..
        } if *i < statuses.len() => Some(StatusRef::Configured(*i)),
        WidgetState::Off => Some(StatusRef::Off),
        _ => None,
    }
}

/// The tooltip for the tray icon.
pub fn tooltip(rows: &[Row]) -> String {
    match rows.first() {
        Some(Row::Header(h)) => format!("LIFX: {}", h.trim_start_matches("Status: ")),
        _ => "LIFX".to_string(),
    }
}

/// Build the native menu. Decision-free: see the module docs.
pub fn render(rows: &[Row]) -> Result<Menu> {
    let menu = Menu::new();
    for row in rows {
        match row {
            Row::Header(text) => menu.append(&MenuItem::new(text, false, None))?,
            Row::Separator => menu.append(&PredefinedMenuItem::separator())?,
            Row::Status {
                id,
                label,
                dot,
                checked,
            } => {
                let icon = Icon::from_rgba(render_dot(DOT_PX, *dot, *checked), DOT_PX, DOT_PX)
                    .context("building menu dot")?;
                menu.append(&IconMenuItem::with_id(
                    id.as_str(),
                    label,
                    true,
                    Some(icon),
                    None,
                ))?
            }
            Row::EndNow { label, bulb } => {
                let icon = Icon::from_rgba(render_bulb(DOT_PX, *bulb), DOT_PX, DOT_PX)
                    .context("building menu bulb")?;
                menu.append(&IconMenuItem::with_id(
                    END_NOW_ID,
                    label,
                    true,
                    Some(icon),
                    None,
                ))?
            }
            Row::Submenu { label, items } => {
                let sub = Submenu::new(label, true);
                for (id, label) in items {
                    sub.append(&MenuItem::with_id(id.as_str(), label, true, None))?;
                }
                menu.append(&sub)?
            }
            Row::Action { id, label } => {
                menu.append(&MenuItem::with_id(*id, *label, true, None))?
            }
        }
    }
    Ok(menu)
}

#[cfg(test)]
mod tests {
    use lifx_status::{Config, Hsbk};

    use super::*;

    fn statuses() -> Vec<StatusDef> {
        Config::default().statuses
    }

    fn lit(status: Option<usize>) -> WidgetState {
        WidgetState::Lit {
            status,
            color: Hsbk {
                hue_deg: 36.0,
                sat: 1.0,
                bri: 0.5,
                kelvin: 3500,
            },
        }
    }

    fn header(rows: &[Row]) -> &str {
        match &rows[0] {
            Row::Header(h) => h,
            other => panic!("first row should be a header, got {other:?}"),
        }
    }

    fn checked(rows: &[Row]) -> Vec<&str> {
        rows.iter()
            .filter_map(|r| match r {
                Row::Status {
                    label,
                    checked: true,
                    ..
                } => Some(label.as_str()),
                _ => None,
            })
            .collect()
    }

    fn status_labels(rows: &[Row]) -> Vec<&str> {
        rows.iter()
            .filter_map(|r| match r {
                Row::Status { label, .. } => Some(label.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn headers_for_each_state() {
        let s = statuses();
        for (state, expected) in [
            (WidgetState::Starting, "Status: checking…"),
            (lit(Some(1)), "Status: Meeting"),
            (lit(None), "Status: Custom"),
            (WidgetState::Off, "Status: Off"),
            (WidgetState::Unreachable, "Bulb unreachable"),
            (WidgetState::NotSetUp, "Not set up: run `lifx-status setup`"),
        ] {
            assert_eq!(
                header(&model(&state, &s, false, &TimerInfo::default())),
                expected,
                "{state:?}"
            );
        }
    }

    #[test]
    fn exactly_the_current_status_is_checked() {
        let s = statuses();
        assert_eq!(
            checked(&model(&lit(Some(1)), &s, false, &TimerInfo::default())),
            ["Meeting (1h)"]
        );
        assert_eq!(
            checked(&model(&WidgetState::Off, &s, false, &TimerInfo::default())),
            ["Off"]
        );
        for state in [
            lit(None),
            WidgetState::Starting,
            WidgetState::Unreachable,
            WidgetState::NotSetUp,
        ] {
            assert!(
                checked(&model(&state, &s, false, &TimerInfo::default())).is_empty(),
                "{state:?}"
            );
        }
    }

    #[test]
    fn stale_status_index_is_custom() {
        let s = statuses();
        let rows = model(&lit(Some(99)), &s, false, &TimerInfo::default());
        assert_eq!(header(&rows), "Status: Custom");
        assert!(checked(&rows).is_empty());
    }

    #[test]
    fn statuses_in_config_order_then_off_then_actions() {
        let rows = model(&WidgetState::Off, &statuses(), false, &TimerInfo::default());
        assert_eq!(
            status_labels(&rows),
            [
                "Working",
                "Meeting (1h)",
                "Chat",
                "Casual",
                "Do Not Disturb (1h)",
                "Off"
            ]
        );
        let tail: Vec<_> = rows.iter().rev().take(3).collect();
        assert_eq!(
            tail,
            [
                &Row::Action {
                    id: QUIT_ID,
                    label: "Quit"
                },
                &Row::Action {
                    id: REFRESH_ID,
                    label: "Refresh now"
                },
                &Row::Separator,
            ]
        );
    }

    #[test]
    fn config_error_adds_a_second_header() {
        let rows = model(&WidgetState::Off, &statuses(), true, &TimerInfo::default());
        assert_eq!(rows[1], Row::Header("⚠ Config error (see log)".into()));
        assert_eq!(
            model(&WidgetState::Off, &statuses(), false, &TimerInfo::default())[1],
            Row::Separator
        );
    }

    #[test]
    fn off_has_hollow_dot_and_statuses_their_colour() {
        let rows = model(&WidgetState::Off, &statuses(), false, &TimerInfo::default());
        let dots: Vec<Dot> = rows
            .iter()
            .filter_map(|r| match r {
                Row::Status { dot, .. } => Some(*dot),
                _ => None,
            })
            .collect();
        assert_eq!(dots[0], Dot::Colour((0, 217, 217)));
        assert_eq!(*dots.last().unwrap(), Dot::Hollow);
    }

    #[test]
    fn every_status_row_id_decodes_back() {
        let s = statuses();
        let rows = model(&WidgetState::Off, &s, false, &TimerInfo::default());
        let clicks: Vec<Click> = rows
            .iter()
            .filter_map(|r| match r {
                Row::Status { id, .. } => click_for(id),
                Row::Action { id, .. } => click_for(id),
                _ => None,
            })
            .collect();
        let mut expected: Vec<Click> = (0..s.len())
            .map(|i| Click::Status(StatusRef::Configured(i)))
            .collect();
        expected.extend([Click::Status(StatusRef::Off), Click::Refresh, Click::Quit]);
        assert_eq!(clicks, expected);
    }

    fn timed(until: Option<SystemTime>) -> Vec<Row> {
        let revert = Some(StatusRef::Configured(0));
        model(
            &lit(Some(1)),
            &statuses(),
            false,
            &TimerInfo { until, revert },
        )
    }

    fn one_pm() -> SystemTime {
        use chrono::TimeZone;
        Local.with_ymd_and_hms(2026, 1, 5, 13, 0, 0).unwrap().into()
    }

    #[test]
    fn running_timer_shows_end_time_and_what_comes_next() {
        let rows = timed(Some(one_pm()));
        assert_eq!(header(&rows), "Status: Meeting until 1:00pm");
        assert_eq!(tooltip(&rows), "LIFX: Meeting until 1:00pm");
        assert_eq!(
            rows[1],
            Row::EndNow {
                label: "Back to Working now".into(),
                bulb: BulbStyle::Filled((0, 217, 217)),
            }
        );
        let Row::Submenu { label, items } = &rows[2] else {
            panic!("expected a submenu, got {:?}", rows[2]);
        };
        assert_eq!(*label, "Change end time");
        let clicks: Vec<_> = items.iter().map(|(id, _)| click_for(id)).collect();
        assert_eq!(
            clicks,
            [Some(15), Some(30), Some(45), Some(60), Some(120), None]
                .map(|m| Some(Click::EndIn(m)))
        );
        assert_eq!(click_for(END_NOW_ID), Some(Click::EndNow));
    }

    #[test]
    fn untimed_status_offers_an_end_time() {
        let rows = timed(None);
        assert_eq!(header(&rows), "Status: Meeting");
        assert!(
            matches!(&rows[1], Row::Submenu { label: "Set end time", items } if items.len() == 5)
        );
        assert_eq!(rows[2], Row::Separator);
    }

    #[test]
    fn timer_is_hidden_when_the_bulb_is_unreachable() {
        let info = TimerInfo {
            until: Some(one_pm()),
            revert: Some(StatusRef::Off),
        };
        let rows = model(&WidgetState::Unreachable, &statuses(), false, &info);
        assert_eq!(header(&rows), "Bulb unreachable");
        assert_eq!(rows[1], Row::Separator);
        assert_eq!(
            end_time(&WidgetState::Unreachable, &statuses(), &info),
            None
        );
        assert_eq!(end_time(&WidgetState::Off, &statuses(), &info), info.until);
    }

    #[test]
    fn durations_are_compact() {
        assert_eq!([45, 60, 75].map(duration), ["45m", "1h", "1h 15m"]);
    }

    #[test]
    fn unknown_ids_decode_to_none() {
        for id in [
            "",
            "status:",
            "status:x",
            "status:-1",
            "end:",
            "end:x",
            "other",
        ] {
            assert_eq!(click_for(id), None, "{id:?}");
        }
    }

    #[test]
    fn tooltip_follows_header() {
        let s = statuses();
        assert_eq!(
            tooltip(&model(&lit(Some(1)), &s, false, &TimerInfo::default())),
            "LIFX: Meeting"
        );
        assert_eq!(
            tooltip(&model(
                &WidgetState::Unreachable,
                &s,
                false,
                &TimerInfo::default()
            )),
            "LIFX: Bulb unreachable"
        );
    }
}

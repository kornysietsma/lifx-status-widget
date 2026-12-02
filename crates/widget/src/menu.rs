//! The tray menu: a pure model (`model`, tested) plus a thin `render` that
//! turns it into `tray_icon::menu` items.
//!
//! `render` can't be unit-tested: muda panics if a `Menu` is created off the
//! main thread, and `cargo test` runs tests on worker threads. So every
//! decision belongs in `model`; `render` only constructs items.

use anyhow::{Context, Result};
use lifx_status::StatusRef;
use lifx_status::color::display_rgb;
use lifx_status::config::StatusDef;
use tray_icon::menu::{Icon, IconMenuItem, Menu, MenuItem, PredefinedMenuItem};

use crate::icon::{Dot, WidgetState, render_dot};

/// Menu dots render at 18pt (muda's fixed menu-icon height) at @2x.
const DOT_PX: u32 = 36;

pub const REFRESH_ID: &str = "refresh";
pub const QUIT_ID: &str = "quit";
const STATUS_PREFIX: &str = "status:";
const OFF_ID: &str = "status:off";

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
    Refresh,
    Quit,
}

/// Decode a clicked item's id.
pub fn click_for(id: &str) -> Option<Click> {
    match id {
        REFRESH_ID => Some(Click::Refresh),
        QUIT_ID => Some(Click::Quit),
        OFF_ID => Some(Click::Status(StatusRef::Off)),
        _ => id
            .strip_prefix(STATUS_PREFIX)?
            .parse()
            .ok()
            .map(|i| Click::Status(StatusRef::Configured(i))),
    }
}

/// Build the menu rows for the current state. `config_error` is shown as an
/// extra header when the config file is broken (the defaults are in use).
pub fn model(state: &WidgetState, statuses: &[StatusDef], config_error: bool) -> Vec<Row> {
    let current = current_status(state, statuses);
    let header = match state {
        WidgetState::Starting => "Status: checking…".to_string(),
        WidgetState::Lit { .. } => match current {
            Some(StatusRef::Configured(i)) => format!("Status: {}", statuses[i].name),
            _ => "Status: Custom".to_string(),
        },
        WidgetState::Off => "Status: Off".to_string(),
        WidgetState::Unreachable => "Bulb unreachable".to_string(),
        WidgetState::NotSetUp => "Not set up: run `lifx-status setup`".to_string(),
    };

    let mut rows = vec![Row::Header(header)];
    if config_error {
        rows.push(Row::Header("⚠ Config error, using defaults".into()));
    }
    rows.push(Row::Separator);
    for (i, s) in statuses.iter().enumerate() {
        rows.push(Row::Status {
            id: format!("{STATUS_PREFIX}{i}"),
            label: s.name.clone(),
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
            assert_eq!(header(&model(&state, &s, false)), expected, "{state:?}");
        }
    }

    #[test]
    fn exactly_the_current_status_is_checked() {
        let s = statuses();
        assert_eq!(checked(&model(&lit(Some(1)), &s, false)), ["Meeting"]);
        assert_eq!(checked(&model(&WidgetState::Off, &s, false)), ["Off"]);
        for state in [
            lit(None),
            WidgetState::Starting,
            WidgetState::Unreachable,
            WidgetState::NotSetUp,
        ] {
            assert!(checked(&model(&state, &s, false)).is_empty(), "{state:?}");
        }
    }

    #[test]
    fn stale_status_index_is_custom() {
        let s = statuses();
        let rows = model(&lit(Some(99)), &s, false);
        assert_eq!(header(&rows), "Status: Custom");
        assert!(checked(&rows).is_empty());
    }

    #[test]
    fn statuses_in_config_order_then_off_then_actions() {
        let rows = model(&WidgetState::Off, &statuses(), false);
        assert_eq!(
            status_labels(&rows),
            [
                "Working",
                "Meeting",
                "Chat",
                "Casual",
                "Do Not Disturb",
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
        let rows = model(&WidgetState::Off, &statuses(), true);
        assert_eq!(
            rows[1],
            Row::Header("⚠ Config error, using defaults".into())
        );
        assert_eq!(
            model(&WidgetState::Off, &statuses(), false)[1],
            Row::Separator
        );
    }

    #[test]
    fn off_has_hollow_dot_and_statuses_their_colour() {
        let rows = model(&WidgetState::Off, &statuses(), false);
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
        let rows = model(&WidgetState::Off, &s, false);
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

    #[test]
    fn unknown_ids_decode_to_none() {
        for id in ["", "status:", "status:x", "status:-1", "other"] {
            assert_eq!(click_for(id), None, "{id:?}");
        }
    }

    #[test]
    fn tooltip_follows_header() {
        let s = statuses();
        assert_eq!(tooltip(&model(&lit(Some(1)), &s, false)), "LIFX: Meeting");
        assert_eq!(
            tooltip(&model(&WidgetState::Unreachable, &s, false)),
            "LIFX: Bulb unreachable"
        );
    }
}

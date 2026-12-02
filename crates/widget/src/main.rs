#![forbid(unsafe_code)]
#![warn(clippy::all)]
#![warn(rust_2018_idioms)]
#![warn(rust_2024_compatibility)]
#![warn(deprecated_safe)]

//! LifxStatus menu-bar app: the `tao` event loop and tray plumbing. All
//! decisions live in the `widget` lib so they can be unit-tested.

use std::fs::{self, OpenOptions};
use std::path::PathBuf;

use anyhow::{Context, Result};
use lifx_status::{Config, StatusRef};
use log::{error, info};
use simplelog::{Config as LogConfig, LevelFilter, WriteLogger};
use tao::event::Event;
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
use tray_icon::menu::MenuEvent;
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};
use widget::icon::{BulbStyle, WidgetState, icon_for, render_bulb};
use widget::menu::{self, Click};

/// Menu-bar icon size in pixels: 18pt at @2x.
const ICON_PX: u32 = 36;

fn log_file_path() -> Result<PathBuf> {
    let home = std::env::var("HOME").context("HOME environment variable not set")?;
    let log_dir = PathBuf::from(home).join("Library/Logs");
    fs::create_dir_all(&log_dir)?;
    Ok(log_dir.join("LifxStatus.log"))
}

fn log_level_from_env() -> LevelFilter {
    match std::env::var("RUST_LOG").as_deref() {
        Ok("trace") => LevelFilter::Trace,
        Ok("debug") => LevelFilter::Debug,
        Ok("warn") => LevelFilter::Warn,
        Ok("error") => LevelFilter::Error,
        Ok("off") => LevelFilter::Off,
        _ => LevelFilter::Info,
    }
}

fn init_logging() -> Result<()> {
    let path = log_file_path()?;
    let file = OpenOptions::new().create(true).append(true).open(path)?;
    WriteLogger::init(log_level_from_env(), LogConfig::default(), file)?;
    Ok(())
}

/// `tao` calls our closure from inside Objective-C callbacks, which Rust
/// can't unwind across: a panic aborts before the default handler prints
/// anything. Log the panic first so the log file says what happened.
fn set_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        error!("panic: {info}");
    }));
}

fn tray_icon(style: BulbStyle) -> Result<Icon> {
    Icon::from_rgba(render_bulb(ICON_PX, style), ICON_PX, ICON_PX).context("building tray icon")
}

/// Show `state` in the tray: icon, tooltip and menu.
fn show(tray: &TrayIcon, state: &WidgetState, config: &Config, config_error: bool) -> Result<()> {
    let rows = menu::model(state, &config.statuses, config_error);
    tray.set_icon(Some(tray_icon(icon_for(state))?))?;
    tray.set_tooltip(Some(menu::tooltip(&rows)))?;
    tray.set_menu(Some(Box::new(menu::render(&rows)?)));
    Ok(())
}

enum UserEvent {
    Menu(MenuEvent),
}

fn main() -> Result<()> {
    init_logging()?;
    set_panic_hook();
    info!("LifxStatus starting");

    let mut event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    // Needed as well as `LSUIElement` in Info.plist: tao otherwise sets the
    // Regular policy at runtime and a Dock icon appears.
    event_loop.set_activation_policy(ActivationPolicy::Accessory);

    let proxy = event_loop.create_proxy();
    MenuEvent::set_event_handler(Some(move |event| {
        let _ = proxy.send_event(UserEvent::Menu(event));
    }));

    // Kept alive for the life of the event loop: dropping it removes the icon.
    let tray = TrayIconBuilder::new()
        .with_icon(tray_icon(BulbStyle::Outline)?)
        .build()
        .context("building tray icon")?;

    // Step 10: a hard-coded state, updated locally on clicks, so the menu
    // can be checked by eye. Step 11 replaces this with the worker thread.
    let config = Config::default();
    let state = WidgetState::Lit {
        status: Some(1),
        color: config.statuses[1].hsbk(),
    };
    show(&tray, &state, &config, false)?;

    event_loop.run(move |event, _target, control_flow| {
        *control_flow = ControlFlow::Wait;
        let Event::UserEvent(UserEvent::Menu(e)) = event else {
            return;
        };
        match menu::click_for(e.id.as_ref()) {
            Some(Click::Quit) => {
                info!("Quit selected, exiting");
                *control_flow = ControlFlow::Exit;
            }
            Some(Click::Status(s)) => {
                info!("picked {}", config.status_name(s));
                let state = match config.status_def(s) {
                    Some(def) => WidgetState::Lit {
                        status: match s {
                            StatusRef::Configured(i) => Some(i),
                            StatusRef::Off => None,
                        },
                        color: def.hsbk(),
                    },
                    None => WidgetState::Off,
                };
                if let Err(err) = show(&tray, &state, &config, false) {
                    error!("updating tray: {err:#}");
                }
            }
            Some(Click::Refresh) => info!("refresh (not wired up yet)"),
            None => error!("unknown menu id {:?}", e.id),
        }
    });
}

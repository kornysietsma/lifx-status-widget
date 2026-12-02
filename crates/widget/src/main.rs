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
use log::{error, info};
use simplelog::{Config as LogConfig, LevelFilter, WriteLogger};
use tao::event::Event;
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, TrayIconBuilder};
use widget::icon::{BulbStyle, render_bulb};

/// Menu-bar icon size in pixels: 18pt at @2x.
const ICON_PX: u32 = 36;
const QUIT_ID: &str = "quit";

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

    let menu = Menu::new();
    menu.append(&MenuItem::with_id(QUIT_ID, "Quit", true, None))?;

    // Kept alive for the life of the event loop: dropping it removes the icon.
    let _tray = TrayIconBuilder::new()
        .with_icon(tray_icon(BulbStyle::Outline)?)
        .with_tooltip("LIFX: starting")
        .with_menu(Box::new(menu))
        .build()
        .context("building tray icon")?;

    event_loop.run(move |event, _target, control_flow| {
        *control_flow = ControlFlow::Wait;
        if let Event::UserEvent(UserEvent::Menu(e)) = event
            && e.id == QUIT_ID
        {
            info!("Quit selected, exiting");
            *control_flow = ControlFlow::Exit;
        }
    });
}

#![forbid(unsafe_code)]
#![warn(clippy::all)]
#![warn(rust_2018_idioms)]
#![warn(rust_2024_compatibility)]
#![warn(deprecated_safe)]

//! LifxStatus menu-bar app: the `tao` event loop and tray plumbing. All
//! decisions live in the `widget` lib so they can be unit-tested.

use std::fs::{self, OpenOptions};
use std::path::PathBuf;
use std::sync::mpsc;

use anyhow::{Context, Result};
use lifx_status::Config;
use lifx_status::config::StatusDef;
use log::{error, info};
use simplelog::{Config as LogConfig, LevelFilter, WriteLogger};
use tao::event::Event;
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
use tray_icon::menu::MenuEvent;
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};
use widget::icon::{BulbStyle, WidgetState, icon_for, render_tray};
use widget::menu::{self, Click};
use widget::timer::TimerInfo;
use widget::worker::{self, Command, Update};

/// Menu-bar icon height in pixels: 18pt at @2x.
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

fn tray_icon(style: BulbStyle, timed: bool) -> Result<Icon> {
    let (width, rgba) = render_tray(ICON_PX, style, timed);
    Icon::from_rgba(rgba, width, ICON_PX).context("building tray icon")
}

/// What the tray currently shows.
struct View {
    state: WidgetState,
    statuses: Vec<StatusDef>,
    config_error: bool,
    timer: TimerInfo,
}

impl View {
    /// Redraw icon, tooltip and menu. Errors are logged, not fatal.
    fn show(&self, tray: &TrayIcon) {
        let rows = menu::model(&self.state, &self.statuses, self.config_error, &self.timer);
        let timed = menu::end_time(&self.state, &self.statuses, &self.timer).is_some();
        let result = (|| -> Result<()> {
            tray.set_icon(Some(tray_icon(icon_for(&self.state), timed)?))?;
            tray.set_tooltip(Some(menu::tooltip(&rows)))?;
            tray.set_menu(Some(Box::new(menu::render(&rows)?)));
            Ok(())
        })();
        if let Err(e) = result {
            error!("updating tray: {e:#}");
        }
    }
}

enum UserEvent {
    Menu(MenuEvent),
    Worker(Update),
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
        .with_icon(tray_icon(BulbStyle::Outline, false)?)
        .build()
        .context("building tray icon")?;

    let mut view = View {
        state: WidgetState::Starting,
        statuses: Vec::new(),
        config_error: false,
        timer: TimerInfo::default(),
    };
    view.show(&tray);

    // The worker owns all network I/O; see worker.rs.
    let (tx, rx) = mpsc::channel::<Command>();
    let proxy = event_loop.create_proxy();
    let path = Config::default_path();
    info!("config: {}", path.display());
    std::thread::spawn(move || {
        worker::run(path, rx, move |update| {
            let _ = proxy.send_event(UserEvent::Worker(update));
        });
    });

    event_loop.run(move |event, _target, control_flow| {
        *control_flow = ControlFlow::Wait;
        let Event::UserEvent(event) = event else {
            return;
        };
        match event {
            UserEvent::Menu(e) => match menu::click_for(e.id.as_ref()) {
                Some(Click::Quit) => {
                    info!("Quit selected, exiting");
                    *control_flow = ControlFlow::Exit;
                }
                Some(Click::Status(s)) => {
                    // Show the choice straight away; the worker's read-back
                    // after setting corrects it if the bulb disagrees.
                    view.state = worker::optimistic(s, &view.statuses);
                    view.timer = TimerInfo::default();
                    view.show(&tray);
                    let _ = tx.send(Command::Set(s));
                }
                Some(Click::EndNow) => {
                    if let Some(s) = view.timer.revert {
                        view.state = worker::optimistic(s, &view.statuses);
                        view.timer = TimerInfo::default();
                        view.show(&tray);
                    }
                    let _ = tx.send(Command::EndNow);
                }
                Some(Click::EndIn(mins)) => {
                    let _ = tx.send(Command::EndIn(mins));
                }
                Some(Click::Refresh) => {
                    let _ = tx.send(Command::Refresh);
                }
                None => error!("unknown menu id {:?}", e.id),
            },
            UserEvent::Worker(Update::State(state)) => {
                if state != view.state {
                    info!("state: {state:?}");
                    view.state = state;
                    view.show(&tray);
                }
            }
            UserEvent::Worker(Update::Timer(timer)) => {
                if timer != view.timer {
                    view.timer = timer;
                    view.show(&tray);
                }
            }
            UserEvent::Worker(Update::Config { statuses, error }) => {
                view.statuses = statuses;
                view.config_error = error;
                view.show(&tray);
            }
        }
    });
}

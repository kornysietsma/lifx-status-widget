#![forbid(unsafe_code)]
#![warn(clippy::all)]
#![warn(rust_2018_idioms)]
#![warn(rust_2024_compatibility)]
#![warn(deprecated_safe)]

//! `lifx-status` command-line tool: set or read the status bulb, and find
//! bulbs on the network.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, anyhow};
use clap::{Parser, Subcommand};
use lifx_status::config::BulbConfig;
use lifx_status::{
    Bulb, BulbState, Client, ClientOptions, Config, Device, Error, Hsbk, Matched, StatusRef,
    Target, match_state,
};
use simplelog::{ColorChoice, LevelFilter, TermLogger, TerminalMode};

/// Set or read the LIFX status bulb over the LAN.
#[derive(Parser)]
#[command(
    version,
    after_help = "Any other word is treated as a status name, e.g. `lifx-status meeting`."
)]
struct Cli {
    /// Show debug logging (packets, retries, discovery) on stderr.
    #[arg(short, long, global = true)]
    verbose: bool,

    /// Config file to use instead of ~/.config/lifx-status/config.toml.
    #[arg(long, global = true, value_name = "PATH")]
    config: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print the bulb's current status.
    Get,
    /// List the configured statuses.
    List,
    /// Find every LIFX device on the network.
    Scan,
    /// Turn the bulb off.
    Off,
    /// Set a status by name, e.g. `meeting` or `do-not-disturb`.
    #[command(external_subcommand)]
    Status(Vec<String>),
}

/// An error with the exit code it should produce.
struct Failure {
    code: u8,
    error: anyhow::Error,
}

impl From<anyhow::Error> for Failure {
    fn from(error: anyhow::Error) -> Self {
        let code = match error.downcast_ref::<Error>() {
            Some(Error::Unreachable(_)) => 2,
            _ => 1,
        };
        Failure { code, error }
    }
}

impl From<Error> for Failure {
    fn from(e: Error) -> Self {
        anyhow::Error::from(e).into()
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let level = if cli.verbose {
        LevelFilter::Debug
    } else {
        LevelFilter::Warn
    };
    // Logging is a nicety; carry on without it if the terminal logger fails.
    let _ = TermLogger::init(
        level,
        simplelog::Config::default(),
        TerminalMode::Stderr,
        ColorChoice::Auto,
    );
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(f) => {
            eprintln!("lifx-status: {:#}", f.error);
            ExitCode::from(f.code)
        }
    }
}

fn run(cli: Cli) -> Result<(), Failure> {
    let path = cli.config.unwrap_or_else(Config::default_path);
    let config = Config::load(&path)?;
    match cli.command {
        Command::List => {
            list(&config);
            Ok(())
        }
        Command::Scan => scan(&config),
        Command::Get => get(&config, &path),
        Command::Off => set(&config, &path, StatusRef::Off),
        Command::Status(args) => {
            let name = args.join(" ");
            let status = config.find_status(&name).ok_or_else(|| {
                let names: Vec<&str> = config.statuses.iter().map(|s| s.name.as_str()).collect();
                anyhow!(
                    "unknown status {name:?}; valid statuses: {}, Off",
                    names.join(", ")
                )
            })?;
            set(&config, &path, status)
        }
    }
}

fn client(config: &Config) -> Result<Client, Failure> {
    Ok(Client::new(ClientOptions::from(&config.behaviour))?)
}

/// The configured bulb, or a "not set up" error.
fn bulb(config: &Config, path: &std::path::Path) -> Result<(Bulb, BulbConfig), Failure> {
    let b = config.bulb.clone().ok_or_else(|| {
        anyhow!(
            "no bulb configured in {}; run `lifx-status setup` (or `lifx-status scan` to look around)",
            path.display()
        )
    })?;
    Ok((Bulb::new(b.mac, b.ip), b))
}

/// After talking to the bulb: mention it if it was found somewhere other
/// than the configured IP.
fn note_drift(bulb: &Bulb, configured: &BulbConfig) {
    if let Some(ip) = bulb.ip()
        && configured.ip != Some(ip)
    {
        let was = configured.ip.map_or("no IP".to_string(), |i| i.to_string());
        eprintln!(
            "note: bulb found at {ip} (config has {was}); run `lifx-status setup` to update the config"
        );
    }
}

fn set(config: &Config, path: &std::path::Path, status: StatusRef) -> Result<(), Failure> {
    let (mut bulb, configured) = bulb(config, path)?;
    let target = match config.status_def(status) {
        Some(def) => Target::On(def.hsbk()),
        None => Target::Off,
    };
    client(config)?
        .set(&mut bulb, target, config.behaviour.fade_ms)
        .with_context(|| format!("setting {}", config.status_name(status)))?;
    note_drift(&bulb, &configured);
    println!("{}", config.status_name(status));
    Ok(())
}

fn get(config: &Config, path: &std::path::Path) -> Result<(), Failure> {
    let (mut bulb, configured) = bulb(config, path)?;
    let state = client(config)?.get_state(&mut bulb)?;
    note_drift(&bulb, &configured);
    println!("{}", describe(config, &state));
    Ok(())
}

fn describe(config: &Config, state: &BulbState) -> String {
    match match_state(state.power, &state.color, &config.statuses) {
        Matched::Known(s) => config.status_name(s).to_string(),
        Matched::Custom => format!("Custom ({})", format_hsbk(&state.color)),
    }
}

fn format_hsbk(c: &Hsbk) -> String {
    format!(
        "hue {:.0}, sat {:.2}, bri {:.2}, {}K",
        c.hue_deg, c.sat, c.bri, c.kelvin
    )
}

fn list(config: &Config) {
    let width = config
        .statuses
        .iter()
        .map(|s| s.name.len())
        .max()
        .unwrap_or(0);
    for s in &config.statuses {
        let aliases = if s.aliases.is_empty() {
            String::new()
        } else {
            format!("  (aliases: {})", s.aliases.join(", "))
        };
        println!("{:width$}  {}{aliases}", s.name, format_hsbk(&s.hsbk()));
    }
    println!("{:width$}  built in", "Off");
}

fn scan(config: &Config) -> Result<(), Failure> {
    let devices = client(config)?.scan()?;
    if devices.is_empty() {
        println!(
            "No LIFX devices answered. If broadcast is blocked on this network, try `lifx-status setup --ip <address>`."
        );
        return Ok(());
    }
    print_devices(config, &devices);
    Ok(())
}

fn print_devices(config: &Config, devices: &[Device]) {
    let rows: Vec<[String; 5]> = devices
        .iter()
        .enumerate()
        .map(|(i, d)| {
            let (label, state) = match &d.state {
                Some(s) => (s.label.clone(), describe(config, s)),
                None => ("?".to_string(), "(no state reply)".to_string()),
            };
            let marker = match &config.bulb {
                Some(b) if b.mac == d.mac => match b.ip {
                    Some(ip) if ip != d.addr.ip() => format!("  ← configured (config has {ip})"),
                    _ => "  ← configured".to_string(),
                },
                _ => String::new(),
            };
            [
                (i + 1).to_string(),
                d.mac.to_string(),
                d.addr.ip().to_string(),
                label,
                format!("{state}{marker}"),
            ]
        })
        .collect();
    let header = ["#", "MAC", "IP", "Label", "State"].map(String::from);
    let mut widths = [0usize; 4];
    for row in std::iter::once(&header).chain(&rows) {
        for (w, cell) in widths.iter_mut().zip(row) {
            *w = (*w).max(cell.chars().count());
        }
    }
    for row in std::iter::once(&header).chain(&rows) {
        println!(
            "{:>w0$}  {:w1$}  {:w2$}  {:w3$}  {}",
            row[0],
            row[1],
            row[2],
            row[3],
            row[4],
            w0 = widths[0],
            w1 = widths[1],
            w2 = widths[2],
            w3 = widths[3],
        );
    }
}

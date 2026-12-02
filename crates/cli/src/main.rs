#![forbid(unsafe_code)]
#![warn(clippy::all)]
#![warn(rust_2018_idioms)]
#![warn(rust_2024_compatibility)]
#![warn(deprecated_safe)]

//! `lifx-status` command-line tool: set or read the status bulb, and find
//! bulbs on the network.

use std::io::{BufRead, Write};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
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
    /// Choose which bulb to use: scan, pick one, flash it, save it to the config.
    Setup {
        /// Skip the scan and use the bulb at this address (if broadcast is blocked).
        #[arg(long)]
        ip: Option<IpAddr>,
    },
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
    if let Command::Setup { ip } = cli.command {
        return setup(&path, ip);
    }
    let config = Config::load(&path)?;
    match cli.command {
        Command::Setup { .. } => unreachable!("handled above"),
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
fn bulb(config: &Config, path: &Path) -> Result<(Bulb, BulbConfig), Failure> {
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

fn set(config: &Config, path: &Path, status: StatusRef) -> Result<(), Failure> {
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

fn get(config: &Config, path: &Path) -> Result<(), Failure> {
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

/// `setup`: choose a bulb and write it into the config.
fn setup(path: &Path, ip: Option<IpAddr>) -> Result<(), Failure> {
    // Setup must work even if the existing config is broken, since it may be
    // how you fix it; fall back to default timeouts.
    let config = Config::load(path).unwrap_or_else(|e| {
        eprintln!("warning: {e}\n(using default settings for the scan)");
        Config::default()
    });
    let mut client = client(&config)?;

    let device = match ip {
        Some(ip) => {
            let device = client.probe(ip)?;
            print_devices(&config, std::slice::from_ref(&device));
            if !confirm(&device)? {
                return Err(anyhow!("cancelled").into());
            }
            device
        }
        None => {
            println!("Scanning for LIFX devices...");
            let mut devices = client.scan()?;
            if devices.is_empty() {
                return Err(anyhow!(
                    "no LIFX devices answered; if broadcast is blocked on this network, try `lifx-status setup --ip <address>`"
                )
                .into());
            }
            print_devices(&config, &devices);
            let index = if devices.len() == 1 {
                if !confirm(&devices[0])? {
                    return Err(anyhow!("cancelled").into());
                }
                0
            } else {
                choose(devices.len())?
            };
            devices.swap_remove(index)
        }
    };

    let label = device.state.as_ref().map(|s| s.label.clone());
    println!("Flashing {}...", label.as_deref().unwrap_or("the bulb"));
    let mut bulb = Bulb::new(device.mac, Some(device.addr.ip()));
    client
        .flash(&mut bulb)
        .context("flashing the bulb (is it a light?)")?;

    let ip = bulb.ip().unwrap_or(device.addr.ip());
    lifx_status::config_write::ensure_bulb(path, device.mac, ip, label.as_deref())?;
    println!(
        "Saved {} ({} at {ip}) to {}",
        label.as_deref().unwrap_or("bulb"),
        device.mac,
        path.display()
    );
    match Config::load(path) {
        Ok(_) => println!(
            "A running LifxStatus widget picks this up at its next poll, or use its Refresh item."
        ),
        Err(e) => eprintln!(
            "warning: the config has other problems, so the widget will use defaults: {e}"
        ),
    }
    Ok(())
}

fn prompt(question: &str) -> Result<String, Failure> {
    print!("{question} ");
    std::io::stdout().flush().context("writing prompt")?;
    let mut line = String::new();
    let n = std::io::stdin()
        .lock()
        .read_line(&mut line)
        .context("reading answer")?;
    if n == 0 {
        return Err(anyhow!("cancelled").into());
    }
    Ok(line.trim().to_string())
}

fn confirm(device: &Device) -> Result<bool, Failure> {
    let label = device.state.as_ref().map_or("?", |s| s.label.as_str());
    let answer = prompt(&format!("Use {label:?} ({})? [Y/n]", device.mac))?;
    Ok(matches!(answer.to_lowercase().as_str(), "" | "y" | "yes"))
}

fn choose(count: usize) -> Result<usize, Failure> {
    loop {
        let answer = prompt(&format!("Use which bulb? [1-{count}]"))?;
        match answer.parse::<usize>() {
            Ok(n) if (1..=count).contains(&n) => return Ok(n - 1),
            _ => println!("Please enter a number from 1 to {count}."),
        }
    }
}

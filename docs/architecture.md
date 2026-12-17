# How it works

A Cargo workspace of three crates:

| Crate | Kind | Responsibility |
|---|---|---|
| `crates/lifx-status` | lib | config, status model, colour maths, LIFX protocol and UDP client: everything both binaries share |
| `crates/cli` | bin `lifx-status` | the command-line tool |
| `crates/widget` | lib + bin `widget` | the menu-bar app, packaged as `LifxStatus.app` |

No tokio: talking to one bulb is a handful of small UDP packets, and plain
blocking sockets with read timeouts are simpler.

## `lifx-status` (shared library)

| Module | Responsibility |
|---|---|
| `config.rs` | `Config` types, `DEFAULT_CONFIG_TOML`, loading and validation |
| `config_write.rs` | `setup`'s writer: updates only `[bulb]`, using `toml_edit`, so the rest of the file survives byte-for-byte |
| `status.rs` | status-name normalisation and lookup; `match_state` maps a bulb reading to a status, Off or Custom |
| `color.rs` | HSBK conversions between config floats and the bulb's `u16`s; RGB for drawing icons |
| `mac.rs` | MAC parsing and formatting, and conversion to and from the protocol's `u64` target |
| `protocol.rs` | a thin, panic-free encode/decode layer over `lifx-core` |
| `client.rs` | the blocking UDP client: requests with retries, get/set/flash, scan, find by MAC |

The default config is a commented TOML *string*, and `Config::default()`
parses it. So the defaults in the code and the file that `setup` writes
can't drift apart.

Every bulb operation in `Client` goes through `with_refind`: if the configured
IP doesn't answer, the client broadcasts for the bulb's MAC once, updates its
in-memory address, and retries. The CLI and widget get this for free.

## `cli`

One `main.rs`: clap subcommands, error-to-exit-code mapping, the scan
table and `setup`'s prompts. Unknown subcommands are treated as status names
(clap's `external_subcommand`), which is how `lifx-status meeting` works.

## `widget`

The menu-bar app is split the same way as in `rust-mpd-controller`:
**all decisions live in the lib** (`src/lib.rs`), where they're unit-tested,
and `main.rs` is just event-loop plumbing.

| Module | Responsibility |
|---|---|
| `icon.rs` | `WidgetState`; the bulb icon and the menu dots, drawn in code (signed-distance shapes, 4×4 supersampled) |
| `menu.rs` | pure `model()` → rows, `click_for()` to decode clicks, and a decision-free `render()` |
| `timer.rs` | timed statuses: what to go back to and when, saved to `timer.toml` (no bulb I/O) |
| `worker.rs` | the worker thread: polling, setting, ending timed statuses, config reload, plus the pure `next_state`/`optimistic` helpers |
| `main.rs` | logging, the `tao` event loop, tray icon, and routing events between menu, worker and view |

`examples/render_icons.rs` writes all the icons as PNGs, along with a
light/dark preview sheet and the app-icon `.iconset`.

## Threading

`tray-icon` needs the `tao` event loop on the main thread, and network calls
block, so a single worker thread owns all the I/O:

```mermaid
sequenceDiagram
    participant Bulb
    participant Worker as Worker thread<br/>(Client, Config, Bulb)
    participant Main as Main thread<br/>(tao event loop, tray + menu)

    Worker->>Main: Update::Config (statuses)
    loop every poll_interval (recv_timeout)
        Worker->>Worker: config mtime changed? reload
        Worker->>Bulb: LightGet
        Bulb-->>Worker: LightState
        Worker->>Main: Update::State
        Main->>Main: redraw icon + menu if changed
    end

    Note over Main: user clicks a status
    Main->>Main: optimistic redraw
    Main->>Worker: Command::Set(status)
    Worker->>Bulb: SetColor / SetPower (each acked)
    Worker->>Worker: wait for the fade
    Worker->>Bulb: LightGet
    Bulb-->>Worker: LightState
    Worker->>Main: Update::State (confirms or corrects)
```

1. The worker blocks on `rx.recv_timeout(poll_interval)`. A timeout *is* the
   poll timer, so there's no separate timer thread. When a
   timed status is running, the wait is shortened to its end time if that's sooner.
2. Every iteration first checks the config file's modification time. That's how
   `lifx-status setup`, or a hand edit, reaches a running widget.
3. Updates reach the main thread through `EventLoopProxy::send_event`. The
   main thread redraws only when the state actually changes.
4. Clicks update the view immediately (optimistic UI). Since the menu
   can't change while it's open (see implementation-details.md), there's no
   race to handle: the worker's read-back simply confirms or corrects the view.

## Testing

Unit tests cover the logic: config parsing and validation, name lookup,
colour conversions and status matching, MAC and protocol round trips (including junk
input), config writing (byte-for-byte preservation), icon pixels, the menu
model and the worker's decisions. As the spec says, there are no network or GUI tests; those were checked by
hand against the real bulb.

```sh
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
```

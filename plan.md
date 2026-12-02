# LIFX Status Widget: Implementation Plan

This plan implements [spec.md](spec.md). Work through the steps in order and tick each box when its verification passes. **Commit after each step**: the code change and the ticked box go in the same commit.

## Technical context and design decisions

### Toolchain and conventions

- Rust 1.97, edition 2024, workspace resolver 3. Licence, authors and README tone match `rust-mpd-controller`.
- Dropbox: before the first build, run `mkdir target && xattr -w com.dropbox.ignored 1 target`.
- Every crate root has `#![forbid(unsafe_code)]`, the same as the MPD app, which needed no unsafe code.
- Errors: binaries and glue code use `anyhow`. The lib has one small `thiserror` enum, `lifx_status::Error`, used only where callers need to branch on the error kind: `Unreachable`, `NotSetUp` and `Config(..)`. The CLI needs those to pick its exit code.
- **Quality gate for every step:** `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test` must pass before committing.

### Crates and modules

```
Cargo.toml                    # workspace
crates/lifx-status/           # lib: everything testable lives here
  src/lib.rs
  src/config.rs               # Config types, defaults, validation, load(path)
  src/config_write.rs         # toml_edit: create file / update [bulb] only
  src/color.rs                # HSBK float<->u16, HSB->RGB for display
  src/status.rs               # Status enum, name normalisation, state->status matching
  src/mac.rs                  # Mac type: parse/format "d0:73:d5:..", <-> lifx-core u64 target
  src/protocol.rs             # thin wrappers: build packet bytes, parse reply bytes (lifx-core)
  src/client.rs               # UDP client: send/ack/retry, get_state, set_status, flash, scan, find_by_mac
crates/cli/                   # bin `lifx-status` (clap derive)
  src/main.rs
crates/widget/                # bin `widget`, packaged as LifxStatus.app
  src/main.rs                 # tao event loop, tray icon, menu events, proxy events
  src/menu.rs                 # pure MenuModel + thin render()
  src/icon.rs                 # pure bulb-icon rasteriser -> RGBA buffer
  src/worker.rs               # worker thread: owns Client, polling, config reload
  examples/render_icons.rs    # dumps icon PNGs for eyeballing + app icon iconset
  assets/Info.plist, assets/icon.icns
install.sh
docs/…
```

Dependencies:
- lib: `lifx-core 0.4`, `serde`, `toml`, `toml_edit`, `thiserror`, `log`. The random `source` comes from std's `RandomState` hasher, so no `rand` crate is needed.
- cli: `clap` (derive), `anyhow`, `simplelog`.
- widget: `tray-icon 0.24`, `tao 0.35`, `anyhow`, `log`, `simplelog`, plus `png` as a dev-dependency for the example.
- **No tokio** anywhere. **No direct `muda` dependency**; use `tray_icon::menu` (see the MPD `implementation-details.md`).

### LIFX protocol facts (checked against the lifx-core 0.4.0 source)

- Packets are built with `RawMessage::build(&BuildOptions { target, ack_required, res_required, sequence, source }, Message::…)` and sent with `.pack()`. Replies are parsed with `RawMessage::unpack(&bytes)` and then `Message::from_raw(&raw)`.
- The messages used are `GetService`/`StateService { service, port }`, `LightGet`/`LightState { color, power, label, .. }`, `LightSetColor { reserved, color: HSBK, duration }`, `LightSetPower { level: u16, duration }` and `Acknowledgement { seq }`.
- **`target` is a `u64` holding the MAC in little-endian byte order**: MAC bytes `d0 73 d5 5b c3 8d` give `u64::from_le_bytes([0xd0,0x73,0xd5,0x5b,0xc3,0x8d,0,0])`. A device's MAC comes from `raw.frame_addr.target` in its `StateService` reply. This is the easiest thing to get wrong, so `mac.rs` round-trips it in a unit test.
- `source` must be non-zero so that bulbs reply by unicast. Pick it at random once per `Client`. `sequence` is a wrapping `u8` that increments on every request. A reply is accepted only if its `source` and `sequence` match the request. Anything else is ignored, so stale replies from a previous timed-out attempt can't confuse later requests.
- **`RawMessage::unpack` can panic on junk.** It `assert!`s the protocol number and the addressable bit, and slices the buffer by the packet's claimed size. `protocol::decode` checks those header fields first, so stray UDP traffic can't crash the app.
- Use `LightSetPower` (type 117, which takes a duration), not device `SetPower` (type 21).
- Discovery: a broadcast `GetService` to `255.255.255.255:56700` from a socket with `set_broadcast(true)`. A device may reply more than once, so de-duplicate by MAC and keep only `service == UDP` with a non-zero `port`.

### Client design (`client.rs`)

- `Client::new(opts: ClientOptions { timeout, retries })` binds one `std::net::UdpSocket` to `0.0.0.0:0` with broadcast enabled.
- `request(addr, target, msg, want) -> Result<Message>` sends the message, waits up to `timeout` for a matching reply, and retries `retries` times. If none comes, it returns `Error::Unreachable`.
- The higher-level calls:
  - `get_state(&mut Bulb)`
  - `set(&mut Bulb, Target::{On(Hsbk), Off}, fade)`. It reads the current power first. If the bulb is off, it sends `SetColor(duration 0)` and then `SetPower(on, fade)`. If it is on, it sends `SetColor(fade)`, plus `SetPower(on)` only if it isn't fully on. For Off it sends only `SetPower(0, fade)`.
  - `flash(&mut Bulb)`
  - `probe(ip) -> Device`: a `LightGet` to one IP, taking the MAC from the reply header and the label from `LightState`. Used by `setup --ip`. `scan` also reads each device's `LightState`, which gives the label and current state in one request, so `GetLabel` isn't needed.
  - `scan(dur) -> Vec<Device>`
  - `find_by_mac(mac, dur)`
- `Bulb { mac, addr: Option<SocketAddr> }` is passed as `&mut`. Every bulb operation goes through a private `with_refind`: if there's no address, or the operation gets `Unreachable`, it calls `find_by_mac` once, updates `bulb.addr` in memory, logs the change and retries once. Callers get re-finding automatically and can see a changed IP in `bulb.addr`.
- A failed `send_to` (macOS returns e.g. EHOSTDOWN for a host that has gone away) counts as a missed reply rather than an I/O error, so that it triggers re-finding.
- The client takes a `SocketAddr` rather than assuming port 56700. That keeps a loopback fake-bulb test possible later, but the spec says no network tests, so none is planned.

### Widget threading (`main.rs` + `worker.rs`)

- Main thread: the `tao` event loop. It owns the `TrayIcon` and `Menu`, calls `set_activation_policy(Accessory)` (needed together with `LSUIElement`; see the MPD notes), and handles `UserEvent::State(WidgetState)` from the worker. Menu click events are forwarded into the event loop through the proxy, as in the MPD app.
- Worker thread: owns the `Client`, `Config`, the config file's mtime and the `Bulb`. It runs a loop on `rx.recv_timeout(poll_interval)`, where a timeout means "poll". Its commands are `Set(StatusId)` and `Refresh`.
  - On every iteration it first checks the config mtime. If the file has changed, it reloads the config. **A broken config at runtime keeps the previous settings** (including the bulb) and only sets the error flag, so a typo doesn't make the widget say "not set up". Only a broken config at startup falls back to the defaults. The menu row therefore reads "⚠ Config error (see log)". If it reloaded, it sends `UserEvent::Config(statuses)` so that main rebuilds the menu.
  - After a `Set`, it reads the bulb back straight away.
  - It sends `UserEvent::State(WidgetState)`, where `WidgetState` is `Status(id) | Custom(Hsbk) | Off | Unreachable | NotSetUp | ConfigError(..)`.
- Optimistic UI: when a status is clicked, main updates the icon and check state immediately and then sends `Set` to the worker. The read-back that follows corrects it if necessary. Because the menu can't change while it is open (see the MPD notes), there are no races to handle.

### Icon (`icon.rs`): drawn in code

- `render_bulb(size_px: u32, style: BulbStyle) -> Vec<u8>` (RGBA), where `BulbStyle` is `Filled(Rgb) | Outline | Unreachable`. The outline colour is fixed grey. Filled bulbs get a darker rim so pale colours still show on a light menu bar.
- `WidgetState` (`Starting | Lit { status: Option<usize>, color } | Off | Unreachable | NotSetUp`) lives in `icon.rs`. `Lit` carries the bulb's actual colour, and `status: None` means Custom. A config error is shown as a separate flag on the menu, not as a `WidgetState`.
- The widget crate has a `lib.rs` holding the pure modules (`icon`, and later `menu` and the worker's decision logic), so that the example and tests can reach them. `main.rs` holds only the event-loop plumbing.
- The shape is built from simple signed-distance primitives: a circle for the glass, a tapered neck (trapezoid) and two or three horizontal bars for the screw base. Pixels are 4× supersampled for antialiasing. The base is always drawn in neutral grey.
- Render at 36 px (18 pt @2x) and pass the result to `tray_icon::Icon::from_rgba`. **Not** a template image, so it doesn't adapt automatically to light and dark menu bars. The outline therefore uses a mid-grey with a darker edge, which reads acceptably on both.
- Display colour from HSBK: HSV→RGB with brightness forced to at least 0.85, so a dim bulb still shows a recognisable hue. Saturation below 0.1 is drawn as a warm white.
- `examples/render_icons.rs` writes PNGs of every style for eyeballing, and an `.iconset` of sizes 16–1024 for the app icon. Run `iconutil -c icns` on it once and commit the resulting `icon.icns`; `install.sh` doesn't need to regenerate it.

### Config file writing (`config_write.rs`)

- `ensure_bulb(path, mac, ip, label)`. If the file has no `[bulb]` table, an empty one is inserted *as text* before the first table header, so the file's leading comment block stays above it. (Inserting it through `toml_edit` would put it above the header comment.) If the file is missing, it creates the parent directory and writes `DEFAULT_CONFIG_TOML` (a `const &str`, the commented example from the spec) with the `[bulb]` values filled in. If the file exists, it parses it with `toml_edit::DocumentMut`, sets only `bulb.mac`, `bulb.ip` and `bulb.label`, and writes it back atomically (write to a temporary file in the same directory, then rename).
- `DEFAULT_CONFIG_TOML` is also what `Config::default()` parses. That keeps the documented defaults and the code defaults from drifting apart, and a test asserts it.

## Checklist

### Step 1: Workspace skeleton
- [x] Create the workspace `Cargo.toml` and the three crates with empty `lib.rs`/`main.rs`. Add `.gitignore` (`/target`), set the Dropbox xattr on `target`, and add a placeholder `README.md` carrying the personal-tool warning.
- **Verify:** the quality gate passes. `cargo run -p cli` and `cargo run -p widget` both build and exit. Running `xattr -p com.dropbox.ignored target` prints `1`.

### Step 2: Config model and loading
- [x] `config.rs`:
  - `Config { bulb: Option<BulbConfig>, behaviour: Behaviour, statuses: Vec<StatusDef> }`
  - serde `Deserialize` with defaults
  - `DEFAULT_CONFIG_TOML`
  - `Config::load(path) -> Result<Config, Error>` (a missing file gives the defaults with `bulb: None`)
  - `Config::default_path()` (`~/.config/lifx-status/config.toml`)
  - validation: hue 0–360, saturation and brightness 0–1, kelvin 1500–9000, non-empty and unique normalised names, no status called "off", and a valid MAC format
- [x] `status.rs`: name normalisation (case-insensitive; spaces, hyphens and underscores are equivalent) and `Config::find_status(name)`, where `off` is built in.
- **Verify:** unit tests cover:
  - the defaults parse to exactly the five statuses in order, with `bulb` set to `None`
  - a missing file gives the defaults
  - each validation rule rejects bad input with a readable message
  - `do-not-disturb`, `Do Not Disturb` and `DO_NOT_DISTURB` all match, and `off` resolves to the built-in Off
  - a partial file (only `[bulb]`) fills the rest from the defaults

### Step 3: Colour maths and state→status matching
- [x] `color.rs`: `Hsbk { hue_deg: f32, sat: f32, bri: f32, kelvin: u16 }`, with conversion to and from `lifx_core::HSBK` (hue `deg/360*65535`, saturation and brightness `x*65535`, rounded), and `display_rgb(&Hsbk) -> (u8,u8,u8)` following the rules in the icon section.
- [x] `status.rs`: `match_state(power: u16, color: &Hsbk, statuses) -> Matched::{Known(StatusRef), Custom}` (Off is `Known(StatusRef::Off)`). White statuses (saturation ≤ 0.1) match on kelvin ±100 K instead of hue. Use the spec's tolerances: circular hue ±5°, saturation and brightness ±0.05, and kelvin compared only when saturation is at most 0.1. The first match wins.
- **Verify:** unit tests cover:
  - u16 round trips stay within one step
  - 359° against a 0° status matches; 6° doesn't
  - brightness 0.54 matches 0.5; 0.56 doesn't
  - power 0 gives Off whatever the colour
  - an unmatched colour gives Custom
  - `display_rgb` for cyan at 0.5 is bright cyan, not muddy

### Step 4: MAC handling and protocol encoding
- [x] `mac.rs`: `Mac([u8;6])` parsing (colon, dash and bare forms), `Display` and serde were pulled forward into Step 2 for config validation. Still to do: `to_target() -> u64` and `from_target(u64)`, both little-endian.
- [x] `protocol.rs`: `encode(msg, target: Option<Mac>, source, seq, ack, res) -> Vec<u8>` and `decode(&[u8]) -> Option<(FrameInfo{source, seq, target: Mac}, Message)>`, plus small constructors for each message used.
- **Verify:** unit tests cover:
  - parsing and formatting a MAC in both forms
  - `to_target` for `d0:73:d5:5b:c3:8d` equals `0x8dc35bd573d0`, and the reverse
  - for every message used: `decode(encode(..))` gives back the same message, source, sequence and target
  - `decode` returns `None` for junk bytes rather than panicking

### Step 5: UDP client
- [x] `client.rs`, as described in "Client design": `request_from` with matching on source and sequence and with retries, `get_state`, `set`, `flash`, `probe`, `scan`, `find_by_mac` and the internal `with_refind`. Log every send, retry and timeout at debug level.
- **Verify:** the quality gate passes. There are no automated network tests (per the spec), so this step's behaviour is checked through the CLI in Step 6. Code review check: no `unwrap()` on network results, and timeouts can't block for longer than `timeout × (retries+1)`.

### Step 6: CLI: scan, get, list, set, off (**the real-bulb milestone**)
- [x] `crates/cli` with clap subcommands `scan`, `get`, `list` and `off`. Any other word is treated as a status name. Load the config, map errors to exit codes (0 for success; 1 for usage, config or not-set-up errors; 2 for unreachable), and add a `-v` flag for debug logging to stderr.
- [x] `scan` prints the table from the spec, marks the configured bulb and notes any IP drift.
- **Verify (manual, against the real bulb):**
  - `lifx-status scan` lists the office bulb with MAC `d0:73:d5:5b:c3:8d`.
  - Before `setup` exists, hand-write `[bulb]` into `~/.config/lifx-status/config.toml`. Then:
    - `lifx-status meeting` turns the bulb orange.
    - `lifx-status get` prints `Meeting`.
    - `lifx-status off` turns it off, and `get` prints `Off`.
  - With an unknown status name, the command exits 1 and lists the valid names.
  - Point `ip` at an unused address. `lifx-status working` still works, through the MAC re-find, and logs the new IP with `-v`.
  - Set a custom colour from the LIFX phone app. `get` prints `Custom (h,s,b,k)`.
  - With the bulb powered off at the wall, the command exits 2 within about 3 s.
  - Compare each status's colour with what the old scripts produced, and tweak the default hue and brightness values in `DEFAULT_CONFIG_TOML` if needed.

### Step 7: CLI setup and config writing
- [x] `config_write.rs` (`ensure_bulb`), as in the design section.
- [x] `lifx-status setup [--ip IP]`: scan, show the numbered table, prompt for a choice (or confirm when only one device is found), flash the bulb, write the config and print a summary. With `--ip`, it calls `Client::probe` on that address, which gets the MAC from the reply header and the label from `LightState`, and skips the scan.
- **Verify:**
  - Unit tests:
    - creating a new file produces a config that parses, with the `[bulb]` values set
    - updating a hand-commented file changes only the `[bulb]` lines (compare the file before and after, outside that table)
    - updating a file that has no `[bulb]` table adds one
    - `Config::default()` matches what `DEFAULT_CONFIG_TOML` parses to
  - Manual:
    - delete the config, run `setup`, and see the bulb flash and then return to its previous state, and the file get created
    - add a comment to the file, re-run `setup`, and check the comment survives
    - `setup --ip <bulb ip>` works

### Step 8: Icon rendering
- [x] `crates/widget/src/icon.rs`: `render_bulb`, plus `icon_for(&WidgetState, &Config) -> BulbStyle`.
- [x] `examples/render_icons.rs` writes `target/icons/*.png` (each status colour, plus Custom, Off and Unreachable) and `target/icons/AppIcon.iconset/`.
- **Verify:**
  - Unit tests:
    - the buffer length is `size²×4`
    - corner pixels are fully transparent
    - the centre pixel of `Filled(rgb)` equals `rgb`
    - the centre of `Outline` is transparent
    - `icon_for` maps each `WidgetState` to the expected style
  - Manual: `cargo run -p widget --example render_icons`, then open the PNGs. Check they're legible on light and dark backgrounds at 18 pt.
- [x] Run `iconutil -c icns target/icons/AppIcon.iconset -o crates/widget/assets/icon.icns` and commit the `.icns`.

### Step 9: Widget skeleton: tray icon and static menu
- [x] Copy and strip the MPD `main.rs` scaffolding:
  - the `tao` event loop
  - `set_activation_policy(Accessory)`
  - `simplelog` logging to `~/Library/Logs/LifxStatus.log`
  - a `TrayIcon` showing the Off bulb
  - a menu containing only `Quit`
  - forwarding menu events through the proxy
- **Gotcha:** `cargo clippy` doesn't rebuild the binary. Run `cargo build` (or `cargo run`) before any manual check, or you'll be testing a stale executable.
- **Verify (manual):** `cargo run -p widget` shows the grey bulb in the menu bar with no Dock icon, and Quit exits cleanly. The log file is created.

### Step 10: Menu model
- [x] `menu.rs`: a pure `MenuModel::new(&WidgetState, &statuses) -> Vec<Row>`, where `Row` is `Header(String) | Status{id, label, checked, dot: Rgb} | Off{checked} | Separator | Refresh | Quit`. `render()` builds the `tray_icon::menu` items from the rows and does no other logic. Each status row uses `IconMenuItem` with a coloured-dot icon (16 px, drawn by a small `icon::render_dot`). The current status is marked by a tick drawn *inside* its dot (dark or white, depending on the dot's brightness), because muda can't combine `CheckMenuItem` and icons, and a "✓ " text prefix would misalign the labels. Off uses a hollow ring. Header text covers each case: `Status: Meeting`, `Status: Custom`, `Status: Off`, `Unreachable`, `Not set up: run lifx-status setup`, and `⚠ Config error, using defaults`.
- [x] Wire `render()` into `main.rs` with a hard-coded `WidgetState` for now, so the menu can be checked visually.
- **Verify:**
  - Unit tests: the model for each `WidgetState` has the right header, exactly one row checked (none for Custom, Unreachable or NotSetUp), statuses in config order, and Off last.
  - Manual: the menu looks right, with readable coloured dots.

### Step 11: Worker thread, polling and live state
- [x] `worker.rs`, as in "Widget threading": the `Set`/`Refresh` commands, the `recv_timeout` poll loop, config mtime reload (re-finding happens inside the client), and `UserEvent::State`/`UserEvent::Config` sent through `EventLoopProxy`.
- [x] `main.rs`:
  - on a status click, apply the optimistic state and send `Set`
  - Refresh sends `Refresh`
  - on `UserEvent::State`, update the icon, tooltip and menu, but only when the state has changed
  - on `UserEvent::Config`, rebuild the menu
- [x] ~~Optional: send `Refresh` when the Mac wakes.~~ Skipped: `tao` has no wake event, and the 30 s poll covers it. To be noted in `docs/future_expansions.md`. Otherwise skip it and note that in `docs/future_expansions.md`.
- **Verify:**
  - Unit tests: extract the worker's decision logic into a pure function, for example `fn next_state(poll_result, &Config) -> WidgetState`, and test the mapping from client results and errors to `WidgetState`. Also test that mtime-based reload triggers only when the mtime has changed.
  - Manual, against the real bulb:
    - clicking each status changes the bulb and the icon, and the tick follows
    - changing the colour in the phone app updates the icon within 30 s, or straight away with Refresh
    - `lifx-status chat` from a terminal is reflected within 30 s
    - power the bulb off at the wall and the icon shows Unreachable, then recovers after power returns
    - edit the config (rename a status) and the menu updates within 30 s without a restart
    - write an invalid config and the header shows the config error while the defaults keep working
    - run `lifx-status setup` while the widget is running and the widget picks up the change

### Step 12: Packaging
- [x] `crates/widget/assets/Info.plist`, adapted from the MPD one: `CFBundleIdentifier com.sietsma.lifxstatus`, name `LifxStatus`, executable `widget`, `LSUIElement` set, and no `CFBundleURLTypes`. `LSApplicationCategoryType` is `public.app-category.utilities`.
- [x] `install.sh`, adapted from the MPD one. It builds both binaries in release mode, assembles and ad-hoc signs `LifxStatus.app`, replaces `/Applications/LifxStatus.app`, and copies `lifx-status` to `~/.local/bin/`. It prints a hint to run `lifx-status setup` if no config exists.
- **Found while verifying:** the installed app needs macOS **Local Network** permission. Without it, every send fails with `No route to host (os error 65)`, while the same code run from Terminal works, because Terminal already has the permission. `Info.plist` now has `NSLocalNetworkUsageDescription`, macOS prompts on first launch, and `install.sh` prints a reminder. This goes in `docs/implementation-details.md`.
- **Verify (manual):**
  - `./install.sh` succeeds, the app launches from Spotlight with the right app icon and no Dock icon, and `which lifx-status` points to `~/.local/bin`.
  - Re-running `./install.sh` while the app is running works. If it doesn't, document the "quit first" requirement.

### Step 13: Documentation
- [x] `README.md`: what it is, the warnings, installation, `setup`, the config file reference, CLI usage and a screenshot of the menu.
- [x] `docs/architecture.md`: the crates, modules and threading, with a mermaid sequence diagram (validated with the mermaid skill).
- [x] `docs/lifx-lan-notes.md`: target byte order, source and sequence matching, retries, discovery de-duplication, setting the colour before powering on, HSBK ranges, and the lifx-core API shape.
- [x] `docs/implementation-details.md`: the tray-icon, muda and tao gotchas that were carried over or newly found.
- [x] `docs/future_expansions.md`: the deferred list from the spec, plus anything deferred along the way.
- **Verify:** the documented commands are run as written once. Links resolve, and the mermaid diagram renders.

### Step 14: Final acceptance
- [ ] Run the full manual checklist from the spec's "Testing" section against the installed app, not `cargo run`.
- [ ] Run a final quality gate and a `/code-review`, and fix anything significant it finds.
- **Verify:** every box above is ticked and the last commit is clean.

## Risks and mitigations

| Risk | Mitigation |
|---|---|
| lifx-core 0.4 (2018 edition, released 2023) fails to build or has a decoding bug | Step 4's round-trip tests catch this early. The fallback is to hand-encode the six messages in `protocol.rs`, which has the same interface. |
| Broadcast discovery is blocked by the mesh or router | `setup --ip` works with no broadcast at all. A DHCP reservation is recommended in the README. |
| The tinted, non-template icon is unreadable on some menu-bar backgrounds | Step 8 checks the PNGs on light and dark backgrounds before any widget code exists. The outline colours can be tuned. |
| The `IconMenuItem` dot plus "✓" prefix looks odd | Step 10 checks it visually. The fallback is `CheckMenuItem` without dots. |
| The bulb reports slightly different HSBK than was set | Matching tolerances (Step 3). Step 6 checks them against the real bulb. |

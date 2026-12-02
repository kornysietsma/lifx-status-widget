# LIFX Status Widget: Specification

## Purpose

A single LIFX bulb outside Korny's office shows his work status. Today it is driven by shell scripts (`~/laptop-config/liberis-2024/bin/status_*.sh`) that `curl` the LIFX cloud HTTP API. This project replaces those scripts with:

1. **A macOS menu-bar app** that shows the bulb's current status as a tinted bulb icon, with a drop-down menu for picking a status.
2. **A small CLI** that sets or reads the status from the terminal. It replaces the shell scripts.

Both talk to the bulb **directly over the LAN protocol** (UDP), with no cloud API, API token or dependency on LIFX's servers.

This is a **personal project**: one user, one bulb, installed from source. Keep it simple. The tests should cover the pure logic and nothing more. The packaging should be no more than the hand-built `.app` approach the MPD project already uses.

## Non-goals (v1)

- Multiple bulbs, groups, or zones.
- Automatic status changes (calendar, mic/camera detection, sleep/lock). These are recorded as future ideas only.
- A URL scheme, global hotkeys or a login-item installer.
- Signed or notarised distribution.
- Any use of the LIFX cloud API.

## Starting point: copy the MPD controller as a template

`/Users/korny/Dropbox/prj/dev/2026/rust-mpd-controller` already solves the menu-bar plumbing. **Copy** the relevant parts into this new, independent repo. Do not create a shared crate between the two projects. Strip out everything specific to MPD.

Bring across:

- The `tao` event loop plus `tray-icon` setup from `crates/controller/src/main.rs`. Note the comment in its `Cargo.toml`: **do not** add `muda` as a direct dependency. Use `tray_icon::menu`.
- The pattern of a pure menu model plus a thin render (`menu.rs`).
- TOML config loading with defaults (`config.rs`).
- Logging setup (`simplelog`).
- `install.sh`: hand-assembled `.app` bundle, ad-hoc `codesign`, copied to `/Applications`. Remove the URL-scheme registration and its message.
- `assets/Info.plist` (set `LSUIElement` so the app has no Dock icon, and remove the `CFBundleURLTypes`) and an app icon.
- The relevant parts of `docs/implementation-details.md`, such as Dock icon and Launch Services quirks.
- The README tone and warnings ("personal tool, shared for ideas").

Do not bring across: `mpd_client`, `albumdb`, `album-tool`, `mpd-conf`, the URL scheme, clipboard support, or tokio (see Threading).

Per Korny's Dropbox convention, before the first build run `mkdir target && xattr -w com.dropbox.ignored 1 target`.

## Workspace layout

A Cargo workspace (edition 2024, resolver 3), with license and authors matching the MPD project:

| Crate | Kind | Responsibility |
|---|---|---|
| `crates/lifx-status` | lib | Config loading, the status model, colour↔status matching, and the LAN client (discovery, get state, set state). Shared by both binaries. |
| `crates/widget` | bin | The menu-bar app, `LifxStatus.app`. |
| `crates/cli` | bin | The `lifx-status` command-line tool. |

## LIFX LAN protocol

### Library choice

Use **[`lifx-core`](https://docs.rs/lifx-core)** (0.4.x, MIT/Apache-2.0) for message types and for encoding and decoding packets. It is the only maintained-ish Rust crate that implements the LAN protocol. The others found (`lifx-rs`, `lifxi`) wrap the HTTP API. `lifx-core` deliberately does **not** do networking, so this project writes a small UDP layer around it. With one bulb that layer is only a few dozen lines.

`lifx-core` was last released in January 2023. The LAN protocol is stable, so that is acceptable. If it fails to build or is missing a message we need, the fallback is to hand-encode the handful of messages below from the official docs at <https://lan.developer.lifx.com>. Only about six message types are needed.

### Transport

- UDP, bulb port **56700**. Bind a local socket on an ephemeral port.
- Every request sets the frame `target` to the bulb's MAC (`d0:73:d5:5b:c3:8d`, from config), a random `source` and an incrementing `sequence`. Replies are matched on `source` and `sequence`.
- Requests that change state set `ack_required`. Wait for `Acknowledgement` with a short timeout (default 500 ms) and retry up to 3 times. UDP is lossy, so retries are expected rather than exceptional.
- Use plain blocking `std::net::UdpSocket` with read timeouts. There is no need for async.

### Messages used

| Purpose | Send | Reply |
|---|---|---|
| Discovery | `GetService`, broadcast to `255.255.255.255:56700` | `StateService` (from the bulb's IP, with its MAC in the header) |
| Read state | `LightGet` | `LightState`: HSBK colour, power level, label |
| Set colour | `LightSetColor` (HSBK plus fade duration) | `Acknowledgement` |
| Set power | `LightSetPower` (level 0 or 65535, plus duration) | `Acknowledgement` |

Setting a status that is "on" sends `LightSetColor` and then `LightSetPower(65535)`. If the bulb is currently off, set the colour with a zero duration **before** powering on, so it does not flash its old colour. Setting `off` sends only `LightSetPower(0)`.

### Finding the bulb

The **CLI owns bulb selection**. `lifx-status setup` scans the network, lets you choose a bulb, and writes both its `mac` and `ip` into the config (see CLI below). After that, both binaries start from the IP in the config.

The shared lib provides:

- `scan(timeout) -> Vec<Device { mac, ip, label }>`: broadcast `GetService`, collect the `StateService` replies for about 1 second, then send `GetLabel` to each device found.
- `find_by_mac(mac) -> Option<Ip>`: a `scan` that stops at the first matching MAC.

At runtime:

1. Talk to `bulb.ip` from the config.
2. If it gets no reply after all retries, quietly try `find_by_mac(bulb.mac)`. If that finds the bulb, cache the new IP **in memory** and carry on. Log the change. Neither binary rewrites the config in this case; `lifx-status setup` is the only thing that writes it.
3. If that also fails, the bulb is **unreachable**. The widget shows the unreachable icon and keeps polling. The CLI exits with code 2 and a message suggesting `lifx-status scan` or `lifx-status setup`.

If the config has no `[bulb]` section, nothing has been set up yet. The widget shows the unreachable icon with a disabled menu row reading "Not set up: run `lifx-status setup`". The CLI's status commands exit 1 with the same hint.

## Configuration

One TOML file, shared by the widget and the CLI, at `~/.config/lifx-status/config.toml`. You hand-edit the statuses and behaviour settings. The `[bulb]` section is normally written by `lifx-status setup`, though you can edit it by hand too. If the file is missing, both binaries use the built-in default statuses and behaviour shown below, but with no `[bulb]` section, so they report "not set up". The first time `setup` runs, it creates the file with this full example content.

```toml
# Written by `lifx-status setup`; safe to edit by hand.
[bulb]
mac = "d0:73:d5:5b:c3:8d"
ip = "192.168.1.50"
label = "Office"         # informational only

[behaviour]
poll_interval_secs = 30
fade_ms = 500            # transition duration for colour/power changes
timeout_ms = 500         # per-attempt reply timeout
retries = 3

# Order here is menu order. `name` is what the CLI accepts (case-insensitive).
# hue: 0-360 degrees, saturation & brightness: 0.0-1.0, kelvin: 1500-9000
[[status]]
name = "Working"
hue = 180          # cyan
saturation = 1.0
brightness = 0.5
kelvin = 3500

[[status]]
name = "Meeting"
hue = 36           # LIFX's "orange"
saturation = 1.0
brightness = 0.5
kelvin = 3500

[[status]]
name = "Chat"
hue = 120          # green
saturation = 1.0
brightness = 0.5
kelvin = 3500

[[status]]
name = "Casual"
hue = 280          # purple
saturation = 1.0
brightness = 0.5
kelvin = 3500

[[status]]
name = "Do Not Disturb"
hue = 0            # red
saturation = 1.0
brightness = 0.5
kelvin = 3500
```

- **Off** is built in. It is always the last menu item, is always accepted by the CLI as `off`, and is not configurable.
- Status names for the CLI are matched case-insensitively, with spaces and hyphens treated as the same, so `do-not-disturb` matches `Do Not Disturb`. An optional `aliases = ["dnd"]` field per status would be cheap to add.
- The initial hue values are LIFX's own named colours, the ones the old scripts used. Confirm the brightness on the real bulb and tweak it in config.
- If the config is invalid (bad TOML, out-of-range values, duplicate names), the widget logs the error and uses the defaults. It also shows "⚠ Config error, using defaults" as a disabled menu row. The CLI prints the error and exits non-zero.

## Mapping bulb state back to a status

This is pure logic in the `lifx-status` lib and is unit-tested.

Given a `LightState`:

1. Power level 0 → **Off**.
2. Otherwise, compare the colour to each configured status. It matches if the hue is within ±5°, using circular distance so that 358° matches 0°, **and** saturation is within ±0.05 **and** brightness is within ±0.05. Kelvin is ignored when saturation is above 0.1. The first match wins.
3. No match → **Custom**, and the icon is tinted to the actual bulb colour.

The tolerances absorb the rounding that comes from converting floating-point values to the bulb's 16-bit HSBK.

## Menu-bar widget (`LifxStatus.app`)

### Icon

A lightbulb glyph drawn at runtime, tinted to the current state. It is **not** a template image, because the colour carries the meaning.

| State | Icon |
|---|---|
| A status, or Custom | Bulb filled with the bulb's actual colour (HSB → RGB, with brightness scaled up for visibility so a 50% bulb doesn't look muddy) |
| Off | Outline bulb, no fill, in a neutral grey that reads in both light and dark menu bars |
| Unreachable | Outline bulb with a small slash or "?" badge |
| Starting up | Outline bulb, as for Off |

To implement this, **draw the bulb in code**, with no image assets: a simple antialiased shape of a round glass, a neck and a screw base, rendered into an RGBA buffer at the required size and colour and passed to `tray_icon::Icon::from_rgba`. The same renderer generates the app icon. Rebuild the icon only when the colour actually changes.

Tooltip: `LIFX: Meeting`, `LIFX: Custom`, `LIFX: Off`, or `LIFX: unreachable`.

### Menu

```
Status: Meeting                 (disabled; "Unreachable" when it can't be reached)
──────────────
✓ ● Working
  ● Meeting
  ● Chat
  ● Casual
  ● Do Not Disturb
  ○ Off
──────────────
Refresh now
Quit
```

- Each status row is a `CheckMenuItem`, or an `IconMenuItem` with a small coloured-dot icon if checkmarks and icons can't be combined cleanly. Prefer showing the dot. Only the current status is checked. When the state is Custom or unreachable, nothing is checked.
- Clicking a status sends the change to the bulb. **Optimistically** update the icon and checkmark, then reconcile with an immediate read-back once the acknowledgement arrives (or once retries fail).
- **Refresh now** forces an immediate poll, including rediscovery if the bulb is unreachable.
- **Picking up config changes:** there is no "Reload config" item. On every poll, the worker checks the config file's modification time. If it has changed, the worker reloads the file, sends the new status list to the main thread to rebuild the menu, and uses the new bulb IP and MAC. This means that after `lifx-status setup`, or a hand edit, the widget catches up within one poll interval, or straight away with **Refresh now**.

### Polling

- Poll with `LightGet` every `poll_interval_secs` (30 s by default), plus immediately at startup and after every change.
- Also poll when the Mac wakes from sleep, if tao or AppKit exposes that cheaply. If not, the 30 s poll covers it.
- While unreachable, keep polling at the same interval. Each failed poll tries discovery once.

### Threading

This copies the MPD app's split, without tokio:

- **Main thread**: the `tao` event loop, which owns the tray icon and menu (tray-icon requires this).
- **One worker thread**: owns the UDP socket and the bulb IP cache. It receives commands (`Set(status)`, `Poll`) on a `std::sync::mpsc` channel, using `recv_timeout(poll_interval)` so the timeout doubles as the poll timer. It sends `StateUpdate { state: Status | Custom(hsbk) | Off | Unreachable }` back to the main thread via `EventLoopProxy`.
- Menu clicks never block the event loop.

### Logging

Use `simplelog`, as in the MPD app, writing to `~/Library/Logs/LifxStatus.log`. Log discovery results, changes of IP, send failures and retries, and config errors.

## CLI (`lifx-status`)

It uses the same config and the same lib, and talks to the bulb directly. It is independent of the widget: the widget does not need to be running, and the widget picks up CLI changes on its next poll.

```
lifx-status <status-name>     # e.g. `lifx-status meeting`, `lifx-status do-not-disturb`
lifx-status off
lifx-status get               # prints current status name, "Custom (h,s,b,k)", "Off"
lifx-status list              # prints configured statuses with their HSBK
lifx-status scan              # broadcasts, prints every LIFX device found (MAC, IP, label, current colour/power)
lifx-status setup             # scan, choose a bulb, write it into config.toml
lifx-status setup --ip 192.168.1.50   # skip the scan: ask that IP for its MAC/label, write both
```

- Use `clap` (derive) for argument parsing.
- Exit codes: 0 on success, 1 for an unknown status, bad config or "not set up", and 2 if the bulb is unreachable.

### `scan`

This is read-only. It prints a table and changes nothing:

```
#  MAC                IP              Label    State
1  d0:73:d5:5b:c3:8d  192.168.1.50    Office   Meeting   ← configured
2  d0:73:d5:11:22:33  192.168.1.61    Lounge   Off
```

The "← configured" marker appears when a device's MAC matches the config. If the IP has drifted, it says so: `← configured (config has 192.168.1.44)`.

### `setup`

1. Run `scan`, print the same numbered table, and prompt `Use which bulb? [1-2]`. Use a plain stdin prompt; there's no need for a TUI crate. With exactly one device found, it still asks for confirmation (`Use "Office" (d0:73:…)? [Y/n]`). With none found, it says so and suggests `--ip`, in case broadcast is blocked on the network.
2. **Flash the chosen bulb** briefly to confirm it's the right one: save its state, set it to bright white for about 1 s, then restore the saved state.
3. Write `mac`, `ip` and `label` into the `[bulb]` section of the config:
   - If the file doesn't exist, create it (and `~/.config/lifx-status/`) with the full default example, including the statuses.
   - If it does exist, edit it with **`toml_edit`** so that comments, the order of statuses and any hand edits are preserved. Only the `[bulb]` table is touched.
4. Print what was written and a reminder that the widget picks up the change on its next poll.

Pinning the IP with a DHCP reservation on the router is still worth doing. If you don't, the widget's quiet re-find by MAC covers address changes until you next run `setup`.
- `install.sh` builds the CLI and copies it to `~/.local/bin/lifx-status`, or wherever Korny keeps personal binaries. Existing shell aliases can then point at it in place of the old scripts.

## Testing

Keep it light, matching the MPD project:

- Unit tests in the `lifx-status` lib for:
  - parsing the config and applying defaults
  - rejecting invalid config
  - matching state to status, including hue wrap-around, tolerance edges, Off and Custom
  - HSB↔u16 conversions
  - normalising CLI names
  - updating `[bulb]` with `toml_edit`: creating a new file, and updating an existing file while its comments and status entries survive byte-for-byte
- One unit test that round-trips the encoding of each message used, through `lifx-core`.
- No GUI or network tests. Manual checks against the real bulb:
  - set each status from the menu and from the CLI
  - change the colour in the LIFX phone app and see the widget pick it up within 30 s
  - unplug the bulb and see the unreachable icon, then plug it back in and see it recover
  - with a deliberately wrong `ip` in the config, confirm the MAC fallback finds the bulb
  - run `setup` while the widget is running, and confirm the widget picks up the new config without a restart

## Documentation

- `README.md`: what it is, the personal-tool warning, how to install, the config file, CLI usage.
- `docs/architecture.md`: the crate breakdown and threading model, with a short mermaid sequence diagram like the MPD one.
- `docs/lifx-lan-notes.md`: the protocol details learned while building it (framing, ack and retry behaviour, discovery quirks, HSBK ranges), since sharing ideas is a goal.
- `docs/future_expansions.md`: the deferred ideas listed below.

## Future expansions (explicitly deferred)

- Automatic changes: turn off when the Mac sleeps, locks or quits the app. Switch to Meeting during calendar events or while the mic or camera is in use.
- A `lifxstatus://` URL scheme, for Raycast, Shortcuts and links.
- Global hotkeys per status.
- An install option that registers the app as a login item.
- Breathing or pulsing effects, such as a pulsing red for Do Not Disturb, via `SetWaveform`.

## Suggested build order

1. Workspace skeleton, config and the status model, with unit tests.
2. LAN client in the lib, plus the CLI's `scan`, `setup`, `get` and `set`. Prove it against the real bulb first, because this is where the real risk is. Doing this also produces a real config file for the widget to use.
3. Copy and strip the MPD menu-bar scaffolding. Static menu, with clicks calling the lib.
4. Worker thread, polling, state mapping and the tinted icon.
5. `install.sh` for the app and the CLI, then the docs.

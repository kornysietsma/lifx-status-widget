# Implementation details

Notes on the things that took real digging. Most of the tray and menu lessons
came from `rust-mpd-controller` and were carried over deliberately. They're recorded
here so a future change doesn't accidentally undo one of them.

For protocol-level notes, see [lifx-lan-notes.md](lifx-lan-notes.md).

## macOS Local Network permission

On recent macOS, an app has to be granted **Local Network** permission before it
can send to devices on the LAN. Without it, every UDP send (broadcast and
unicast) fails with `No route to host (os error 65)`.

This one is easy to miss, because **the same code works when run from
Terminal**: the permission belongs to the *responsible* app, and Terminal (or
iTerm, WezTerm and so on) already has it. So `cargo run -p widget` and the CLI work,
while the installed `LifxStatus.app` fails.

Fixes:

- `Info.plist` has `NSLocalNetworkUsageDescription`, so macOS prompts with a
  sensible explanation on first launch.
- `install.sh` prints a reminder of where to find the setting.
- The client counts a failed `send_to` (unicast *or* discovery broadcast) as a
  missed reply rather than a hard error, so you see "unreachable" (and the log says why) instead of a crash.

The app is ad-hoc signed, and each `install.sh` produces a new signature, so
macOS *may* ask again after a reinstall. If the icon shows unreachable after
an install, check System Settings → Privacy & Security → Local Network.

## `LSUIElement = true` is not enough to hide the Dock icon

`tao`'s event loop sets `NSApplicationActivationPolicyRegular` at runtime,
which overrides `Info.plist` and adds a Dock icon. `main.rs` therefore also
calls `event_loop.set_activation_policy(ActivationPolicy::Accessory)`. Both are
needed.

## `tray-icon` / `muda` sharp edges

- **Don't add `muda` as a direct dependency.** `tray_icon::menu` re-exports
  it, and a second resolved muda version makes menu clicks silently stop
  arriving, because muda's event handling is process-global.
- **`muda::Menu::new` panics off the main thread**, and `cargo test` runs
  tests on worker threads. That's why `menu.rs` is split into a pure `model()`,
  which is tested, and a decision-free `render()`. Keep every condition in `model()`.
- **There's no menu-open hook, and the menu can't change while it's open.** Clicks are
  delivered after the menu's modal tracking loop ends. So freshness comes from
  polling ahead of time, and the optimistic redraw after a click can't race the
  open menu.
- **No checkmark and icon on the same item.** muda's `CheckMenuItem` has no
  icon and `IconMenuItem` has no check. The current status is therefore shown as a tick
  drawn *inside* its coloured dot. A "✓ " text prefix was the alternative, but it misaligns
  the labels.
- **Menu icons are fixed at 18pt high** (muda passes `Some(18.)` to
  `to_nsimage`), so the dots are rendered at 36 px for Retina screens.

## The icon is not a template image

macOS template images adapt to light and dark menu bars automatically, but they're
monochrome, and here the colour *is* the information. The filled bulb gets a
darker rim so pale colours still show on a light menu bar. The outline and base
use a mid-grey (`#8e8e93`) that reads on both. Check any change with
`cargo run -p widget --example render_icons` and `target/icons/preview.png`.

## Panics inside the event loop abort silently

`tao` calls our closure from Objective-C callbacks, which Rust can't unwind
across, so a panic aborts the process before the default handler prints
anything. `main.rs` installs a panic hook that logs the panic message to
`~/Library/Logs/LifxStatus.log` first.

## Config errors at runtime keep the previous settings

If the config file becomes invalid while the widget is running, the worker keeps the
last good config, bulb included, and only sets an error flag. Falling back to the
defaults would lose the `[bulb]` section, so a typo would make the widget
claim it's "Not set up". Only a config that's already broken *at startup* falls back to the defaults.

## `setup` inserts `[bulb]` as text

When the config has no `[bulb]` table, `toml_edit` would place a new one
above the file's leading comment block, because that comment is part of the
first table's decor. Instead, `config_write` inserts an empty `[bulb]` header
as text just before the first table header, then fills in the values with
`toml_edit`. That keeps the header comment at the top of the file.

## Development gotcha

`cargo clippy` checks the code but doesn't rebuild the binaries. Run
`cargo build` (or `cargo run`) before any manual test, or you'll be running a
stale executable.

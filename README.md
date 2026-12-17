# LifxStatus

A macOS menu-bar widget and a small CLI that set a single LIFX bulb to a
"work status" colour: Working, Meeting, Do Not Disturb and so on. It talks to
the bulb **directly over the LIFX LAN protocol** (UDP), so there's no cloud
API, no API token, and it doesn't depend on LIFX's servers.

I have one bulb outside my office door that tells people whether they can
come in. This replaced a handful of shell scripts that `curl`ed the LIFX cloud
API.

![Bulb icons on light and dark menu bars](docs/images/icons.png)

*Menu-bar icons: the five default statuses, a custom colour, Off and Unreachable, then three timed statuses.*

> [!WARNING]
> This is a personal tool! I am sharing it in case others find the code useful, but it
> is deliberately written just for me, for one bulb, and has no security guarantees.

I'm not planning to maintain this as an open-source tool. It's more an example of how easily
you can build personal tools these days with AI tools: sometimes it's easier to write the tool you want
than to hunt for one someone else maintains.

> [!NOTE]
> Most of this was written by Claude Code. I applied a human-in-the-loop check
> at all stages, so it is not "vibe coded", but I haven't applied as much
> rigour as I would for commercial code. If you don't like AI-written code,
> I suggest you look elsewhere.

Testing and documentation are intentionally light: enough to be reliable
for daily personal use, not production-grade.

## Install

You need a Rust toolchain and macOS. Then:

```sh
./install.sh
```

This builds and installs:

- `LifxStatus.app` into `/Applications`: the menu-bar widget, with no Dock icon.
- `lifx-status` into `~/.local/bin`: the CLI.

Then choose your bulb:

```sh
lifx-status setup
```

This scans the network, asks which bulb to use, flashes it so you can see it's
the right one, and writes `~/.config/lifx-status/config.toml`.

Launch LifxStatus from `/Applications` or Spotlight. **On first launch macOS asks
whether LifxStatus may find devices on your local network; allow it.** Without
that permission the app can't reach the bulb and shows it as unreachable. If
you missed the prompt, turn LifxStatus on under System Settings → Privacy &
Security → Local Network. Add the app to your Login Items if you want it
to start automatically.

It's worth giving the bulb a fixed IP with a DHCP reservation on your router.
If you don't, both the widget and the CLI search for the bulb by MAC address
whenever its IP stops answering.

## The menu-bar widget

The icon is a bulb tinted with the bulb's actual colour, an empty outline
when it's off, and a slashed outline when it can't be reached (or isn't set up
yet). A small clock beside the bulb means the current status is timed. Clicking it shows:

- **Status:** the current status name, "Custom" for a colour that matches no
  status (for example, one set from the LIFX phone app), "Bulb unreachable" or "Not set up".
- **Each status**, with a coloured dot. The current one has a tick in its dot.
- **Off**.
- **Back to … now** and **Change end time**, while a timed status is running (see below).
- **Refresh now**, which reads the bulb immediately.
- **Quit**.

The widget reads the bulb every 30 seconds, so changes made from the
phone app or the CLI show up within that time. It also notices edits to the config
file without a restart. Its log is at `~/Library/Logs/LifxStatus.log`. To get
debug logging, launch it with `RUST_LOG=debug`.

### Timed statuses

A status with `duration_mins` in the config (by default Meeting and Do Not Disturb, for an hour)
ends by itself: the menu shows "Meeting until 1:00pm", and then the bulb goes
back to the last untimed status. **Back to … now** ends it early, and **Change end
time** picks a new end or removes it. Untimed statuses have **Set end time** instead.

Picking another status, or changing the bulb from the phone app or the CLI, cancels the
timer. If the Mac is asleep or the bulb is unreachable at the end time, the bulb
is set back as soon as possible afterwards. A running timer is kept in `timer.toml`, next to the
config file, so it survives a restart. Only the widget runs timers:
`lifx-status meeting` sets an untimed status.

## The CLI

```sh
lifx-status meeting            # set a status by name (case and -/_/space don't matter)
lifx-status do-not-disturb
lifx-status off
lifx-status get                # print the current status, e.g. "Meeting" or "Custom (hue 194, …)"
lifx-status list               # show the configured statuses
lifx-status scan               # list every LIFX device on the network
lifx-status setup              # choose a bulb and save it to the config
lifx-status setup --ip 1.2.3.4 # the same, without broadcast discovery
```

Add `-v` for debug logging (packets, retries, discovery), or `--config PATH` to use
a different config file. Exit codes: `0` for success, `1` for a bad status name, bad config or not set
up, and `2` when the bulb is unreachable.

## Configuration

`~/.config/lifx-status/config.toml` is shared by the widget and the CLI. `setup`
writes `[bulb]`; everything else is yours to edit. `setup` preserves your edits
and comments.

```toml
[bulb]                     # written by `lifx-status setup`
mac = "d0:73:d5:5b:c3:8d"
ip = "192.168.86.40"       # optional: found by MAC if missing or stale
label = "LIFX status light"

[behaviour]
poll_interval_secs = 30
fade_ms = 500              # colour/power transition time
timeout_ms = 500           # per-attempt reply timeout
retries = 3

# Menu order. hue 0-360, saturation & brightness 0-1, kelvin 1500-9000.
[[status]]
name = "Meeting"
aliases = ["mtg"]          # optional extra CLI names
hue = 36
saturation = 1.0
brightness = 0.5
kelvin = 3500
duration_mins = 60         # optional: how long the widget keeps it (1-1440)
```

If there are no `[[status]]` entries, you get the defaults: Working (cyan), Meeting (orange), Chat
(green), Casual (purple) and Do Not Disturb (red). Off is always available. A broken
config is reported, not fatal: the widget shows "⚠ Config error (see log)" and
carries on with its previous settings.

## More docs

- [docs/architecture.md](docs/architecture.md): the crates, modules and threading model.
- [docs/lifx-lan-notes.md](docs/lifx-lan-notes.md): what I learned about the LIFX
  LAN protocol and the `lifx-core` crate.
- [docs/implementation-details.md](docs/implementation-details.md): the
  macOS and tray-icon problems that took some digging.
- [docs/future_expansions.md](docs/future_expansions.md): deferred ideas.
- [spec.md](spec.md) and [plan.md](plan.md): the original spec and build plan.

## Licence

MIT. See [LICENSE](LICENSE).

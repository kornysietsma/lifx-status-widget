# Future expansions

Deliberately left out of v1, to keep it simple. None of these are planned;
they're here in case I want them later.

## Automatic status changes

- **Turn off on sleep, lock or quit.** This needs AppKit notifications
  (`NSWorkspace` sleep and screen-lock notifications), which `tao` doesn't expose.
- **Meeting during calendar events.** EventKit, plus a permission prompt.
- **Meeting while the mic or camera is in use**, for Zoom or Meet calls. CoreAudio
  and CoreMediaIO have "device is running somewhere" properties.

## Timed statuses

- A notification a few minutes before a timed status ends, in case a meeting overruns.
- `lifx-status meeting --for 1h`. The CLI exits straight away, so it would have to
  hand the timer over to the widget.

## Refresh on wake

The widget doesn't refresh when the Mac wakes from sleep, because `tao` has no
wake event. The 30-second poll covers it. An `NSWorkspaceDidWakeNotification`
observer would make it immediate.

## Known small glitch

If you click a status while a slow poll is in progress (for example, while the bulb is
being re-found), that poll's result can briefly flip the icon back to the old
status before the post-set read-back corrects it, within about a second. Fixing it
would mean tagging updates with a generation number. Not worth it for now.

## Other ways to set the status

- A `lifxstatus://meeting` URL scheme, for Raycast, Shortcuts and links.
  `rust-mpd-controller` shows how: `tao` delivers `Event::Opened`.
- Global hotkeys for each status.

## Install and packaging

- An `install.sh` option to register the app as a login item.
- A stable signing identity, so macOS's Local Network permission survives
  reinstalls.

## Effects

- A slow pulse for Do Not Disturb, using `SetWaveform`.

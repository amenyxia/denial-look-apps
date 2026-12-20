# Denial Look Apps

Apps for Linux phones drawn with Denial's own UI toolkit -
[GPUI](https://github.com/denialwm/gpui) plus
[`denial-look` / `denial-look-gpui`](https://github.com/denialwm/denial-apps) -
so they share the shell's mobile materials: islands, glass groups, chips and
the same icons, motion and typography.

| App | What it does |
| --- | --- |
| [`audio-share`](apps/audio-share) | Client for [Audio Share](https://github.com/mkckr0/audio-share): listens to a server's audio over the network, with MPRIS so Denial's media card and lock screen control it. |
| [`clockwork`](apps/clockwork) | Clocks, alarms with a background daemon, timer and stopwatch. |
| [`files`](apps/files) | File manager for local folders, network shares and the trash, with thumbnails and a destination picker. |
| [`gallery`](apps/gallery) | Photo gallery for the pictures in `~/Pictures`: albums, favorites, and a full-screen viewer with pinch zoom and swipes between photos. |
| [`video-player`](apps/video-player) | Video player with a libmpv backend and a GPUI frontend: local files and network URLs, touch controls, scrubbing and preferences. |

## Building

The toolkit is not on crates.io, so GPUI comes from a sibling checkout with
our small patches applied:

```sh
git clone https://github.com/coffeecode3d/denial-look-apps
git clone https://github.com/denialwm/gpui gpui-ashare
cd gpui-ashare
git apply ../denial-look-apps/patches/gpui-subsurface.patch
git apply ../denial-look-apps/patches/gpui-text-input-panel.patch
git apply ../denial-look-apps/patches/gpui-touch-pinch.patch
cd ..

cargo build --release -p audio-share-gpui
cargo build --release -p clockwork
cargo build --release -p files-gpui
cargo build --release -p gallery-gpui
cargo build --release -p video-player-gpui
```

`vendor/` carries the `denial-look` and `denial-look-gpui` libraries from
[denial-apps](https://github.com/denialwm/denial-apps), pointed at the same
GPUI checkout. The subsurface patch only *adds* API (it exposes the window's
Wayland surface and lets an app create a subsurface), so a patched GPUI still
works for every other GPUI app. The text-input panel patch binds
text-input-v3 at version 2 and sends `show_input_panel`/`hide_input_panel`
on request, which Denial's phone compositor needs before it raises the
on-screen keyboard for a tapped text field. The touch pinch patch teaches
GPUI's touch recognizer two-finger pinch: a second finger landing during a
single-finger gesture cancels it and reports the pair's spreading as
`PinchEvent`s, so `.on_pinch` works on a touchscreen like it does on a
trackpad.

Rust 1.100 or newer, a Wayland session, `alsa-lib` (Audio Share links
libasound) and `mpv` (Video links libmpv) are required. The workspace
`Cargo.toml` assumes the `gpui-ashare` checkout is a sibling of this repo;
adjust the path if yours is elsewhere.

## Releases

GitHub releases carry aarch64 Linux builds (the architecture of the Denial
phones these are made for), with the desktop entries, icons and service units.

## License

Each app keeps its own license:

- Audio Share: Apache-2.0 (it speaks the protocol of the Apache-2.0
  [Audio Share](https://github.com/mkckr0/audio-share) project)
- Clockwork: GPL-3.0-or-later (it links Denial's GPL toolkit)
- Files: GPL-3.0-or-later (it links Denial's GPL toolkit)
- Gallery: GPL-3.0-or-later (it links Denial's GPL toolkit)

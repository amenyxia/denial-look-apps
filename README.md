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
| [`video-player`](apps/video-player) | Video player with a libmpv backend and a GPUI frontend: local files and network URLs, touch controls, scrubbing and preferences. |

## Building

The toolkit is not on crates.io, so it comes from sibling checkouts:

```sh
git clone https://github.com/coffeecode3d/denial-look-apps
git clone https://github.com/denialwm/gpui
git clone https://github.com/denialwm/denial-apps
cd denial-look-apps

cargo build --release -p audio-share-gpui
cargo build --release -p clockwork
```

Rust 1.100 or newer, a Wayland session, and `alsa-lib` (Audio Share links
libasound). The workspace `Cargo.toml` assumes the three checkouts are
siblings; adjust the paths if yours are elsewhere.

## Releases

GitHub releases carry aarch64 Linux builds (the architecture of the Denial
phones these are made for), with the desktop entries, icons and service units.

## License

Each app keeps its own license:

- Audio Share: Apache-2.0 (it speaks the protocol of the Apache-2.0
  [Audio Share](https://github.com/mkckr0/audio-share) project)
- Clockwork: GPL-3.0-or-later (it links Denial's GPL toolkit)

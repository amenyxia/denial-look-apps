# audio-share-gpui

A native Denial app for Audio Share, drawn with Denial's own UI toolkit:
Rust + [GPUI](https://github.com/denialwm/gpui) and the
[denial-apps](https://github.com/denialwm/denial-apps) libraries
(`denial-look`, `denial-look-gpui`). It uses the shell's mobile materials -
islands, glass, chips and the shared icons - so it looks and opens like the
phone's built-in apps.

It speaks the same protocol as the Android app and the original Audio Share
project, and plays the stream through ALSA, preferring PipeWire/PulseAudio so
the system volume and headphone routing apply.

| Home | Playing |
| --- | --- |
| ![Home](docs/home.png) | ![Playing](docs/playing.png) |

## Building

The toolkit is not on crates.io, so it comes from sibling checkouts:

```sh
# in a directory containing:
#   gpui/          git clone https://github.com/denialwm/gpui
#   denial-apps/   git clone https://github.com/denialwm/denial-apps
#   audio-share-gpui/   this directory
cd audio-share-gpui
cargo build --release
```

Rust 1.100 or newer, a Wayland session, and `alsa-lib` are required. The
`Cargo.toml` paths assume the three checkouts are siblings; adjust them if
yours are elsewhere.

## Installing on a phone

```sh
install -Dm755 target/release/audio-share-gpui /usr/lib/audio-share/audio-share-gpui
install -Dm644 packaging/io.github.mkckr0.AudioShare.desktop \
    /usr/share/applications/io.github.mkckr0.AudioShare.desktop
install -Dm644 packaging/io.github.mkckr0.AudioShare.svg \
    /usr/share/icons/hicolor/scalable/apps/io.github.mkckr0.AudioShare.svg
gtk-update-icon-cache -f /usr/share/icons/hicolor
update-desktop-database /usr/share/applications
```

The launcher picks the desktop entry up from `/usr/share/applications`.

Settings are kept in `$XDG_CONFIG_HOME/audio-share/gpui.conf`.

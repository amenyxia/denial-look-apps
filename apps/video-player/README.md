# Video

A video player for Denial phones: **libmpv** does the decoding and audio,
**GPUI** draws the window and all the touch controls.

The video itself is rendered by mpv through OpenGL into a Wayland subsurface
that GPUI creates beneath its own UI. The frame never passes through the CPU,
so playback is hardware-accelerated end to end (Mali GPU via Mesa), while the
GPUI controls are drawn on top of it.

- Plays local files and network URLs (HTTP, RTSP, ... whatever mpv handles)
- Touch controls: tap the video to show/hide them, drag the progress bar to
  scrub, ±10 s, play/pause, mute
- Double tap the sides of the video to seek (5/10/15/30 s, configurable),
  double tap the middle for fullscreen
- Speed presets, audio/subtitle track cycling
- Hardware decode toggle, showing the decoder mpv picked

## Requirements

- `mpv` (libmpv)
- `alsa-lib` (mpv's audio output goes through PipeWire/PulseAudio when present)
- A GPUI checkout with `patches/gpui-subsurface.patch` from this repository

## Build

Part of the [denial-look-apps](../../README.md) workspace:

```sh
cargo build --release -p video-player-gpui
```

## Install

```sh
install -Dm755 target/release/video-player-gpui /usr/lib/video/video-player-gpui
install -Dm644 packaging/io.github.coffeecode3d.Video.desktop /usr/share/applications/
install -Dm644 packaging/io.github.coffeecode3d.Video.svg /usr/share/icons/hicolor/scalable/apps/
update-desktop-database /usr/share/applications
gtk-update-icon-cache -f /usr/share/icons/hicolor
```

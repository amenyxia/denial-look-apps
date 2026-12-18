# Video

A video player for Denial phones: **libmpv** does the decoding and audio,
**GPUI** draws the window, the video surface and all the touch controls.

- Plays local files and network URLs (HTTP, RTSP, ... whatever mpv handles)
- Touch controls: tap the video to show/hide them, drag the progress bar to
  scrub, ±10 s, play/pause, mute
- Double tap the video to toggle fullscreen
- Speed presets, audio/subtitle track cycling
- Adjustable render width if playback stutters
- Shows the active hardware decoder (`hwdec-current`)

## Hardware acceleration

mpv is configured with `hwdec=auto`, so hardware decoding is used when the
device and codec offer it (V4L2/VA-API on ARM). The decoded frame is converted
to RGB and handed to GPUI as a texture, and the GPU scales and composites it to
the screen. GPUI on Linux only accepts CPU image buffers, so the conversion
step itself is not GPU-accelerated - lower the render width in the preferences
if a high-resolution video stutters.

## Dependencies

- `mpv` (libmpv) at runtime
- `alsa-lib` (mpv's audio output goes through PipeWire/PulseAudio when present)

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

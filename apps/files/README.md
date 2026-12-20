# Files

A file manager for Denial phones, drawn with GPUI and Denial's mobile
materials.

- Browses local folders, mounted network shares and the trash.
- List and grid views, sorted by name, size, modified time or kind.
- Thumbnails for pictures and video stills, cached on disk, including files on
  network shares.
- A hidden-files toggle, a thumbnails toggle, the default view and the
  interface size, kept in `~/.config/files/config.json`.
- Copy, move, rename, new folder, trash, permanent delete, restore and empty
  trash. Long press selects, and the browser doubles as a destination picker
  for copy and move.
- Network shares through GVfs: SMB, SFTP, FTP, WebDAV and HTTP, with saved
  servers and an optional remembered password.
- The system file picker: a `org.freedesktop.impl.portal.FileChooser`
  backend for the Desktop Portal. Apps can open files and folders or pick
  save locations and names in the same touch-friendly Files window, with
  long-press multi-selection, file-type filters, and the caller's choices.

## Installing

The desktop entry and icon go under `/usr/share/applications` and
`/usr/share/icons/hicolor/scalable/apps`:

```sh
install -Dm755 target/release/files-gpui /usr/lib/files/files-gpui
install -Dm644 packaging/io.github.coffeecode3d.Files.desktop \
  /usr/share/applications/io.github.coffeecode3d.Files.desktop
install -Dm644 packaging/io.github.coffeecode3d.Files.svg \
  /usr/share/icons/hicolor/scalable/apps/io.github.coffeecode3d.Files.svg
```

For the system file picker, install its portal descriptor and D-Bus
activation service, and route `FileChooser` to it in the desktop's portal
configuration:

```sh
install -Dm644 packaging/files.portal \
  /usr/share/xdg-desktop-portal/portals/files.portal
install -Dm644 packaging/org.freedesktop.impl.portal.desktop.files.service \
  /usr/share/dbus-1/services/org.freedesktop.impl.portal.desktop.files.service
```

Then add `org.freedesktop.impl.portal.FileChooser=files;gtk` under
`[preferred]` in `/usr/share/xdg-desktop-portal/denial-portals.conf` (or
your desktop's `*-portals.conf`) and restart `xdg-desktop-portal`. With no
`files` entry, the portal falls back to the next configured backend.

The network places need GVfs with the matching backend, such as `gvfs-smb`
for SMB, on the phone. Thumbnails for video need `ffmpeg`; pictures are
decoded in the app.

## Building

From the workspace root, with the `gpui-ashare` checkout beside it:

```sh
cargo build --release -p files-gpui
```

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).

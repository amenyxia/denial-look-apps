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

# Text Editor

A code editor for Denial phones, drawn with GPUI and Denial's mobile
materials.

<img src="../../docs/icons/text-editor.png" width="72" alt="Text Editor icon">

- Syntax highlighting for 18 languages: plain text, Rust, Python, JavaScript,
  TypeScript, JSON, TOML, Shell, C, C++, Markdown, CSS, HTML, YAML, Makefile,
  Go, Java and `.desktop` files. Languages are picked from the file extension
  or shebang, and colours follow Denial's light and dark appearance.
- Line numbers, soft wrapping, current-line tint, selection highlighting and a
  blinking cursor, with a monospace font chosen from the fonts installed on the
  device.
- Built-in file browser for local folders, with a "Continue editing" row when
  a document is still open. Portrait switches between browser and editor;
  landscape shows both side by side.
- Open, create, edit, save and save as, with an unsaved-changes sheet before
  replacing a dirty document, plus dirty/saved status, language chip and
  `Ln, Col` in the status bar.
- Undo and redo, word and line navigation, shift selection, select all, copy,
  cut and paste, IME/marked-text input with an underline, and on-screen
  keyboard support.
- Optional command-line arguments: pass a file path to open it directly, a
  directory to start the browser there, and `--fullscreen`.

![Text Editor](../../docs/screenshots/text-editor.png)

## Keyboard shortcuts

| Keys | Action |
| --- | --- |
| Ctrl+S / Ctrl+Shift+S | Save / Save as |
| Ctrl+N / Ctrl+O | New document / refresh browser |
| Ctrl+Z / Ctrl+Shift+Z or Ctrl+Y | Undo / Redo |
| Ctrl+A, Ctrl+C, Ctrl+X, Ctrl+V | Select all, copy, cut, paste |
| Arrows, Shift+Arrows, Home/End | Move and select |
| Ctrl+Left/Right, Ctrl+Backspace/Delete | Word movement and deletion |
| Enter, Tab, Backspace, Delete | Edit |

## Running

```sh
cargo run --release -p text-editor-gpui
# or open a file or folder directly:
cargo run --release -p text-editor-gpui -- ~/notes.rs
```

The window takes `--fullscreen`.

## Installing on a phone

```sh
install -Dm755 target/release/text-editor-gpui /usr/lib/text-editor-gpui/text-editor-gpui
install -Dm644 packaging/io.github.coffeecode3d.Editor.desktop \
  /usr/share/applications/io.github.coffeecode3d.Editor.desktop
install -Dm644 packaging/io.github.coffeecode3d.Editor.png \
  /usr/share/icons/hicolor/512x512/apps/io.github.coffeecode3d.Editor.png
gtk-update-icon-cache -f /usr/share/icons/hicolor
update-desktop-database /usr/share/applications
```

On Arch Linux ARM, `denial-look-apps` in `packaging/arch/` packages this and
the other apps into a pacman repository (see the top-level README).

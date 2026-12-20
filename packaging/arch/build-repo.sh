#!/usr/bin/env bash
# Builds the Arch Linux ARM packages for every app and updates the pacman
# repository database. Run after a release build of the workspace:
#
#   cargo build --release --workspace
#   packaging/arch/build-repo.sh [BIN_DIR] [REPO_DIR]
#
# BIN_DIR defaults to <repo>/target/release (on the phone pass the shared
# target's release directory). REPO_DIR defaults to <repo>/build/arch-repo and
# receives aarch64/ with the packages and denial-look.db.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
bin="${1:-$root/target/release}"
out="${2:-$root/build/arch-repo}"
archdir="$out/aarch64"

if [[ $(id -u) -eq 0 ]]; then
  echo "build-repo.sh: run as a regular user (makepkg refuses root)" >&2
  exit 1
fi

for required in audio-share-gpui calculator-gpui clockwork files-gpui gallery-gpui text-editor-gpui video-player-gpui; do
  if [[ ! -x "$bin/$required" ]]; then
    echo "build-repo.sh: missing $bin/$required (build the workspace first)" >&2
    exit 1
  fi
done

rm -rf "$out"
mkdir -p "$archdir"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

package() {
  local pkg="$1"
  shift
  local dir="$work/$pkg"
  mkdir -p "$dir"
  cp "$here/$pkg/PKGBUILD" "$dir/PKGBUILD"
  local asset
  for asset in "$@"; do
    cp "$asset" "$dir/"
  done
  (
    cd "$dir"
    CARCH=aarch64 PKGEXT=.pkg.tar.xz PKGDEST="$archdir" BUILDDIR="$work/build-$pkg" \
      makepkg --force --nodeps --noconfirm --ignorearch --cleanbuild \
      >"$work/$pkg.log" 2>&1 || { cat "$work/$pkg.log" >&2; exit 1; }
  )
  echo "built $(basename "$(ls "$archdir/${pkg}-"*.pkg.tar.* | head -n1)")"
}

apps="$root/apps"
package audio-share-gpui \
  "$bin/audio-share-gpui" \
  "$apps/audio-share/packaging/io.github.mkckr0.AudioShare.desktop" \
  "$apps/audio-share/packaging/io.github.mkckr0.AudioShare.png" \
  "$apps/audio-share/LICENSE"
package calculator-gpui \
  "$bin/calculator-gpui" \
  "$apps/calculator/packaging/io.github.coffeecode3d.Calculator.desktop" \
  "$apps/calculator/packaging/io.github.coffeecode3d.Calculator.png"
package clockwork \
  "$bin/clockwork" \
  "$apps/clockwork/packaging/io.github.coffeecode3d.Clockwork.desktop" \
  "$apps/clockwork/packaging/io.github.coffeecode3d.Clockwork.png" \
  "$apps/clockwork/packaging/clockwork-alarmd.service" \
  "$apps/clockwork/packaging/io.github.coffeecode3d.Clockwork.service" \
  "$apps/clockwork/LICENSE"
package files-gpui \
  "$bin/files-gpui" \
  "$apps/files/packaging/io.github.coffeecode3d.Files.desktop" \
  "$apps/files/packaging/io.github.coffeecode3d.Files.png" \
  "$apps/files/packaging/files.portal" \
  "$apps/files/packaging/org.freedesktop.impl.portal.desktop.files.service" \
  "$apps/files/LICENSE"
package gallery-gpui \
  "$bin/gallery-gpui" \
  "$apps/gallery/packaging/io.github.coffeecode3d.Gallery.desktop" \
  "$apps/gallery/packaging/io.github.coffeecode3d.Gallery.png"
package text-editor-gpui \
  "$bin/text-editor-gpui" \
  "$apps/text-editor/packaging/io.github.coffeecode3d.Editor.desktop" \
  "$apps/text-editor/packaging/io.github.coffeecode3d.Editor.png"
package video-player-gpui \
  "$bin/video-player-gpui" \
  "$apps/video-player/packaging/io.github.coffeecode3d.Video.desktop" \
  "$apps/video-player/packaging/io.github.coffeecode3d.Video.png"
package denial-look-apps

repo-add --nocolor --remove "$archdir/denial-look.db.tar.gz" "$archdir/"*.pkg.tar.*

# GitHub Pages does not serve symlinks usefully; pacman wants plain
# denial-look.db and denial-look.files names.
for name in denial-look.db denial-look.files; do
  if [[ -L "$archdir/$name" ]]; then
    target="$(readlink "$archdir/$name")"
    rm "$archdir/$name"
    cp "$archdir/$target" "$archdir/$name"
  fi
done

if [[ -f "$here/index.html" ]]; then
  cp "$here/index.html" "$out/index.html"
fi
if [[ -d "$root/docs/icons" ]]; then
  cp -r "$root/docs/icons" "$out/icons"
fi
if [[ -d "$root/docs/screenshots" ]]; then
  cp -r "$root/docs/screenshots" "$out/screenshots"
fi
touch "$out/.nojekyll"

echo "repository ready in $out"

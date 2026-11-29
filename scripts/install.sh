#!/bin/sh
# Build Sidechain and install it for this user: ~/.local/bin/sidechain, an app-launcher entry and
# an icon. Nothing system-wide, no background service. Run from the project folder.
set -e
cd "$(dirname "$0")/.."

need() { command -v "$1" >/dev/null 2>&1; }
missing=""
for p in cargo cc pkg-config mpv yt-dlp curl pw-record pw-dump pactl hyprctl xdg-open; do need "$p" || missing="$missing $p"; done
need node || need deno || need bun || missing="$missing nodejs"
if need pkg-config; then
  for lib in gtk4 gtk4-layer-shell-0 webkitgtk-6.0; do pkg-config --exists "$lib" || missing="$missing $lib"; done
fi
if [ -n "$missing" ]; then
  echo "Sidechain needs:$missing"
  echo "On Arch / Omarchy:  sudo pacman -S --needed base-devel rust mpv yt-dlp curl pipewire pipewire-pulse nodejs gtk4 gtk4-layer-shell webkitgtk-6.0 xdg-utils"
  echo "(hyprctl comes with Hyprland; Sidechain is built for Hyprland.)"
  exit 1
fi

cargo build --release
bin="$HOME/.local/bin"
apps="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
icons="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/scalable/apps"
mkdir -p "$bin" "$apps" "$icons"
install -m755 target/release/sidechain "$bin/sidechain.new" && mv "$bin/sidechain.new" "$bin/sidechain"
install -m644 assets/sidechain.svg "$icons/sidechain.svg"
cat > "$apps/io.github.CodeFu72.Sidechain.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Sidechain
GenericName=Music Rack
Comment=Your music in a studio rack that slides out when you step away
Exec="$bin/sidechain"
Icon=sidechain
Terminal=false
Categories=AudioVideo;Audio;Player;
StartupNotify=false
DESKTOP
command -v update-desktop-database >/dev/null && update-desktop-database "$apps" 2>/dev/null || true
echo "Installed. Open Sidechain from your app launcher, or run: sidechain"
echo "To remove it: scripts/uninstall.sh (your settings in ~/.local/share/sidechain stay unless you delete them)."

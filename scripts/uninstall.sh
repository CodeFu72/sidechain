#!/bin/sh
# Remove what scripts/install.sh added. Settings, patches and artist notes in
# ~/.local/share/sidechain are kept; delete that folder yourself if you want them gone.
pkill -x sidechain 2>/dev/null || true
rm -f "$HOME/.local/bin/sidechain"
rm -f "${XDG_DATA_HOME:-$HOME/.local/share}/applications/io.github.CodeFu72.Sidechain.desktop"
rm -f "${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/scalable/apps/sidechain.svg"
rm -rf "${XDG_CACHE_HOME:-$HOME/.cache}/sidechain"
command -v update-desktop-database >/dev/null && update-desktop-database "${XDG_DATA_HOME:-$HOME/.local/share}/applications" 2>/dev/null || true
echo "Sidechain removed. Your settings are still in ~/.local/share/sidechain."

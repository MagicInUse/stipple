#!/bin/sh
# Adds Stipple to your own programs and app menu. Needs no administrator rights.
# To take it out again: ./install.sh --remove
set -eu

data="${XDG_DATA_HOME:-$HOME/.local/share}"
config="${XDG_CONFIG_HOME:-$HOME/.config}"
program="$HOME/.local/bin/stipple"
entry="$data/applications/stipple.desktop"
icon="$data/icons/hicolor/256x256/apps/stipple.png"

if [ "${1:-}" = "--remove" ]; then
    rm -f "$program" "$entry" "$icon" "$config/autostart/stipple.desktop"
    echo "Stipple is removed. Your settings are still in $config/stipple."
    exit
fi

cd "$(dirname "$0")"
install -Dm755 stipple "$program"
install -Dm644 stipple.png "$icon"
mkdir -p "$(dirname "$entry")"
# The full path makes it work where ~/.local/bin is not searched for programs.
sed "s|^Exec=.*|Exec=\"$program\"|" stipple.desktop > "$entry"
echo "Stipple is in your app menu now."

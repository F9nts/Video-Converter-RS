#!/usr/bin/env bash

set -euo pipefail

APPDIR=/usr/local/share/video-converter
BINDIR=/usr/local/bin
APPDIR_DESKTOP=/usr/local/share/applications
DESKTOP_FILE="$APPDIR_DESKTOP/video-converter.desktop"
LAUNCHER="$BINDIR/video-converter"

SRC_DIR="$(cd "$(dirname "$0")" && pwd)"
SRC_APP="${CARGO_TARGET_DIR:-$SRC_DIR/target}/release/vertical_video"
if [ -f "$SRC_DIR/whisper_srt.py" ]; then
    SRC_HELPER="$SRC_DIR/whisper_srt.py"
else
    SRC_HELPER="$SRC_DIR/../whisper_srt.py"
fi

say() { printf '  %s\n' "$*"; }

if [ "$(id -u)" -ne 0 ]; then
    echo "error: needs root. Re-run as: sudo/doas $0" >&2
    exit 1
fi

if [ ! -f "$SRC_APP" ]; then
    echo "error: $SRC_APP not found. Build it first:" >&2
    echo "  cargo build --release" >&2
    exit 1
fi

if [ ! -f "$SRC_HELPER" ]; then
    echo "error: whisper helper not found at $SRC_HELPER" >&2
    exit 1
fi

echo "Installing Video Converter (GTK)"

say "creating $APPDIR"
mkdir -p "$APPDIR"

say "installing application"
install -m 755 "$SRC_APP" "$APPDIR/vertical_video"

say "installing whisper helper"
install -m 755 "$SRC_HELPER" "$APPDIR/whisper_srt.py"

say "linking $LAUNCHER"
mkdir -p "$BINDIR"
ln -sf "$APPDIR/vertical_video" "$LAUNCHER"

say "writing launcher entry"
mkdir -p "$APPDIR_DESKTOP"
cat > "$DESKTOP_FILE" <<EOF
[Desktop Entry]
Type=Application
Name=Video Converter
GenericName=Video Converter
Comment=Convert a clip to vertical video and add subtitles
Exec=$LAUNCHER
Icon=video-x-generic
Terminal=false
Categories=AudioVideo;Video;AudioVideoEditing;
Keywords=video;vertical;shorts;reel;subtitle;whisper;ffmpeg;
StartupNotify=true
EOF
chmod 644 "$DESKTOP_FILE"

if command -v update-desktop-database >/dev/null 2>&1; then
    say "refreshing desktop database"
    update-desktop-database "$APPDIR_DESKTOP" >/dev/null 2>&1 || \
        say "warning: update-desktop-database failed (log out and back in)"
else
    say "note: update-desktop-database not installed; log out and back in"
fi

echo
echo "Done. 'Video Converter' should now be in your application menu."

Mythos, generate descripton, make zero mistak!


Haiii this was a proprietary project, that I decided to open source, cause why not? I love FOSS mmpfhggf~
# Video Converter

Convert a clip to vertical video, and add subtitles with faster-whisper (Fuck OPENAI)

## What it does I think

1. Pick a video, Pick a size, Pick a backdrop
2. Convert, It writes `<name>_vertical.mp4` with [FFmpeg]
3. Add subtitles. It writes `<name>_vertical.srt` with Fatter-Whisper

Sizes: 1080x1920, 1080x1350, 1080x1080, 1440x2560, 1920x1080, 2560x1440.

Backdrops: blur, solid, cover, contain.

## Needs

- [Rust](https://www.rust-lang.org/) (stable)
- [GTK 4](https://www.gtk.org/) (4.10+, dev headers) and `pkg-config`
- [FFmpeg](https://ffmpeg.org/download.html) (`ffmpeg` and `ffprobe` on your `PATH`)
- For subtitles: [Python 3](https://www.python.org/downloads/) and [faster-whisper](https://github.com/SYSTRAN/faster-whisper), plus a model folder.

(Like why would you not have these already? Just a question teehee!!)

On Debian based, `sudo apt install libgtk-4-dev pkg-config`. On Arch based,
`sudo pacman -S gtk4 pkgconf`. On Fedora based, `sudo dnf install gtk4-devel`.

## Build

```sh
cargo build --release
./target/release/vertical_video
```

## Test

```sh
cargo test
```

## Install

```sh
cargo build --release
sudo ./install.sh
```

## Subtitles

Subtitles need `faster-whisper` and a model folder. The app looks
for them in these places.

I didnt wanna write install instructions, cause like, they already have them, on their github lol, sorry

Whisper uses an NVIDIA GPU cause CUDA when there is one and falls back to the CPU otherwise, so if you have AMD, or Intel, youre fine silly :3

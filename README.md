# Title Slideshow

A full-screen slideshow of pictures and movies for Windows that shows each one's **Title**
wherever you want it. Drag the title to the top of the screen so people at the
back of the room can read it.

## Use it

1. Download `TitleSlideshow.exe` from the [latest release](../../releases/latest).
2. Put it in the folder with your pictures and movies and double-click it.

You can also run it from anywhere and choose a folder, or drop a folder onto it.
There is nothing to install. Windows may say "Windows protected your PC", because
the program isn't signed: click **More info**, then **Run anyway**.

**Drag the title** to move it, and scroll the mouse wheel over it to change its
size. Move the mouse to see the other controls, including a choice of what to
show; hover over a choice to preview it. A picture with no title shows its
description instead, and the other way round. Everything is remembered for
next time.

## Voice commands

Say **"slideshow pause"**, **"slideshow play"** or **"slideshow back"**, followed by
a short silence. Say it again if it's missed; background noise makes that more likely.

Move the mouse to turn voice commands off or choose a microphone. The bar moves
when the microphone picks up sound. Speech is recognised on your own computer:
nothing is recorded or sent anywhere.

## Keys

| Key | |
|---|---|
| Space | Pause / play |
| → / ←, Page Down / Page Up (clickers) | Next / previous |
| M | Move to the other screen or projector |
| D | Change what is shown: title, description, both, file name, or date taken |
| T | Show / hide the text |
| S | Shuffle |
| O | Choose a folder |
| Home | Back to the first picture |
| F | Full screen on / off |
| Esc | Quit |

It reads JPEG, PNG, GIF, BMP, WebP and TIFF pictures, but not HEIC. Pictures and movies
play in name order.

## Movies

Movies play once, with their sound, and then the show moves on. Pausing the show pauses
the movie. The title and description are the **Title** and **Comments** that Explorer
shows under Properties > Details.

Windows itself does the decoding, so what plays depends on the computer. MP4, M4V, MOV,
AVI and WMV movies normally do, and usually MKV. Some newer phone movies (HEVC), WebM and
MPEG-2 may need a free or paid extension from the Microsoft Store. A movie that can't be
played is skipped, so try yours on the computer you'll present with.

## Build it

`cargo build --release`, or `./build-mac.sh` for a Mac app.

Speech recognition uses [Moonshine](https://github.com/moonshine-ai/moonshine) Tiny
(English, MIT license) and [Silero VAD](https://github.com/snakers4/silero-vad) (MIT),
run by [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx) (Apache 2.0).

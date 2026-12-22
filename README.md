# Title Slideshow

A full-screen picture slideshow for Windows that shows each picture's **Title**
wherever you want it. Drag the title to the top of the screen so people at the
back of the room can read it.

## Use it

1. Download `TitleSlideshow.exe` from the [latest release](../../releases/latest).
2. Put it in the folder with your pictures and double-click it.

You can also run it from anywhere and choose a folder, or drop a folder onto it.
There is nothing to install. Windows may say "Windows protected your PC", because
the program isn't signed: click **More info**, then **Run anyway**.

**Drag the title** to move it, and scroll the mouse wheel over it to change its
size. Move the mouse to see the other controls, including a choice of what to
show; hover over a choice to preview it. A picture with no title shows its
description instead, and the other way round. Everything is remembered for
next time.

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

It reads JPEG, PNG, GIF, BMP, WebP and TIFF, but not HEIC. Pictures play in name order.

## Build it

`cargo build --release`, or `./build-mac.sh` for a Mac app.

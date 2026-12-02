<p align="center">
  <img src="docs/icon.png" width="128" alt="Glance icon">
</p>

<h1 align="center">Glance</h1>

<p align="center">
  A fast, minimal image and comic viewer for macOS, written in Rust.
</p>

![Glance showing an image with the thumbnail strip](docs/viewer.png)

Glance shows the image and stays out of the way. There is no toolbar and no
title bar: a small info pill fades in when you move, and everything else is a
keystroke or a right-click away.

## Features

**Viewing**

- Edge-to-edge images on a dark or frosted-glass background, with adjustable
  transparency
- Zoom around the pointer with scroll or pinch, pan by dragging, pixel-exact at
  100%
- Rotate and flip, with EXIF orientation applied automatically
- Animated GIF, APNG and WebP playback
- Fit to window, or fit to width and scroll for tall pages
- Image information: dimensions, file size, format, and camera details (date
  taken, camera, lens, exposure) when the file has them

**Browsing**

- Open a file, a folder, or a comic; the rest of the folder is one arrow key away
- Thumbnail strip for jumping around
- Sort folders by name, date or size
- The next image is decoded in the background, so paging is instant
- Slideshow with an adjustable interval
- Open Recent, and files open from Finder (Open With, Dock, double-click)

**Comics**

- `.cbz` (zip) and `.cbr` (RAR) archives, detected by content rather than
  extension
- Two-page spreads, with the cover and double-page scans shown on their own
- Right-to-left reading for manga
- Reopens each comic at the page you left it on

**Files**

- Copy the image to the clipboard
- Save a copy as PNG, JPEG, WebP, TIFF or BMP, with rotation and flip applied
- Move to Trash, with confirmation
- Show in Finder

<table>
  <tr>
    <td><img src="docs/menu.png" alt="The right-click menu"></td>
    <td><img src="docs/settings.png" alt="The settings panel"></td>
  </tr>
</table>

## Supported formats

| Kind | Formats |
|---|---|
| Images | PNG, JPEG, GIF, WebP, BMP, TIFF, ICO, TGA, QOI, HDR, OpenEXR, PNM, DDS, Farbfeld |
| Via macOS | HEIC, HEIF, AVIF, and anything else the system can decode |
| Comics | CBZ, CBR |

HEIC, HEIF and AVIF are decoded by macOS's own ImageIO framework and converted
to sRGB. 7-Zip comics (`.cb7`) and password-protected archives are not
supported.

## Install

Glance is built from source. You need a recent [Rust toolchain](https://rustup.rs)
(1.88 or later) and the Xcode command line tools.

```bash
git clone https://github.com/proc/Glance.git
```

```bash
cd Glance
```

```bash
./scripts/bundle.sh
```

This builds `dist/Glance.app`. Drag it into Applications. The bundle is signed
ad hoc, which is enough to run on the Mac that built it; it is not notarized
for distribution, and it is built for that Mac's architecture only.

To run without bundling:

```bash
cargo run --release -- path/to/image-or-folder-or-comic
```

## Usage

Drop a file or folder on the window, press `O`, or pass a path on the command
line. Right-click anywhere for the full list of actions, or press `?` for the
shortcuts.

### Keyboard shortcuts

| Key | Action |
|---|---|
| `←` `→` | Previous / next (reversed when reading right to left) |
| `Shift+←` `Shift+→` | Jump ten |
| `Home` `End` | First / last |
| `Space` | Next; in fit-to-width, scroll down first |
| `↑` `↓` | Scroll a tall page |
| Scroll, pinch, `+` `-` | Zoom |
| `0` `1` | Reset zoom / actual size |
| Double-click | Toggle between fit and actual size |
| `W` | Fit to width |
| `R` `Shift+R` | Rotate right / left |
| `H` `V` | Flip horizontal / vertical |
| `T` | Thumbnail strip |
| `D` | Two-page comics |
| `M` | Right-to-left comics |
| `S` | Slideshow |
| `I` | Image information |
| `G` | Glass background |
| `F` | Full screen (`Esc` to leave) |
| `O` | Open |
| `Cmd+C` | Copy image |
| `Cmd+Shift+S` | Save a copy |
| `Cmd+Delete` | Move to Trash |
| `Cmd+,` | Settings |
| `?` | Show shortcuts |

Clicking the left or right edge of the window also turns the page.

### Settings

`File > Settings…` (`Cmd+,`) has the glass background and its transparency,
two-page and right-to-left comics, fit to width, the thumbnail strip, sort
order and the slideshow interval. Settings and history are plain text files in
`~/Library/Application Support/Glance/`.

## Platform support

Glance is developed and tested on macOS on Apple Silicon. The core viewer is
built on cross-platform libraries, but several features are macOS-only: the
menu bar, the glass background, HEIC/HEIF/AVIF decoding, opening files from
Finder, and choosing a folder in the open dialog. Other platforms are untested.

## Development

```bash
cargo test
```

The tests cover page turning and spreads, archive reading, sorting, exporting,
preloading, animation timing and the settings files. Sample comics for them
live in `tests/fixtures/`.

| File | What it holds |
|---|---|
| `src/main.rs` | The viewer: loading, layout, input, panels |
| `src/archive.rs` | Reading CBZ and CBR archives |
| `src/imageio.rs` | Decoding through macOS ImageIO |
| `src/thumbs.rs` | Background thumbnail decoding |
| `src/command.rs` | The list of actions shared by keys and menus |
| `src/menu.rs` | The macOS menu bar |
| `src/finder.rs` | Receiving files opened from Finder |
| `src/settings.rs`, `src/history.rs` | Preferences, recents and comic bookmarks |
| `scripts/bundle.sh` | Builds `Glance.app` |
| `scripts/make-icon.swift` | Renders the app icon |

Glance is built with [egui](https://github.com/emilk/egui) and
[eframe](https://github.com/emilk/egui/tree/main/crates/eframe), and decodes
images with the [image](https://github.com/image-rs/image) crate. RAR support
comes from the [unrar](https://crates.io/crates/unrar) crate, which compiles the
official UnRAR source; its licence permits extraction but not building a RAR
compressor.

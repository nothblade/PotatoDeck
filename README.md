# PotatoDeck - Voicemeeter Potato Theme

A free theme and custom skin for **Voicemeeter Potato**: your own backgrounds, GIFs, colours and knob shapes, in an
interface that runs inside Voicemeeter itself.

**Website:** [potatodeck.y5fmotion.com](https://potatodeck.y5fmotion.com/) - [العربية](https://potatodeck.y5fmotion.com/ar/)

**Ready-made themes:** [six free Voicemeeter Potato themes to download](https://potatodeck.y5fmotion.com/themes/)

**Questions or problems?** Message me on Discord: `lxug`

PotatoDeck draws its own copy of the Potato mixer over the original window - same layout, same buttons,
same sliders - and lets you change how it looks: background pictures or animated GIFs, free pictures
you lay anywhere under the controls, pictures inside panels, sections and fader knobs, the shape of the
knobs, your own colours for texts, outlines, faders, meters, lit buttons and arrows (each with an
eyedropper), line thickness, hidden header pieces, a resizable window, and more. Everything is set in one
settings window.

It is an unofficial project and is not affiliated with VB-Audio. Voicemeeter is a product of VB-Audio
Software; you need your own installed copy.

## Video

Click a picture to play the video.

**English**

[![PotatoDeck video in English: Voicemeeter Potato themes, moving backgrounds, colours and knob shapes](docs/preview-en.webp)](https://github.com/nothblade/PotatoDeck/blob/main/docs/potatodeck-en.mp4)

**Arabic**

[![PotatoDeck video in Arabic: Voicemeeter Potato themes, moving backgrounds, colours and knob shapes](docs/preview-ar.webp)](https://github.com/nothblade/PotatoDeck/blob/main/docs/potatodeck-ar.mp4)

## How it works

- `potatodeck_embed.dll` is the interface.
- `PotatoDeck.exe`, in Voicemeeter's folder, starts Voicemeeter Potato (64-bit) and loads the DLL into it before it runs.
- The interface is a child window that covers the mixer window. It talks to the mixer through the
  official Voicemeeter Remote API, so every control drives the real mixer.

No file of Voicemeeter is changed. Start Voicemeeter the normal way and you get the original interface.

## Requirements

- Windows 10 or 11, 64-bit
- Voicemeeter Potato installed (written for and tried with version 3.1.3.0)

## Install

1. Download the PotatoDeck ZIP from the [latest release](https://github.com/nothblade/PotatoDeck/releases/latest) and unpack it anywhere.
2. Run `install.bat`. It adds `PotatoDeck.exe` and its DLL to Voicemeeter's folder, with a Desktop and a Start menu shortcut.
   Windows asks for permission once, because that folder belongs to the administrator.
3. Open **PotatoDeck**. It opens Voicemeeter with the interface in it. If Voicemeeter is already open with
   its original interface, it asks whether to close it first.

Voicemeeter's own files are not changed: opened from its own shortcut, Voicemeeter looks as it always did.
`uninstall.bat` takes PotatoDeck out again. `PotatoDeck.bat` starts it from this folder without installing.

## Using it

- Everything works as in the original: left click, right click, drag, mouse wheel.
- **Right click** on an input's name or device: the device list, "Rename..." and the strip menu (reset, copy,
  paste, save, load). On a virtual input's name: rename, multichannel mode, latency, strip menu. On Comp.,
  Gate or Denoiser: their detailed values. On a fader: type its value (at its bottom end: the name). On
  VBAN: the chat room. On the cassette: the recorder options.
- Drag in a level meter to set its limiter, double click to switch it off.
- The small **i** at the top left of an input appears while a program uses the Voicemeeter insert driver, or
  the insert is on: a click switches the insert of that input on and off.
- **SEL** on a master bus turns the input faders to that bus's own mix; Ctrl+click selects several.
- The **Menu** button opens Voicemeeter's own menu, with PotatoDeck's entries added.
- **Menu - PotatoDeck settings...** opens the settings window. A middle click on any part of the
  interface opens the page with all settings of that part; so does a click in the small live picture of the
  mixer in that window.
- Drag the three lines in the bottom right corner to resize the window.
- **Menu - Close PotatoDeck** removes the interface and shows the original one until the next start.
- Your settings are kept in `Documents\PotatoDeck` (beside the DLL when it is started with `PotatoDeck.bat`).
- **Header lamps**: the R and A boxes at the top left light up while a program is connected there, like the
  original's.
- **Free pictures** (Background and themes page): up to ten pictures over the background and under every
  control. "Move pictures" lets you drag and resize them on the deck; Esc or Done ends it.
  "Crop..." shows the whole picture with a frame to drag; the file is not changed, and the crop can be set again.
- **Every picture** has its own opacity, brightness, position and size, and two more tabs beside them. "Main
  background" on the Background and themes page is the colour under all of them.
- **Remove background** takes up to two colours out of a picture, each with its own strength: from the edges, which
  keeps the same colour inside the subject, or everywhere. "Automatic" finds the colours by itself.
- **Rotation and flip**: "Rotation" turns a picture about its middle, "Turn 90°" by a quarter at a click, and the two
  flip buttons mirror it. Turned free pictures are moved and resized with the mouse as before.
- **Filters**: Black & White, Sepia, Invert, Warm, Cool or a tint of your own, with strength, contrast, saturation
  and blur. They work on moving pictures too.
- **Round knobs** can have a picture inside: each stereo input its own, the virtual inputs, FX RET. and External FX
  Return. Middle click a knob, or open "Round knobs" under Pictures.
- **Reverb and Delay** can have a picture inside each button: middle click the button.
- **All**, after the numbers 1-5 of the INTELLIPAN panels, the stereo input strips and the round knobs, changes all of
  them at once. For the round knobs that is every one of the mixer.
- **Line thickness**: every part has its own on its page, in pixels; "as all" follows the one for all lines.
- **Knobs and arrows**: the Faders page has seven knob shapes, six shapes for the fader itself and a picture inside the knob. The A1-B3 buttons
  page has the colour of the small arrows, and shows or hides them. "Knob size" on the Faders page makes
  the knobs smaller and larger. The Round knobs page has the colour
  of their dots, the App list page that of the lines under the programs.
- **Colours**: "Change..." opens a colour window beside the row, the eyedropper takes a colour from anywhere
  on the screen, "Reset" puts one colour back. Every part has its own colours on its page;
  "All text, outlines, separators" is for what has none of its own.
- **Cassette**: "Input, level" on its page has the colours of the "input" display and of the small level cells.
- **Comp., Gate, Denoiser panels** (opened with a right click): their page has their colours, how solid their
  background is (down to none) and a picture for them.
- **Picture types**: PNG, JPG, GIF, WebP (moving ones too), BMP, TIFF and ICO always work. AVIF, HEIC and JPEG XL work
  when Windows has the extension for them (Microsoft Store). The settings window says why a picture cannot be shown.
- Pictures may take 64 MB each and 256 MB together inside Voicemeeter. A larger photo is read with fewer pixels, so
  that it fits. A picture that does not fit is marked
  in the settings window; a long GIF or WebP then loses its last frames.
- **Share a theme**: "Share theme..." on the Background and themes page writes one `.potatotheme` file with all its
  pictures inside. Whoever gets it presses "Open shared..." there.
- **Themes**: the Background and themes page of the settings window keeps up to five complete looks (Save 1-5, Load 1-5)
  and has **New theme** to go back to the original look. **Undo theme change** brings back what Load, New theme or
  Open shared replaced, even if it was not saved. They are stored as `potatodeck_theme1.cfg` ...
  `potatodeck_theme5.cfg` beside the settings file.
- **Sleep after** (General page): how many seconds after you turn to another program the interface stops
  drawing. A change in the mixer is still shown while it sleeps.

If the interface ever fails, it removes itself and Voicemeeter keeps running with its own interface.
The reason is written to `potatodeck_embed.log` beside the settings.

## Standalone program

`install.bat /build` also makes `PotatoDeck-standalone.exe`: the same interface as a separate window beside a
normally started Voicemeeter. It keeps its settings in `potatodeck.cfg` beside the exe. Do not run it
together with the embedded interface.

## Update

Close Voicemeeter and run `update.bat` in the PotatoDeck folder. It downloads the newest version, puts it
over yours and installs it. Your settings and themes are kept.

If your version came without `update.bat`, download that one file from this page into your PotatoDeck
folder and run it. With a git copy, use `git pull` and then `install.bat`.

What changed in each version is in [CHANGELOG.md](CHANGELOG.md) and under Releases.

## Building by hand

The `app` folder holds the ready-made files. `install.bat /build` builds from the source instead and installs
that; it gets the Rust build tools if they are missing. Or:

```
cargo +stable-x86_64-pc-windows-gnu build --release
cargo +stable-x86_64-pc-windows-gnu build --release --manifest-path launcher/Cargo.toml
```

It uses the `windows` crate (MIT or Apache-2.0) and, for WebP pictures, `image-webp` (MIT or Apache-2.0) with its
two helpers `byteorder-lite` (Unlicense or MIT) and `quick-error` (MIT or Apache-2.0).

## Limits

- 64-bit Voicemeeter Potato only. Banana and the standard edition are not supported.
- A new Voicemeeter version may need an update of PotatoDeck.
- Some security programs warn about programs that load a DLL into another program, which is what the
  launcher does. The source of the launcher is in `launcher/`.

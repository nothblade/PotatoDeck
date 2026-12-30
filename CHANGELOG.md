# Updates

What is new and what was fixed in each version, the newest first.
To update, close Voicemeeter and run `update.bat`.

## 2.3 - 2026-12-30

New
- "Undo theme change" on the Background and themes page brings back the look that Load, New theme or Open shared
  replaced, saved or not. A second click goes back again.

## 2.2 - 2026-12-30

New
- "Remove background" takes two colours out of a picture, each with its own strength, from the edges or
  everywhere in it.
- Filters for every picture: Black & White, Sepia, Invert, Warm, Cool and a tint of your own, with strength,
  contrast, saturation and blur. GIFs too.
- Free pictures can be cropped: "Crop..." shows the whole picture with a frame to drag.
- Every picture can be turned ("Rotation", or "Turn 90°" a click) and flipped, left to right and top to bottom.
- Large photos, such as those of 48 megapixels, are shown: they are read with fewer pixels, so that they fit.
- A picture inside the Reverb and the Delay button. A middle click on the button opens its page.
- "All" after the numbers 1-5 of the INTELLIPAN panels, the stereo input strips and the round knobs: a picture and
  its settings go to all of them at once.
- WebP pictures, moving ones too, TIFF and ICO; AVIF, HEIC and JPEG XL where Windows has the extension for them.
  When a picture cannot be shown, the settings window says why.
- Of an icon with several sizes the largest one is shown. Until now it was the first one in the file, so an
  icon in an older theme can look sharper, or different, now.
- The cassette's "input" display and the small cells of its level have their own colours, and the grey box
  behind "input" can be hidden: "Input, level" on the Cassette page.

## 2.1 - 2026-12-28

New
- Every picture has its own opacity, brightness, position, size and "Remove background": the main background,
  the free pictures and the pictures of every place.
- The main background picture can be moved and resized, and the colour under it can be changed.
- The edge around the bars of the level meters has its own colour, opacity and brightness, and can be hidden.
- Pictures inside the round knobs: one for each stereo input, for the virtual inputs, for FX RET. and for External
  FX Return.
- "Share theme..." writes a theme and all its pictures into one file; "Open shared..." uses it on any PC.
- The small EQ button over an INTELLIPAN panel has its own colours for its letters and outline.

Fixed
- When Voicemeeter ends unexpectedly, `potatodeck_embed.log` in Documents\PotatoDeck says how and where.
- The colours of the level's middle and top part, the meter brightness and the opacity of the meter
  background now work with the meter style "cells" too, not only with the bars.

## 2.0 - 2026-12-28

New
- A limiter in a level meter shows as a coloured area with its value; colour, number and opacity are on the
  Level meters page.
- The lines inside the INTELLIPAN panels have a colour and an opacity, and can be hidden.
- Line thickness for each place by itself, in pixels, on its page: A1-B3, the other buttons, HARDWARE OUT,
  round knobs, External FX Return, faders, INTELLIPAN frames and the lines in them, cassette and more.
- Six shapes for the faders themselves: cylinder, rectangle, rounded, cut corners, dome and a single line.
- A renamed input or output has its name on its fader in place of "Fader Gain".

Fixed
- The outlines of the faders and their knobs are as thin as the other outlines.
- The value stands inside the diamond knob.
- A grey or white colour chosen for the faders' lines showed as the general outline colour.
- The lines in the VOICE and MODULATION panels were missing over a background picture.

## 1.9 - 2026-12-28

New
- The settings window goes by place: every part of the mixer has one page with all of its settings (inside,
  outline, text, when on, arrows). Its list is sorted into the whole mixer, the pictures and the parts.
- A small live picture of the mixer in the settings window: point at a part to see its name, click it to open
  its page. While the window is open, the part under the mouse is marked on the mixer too, and pointing at an
  entry of the list marks its places.
- Outlines, texts and "when on" colours of their own for the A1-B3 buttons, the other buttons, HARDWARE OUT,
  the round knobs, FX Return, Reverb and Delay, and Menu. Without one, the common colour stays.
- The panels that a right click on Comp., Gate and Denoiser opens have their own page: seven colours, a
  background that can be made see-through or taken away, and a picture. A middle click on a panel opens it.

Fixed
- The text in those panels could not be read with a dark text colour.
- Names given to the virtual inputs are large and bold like those of the stereo inputs, and the input's own
  name stays under them.

## 1.8 - 2026-12-28

New
- PotatoDeck.exe lies in Voicemeeter's own folder and is opened like any other program, from the Desktop or
  the Start menu. When Voicemeeter is open with its original interface, it asks whether to close it first.
- The files come ready-made: `install.bat` no longer needs the Rust build tools. `install.bat /build` still
  builds from the source.
- `uninstall.bat` takes PotatoDeck out of Voicemeeter's folder.
- Settings and themes are kept in `Documents\PotatoDeck`. Those of an older version are taken over.

## 1.7 - 2026-12-28

New
- "Inside colours": a colour for the inside of the fader knobs, the round knobs, the A1-B3 buttons, the
  HARDWARE OUT buttons, Reverb and Delay, the cassette buttons, Menu and the other buttons, each on its own.
  "Reset" takes it away.
- Colours for the VOICEMEETER logo and the word Potato, on the Header page.
- Colours for the cassette: the label and its writing, the body, the lower part, the tape and the wheels.
- "Knob size" on the Faders page makes the fader knobs smaller and larger, in every shape.

Fixed
- A right click in the virtual inputs changes the view of the column under the mouse. Before, it always
  changed the first one.
- The old version number under the logo is gone.

## 1.6 - 2026-12-26

New
- The AUX and VAIO3 virtual inputs have an application list of their own, under their equalizer.
- A virtual input that was renamed shows its name in the middle of its column.

Fixed
- An application sent to another device in Windows moves to the list of that device, also while it is silent.
  Before, it stayed in the first list.

## 1.5 - 2026-12-26

New
- Free pictures: "Remove background" makes the plain colour around a picture see-through, for each picture
  on its own. The colour comes from the picture's corner, the colour window or the eyedropper.
- Colours for the application list: the lines under the names, and the sound level.
- The settings window can be made smaller and larger with the grip in its bottom right corner. It keeps its
  size; a double click on the grip puts it back.

## 1.4 - 2026-12-26

New
- A colour for the small dots inside the round knobs ("Colours and lines", "Text and outlines"). A middle
  click on a round knob opens that page.

## 1.3 - 2026-12-25

New
- One-click update: `update.bat` downloads the newest version over the one you have and keeps your
  settings and themes.
- Several background pictures to switch between.
- Free pictures: up to ten, laid anywhere under the controls, moved and resized with the mouse.
- Seven fader knob shapes, and a picture or GIF inside the knob.
- A new colour window, and an eyedropper for every colour that takes it from anywhere on the screen.
- The small arrows of the A1-B3 and HARDWARE OUT buttons can be coloured or hidden.
- The header's R and A boxes light up like the original's.
- The insert button (i) of the inputs.
- The remaining controls and menus of the original: device lists, rename, strip menus, limiters, SEL,
  detailed compressor, gate and denoiser values, and more.

Fixed
- Dragging faders and knobs is smooth, and the interface uses less of the processor.
- Installing a new version over an older one could keep the old build, so fixes did not arrive.
- Lines of the loudspeaker logo stayed when it was hidden.
- The last value of a drag could get lost.

## 1.2 - 2026-12-22

New
- Themes: five places to save and load a complete look, and New theme.
- Sleep timer: how long the interface keeps drawing after you turn to another program.
- The settings window is sorted into General and one section per kind of colour.
- The header's R and A marks can be hidden.

Fixed
- System Settings opens from the menu.
- Right click on Reverb and Delay opens their own windows.
- The original interface no longer flashes through while resizing.

## 1.1 - 2026-12-22

New
- PotatoDeck runs inside Voicemeeter Potato itself, with a launcher that starts both.

## 1.0 - 2026-12-21

- First version: a custom interface for Voicemeeter Potato in a window of its own.

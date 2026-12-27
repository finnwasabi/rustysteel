# Architecture

Three processes, so that each part is only there while it is needed and none can take another one down.

| Process | Job | Lives |
|---|---|---|
| `rustysteel` | tray icon, settings, hotkeys, volume panel, the sound engine, updates. Starts and watches the others | always |
| `rustysteel-capture` | finds the game, records it into memory, saves clips | while recording is switched on |
| `rustysteel-ui` | the window: mixer, presets, clips, editor, soundboard, settings | while it is open |

They talk over a named pipe, one JSON object per line (`crates/common/src/ipc.rs`). The main process owns the settings, everybody else asks for them.

## Crates

| Crate | What is in it |
|---|---|
| `crates/common` | settings, pipe, clip notes, hotkeys, logs |
| `crates/dsp` | everything that calculates sound: equaliser, virtual surround, limiter, noise removal, echo removal, voice changer. No Windows in it, so it is easy to test |
| `crates/audio` | devices, reading and playing sound, the channels, presets, the driver |
| `crates/media` | encoders, MP4 files, decoding, the graphics card |

## The way of the sound

The driver of SteelSeries Sonar gives Windows four outputs and a microphone. Programs play into them. RustySteel reads what arrives there, runs it through the preset of the channel, mixes the channels and plays them on your real device. The microphone goes the other way.

Sonar does its work with an effect that hangs on those channels. Both at once would be heard twice, so RustySteel takes the effect off while it handles the sound, writes down what was there, and puts it back when it ends. A small guard process does that after a crash (`takeover.rs`, `autostart.rs`).

RustySteel does not contain the driver. It copies it from the driver store of the PC to its own folder, and can install it again from there (`driver.rs`).

## The way of the picture

Windows Graphics Capture hands over the pictures of the game window on the graphics card. They are scaled and converted there, and go to the hardware encoder: AMF directly on AMD cards, Media Foundation on others. The encoded pictures and the sound tracks wait in a ring in memory (`ring.rs`), and saving a clip writes that ring into an MP4 file without encoding the picture again.

## The window

Tauri with WebView2, and pages in plain JavaScript modules (`apps/rustysteel-ui/web`), without a framework or a build step. The page shows the state it gets every two seconds, and every change goes through `change` in `ui.js`.

## Where things are on the PC

| Folder | Content |
|---|---|
| `%APPDATA%\RustySteel` | settings, presets, notes on clips, sounds, logs, the copy of the driver |
| `Videos\RustySteel` | clips, unless you choose another folder |
| `%LOCALAPPDATA%\Programs\RustySteel` | the program |

Installations from before 0.7.0 keep their folders with the name `RustySteelGG`.

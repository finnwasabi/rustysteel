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
| `crates/headset` | SteelSeries Arctis Nova Pro Wireless base station over USB HID: battery, status and settings |

## Headset

The main process waits for Windows HID notifications on a worker thread. If registration fails, the worker checks for a base station every five seconds. The window reads the last known state from `Status` and sends one setting at a time with `SetHeadset`. The worker checks for GG and Engine before writing and reads the setting back before scheduling a flash save.

To inspect a firmware version, close RustySteel and GG and run `cargo run -p rustysteel-headset --example read`. It prints the raw firmware, screen and status replies alongside the decoded values without changing settings.

## The way of the sound

Every channel is a virtual output of Windows that programs play into, and there is a virtual microphone. RustySteel reads what arrives on an output, runs it through the preset of the channel, mixes the channels and plays them on your real device, past the effects that came with it: they would work on top of ours, and those of some headsets take more than 40 ms. The microphone goes the other way.

There are two kinds of channels, and `device::settle` decides which one is used:

- **Our own**, named "RustySteel - Game", "Chat", "Media", "Aux" and "Microphone". They are devices of the signed drivers that Steam puts on a PC for its streaming (`driver.rs`), with names and formats that `cables.rs` gives them. In the tree of devices they are under `ROOT\RUSTYSTEEL`, which is how they are told from those of Steam itself.
- **Those of SteelSeries Sonar**, where SteelSeries GG is or was. `rustysteel.exe --driver make` and `unmake` make and remove our own, `install` and `remove` do the same with those of Sonar. Windows asks for an administrator each time.

Sonar does its work with an effect that hangs on its channels. Both at once would be heard twice, so RustySteel takes the effect off while it handles the sound, writes down what was there, and puts it back when it ends. A small guard process does that after a crash (`takeover.rs`, `autostart.rs`).

RustySteel contains no driver. The one of Steam stays where Steam put it. The one of Sonar is copied from the driver store of the PC to the folder of RustySteel, and can be installed again from there.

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

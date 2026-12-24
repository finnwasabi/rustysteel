# RustySteel GG

A light Windows replacement for the Sonar and Moments parts of SteelSeries GG. Private, early work.

| Process | Job |
|---|---|
| `rustysteel` | tray icon, settings, hotkeys, volume panel and the audio engine. Starts and watches the other two |
| `rustysteel-capture` | records the game and saves clips |
| `rustysteel-ui` | the window, only alive while it is open |
| `rustysteel-speech` | writes down the voices of a clip for subtitles, only while the window asks for it. Built apart, see `tools/speech` |

They talk over a named pipe, one JSON object per line (`crates/common/src/ipc.rs`). Settings live in `%APPDATA%\RustySteelGG`.

```
cargo build --workspace
cargo test --workspace
```

Set `RUSTYSTEEL_INSTANCE` and `RUSTYSTEEL_DATA` to run a copy apart from the installed one. `spikes/` holds measurement tools, not product code.

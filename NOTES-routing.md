# Notes for whoever carries on (delete in the last commit)

Streamer mode is dropped on request. No code of it is left.

Done, with tests: speaker mode, Distance (gain of the surround speakers), smart volume level (crates/dsp), one session for each
output device with excluded devices and strict mode (crates/audio engine.rs, device.rs), routing.rs, tones.rs,
takeover::add_channel (implemented, NEVER run: it changes devices), config keys, requests, apps/rustysteel/src/routes.rs, hotkeys.

Measured, 3 channels with surround, 50 s each, percent of one core, before and after in turn: see the CPU lines below.
Latency before 68.98 to 77.58 ms, after 70.30 to 77.01 ms (6 runs each). 96 kHz device: 20 s, 0 underruns, 0 cuts.

Next: web UI for all of it (sonar.js, settings.js, style.css, icons.js), a run of the UI in light and dark, an ignored test in
apps/rustysteel/tests/processes.rs, measure the cost of routes::Keeper, clippy, fmt, all tests.
Clean up at the end: D:/rustysteel-agents/routing-base, lat.sh, cpu.sh, scratchpad/routing-tmp.

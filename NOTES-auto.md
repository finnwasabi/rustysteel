# Notes for work/auto (temporary, removed in the last commit)

## Done
- `src/valorant.rs`: detector that reads the kill feed (own lines have a bright frame and a yellow portrait), headshot sign, score, allies alive. Not yet declared in main.rs.
- `examples/detect.rs`: runs it over clips. `examples/scene.rs`: windowed D3D11 test scene with frame numbers.
- `src/events.rs`: kinds of events, titles, `Director` joins events into one clip. Needs `config::AutoClip {enabled, rules, keep}`, which does not exist yet.
- `src/league.rs`: Live Client Data API through WinHTTP. Needs the WinHttp feature of `windows`. Not compiled yet.
- `crates/common/src/clips.rs`: clips.json shared by both processes, with an `auto` mark, limit and recycle bin. Not declared in lib.rs, features missing, not compiled yet.

## Measured
- Detector on 53 labelled clips at 1080p: even clips (tuned on) 15 of 15 kills, no false one, 10 of 10 headshots. Odd clips 17 of 17, no false one, 6 of 6. The odd clips were looked at while fixing misses, so they are NOT a clean hold out any more. Clean checks still to do: clips of other games, and scaled clips (720p, 900p).
- 24 clips of other games: check for false alarms was running.
- Recorder baseline, 1080p60: 26 to 35 ms CPU per second, 46 to 50 MB private, but the save failed ("only just started") because no frames arrived. Not a valid before number.

## Next
1. Find out why the capture gets no frames from the test scene (screen asleep or locked?), then measure before and after.
2. Config, ipc, integration in main.rs and video.rs, `ClipSaved` title, moments.js popover.
3. Codec study, HDR, exclusive full screen, recovery.
4. Extra items: desktop recording, screen choice, cursor, game list, hotkeys, sound volume, disk warning, list after a match.

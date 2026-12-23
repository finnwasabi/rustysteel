# Clip editor, state of the work

Order of priority: be like the original Moments editor first, extras of our own last.

## Done
- `crates/media`: MP4 reader and writer, H.264 parameter sets, hardware decoder, encoder and scaler, AAC, mixing (`sound`),
  pictures and GIFs (`picture`), painting (`paint`), exports (`export`). Capture uses its encoder parts.
- `export::serve` runs one export: the job is one line of JSON on stdin, progress comes as JSON lines on stdout, the end of
  stdin stops it. `crates/media/examples/export.rs` does the same for tests. The window is meant to start itself as
  `rustysteel-ui.exe --export` below normal priority.
- Texts are meant to be drawn by the page and handed over as PNG files, so they are stickers too.

## Measured (with a CPU at about 90 % from other work, so times are upper limits)
- Trim of 14.75 s out of a 60 s clip: 885 of 885 frames, 20 encoded anew (47 to 52 dB), 865 bit identical, all three sound
  tracks sample exact. 1.2 to 2.6 s, nearly all of it is the start of the encoder. A cut on a key frame: 63 ms.
- Trim of an own recording and of a clip with missing frames: frames right, the rest bit identical.
- Mix of three tracks against ffmpeg: offset 0 samples, same level.
- 60 s at 1080p60 to 720p60: 19 s, 3596 of 3596 frames, 38.6 dB on average.
- Size limits: 10 MB gave 10064731 bytes, 25 MB gave 25218061 bytes.

## Not checked yet
- How the blend, fade, 9:16, GIF and music exports look and sound. Lengths and frame counts are right.
- Real recording since the encoder moved out of the capture app. Its tests have not run since then either.

## Next
1. Window: child process for exports, commands, sound chunks, peaks and film strip, snapshot, file on the clipboard, drag out,
   share targets (YouTube, Reddit, X, Facebook, TikTok, Discord: open the page, show the file, never upload).
2. `web/editor.js` in the layout of the original. Save trim makes a new clip there too. File sizes there: original, 10, 50, 100 MB.
   Text styles there: white with a thin or thick black rim, white on black, yellow with a black rim. Texts last 4 s at first.
   Keys there: space or K, left and right 5 s, J and L 10 s, comma and full stop one frame, 0 to 9, Home, End, up and down
   for loudness, M.
3. Library: create montage (2 to 50 clips), choose several, filters (starred, trimmed, edited, uploaded, by tag), badges.
4. fmt, clippy, all tests, remove this file.

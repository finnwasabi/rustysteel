<div align="center">

<img src="docs/images/banner.jpg" alt="RustySteel">

### Game sound and clips, made light.

A free, open-source alternative to SteelSeries GG for Windows: the mixer of Sonar and the game clips of Moments.<br>
Written in Rust, and light enough to forget. No account.

[![CI](https://github.com/finnwasabi/rustysteel/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/finnwasabi/rustysteel/actions/workflows/ci.yml)
[![License: GPL-3.0-or-later](docs/images/badge-license.svg)](LICENSE)
[![Windows 10 2004 or later, and 11](docs/images/badge-windows.svg)](#install)
![Made with Rust](docs/images/badge-rust.svg)

[![Download for Windows](docs/images/download.svg)](https://github.com/finnwasabi/rustysteel/releases/latest)

[Discussions](https://github.com/finnwasabi/rustysteel/discussions) &nbsp;|&nbsp; [Report a problem](https://github.com/finnwasabi/rustysteel/issues/new/choose) &nbsp;|&nbsp; [**Tiếng Việt bên dưới**](#tieng-viet)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/mixer-dark.png">
  <img src="docs/images/mixer-light.png" alt="The mixer of RustySteel with the channels Master, Game, Chat, Media and Mic">
</picture>

</div>

RustySteel does the job of **Sonar** and **Moments** in SteelSeries GG: it splits your sound into channels, shapes each of them, cleans up your microphone, and saves the last seconds of a match. No account or advertising. Your recordings, settings and audio stay on your PC; the app uses the internet for updates and optional setup downloads. SteelSeries GG does not have to be installed.

> RustySteel is a personal project. It is **not affiliated with, sponsored or endorsed by SteelSeries**. SteelSeries, SteelSeries GG, Sonar and Moments are trademarks of their owners.

## What it does

**Sound**
- Separate channels for Game, Chat, Media and Aux, each with its own volume, preset and output device. Drag an app onto another channel and it moves.
- **No delay** for games that need it: a game can play straight on your headphones, past the mixer. Its slider and its sound in clips still work, the equaliser does not.
- A 10 band equaliser, virtual surround for headphones and speakers, smart volume, ChatMix.
- Presets that follow the game you play. Hotkeys, and a volume panel on the screen.
- When headphones are unplugged, the sound moves on to the next device.

**Microphone**
- Noise removal with a neural network that runs on the CPU, echo removal, noise gate, compressor, and up to 30 dB of boost.
- Studio voice, tuned to how you speak, and a voice changer. The base mic preset and personal correction are shown separately; compare a new tuning with your current one (or no tuning) before applying or discarding it.
- A soundboard: drop a file, give it a key, and play it into your microphone.

**Clips**
- <kbd>Alt</kbd>+<kbd>S</kbd> saves the last 60 seconds by default. Games are found automatically, and highlights in supported VALORANT and League of Legends configurations can be saved automatically. The automatic clip limit applies only to verified recordings; older-version clips without file identity, starred clips and files no longer matching their recorded identity, size or modification time are retained for manual cleanup.
- Game recording is on by default; desktop recording is opt-in. Enable both in Settings for one continuous selected-screen buffer across Alt+Tab. In mixed screen capture, VALORANT auto-clips require the game to fill that screen.
- For a full video instead of a replay clip, choose **Record Screen** in Moments, confirm the selected screen/audio, then **Stop & Save**. It records from Start rather than saving the replay buffer, shares the existing video encoder, and streams to disk (up to 60 minutes, or until disk space is low). Privacy or source changes can end the recording; completed portions are reported separately. After an unexpected interruption, recovery of the last valid checkpoint is attempted on app startup or the next capture run, without starting a recording. Recovered videos are marked `(Recovered)` in the file name.
- The Capture menu lets you choose a screen and clip microphone. Open it to see a one-time, local thumbnail of the currently selected display; selecting another display refreshes that thumbnail. No polling, no separate image file, and no preview while a full recording starts, runs or saves. Windows default follows the normal input; an explicit unavailable microphone stays silent until it returns. None omits the microphone track. Changing active sources can restart the unsaved replay buffer after confirmation; saved clips stay untouched. These controls do not change Windows or Sonar audio routing.
- Game, Chat, Media and Mic are separate tracks in the video, so you can still mix them afterwards.
- An editor with trimming, text, pictures, vertical video and montages. Exports hit the size that Discord allows.

| Clip editor | Equaliser and surround |
|---|---|
| ![Clip editor](docs/images/editor-dark.png) | ![Equaliser and surround](docs/images/preset-dark.png) |
| **Clip library** | **Soundboard** |
| ![Clip library](docs/images/clips-dark.png) | ![Soundboard](docs/images/board-dark.png) |

## How light

**RustySteel 0.13.20 vs SteelSeries GG 126.0.0 — 1 January 2027.** Measured sequentially on the same Windows 11 PC (Ryzen 7 5700X3D, Radeon RX 7800 XT, driver 26.12.1), with only one product running at a time. Both used Sonar's virtual channels, the same physical output and microphone, and no other capture app.

| Product footprint | SteelSeries GG | RustySteel | Difference |
|---|---:|---:|---:|
| Installed program files | 1,260.1 MiB | **38.4 MiB** | −97.0% |
| Tray: private resident RAM | 259.2 MiB (5 processes) | **11.7 MiB (2 processes)** | −95.5% |
| Tray: private committed memory | 325.7 MiB | **14.8 MiB** | −95.5% |
| Tray: CPU (whole machine) | 0.065% | 0.065% | essentially equal |
| Mixer open: private resident RAM | 651.2 MiB | **150.0 MiB** | −77.0% |
| Mixer open: private committed memory | 893.6 MiB | **247.7 MiB** | −72.3% |
| Mixer open: CPU | 1.71% | **0.60%** | −64.7% |
| Game, capture off: private resident RAM | 254.1 MiB | **10.9 MiB** | −95.7% |
| Game, capture off: CPU | **0.065%** | 0.197% | +0.132 percentage points |
| Game, capture on: private resident RAM | 524.2 MiB | **208.0 MiB** | −60.3% |
| Game, capture on: private committed memory | 1,276.0 MiB | **239.7 MiB** | −81.2% |
| Game, capture on: CPU | 1.93% | **0.32%** | −83.4% |
| Game, capture on: dedicated GPU memory | 298.9 MiB | **90.1 MiB** | −69.9% |

### Real-game benchmark

The built-in Assassin's Creed Black Flag Resynced benchmark (v1.0.9, 138 seconds) was run with identical game settings: 2560×1440 borderless, uncapped frame rate, VSync off, Native AA, AMD FSR 2× frame generation. Average FPS is reported by the game and includes generated frames. The low figures are arithmetic means of the lowest 1% or 0.1% of the game's exported FPS samples (rounded up to a whole sample), not standardized frame-time percentiles. **One run per app and capture state.**

| Game-reported metric | SteelSeries GG | RustySteel |
|---|---:|---:|
| Capture off: average FPS | 61 | 67 |
| Capture off: lowest 1% FPS samples | 46 | 49 |
| Capture off: lowest 0.1% FPS samples | 28 | 24 |
| Capture on: average FPS | 55 | 70 |
| Capture on: lowest 1% FPS samples | 41 | 55 |
| Capture on: lowest 0.1% FPS samples | 24 | 36 |

With rolling capture active, RustySteel recorded a 60.78-second H.264 clip at 1920×1080, 60 fps (16.56 Mbit/s total, 125.83 MB), verified with ffprobe. GG was confirmed capturing gameplay at High / 1080p60 / one minute, but its saved clip could not be verified. RustySteel's target was 20 Mbit/s; GG's actual codec/bitrate and visual quality were not verified. Microphone and other optional capture audio were disabled for testing.

<details>
<summary>Measurement method and limitations</summary>

- Resource values are sample medians. RAM is summed **private resident memory** (MiB); committed memory is reported separately. CPU is a percentage of the entire 16-logical-CPU machine, not one core. Installed size counts logical file bytes under each product's program directory, excluding shared drivers/runtimes, user settings, caches and clips.
- Product trees include background workers and UI children; Windows Audio (`audiodg`), DWM and the game are counted separately. During the no-capture game run, median Windows Audio CPU was 0.449% with GG and 0.327% with RustySteel; the app's CPU alone was higher with RustySteel in this condition.
- Resource samples were taken about every 3 seconds: tray 60 seconds (two RustySteel measurement windows, one GG window; per-run medians, plus a separate 30-second RustySteel check); mixer 30 seconds each; game 135 seconds except GG capture (90 seconds). Capture resource windows therefore differ. Video Encode utilization was unavailable and is **not** reported as zero.
- This is a first-pass comparison on one machine, not a guarantee of FPS improvement or equal recording quality. The runs were sequential, not randomized; performance variation is visible (RustySteel's capture-on run even exceeded its capture-off run). Repeat trials, matched output-quality tests, extended memory testing, controlled active-audio CPU and physical audio latency remain unverified for these versions.
- GG also manages devices, lighting, mice, keyboards and headsets. This comparison is for people using Sonar and Moments.

</details>

<details>
<summary>Historical measurements — older RustySteel versions</summary>

Historical comparison (not a fresh measurement of the current releases): both programs measured on one PC (Ryzen 7 5700X3D, RX 7800 XT, Windows 11) with the same script, one right after the other, on 28 December 2026. Both ran with their window closed. Percentages are of one CPU core. Your numbers will differ.

| | SteelSeries GG 126 | RustySteel 0.8 |
|---|---:|---:|
| Memory while nothing is played | 421.76 MB, 6 processes | **13.75 MB**, 3 processes |
| CPU in silence, with Windows Audio | 1.891% | **0.450%** |
| CPU with sound, with Windows Audio | 8.712% | **5.325%** |
| Delay of the Game channel to a USB headset | 31.98 to 33.13 ms | **24.97 to 25.47 ms** |
| Size of the program | 1425.03 MB | **37.99 MB** |

Recording was compared once, on 24 December 2026, in the lobby of VALORANT at 1080p60 with RustySteel 0.3: GG took 27.70% and 30.79% of a core and 1353.83 to 1359.25 MB, RustySteel 5.40% and 5.01% and 305.95 MB.

GG does more than RustySteel (lights, mice, keyboards, headsets), so this is for people who only use Sonar and Moments.

</details>

### Recent capture regression check (31 December 2026)

An isolated synthetic Direct3D scene on the same Ryzen 7 5700X3D / RX 7800 XT PC, using the exact optimized v0.13.4 and v0.13.5 sources, AMD hardware H.264 at 1080p60, 20 Mbps, and a 60-second rolling buffer. Three alternating 60-second samples per version after warm-up. Numbers below are medians; measurements cover the recorder process only, not all RustySteel processes or Windows Audio.

| | 0.13.4 | 0.13.5 |
|---|---:|---:|
| Recorder CPU (one core, cycle-based) | 3.218% | 3.248% |
| Recorder private memory (end of sample) | 212.21 MB | 211.16 MB |
| Recorder GPU 3D engine | 1.203% | 1.131% |
| Recorder dedicated GPU memory | 74.01 MB | 74.01 MB |
| Saved clip frame rate | 60.000 FPS | 60.000 FPS |

All six clips passed H.264/1080p60 validation with no consecutive duplicate synthetic frame IDs. Unpaced synthetic present-submission throughput: 5,118/s without recording, 5,063/s with 0.13.4 and 5,041/s with 0.13.5 (about 0.45% lower between versions; repeat ranges overlap). This is not actual game or monitor-displayed FPS. The Video Encode engine counter was unavailable. No material capture regression was observed in this fixture; real-game FPS, desktop switching and whole-app idle/audio resource use need separate measurements. This test does not update the historical GG comparison.

With capture paused, recorder-only CPU was 0.024% vs 0.022% of one core and private memory 2.032 vs 2.036 MB (medians of three samples each). An offline DSP fixture (6,000 iterations per case, three runs) measured stereo EQ + surround at 38.5 µs per 10 ms block for both versions and 8-channel EQ + surround at 114.7 vs 114.4 µs. These are isolated component checks, not whole-app idle or physical audio latency.

### 0.13.6 candidate (31 December 2026)

A separate paired run of the same fixture compared v0.13.5 with candidate source commit `3b1312a` (update refresh, Settings reorganisation, EN/VI localization and faster foreground preset switching). Three repeats each, freshly measured together. Do not compare absolute scene throughput across the two sessions.

| | 0.13.5 | 0.13.6 candidate |
|---|---:|---:|
| Recorder CPU (one core, cycle-based) | 3.193% | 3.219% |
| Recorder private memory (end of sample) | 209.93 MB | 212.25 MB |
| Recorder GPU 3D engine | 1.209% | 1.182% |
| Recorder dedicated GPU memory | 74.01 MB | 74.01 MB |
| Saved clip frame rate | 60.000 FPS | 60.000 FPS |

Six clips passed the same frame validation. Unpaced synthetic submission throughput changed from 4,568.52 to 4,514.97/s (−1.17%, overlapping repeat ranges), with scene-only baseline 4,556.23/s. Paused recorder CPU 0.023% in both cases; private memory 2.032→2.036 MB. Offline 10 ms DSP blocks: stereo EQ + surround 38.7→38.6 µs; 8-channel EQ + surround 115.2→115.4 µs. These small differences do not indicate a material regression in this fixture; no actual-game FPS, whole-app idle, physical audio latency, or Video Encode utilization claim.

### 0.13.8 candidate (31 December 2026)

Same guarded synthetic scene, three alternating runs of v0.13.7 and candidate `a844c04` (microphone continuity and capture controls), 1080p60 H.264, 20 Mbps, 60-second clips. This measurement precedes the small clip-review/save-state follow-up; no actual game or personal screen/audio was captured.

| | 0.13.7 | 0.13.8 candidate |
|---|---:|---:|
| Recorder CPU (one core, cycle-based) | 3.249% | 3.270% |
| Recorder private memory (end of sample) | 211.24 MB | 211.46 MB |
| Recorder GPU 3D engine | 1.009% | 1.071% |
| Recorder dedicated GPU memory | 74.01 MB | 74.01 MB |
| Saved clip frame rate | 60.000 FPS | 60.000 FPS |

All six clips passed frame-marker validation (zero adjacent duplicate markers). Unpaced synthetic submission rate was 5,104/s without recording, 5,060/s vs 5,038/s with recording (-0.44% between candidates); it is not game or displayed FPS. Paused recorder CPU was 0.024% of one core in both, private memory 1.966 vs 1.962 MB. Offline DSP median per 10 ms block: stereo EQ + surround 38.4 vs 38.8 µs; 8-channel 115.8 vs 114.4 µs. GPU 3D values use valid sampled counters, while the Video Encode counter was unavailable. No material regression was observed in the synthetic workload; this does not replace real-game, hardware microphone or whole-app testing.

Separate synthetic microphone tests reduced the transient from an intentionally dropped 10 ms packet by 94.7–97.1%, without adding buffered samples. In a paired offline CPU test, exclusive-mode processing used 0.2865% of one core both before and after, with shared-mode results within one observed timer quantum. These are fixture measurements, not real meeting audio quality or physical latency.

## Install

1. Get `RustySteel-...-setup.exe` from the [releases](https://github.com/finnwasabi/rustysteel/releases/latest) and run it. It needs no administrator.
2. Windows may show a SmartScreen warning because the setup is not Authenticode-signed. Verify the official release file first using [SECURITY.md](SECURITY.md). If Defender or another antivirus reports a detection, do not disable protection; please report the detection name and which release you used.
3. Open RustySteel. On first launch, choose English, Vietnamese or Turkish (the Windows display language is preselected when supported); you can change it later in **Settings > General**. Follow the setup window. It sees which case your PC is:

| Your PC | What RustySteel does |
|---|---|
| Has neither SteelSeries GG nor Steam | Shows both ways next to each other. **SteelSeries GG** is the recommended one, because it brings over 400 presets: RustySteel downloads it from its maker, starts the installer, and takes the driver and the presets by itself. You need not set up anything in GG. **Steam** works as well, without those presets: install it, wait for its sign-in window, and the driver is there. You need no account |
| Has Steam, never had SteelSeries GG | The same choice, and here Steam is the quickest: **Set up channels**, Windows asks once, done |
| Uses SteelSeries GG | Copies your presets by itself. You press **Switch to RustySteel** when you are ready. Only one of the two can handle your sound, so RustySteel asks you to quit GG, starts with Windows itself, and then lets you choose: keep GG, and switch off its start with Windows, or uninstall it. You can go back at any time |
| SteelSeries GG was uninstalled | Choose **Restore Sonar** on the Audio page to use the saved driver, even with Steam installed. If you already use RustySteel channels, switch back under **Settings > Audio** |
| Only for recording | Nothing more is needed. Recording, editing and saving clips work right away |

<details>
<summary><b>Where do the sound channels come from?</b></summary>

Windows only shows a new sound device when there is a driver for it that Microsoft has signed. A driver of our own would need a company and a certificate that costs money every year, and asking you to weaken Windows for it is out of the question. Steam already puts a signed driver for virtual speakers on your PC, for its streaming. RustySteel asks Windows to make its own devices with it: *RustySteel - Game*, *Chat*, *Media*, *Aux* and *Microphone*. Nothing of Steam is changed, and nothing of Valve or SteelSeries is part of the download. The uninstaller offers to take the devices away again.
</details>

**Updates:** RustySteel checks daily and when you open its window (rapid reopens share a cooldown). Automatic update work waits until no game is running. Downloads are checked against a signature, and you decide when to install. In **Settings > Updates & Help**, check manually or use the refresh icon beside Install to look for a newer release before installing. A failed refresh leaves the already verified update available.

Settings is organised into five sections: General, Audio, Capture, Shortcuts, and Updates & Help.

## Questions

<details>
<summary><b>Will an anti-cheat ban me?</b></summary>

RustySteel does not open, change or inject anything into a game. It records the window with Windows Graphics Capture, like other recorders. The author has played many VALORANT matches with it without a problem. Still, nobody but the publisher of a game can promise anything for them.
</details>

<details>
<summary><b>Does it work with headsets of other makers?</b></summary>

Yes, with every sound device that Windows shows, and with speakers.
</details>

<details>
<summary><b>How do I set up surround?</b></summary>

1. In the game, choose **7.1** or **surround** as the sound output. If the game has its own 3D sound for headphones, such as HRTF in VALORANT, use that and leave Spatial audio off. Both together blur each other.
2. On the Audio page, open the Game channel, pick a preset such as Footsteps, switch on **Spatial audio** and choose **Headphones**.
3. Press **Find my fit**. A sound goes round your head, twice in a row, and you pick the one that is clearer behind you. After five rounds you have your fit. No time for that? **Standard** is fine for most ears.

The fits are the ears of 20 measured heads. Your ears tell front from behind by their shape, so the closer a fit is to yours, the better you hear where steps come from.
</details>

<details>
<summary><b>What about NVIDIA and Intel graphics?</b></summary>

RustySteel uses the hardware encoder through Media Foundation of Windows. The author only has an AMD card, so the others have had little testing. If something goes wrong, please [say so](https://github.com/finnwasabi/rustysteel/issues/new/choose).
</details>

<details>
<summary><b>Is it finished with SteelSeries GG after this?</b></summary>

For the sound and the clips, yes. If you have a SteelSeries mouse, keyboard or headset, GG is still what sets their lights and buttons. Both can be installed together, only one of them should do the sound at a time.
</details>

<details>
<summary><b>Where are my clips and settings?</b></summary>

Clips are in `Videos\RustySteel`, which you can change in Settings. Settings and presets are in `%APPDATA%\RustySteel`. Uninstalling leaves both alone.
</details>

<details>
<summary><b>What is missing?</b></summary>

There is no Streamer mode, no control of lights or SteelSeries hardware, and no HDR recording. The window supports English, Vietnamese and Turkish; choose your language on the first start or under Settings → General. The installer and technical diagnostics remain in English.
</details>

## Contribute

Bug reports, ideas and pull requests are welcome, in English or Vietnamese. Start with [CONTRIBUTING.md](CONTRIBUTING.md). [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) explains how the parts fit together.

## Thanks

To [SADIE II](https://www.york.ac.uk/sadie-project/database.html) for the head measurements behind the surround sound, [DeepFilterNet](https://github.com/Rikorose/DeepFilterNet) for the network behind the noise removal, and [open-gg](THIRD_PARTY_NOTICES.md) for showing how the effect of a sound device is read and changed. All notices are in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

## Licence

[GPL-3.0 or later](LICENSE). You may use, change and share it. Whoever shares a changed version shares its source code too.

---

<a id="tieng-viet"></a>

<div align="center">

# Tiếng Việt

### Tiếng game, clip game, nhẹ tênh.

Mixer như Sonar, lưu clip như Moments, mà không cần mở SteelSeries GG. Dành cho Windows, miễn phí, mã nguồn mở.<br>
Viết bằng Rust, nhẹ tới mức bạn quên luôn là nó đang chạy. Khỏi tạo tài khoản.

[![Tải về cho Windows](docs/images/download-vi.svg)](https://github.com/finnwasabi/rustysteel/releases/latest)

[Hỏi đáp](https://github.com/finnwasabi/rustysteel/discussions) &nbsp;|&nbsp; [Báo lỗi](https://github.com/finnwasabi/rustysteel/issues/new/choose) &nbsp;|&nbsp; [English](#what-it-does)

</div>

Mình thích **Sonar** và **Moments**, nhưng không thích phải chạy cả bộ SteelSeries GG chỉ để dùng hai thứ đó. Nên mình làm RustySteel: tách tiếng game, tiếng chat và nhạc ra từng kênh để chỉnh riêng, lọc mic cho sạch, và bấm một phím là có ngay clip pha vừa rồi. Không quảng cáo hay tài khoản. Clip, cài đặt và âm thanh nằm trên máy bạn; app dùng internet để cập nhật và tải thành phần cài đặt khi bạn chọn. Máy không cài SteelSeries GG vẫn dùng được.

> RustySteel là dự án cá nhân, **không liên quan gì tới SteelSeries**, cũng không được họ tài trợ hay chứng nhận. SteelSeries, SteelSeries GG, Sonar và Moments là nhãn hiệu của chủ sở hữu.

## Có gì trong đó

**Âm thanh**
- Game, Chat, Media và Aux mỗi thứ một kênh, có âm lượng, preset và tai nghe hay loa riêng. Muốn app nào sang kênh khác thì kéo qua.
- Game nào cần **không trễ** thì cho phát thẳng ra tai nghe, bỏ qua bộ trộn. Thanh âm lượng và tiếng trong clip vẫn chạy, chỉ EQ là không.
- EQ 10 băng, giả lập surround cho cả tai nghe lẫn loa, smart volume, ChatMix.
- Vào game nào tự đổi sang preset của game đó. Có phím tắt, chỉnh âm lượng thì hiện ngay trên màn hình.
- Rút tai nghe ra, tiếng tự nhảy sang thiết bị kế tiếp.

**Mic**
- Lọc ồn bằng AI chạy ngay trên CPU, khử vọng, noise gate, compressor. Mic nhỏ quá thì kéo thêm được tới 30 dB.
- Studio voice chỉnh theo đúng giọng bạn. Thiết lập mic gốc và hiệu chỉnh cá nhân được hiển thị riêng; nghe thử hiệu chỉnh mới rồi chọn áp dụng hoặc bỏ qua. Thích phá thì có đổi giọng.
- Soundboard: thả file vào, gán phím, bấm là cả team nghe.

**Clip**
- Vừa có pha đẹp? <kbd>Alt</kbd>+<kbd>S</kbd> là lưu lại 60 giây trước đó theo mặc định. App tự nhận ra game và có thể tự lưu highlight trong các cấu hình VALORANT và League of Legends được hỗ trợ.
- Mặc định app chỉ ghi game để giữ riêng tư. Bật cả ghi game và desktop trong Cài đặt để clip liền mạch qua Alt+Tab trên màn hình đã chọn. Khi ghi cả màn hình, VALORANT chỉ tự lưu highlight nếu game lấp đầy màn hình đã chọn.
- Nếu muốn quay video toàn bộ thay vì lưu clip gần nhất, chọn **Quay màn hình** trong Moments, xác nhận màn hình/âm thanh rồi bấm **Dừng và lưu**. Video bắt đầu từ lúc quay, dùng chung bộ mã hóa video hiện có và ghi trực tiếp xuống ổ đĩa (tối đa 60 phút hoặc khi ổ đĩa sắp đầy). Thay đổi quyền riêng tư hoặc nguồn quay có thể làm dừng phiên; app sẽ báo nếu chỉ lưu được một phần. Sau khi xảy ra sự cố bất ngờ, app sẽ thử khôi phục mốc lưu hợp lệ gần nhất khi mở app hoặc khi tính năng ghi hình chạy lại, không tự bắt đầu quay. Video khôi phục có thêm `(Recovered)` ở tên tệp.
- Chọn màn hình và mic cho clip ngay trong menu Capture. Ảnh thu nhỏ của màn hình đang chọn tự hiện khi mở menu và cập nhật khi đổi màn hình; app chỉ chụp một ảnh, không cập nhật liên tục hay lưu thành tệp riêng. Khi đang bắt đầu, quay hoặc lưu video dài, app không chụp ảnh xem trước. Mic mặc định theo Windows; mic đã chọn mà mất kết nối sẽ im lặng đến khi kết nối lại, không tự chuyển mic. Chọn Không ghi âm mic để bỏ kênh mic. Đổi nguồn đang ghi có thể làm mất bộ đệm chưa lưu sau khi xác nhận; clip đã lưu vẫn được giữ. Không thay đổi mic mặc định Windows hay định tuyến Sonar.
- Trong video, tiếng Game, Chat, Media và Mic nằm riêng từng track. Quay xong vẫn chỉnh to nhỏ từng cái được.
- Cắt, chèn chữ, chèn hình, làm video dọc, ghép nhiều clip, tất cả trong app. Xuất ra vừa đúng mức Discord cho gửi.

## Nhẹ cỡ nào

**RustySteel 0.13.20 so với SteelSeries GG 126.0.0 — ngày 01/01/2027.** Đo lần lượt trên cùng một máy Windows 11 (Ryzen 7 5700X3D, Radeon RX 7800 XT, driver 26.12.1), mỗi lúc chỉ chạy một app. Cả hai dùng kênh âm thanh ảo Sonar, cùng loa và mic vật lý, không chạy phần mềm ghi hình khác.

| Mức sử dụng tài nguyên | SteelSeries GG | RustySteel | Chênh lệch |
|---|---:|---:|---:|
| Dung lượng chương trình sau khi cài | 1.260,1 MiB | **38,4 MiB** | −97,0% |
| Chạy ở khay hệ thống: RAM riêng đang dùng | 259,2 MiB (5 tiến trình) | **11,7 MiB (2 tiến trình)** | −95,5% |
| Chạy ở khay hệ thống: bộ nhớ riêng đã cấp | 325,7 MiB | **14,8 MiB** | −95,5% |
| Chạy ở khay hệ thống: CPU toàn máy | 0,065% | 0,065% | gần như bằng nhau |
| Mở mixer: RAM riêng đang dùng | 651,2 MiB | **150,0 MiB** | −77,0% |
| Mở mixer: bộ nhớ riêng đã cấp | 893,6 MiB | **247,7 MiB** | −72,3% |
| Mở mixer: CPU | 1,71% | **0,60%** | −64,7% |
| Trong game, tắt ghi hình: RAM riêng đang dùng | 254,1 MiB | **10,9 MiB** | −95,7% |
| Trong game, tắt ghi hình: CPU | **0,065%** | 0,197% | +0,132 điểm phần trăm |
| Trong game, bật ghi hình: RAM riêng đang dùng | 524,2 MiB | **208,0 MiB** | −60,3% |
| Trong game, bật ghi hình: bộ nhớ riêng đã cấp | 1.276,0 MiB | **239,7 MiB** | −81,2% |
| Trong game, bật ghi hình: CPU | 1,93% | **0,32%** | −83,4% |
| Trong game, bật ghi hình: VRAM riêng | 298,9 MiB | **90,1 MiB** | −69,9% |

### Đo hiệu năng trong game thật

Chạy bài benchmark tích hợp trong Assassin's Creed Black Flag Resynced (v1.0.9, 138 giây) với cài đặt game giống nhau: 2560×1440 borderless, không giới hạn FPS, tắt VSync, Native AA, AMD FSR tạo khung hình 2×. FPS trung bình do game báo, bao gồm cả khung hình được tạo thêm. Các chỉ số low là trung bình số học của 1% hoặc 0,1% mẫu FPS thấp nhất trong báo cáo xuất ra từ game (làm tròn lên đến một mẫu nguyên), không phải phân vị frame-time chuẩn. **Mỗi app và mỗi chế độ ghi hình chạy một lượt.**

| Chỉ số trong game | SteelSeries GG | RustySteel |
|---|---:|---:|
| Tắt ghi hình: FPS trung bình | 61 | 67 |
| Tắt ghi hình: 1% mẫu FPS thấp nhất | 46 | 49 |
| Tắt ghi hình: 0,1% mẫu FPS thấp nhất | 28 | 24 |
| Bật ghi hình: FPS trung bình | 55 | 70 |
| Bật ghi hình: 1% mẫu FPS thấp nhất | 41 | 55 |
| Bật ghi hình: 0,1% mẫu FPS thấp nhất | 24 | 36 |

Khi bật ghi hình cuốn chiếu, RustySteel lưu thành công clip dài 60,78 giây, H.264 1920×1080, 60 fps (tổng 16,56 Mbit/s, 125,83 MB), đã kiểm tra bằng ffprobe. GG được xác nhận đang ghi game ở mức High / 1080p60 / một phút, nhưng chưa xác minh được file clip đã lưu. RustySteel đặt mục tiêu 20 Mbit/s; chưa đo được codec, bitrate thực tế hay chất lượng hình ảnh của GG. Mic và các nguồn âm thanh ghi hình bổ sung đều đã tắt trong bài test.

<details>
<summary>Cách đo và giới hạn của kết quả</summary>

- Các số liệu tài nguyên là trung vị của các mẫu đo. RAM là tổng bộ nhớ riêng đang nằm trong RAM vật lý (MiB); bộ nhớ riêng đã cấp được ghi riêng. CPU tính trên toàn máy 16 luồng, không phải một nhân. Dung lượng cài đặt chỉ tính độ dài file trong thư mục chương trình mỗi app, không tính driver/runtime dùng chung, cài đặt cá nhân, cache hay clip.
- Tính cả tiến trình nền và tiến trình giao diện con; Windows Audio (`audiodg`), DWM và game được tính riêng. Khi chơi game không ghi, CPU trung vị của Windows Audio là 0,449% với GG và 0,327% với RustySteel; riêng CPU app ở chế độ này của RustySteel cao hơn.
- Lấy mẫu khoảng 3 giây/lần: chạy khay hệ thống 60 giây (hai lượt RustySteel, một lượt GG; lấy trung vị từng lượt, thêm một lượt RustySteel 30 giây để tham khảo); mở mixer 30 giây mỗi app; trong game 135 giây, riêng GG bật ghi hình 90 giây. Do đó thời lượng lấy mẫu khi ghi của hai app chưa bằng nhau. Không đọc được chỉ số Video Encode, **không** coi là 0%.
- Đây là kết quả bước đầu trên một máy, không phải lời đảm bảo tăng FPS hay chất lượng clip tương đương. Các lượt chạy nối tiếp, chưa đảo thứ tự ngẫu nhiên; kết quả có dao động (lượt RustySteel bật ghi hình thậm chí cao hơn lượt tắt). Chưa hoàn tất các lượt lặp, so sánh chất lượng video tương đương, kiểm tra RAM dài hạn, CPU khi phát tín hiệu âm thanh có kiểm soát và độ trễ âm thanh vật lý của hai phiên bản này.
- Nói cho công bằng: GG còn quản lý thiết bị, đèn, chuột, bàn phím, tai nghe. Bảng này dành cho ai chủ yếu dùng Sonar và Moments.

</details>

<details>
<summary>Số đo lịch sử — các bản RustySteel cũ</summary>

Số đo tham khảo của các bản cũ, không phải kết quả của các bản mới nhất. Mình đo cả hai app trên cùng một máy (Ryzen 7 5700X3D, RX 7800 XT, Windows 11), cùng một script, đo liền nhau ngày 28/12/2026, app nào cũng đóng cửa sổ. Phần trăm tính trên một nhân CPU. Máy bạn sẽ ra số khác.

| | SteelSeries GG 126 | RustySteel 0.8 |
|---|---:|---:|
| RAM lúc không phát gì | 421,76 MB, 6 tiến trình | **13,75 MB**, 3 tiến trình |
| CPU lúc im lặng, tính cả Windows Audio | 1,891% | **0,450%** |
| CPU lúc có tiếng, tính cả Windows Audio | 8,712% | **5,325%** |
| Độ trễ kênh Game ra tai nghe USB | 31,98 tới 33,13 ms | **24,97 tới 25,47 ms** |
| Dung lượng cài đặt | 1425,03 MB | **37,99 MB** |

Phần quay video mình mới so được một lần, ngày 24/12/2026, ở sảnh VALORANT 1080p60, hồi RustySteel còn bản 0.3. GG ăn 27,70% và 30,79% một nhân, RAM 1353,83 tới 1359,25 MB. RustySteel ăn 5,40% và 5,01%, RAM 305,95 MB.

Nói cho công bằng: GG còn lo đèn, chuột, bàn phím, tai nghe, những thứ RustySteel không làm. Bảng này dành cho ai chỉ dùng Sonar và Moments.

</details>

### Kiểm tra hiệu năng ghi hình gần đây (31/12/2026)

Mình đo trên cùng máy Ryzen 7 5700X3D / RX 7800 XT, dùng một cảnh Direct3D mô phỏng độc lập và mã nguồn tối ưu đúng phiên bản 0.13.4, 0.13.5. Cả hai ghi H.264 bằng phần cứng AMD ở 1080p60, 20 Mbps, bộ đệm 60 giây. Mỗi bản đo ba lượt xen kẽ, mỗi lượt 60 giây sau khi làm nóng. Bảng là trung vị, chỉ tính tiến trình ghi hình, không tính toàn bộ RustySteel hay Windows Audio.

| | 0.13.4 | 0.13.5 |
|---|---:|---:|
| CPU ghi hình (một nhân, tính theo chu kỳ) | 3,218% | 3,248% |
| Bộ nhớ riêng của tiến trình (cuối lượt đo) | 212,21 MB | 211,16 MB |
| GPU 3D của tiến trình ghi hình | 1,203% | 1,131% |
| VRAM riêng của tiến trình | 74,01 MB | 74,01 MB |
| Tốc độ khung hình clip đã lưu | 60,000 FPS | 60,000 FPS |

Cả sáu clip đều đúng H.264/1080p60, không có hai khung hình mô phỏng liên tiếp trùng mã. Tốc độ gửi khung hình của cảnh mô phỏng chạy không giới hạn: 5.118 lần/giây khi không ghi, 5.063 với 0.13.4 và 5.041 với 0.13.5 (chênh khoảng 0,45% giữa hai bản; khoảng dao động các lượt đo có phần giao nhau). Đây không phải FPS trong game hay FPS hiển thị trên màn hình. Không đọc được chỉ số Video Encode. Chưa thấy mức giảm hiệu năng ghi hình đáng kể trong phép thử này; FPS game thật, chuyển qua lại desktop và mức sử dụng tài nguyên của toàn app cần được đo riêng. Kết quả này không thay thế bảng so sánh GG cũ.

Khi tạm dừng ghi hình, CPU riêng tiến trình là 0,024% so với 0,022% của một nhân; bộ nhớ riêng là 2,032 so với 2,036 MB (trung vị ba lượt mỗi bản). Phép thử xử lý âm thanh ngoại tuyến (6.000 vòng mỗi trường hợp, ba lượt) đo EQ + surround stereo ở mức 38,5 µs mỗi khối 10 ms cho cả hai bản; EQ + surround 8 kênh là 114,7 so với 114,4 µs. Đây là phép thử riêng từng thành phần, không phải mức idle toàn app hay độ trễ âm thanh thực tế.

### Ứng viên 0.13.6 (31/12/2026)

Mình đo lại cùng phép thử, lần này so trực tiếp 0.13.5 với mã nguồn bản thử nghiệm `3b1312a` (làm mới bản cập nhật, chia mục Cài đặt, ngôn ngữ Anh/Việt và chuyển preset nhanh hơn theo game). Ba lượt mỗi bản, đo xen kẽ trong cùng đợt. Không so trực tiếp số khung hình mô phỏng tuyệt đối giữa hai đợt đo.

| | 0.13.5 | Ứng viên 0.13.6 |
|---|---:|---:|
| CPU ghi hình (một nhân, tính theo chu kỳ) | 3,193% | 3,219% |
| Bộ nhớ riêng của tiến trình (cuối lượt đo) | 209,93 MB | 212,25 MB |
| GPU 3D của tiến trình ghi hình | 1,209% | 1,182% |
| VRAM riêng của tiến trình | 74,01 MB | 74,01 MB |
| Tốc độ khung hình clip đã lưu | 60,000 FPS | 60,000 FPS |

Cả sáu clip đều qua cùng phép kiểm tra khung hình. Tốc độ gửi khung hình mô phỏng giảm từ 4.568,52 xuống 4.514,97 lần/giây (−1,17%, khoảng dao động các lượt đo có phần giao nhau), khi không ghi là 4.556,23 lần/giây. CPU khi tạm dừng ghi hình đều là 0,023%; bộ nhớ riêng 2,032→2,036 MB. Xử lý âm thanh ngoại tuyến mỗi khối 10 ms: EQ + surround stereo 38,7→38,6 µs, EQ + surround 8 kênh 115,2→115,4 µs. Chênh lệch nhỏ này chưa cho thấy suy giảm hiệu năng đáng kể trong phép thử. Chưa đo FPS game thật, toàn app khi nghỉ, độ trễ âm thanh thật hay mức sử dụng Video Encode.

### Ứng viên 0.13.8 (31/12/2026)

Cùng cảnh mô phỏng và cơ chế bảo vệ quyền riêng tư, đo xen kẽ ba lượt mỗi bản: v0.13.7 và ứng viên `a844c04` (ổn định mic, cải thiện điều khiển ghi hình), H.264 1080p60, 20 Mbps, clip 60 giây. Phép đo trước bản chỉnh nhỏ về danh sách xem lại và trạng thái lưu clip; không thu hình hay âm thanh cá nhân, không chạy game thật.

| | 0.13.7 | Ứng viên 0.13.8 |
|---|---:|---:|
| CPU ghi hình (một nhân, tính theo chu kỳ) | 3,249% | 3,270% |
| Bộ nhớ riêng của tiến trình (cuối lượt đo) | 211,24 MB | 211,46 MB |
| GPU 3D của tiến trình ghi hình | 1,009% | 1,071% |
| VRAM riêng của tiến trình | 74,01 MB | 74,01 MB |
| Tốc độ khung hình clip đã lưu | 60,000 FPS | 60,000 FPS |

Cả sáu clip qua kiểm tra mã khung hình, không có khung liên tiếp trùng mã. Tốc độ gửi khung hình mô phỏng khi không ghi là 5.104 lần/giây, khi ghi là 5.060 so với 5.038 (-0,44% giữa hai bản); đây không phải FPS game hoặc FPS hiển thị. Khi tạm dừng ghi, CPU tiến trình là 0,024% một nhân ở cả hai bản; bộ nhớ riêng 1,966 so với 1,962 MB. DSP ngoại tuyến mỗi khối 10 ms: EQ + surround stereo 38,4 so với 38,8 µs; 8 kênh 115,8 so với 114,4 µs. GPU 3D tính từ các mẫu hợp lệ; bộ đếm Video Encode không khả dụng. Chưa thấy suy giảm đáng kể trong phép thử này; kết quả không thay thế đo game thật, mic thật hoặc toàn bộ app.

Phép thử mic bằng tín hiệu mô phỏng riêng cho thấy mức đột biến do mất có chủ đích một gói 10 ms giảm 94,7–97,1%, không thêm mẫu vào bộ đệm. CPU xử lý mic chế độ exclusive là 0,2865% một nhân ở cả hai bản; chênh lệch chế độ shared nằm trong một bước đo thời gian. Đây là số đo mô phỏng, không phải chất lượng cuộc họp hay độ trễ mic vật lý.

## Cài đặt

1. Tải `RustySteel-...-setup.exe` ở [trang phát hành](https://github.com/finnwasabi/rustysteel/releases/latest) rồi chạy. Không cần quyền admin.
2. Windows có thể hiện cảnh báo SmartScreen vì bộ cài chưa có chữ ký Authenticode. Kiểm tra file từ bản phát hành chính thức trước theo [SECURITY.md](SECURITY.md). Nếu Defender hoặc phần mềm diệt virus báo phát hiện, đừng tắt bảo vệ; hãy báo tên phát hiện và phiên bản bạn dùng.
3. Mở RustySteel. Lần đầu, bạn có thể chọn tiếng Việt hoặc tiếng Anh (app chọn sẵn theo ngôn ngữ hiển thị Windows nếu được hỗ trợ). Bạn có thể đổi lại trong **Cài đặt > Chung**. Tiếp tục làm theo màn hình; app tự nhận ra máy bạn đang có gì:

| Máy bạn | RustySteel làm gì |
|---|---|
| Chưa có cả SteelSeries GG lẫn Steam | Đưa ra hai cách cho bạn chọn. Nên chọn **SteelSeries GG** vì được thêm hơn 400 preset: RustySteel tải từ trang của hãng, mở bộ cài, rồi tự lấy driver và preset. Bạn không phải chỉnh gì trong GG. Chọn **Steam** cũng được, chỉ là không có mớ preset đó: cài xong, đợi cửa sổ đăng nhập hiện lên là đã có driver, khỏi cần tài khoản |
| Có Steam, chưa cài SteelSeries GG bao giờ | Vẫn hai lựa chọn trên, nhưng lúc này Steam nhanh nhất: bấm **Set up channels**, Windows hỏi quyền một lần, xong |
| Đang dùng SteelSeries GG | Tự chép preset của bạn sang. Khi nào sẵn sàng thì bấm **Switch to RustySteel**. Mỗi lúc chỉ một app lo được phần tiếng, nên RustySteel sẽ nhắc bạn thoát GG và tự chạy cùng Windows. Sau đó tuỳ bạn: giữ GG lại và tắt tự khởi động của nó, hoặc gỡ luôn. Đổi ý lúc nào cũng quay lại được |
| Đã gỡ SteelSeries GG | Bấm **Restore Sonar** ở trang Audio để dùng lại driver đã lưu, kể cả khi máy có Steam. Nếu đang dùng các kênh RustySteel, chuyển lại trong **Settings > Audio** |
| Chỉ cần quay game | Khỏi cài thêm gì. Quay, cắt, lưu clip được ngay |

<details>
<summary><b>Mấy kênh âm thanh đó ở đâu ra?</b></summary>

Windows chỉ nhận một thiết bị âm thanh mới khi driver của nó có chữ ký của Microsoft. Muốn có driver riêng thì phải có công ty và trả tiền chứng chỉ hằng năm. Còn bảo bạn hạ bảo mật Windows xuống để cài thì mình không làm.

May là Steam có sẵn một driver loa ảo đã ký, dùng cho tính năng stream của họ. RustySteel nhờ Windows lấy driver đó tạo ra thiết bị riêng: *RustySteel - Game*, *Chat*, *Media*, *Aux* và *Microphone*. Steam vẫn y nguyên, và trong bộ cài không có món nào của Valve hay SteelSeries. Lúc gỡ app, bộ gỡ sẽ hỏi bạn có muốn xoá luôn mấy thiết bị này không.
</details>

**Cập nhật:** app kiểm tra mỗi ngày và khi bạn mở cửa sổ (mở liên tục không kiểm tra dồn dập). Việc cập nhật tự động đợi đến khi không chơi game. File tải về phải đúng chữ ký mới được dùng, còn cài lúc nào là do bạn. Trong **Cài đặt > Cập nhật & Trợ giúp**, bạn có thể kiểm tra thủ công hoặc bấm biểu tượng làm mới cạnh nút cài đặt để tìm bản mới hơn. Nếu kiểm tra lại thất bại, bản đã xác minh vẫn được giữ lại.

Cài đặt được chia thành năm mục: Chung, Âm thanh, Ghi hình, Phím tắt và Cập nhật & Trợ giúp.

## Hay được hỏi

<details>
<summary><b>Dùng có bị anti-cheat ban không?</b></summary>

RustySteel không mở, không sửa, không chèn gì vào game. Nó quay cửa sổ bằng Windows Graphics Capture, như các app quay màn hình khác. Mình bật nó chơi VALORANT nhiều trận rồi, chưa bị gì. Nhưng nói thật, chuyện ban hay không thì chỉ nhà phát hành game mới dám hứa.
</details>

<details>
<summary><b>Tai nghe hãng khác có dùng được không?</b></summary>

Được hết. Windows nhận ra thiết bị nào thì RustySteel dùng được thiết bị đó, loa cũng vậy.
</details>

<details>
<summary><b>Chỉnh surround sao cho đúng?</b></summary>

1. Vào game, chọn ngõ ra âm thanh **7.1** hoặc **surround**. Game nào có sẵn âm thanh 3D cho tai nghe, như HRTF của VALORANT, thì dùng của game và để Spatial audio tắt. Bật cả hai là tiếng bị nhoè.
2. Ở trang Audio, mở kênh Game, chọn một preset, ví dụ Footsteps, bật **Spatial audio** rồi chọn **Headphones**.
3. Bấm **Find my fit**. App cho tiếng chạy vòng quanh đầu bạn, hai lần liên tiếp, bạn chọn lần nghe rõ phía sau hơn. Năm lượt là xong. Lười thì cứ để **Standard**, hợp với đa số.

Mỗi "Fit" là đôi tai của một người đã được đo thật, có 20 đôi như vậy. Tai mình phân biệt trước với sau nhờ hình dáng vành tai, nên chọn đôi càng giống tai bạn thì càng nghe ra tiếng chân ở đâu.
</details>

<details>
<summary><b>Card NVIDIA hay Intel thì sao?</b></summary>

App quay bằng bộ mã hoá có sẵn trên card, qua Media Foundation của Windows. Mình chỉ có card AMD nên hai hãng kia chưa thử được nhiều. Bạn gặp lỗi thì [báo mình với](https://github.com/finnwasabi/rustysteel/issues/new/choose).
</details>

<details>
<summary><b>Có app này rồi thì gỡ luôn SteelSeries GG được chưa?</b></summary>

Nếu chỉ cần phần tiếng và clip thì được. Còn nếu bạn xài chuột, phím hay tai nghe SteelSeries thì vẫn cần GG để chỉnh đèn và nút. Hai app cài chung máy không sao, chỉ cần nhớ mỗi lúc để một app lo phần tiếng.
</details>

<details>
<summary><b>Clip và cài đặt lưu ở đâu?</b></summary>

Clip nằm trong `Videos\RustySteel`, đổi chỗ khác được trong Settings. Cài đặt và preset nằm trong `%APPDATA%\RustySteel`. Gỡ app thì cả hai vẫn còn đó.
</details>

<details>
<summary><b>App còn thiếu gì?</b></summary>

Không có Streamer mode, không chỉnh được đèn hay đồ SteelSeries, chưa quay được HDR. Giao diện hỗ trợ tiếng Anh và tiếng Việt; chọn ngôn ngữ khi mở lần đầu hoặc trong Cài đặt → Chung. Bộ cài và nhật ký kỹ thuật vẫn bằng tiếng Anh.
</details>

## Góp một tay

Gặp lỗi, có ý tưởng hay muốn gửi pull request, cứ tự nhiên, viết tiếng Việt hay tiếng Anh đều được. Đọc [CONTRIBUTING.md](CONTRIBUTING.md) trước, còn muốn hiểu bên trong chạy ra sao thì có [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

```
cargo build --workspace
cargo test --workspace
```

<div align="center">

<img src="assets/icon.png" width="96" alt="">

# RustySteel

**Mixer âm thanh cho từng ứng dụng và bộ lưu khoảnh khắc game cho Windows, viết bằng Rust, nhẹ tới mức quên là nó đang chạy.**

[![CI](https://github.com/finnwasabi/rustysteel/actions/workflows/ci.yml/badge.svg)](https://github.com/finnwasabi/rustysteel/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/finnwasabi/rustysteel?color=black)](https://github.com/finnwasabi/rustysteel/releases/latest)
[![License](https://img.shields.io/badge/license-GPL--3.0--or--later-black)](LICENSE)
![Windows 10 2004+](https://img.shields.io/badge/Windows-10%202004%2B%20%7C%2011-black)

[**Tải bản mới nhất**](https://github.com/finnwasabi/rustysteel/releases/latest) &nbsp;|&nbsp; [Hỏi đáp](https://github.com/finnwasabi/rustysteel/discussions) &nbsp;|&nbsp; [Báo lỗi](https://github.com/finnwasabi/rustysteel/issues/new/choose) &nbsp;|&nbsp; [**English below**](#english)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/mixer-dark.png">
  <img src="docs/images/mixer-light.png" alt="Mixer của RustySteel với các kênh Master, Game, Chat, Media và Mic">
</picture>

</div>

RustySteel làm phần việc của **Sonar** và **Moments** trong SteelSeries GG: chia âm thanh thành kênh, chỉnh từng kênh, làm sạch mic, và lưu lại những giây vừa qua của trận đấu. Không cần tài khoản, không quảng cáo, không gửi dữ liệu đi đâu. Mọi thứ nằm trên máy bạn.

> RustySteel là dự án cá nhân, **không liên quan tới SteelSeries** và không được SteelSeries tài trợ hay xác nhận. SteelSeries, SteelSeries GG, Sonar và Moments là nhãn hiệu của chủ sở hữu tương ứng.

## Có gì trong đó

**Âm thanh**
- Kênh Game, Chat, Media và Aux riêng. Mỗi kênh có âm lượng, preset và thiết bị phát của nó. Kéo ứng dụng sang kênh khác là xong.
- Equalizer 10 băng, virtual surround cho tai nghe và loa, smart volume, ChatMix.
- Tự đổi preset theo game đang chơi. Phím tắt và bảng âm lượng hiện trên màn hình.
- Rút tai nghe thì tiếng tự chuyển sang thiết bị kế tiếp.

**Micro**
- Khử ồn bằng mạng nơ-ron chạy ngay trên CPU, khử tiếng vọng, noise gate, compressor, tăng âm lượng tới 30 dB.
- Studio voice chỉnh theo giọng của bạn, và bộ đổi giọng.
- Soundboard: thả file vào, gán phím, phát thẳng vào mic.

**Khoảnh khắc game**
- Bấm <kbd>Alt</kbd>+<kbd>S</kbd> để lưu 60 giây vừa qua. Tự nhận game, tự lưu highlight trong VALORANT và League of Legends.
- Game, Chat, Media và Mic là các đường tiếng riêng trong video, chỉnh lại được sau khi quay.
- Trình sửa: cắt, chữ, hình, khung dọc 9:16, ghép nhiều clip. Xuất đúng dung lượng để gửi qua Discord.

| Trình sửa clip | Equalizer và surround |
|---|---|
| ![Trình sửa clip](docs/images/editor-dark.png) | ![Trang preset](docs/images/preset-dark.png) |
| **Thư viện clip** | **Soundboard** |
| ![Thư viện clip](docs/images/moments-dark.png) | ![Soundboard](docs/images/board-dark.png) |

## Nhẹ cỡ nào

Đo trên cùng một PC (Ryzen 7 5700X3D, RX 7800 XT, Windows 11), cùng kịch bản, ngày 24/12/2026. Phần trăm là của một nhân CPU. Máy khác sẽ ra số khác.

| | SteelSeries GG 126 | RustySteel 0.3 |
|---|---:|---:|
| RAM lúc không chơi | 383,6 MB, 6 tiến trình | **10,1 MB**, 2 tiến trình |
| CPU lúc im lặng, tính cả Windows Audio | 3,472% | **0,892%** |
| CPU khi có tiếng, tính cả Windows Audio | 9,285% | **4,825%** |
| CPU khi quay 1080p60 trong VALORANT | 27,70% và 30,79% | **5,40% và 5,01%** |
| RAM khi quay | 1353,83 tới 1359,25 MB | **305,95 MB** |
| Độ trễ kênh Game | 31,62 tới 31,84 ms | **23,67 tới 28,70 ms** |
| Dung lượng chương trình | 1425,0 MB | **34,4 MB** |

GG làm nhiều việc hơn RustySteel (đèn, chuột, bàn phím, tai nghe), nên đây là so sánh cho người chỉ dùng Sonar và Moments.

## Cài đặt

1. Tải `RustySteel-...-setup.exe` ở [trang phát hành](https://github.com/finnwasabi/rustysteel/releases/latest) rồi chạy. Không cần quyền quản trị.
2. Windows có thể hiện "Windows protected your PC", vì bộ cài chưa mua chứng chỉ ký. Bấm **More info**, rồi **Run anyway**. [SECURITY.md](SECURITY.md) chỉ cách kiểm file trước khi chạy.
3. Mở RustySteel và làm theo hướng dẫn trong cửa sổ. App tự biết máy bạn thuộc trường hợp nào:

| Máy của bạn | RustySteel làm gì |
|---|---|
| Đang dùng SteelSeries GG | Đề nghị chép preset từ Sonar. Bạn bấm **Switch to RustySteel** khi sẵn sàng. GG không bị sửa hay gỡ, và đổi lại được bất cứ lúc nào |
| Có GG nhưng đang tắt | Như trên |
| Đã gỡ GG sau khi dùng RustySteel | Cài lại driver kênh âm thanh từ bản sao đã giữ, Windows hỏi quyền một lần |
| Chưa từng có GG | Bấm **Get the channels**: app tải bộ cài chính thức từ steelseries.com, kiểm chữ ký rồi mở cho bạn cài. Xong thì có thể gỡ GG |
| Chỉ muốn quay game | Không cần gì thêm. Quay, sửa và lưu clip chạy được ngay |

Vì sao cần GG một lần? Các kênh âm thanh ảo cần một driver được Microsoft ký. RustySteel dùng driver của Sonar nhưng không được phép phát kèm nó, nên bạn lấy trực tiếp từ SteelSeries.

**Cập nhật:** mỗi ngày một lần, và chỉ khi không có game nào chạy, app xem có bản mới không và tải sẵn. File được kiểm bằng chữ ký, còn cài lúc nào do bạn bấm. Tắt được trong Settings.

## Câu hỏi thường gặp

<details>
<summary><b>Có bị anti-cheat khoá không?</b></summary>

RustySteel không mở, sửa hay chèn gì vào game. Nó quay cửa sổ bằng Windows Graphics Capture, giống các phần mềm quay khác. Tác giả đã chơi nhiều trận VALORANT với nó mà không gặp vấn đề. Dù vậy, không ai ngoài nhà phát hành game có thể bảo đảm thay cho họ.
</details>

<details>
<summary><b>Dùng được tai nghe hãng khác không?</b></summary>

Được. Mọi thiết bị âm thanh Windows thấy đều dùng được, kể cả loa.
</details>

<details>
<summary><b>Card NVIDIA hay Intel thì sao?</b></summary>

App dùng bộ mã hoá phần cứng qua Media Foundation của Windows. Tác giả chỉ có card AMD, nên hai hãng kia chưa được thử nhiều. Nếu gặp lỗi, hãy [báo giúp](https://github.com/finnwasabi/rustysteel/issues/new/choose).
</details>

<details>
<summary><b>Clip và cấu hình nằm ở đâu?</b></summary>

Clip ở `Videos\RustySteel`, đổi được trong Settings. Cấu hình và preset ở `%APPDATA%\RustySteel`. Gỡ app không xoá hai chỗ này.
</details>

<details>
<summary><b>Chưa có gì?</b></summary>

Không có chế độ Streamer, không điều khiển đèn hay thiết bị SteelSeries, chưa quay HDR. Giao diện mới có tiếng Anh.
</details>

## Đóng góp

Báo lỗi, ý tưởng và pull request đều được chào đón, viết tiếng Việt hay tiếng Anh đều được. Bắt đầu ở [CONTRIBUTING.md](CONTRIBUTING.md), còn [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) giải thích các phần ghép với nhau ra sao.

```
cargo build --workspace
cargo test --workspace
```

---

<a id="english"></a>

# English

**A mixer for each kind of sound and a clip recorder for games on Windows, written in Rust and light enough to forget.**

RustySteel does the job of **Sonar** and **Moments** in SteelSeries GG: it splits your sound into channels, shapes each of them, cleans up your microphone, and saves the last seconds of a match. No account, no advertising, nothing sent anywhere. Everything stays on your PC.

> RustySteel is a personal project. It is **not affiliated with, sponsored or endorsed by SteelSeries**. SteelSeries, SteelSeries GG, Sonar and Moments are trademarks of their owners.

## What it does

**Sound**
- Separate channels for Game, Chat, Media and Aux, each with its own volume, preset and output device. Drag an app onto another channel and it moves.
- A 10 band equaliser, virtual surround for headphones and speakers, smart volume, ChatMix.
- Presets that follow the game you play. Hotkeys, and a volume panel on the screen.
- When headphones are unplugged, the sound moves on to the next device.

**Microphone**
- Noise removal with a neural network that runs on the CPU, echo removal, noise gate, compressor, and up to 30 dB of boost.
- Studio voice, tuned to how you speak, and a voice changer.
- A soundboard: drop a file, give it a key, and play it into your microphone.

**Clips**
- <kbd>Alt</kbd>+<kbd>S</kbd> saves the last 60 seconds. Games are found by themselves, and highlights in VALORANT and League of Legends are saved for you.
- Game, Chat, Media and Mic are separate tracks in the video, so you can still mix them afterwards.
- An editor with trimming, text, pictures, vertical video and montages. Exports hit the size that Discord allows.

## How light

Measured on one PC (Ryzen 7 5700X3D, RX 7800 XT, Windows 11) in the same situations, on 24 December 2026. Percentages are of one CPU core. Your numbers will differ.

| | SteelSeries GG 126 | RustySteel 0.3 |
|---|---:|---:|
| Memory while nothing is played | 383.6 MB, 6 processes | **10.1 MB**, 2 processes |
| CPU in silence, with Windows Audio | 3.472% | **0.892%** |
| CPU with sound, with Windows Audio | 9.285% | **4.825%** |
| CPU while recording VALORANT in 1080p60 | 27.70% and 30.79% | **5.40% and 5.01%** |
| Memory while recording | 1353.83 to 1359.25 MB | **305.95 MB** |
| Delay of the Game channel | 31.62 to 31.84 ms | **23.67 to 28.70 ms** |
| Size of the program | 1425.0 MB | **34.4 MB** |

GG does more than RustySteel (lights, mice, keyboards, headsets), so this is for people who only use Sonar and Moments.

## Install

1. Get `RustySteel-...-setup.exe` from the [releases](https://github.com/finnwasabi/rustysteel/releases/latest) and run it. It needs no administrator.
2. Windows may say "Windows protected your PC", because the installer has no paid certificate. Choose **More info**, then **Run anyway**. [SECURITY.md](SECURITY.md) shows how to check the file first.
3. Open RustySteel and follow the window. It sees which case your PC is:

| Your PC | What RustySteel does |
|---|---|
| Uses SteelSeries GG | Offers to copy your presets from Sonar. You press **Switch to RustySteel** when you are ready. GG is not changed or removed, and you can go back at any time |
| Has GG, but it is closed | The same |
| GG was uninstalled after RustySteel came | Installs the driver of the sound channels from the copy it kept. Windows asks once |
| Never had GG | **Get the channels** downloads the official installer from steelseries.com, checks its signature and opens it for you. Afterwards you can uninstall GG |
| Only for recording | Nothing more is needed. Recording, editing and saving clips work right away |

Why is GG needed once? Virtual sound channels need a driver signed by Microsoft. RustySteel uses the one of Sonar but may not hand it out, so you get it from SteelSeries itself.

**Updates:** once a day, and only while no game runs, RustySteel looks for a new version and downloads it. The file is checked against a signature, and you decide when it is installed. You can switch this off in Settings.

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
<summary><b>What about NVIDIA and Intel graphics?</b></summary>

RustySteel uses the hardware encoder through Media Foundation of Windows. The author only has an AMD card, so the others have had little testing. If something goes wrong, please [say so](https://github.com/finnwasabi/rustysteel/issues/new/choose).
</details>

<details>
<summary><b>Where are my clips and settings?</b></summary>

Clips are in `Videos\RustySteel`, which you can change in Settings. Settings and presets are in `%APPDATA%\RustySteel`. Uninstalling leaves both alone.
</details>

<details>
<summary><b>What is missing?</b></summary>

There is no Streamer mode, no control of lights or SteelSeries hardware, and no HDR recording. The window is in English only.
</details>

## Contribute

Bug reports, ideas and pull requests are welcome, in English or Vietnamese. Start with [CONTRIBUTING.md](CONTRIBUTING.md). [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) explains how the parts fit together.

## Thanks

To [SADIE II](https://www.york.ac.uk/sadie-project/database.html) for the head measurements behind the surround sound, [DeepFilterNet](https://github.com/Rikorose/DeepFilterNet) for the network behind the noise removal, and [open-gg](THIRD_PARTY_NOTICES.md) for showing how the effect of a sound device is read and changed. All notices are in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

## Licence

[GPL-3.0 or later](LICENSE). You may use, change and share it. Whoever shares a changed version shares its source code too.

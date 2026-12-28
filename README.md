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

RustySteel does the job of **Sonar** and **Moments** in SteelSeries GG: it splits your sound into channels, shapes each of them, cleans up your microphone, and saves the last seconds of a match. No account, no advertising, nothing sent anywhere. Everything stays on your PC. SteelSeries GG does not have to be installed.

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

| Clip editor | Equaliser and surround |
|---|---|
| ![Clip editor](docs/images/editor-dark.png) | ![Equaliser and surround](docs/images/preset-dark.png) |
| **Clip library** | **Soundboard** |
| ![Clip library](docs/images/clips-dark.png) | ![Soundboard](docs/images/board-dark.png) |

## How light

Both programs measured on one PC (Ryzen 7 5700X3D, RX 7800 XT, Windows 11) with the same script, one right after the other, on 28 December 2026. Both ran with their window closed. Percentages are of one CPU core. Your numbers will differ.

| | SteelSeries GG 126 | RustySteel 0.8 |
|---|---:|---:|
| Memory while nothing is played | 421.76 MB, 6 processes | **13.75 MB**, 3 processes |
| CPU in silence, with Windows Audio | 1.891% | **0.450%** |
| CPU with sound, with Windows Audio | 8.712% | **5.325%** |
| Delay of the Game channel to a USB headset | 31.98 to 33.13 ms | **24.97 to 25.47 ms** |
| Size of the program | 1425.03 MB | **37.99 MB** |

Recording was compared once, on 24 December 2026, in the lobby of VALORANT at 1080p60 with RustySteel 0.3: GG took 27.70% and 30.79% of a core and 1353.83 to 1359.25 MB, RustySteel 5.40% and 5.01% and 305.95 MB.

GG does more than RustySteel (lights, mice, keyboards, headsets), so this is for people who only use Sonar and Moments.

## Install

1. Get `RustySteel-...-setup.exe` from the [releases](https://github.com/finnwasabi/rustysteel/releases/latest) and run it. It needs no administrator.
2. Windows may say "Windows protected your PC", because the installer has no paid certificate. Choose **More info**, then **Run anyway**. [SECURITY.md](SECURITY.md) shows how to check the file first.
3. Open RustySteel and follow the window. It sees which case your PC is:

| Your PC | What RustySteel does |
|---|---|
| Has neither SteelSeries GG nor Steam | Shows both ways next to each other. **SteelSeries GG** is the recommended one, because it brings over 400 presets: RustySteel downloads it from its maker, starts the installer, and takes the driver and the presets by itself. You need not set up anything in GG. **Steam** works as well, without those presets: install it, wait for its sign-in window, and the driver is there. You need no account |
| Has Steam, never had SteelSeries GG | The same choice, and here Steam is the quickest: **Set up channels**, Windows asks once, done |
| Uses SteelSeries GG | Copies your presets by itself. You press **Switch to RustySteel** when you are ready. Only one of the two can handle your sound, so RustySteel asks you to quit GG, starts with Windows itself, and then lets you choose: keep GG, and switch off its start with Windows, or uninstall it. You can go back at any time |
| SteelSeries GG was uninstalled | Its uninstaller takes the sound channels along. RustySteel has a copy of the driver, and **Set up channels** brings them back. Your presets and volumes are still there |
| Only for recording | Nothing more is needed. Recording, editing and saving clips work right away |

<details>
<summary><b>Where do the sound channels come from?</b></summary>

Windows only shows a new sound device when there is a driver for it that Microsoft has signed. A driver of our own would need a company and a certificate that costs money every year, and asking you to weaken Windows for it is out of the question. Steam already puts a signed driver for virtual speakers on your PC, for its streaming. RustySteel asks Windows to make its own devices with it: *RustySteel - Game*, *Chat*, *Media*, *Aux* and *Microphone*. Nothing of Steam is changed, and nothing of Valve or SteelSeries is part of the download. The uninstaller offers to take the devices away again.
</details>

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
<summary><b>Is it finished with SteelSeries GG after this?</b></summary>

For the sound and the clips, yes. If you have a SteelSeries mouse, keyboard or headset, GG is still what sets their lights and buttons. Both can be installed together, only one of them should do the sound at a time.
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

---

<a id="tieng-viet"></a>

<div align="center">

# Tiếng Việt

### Âm thanh và clip game, nhẹ tênh.

Bản thay thế SteelSeries GG miễn phí, mã nguồn mở cho Windows: mixer của Sonar và phần lưu clip của Moments.<br>
Viết bằng Rust, nhẹ tới mức quên là nó đang chạy. Không cần tài khoản.

[![Tải về cho Windows](docs/images/download-vi.svg)](https://github.com/finnwasabi/rustysteel/releases/latest)

[Hỏi đáp](https://github.com/finnwasabi/rustysteel/discussions) &nbsp;|&nbsp; [Báo lỗi](https://github.com/finnwasabi/rustysteel/issues/new/choose) &nbsp;|&nbsp; [English](#what-it-does)

</div>

RustySteel làm phần việc của **Sonar** và **Moments** trong SteelSeries GG: chia âm thanh thành kênh, chỉnh từng kênh, làm sạch mic, và lưu lại những giây vừa qua của trận đấu. Không cần tài khoản, không quảng cáo, không gửi dữ liệu đi đâu. Mọi thứ nằm trên máy bạn. Không cần cài SteelSeries GG.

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

## Nhẹ cỡ nào

Hai app đo trên cùng một PC (Ryzen 7 5700X3D, RX 7800 XT, Windows 11), cùng một script, đo liền nhau ngày 28/12/2026, đều đóng cửa sổ. Phần trăm là của một nhân CPU. Máy khác sẽ ra số khác.

| | SteelSeries GG 126 | RustySteel 0.8 |
|---|---:|---:|
| RAM lúc không chơi | 421,76 MB, 6 tiến trình | **13,75 MB**, 3 tiến trình |
| CPU lúc im lặng, tính cả Windows Audio | 1,891% | **0,450%** |
| CPU khi có tiếng, tính cả Windows Audio | 8,712% | **5,325%** |
| Độ trễ kênh Game tới tai nghe USB | 31,98 tới 33,13 ms | **24,97 tới 25,47 ms** |
| Dung lượng chương trình | 1425,03 MB | **37,99 MB** |

Phần quay mới so một lần, ngày 24/12/2026, ở sảnh VALORANT 1080p60 với RustySteel 0.3: GG tốn 27,70% và 30,79% một nhân, 1353,83 tới 1359,25 MB; RustySteel tốn 5,40% và 5,01%, 305,95 MB.

GG làm nhiều việc hơn RustySteel (đèn, chuột, bàn phím, tai nghe), nên đây là so sánh cho người chỉ dùng Sonar và Moments.

## Cài đặt

1. Tải `RustySteel-...-setup.exe` ở [trang phát hành](https://github.com/finnwasabi/rustysteel/releases/latest) rồi chạy. Không cần quyền quản trị.
2. Windows có thể hiện "Windows protected your PC", vì bộ cài chưa mua chứng chỉ ký. Bấm **More info**, rồi **Run anyway**. [SECURITY.md](SECURITY.md) chỉ cách kiểm file trước khi chạy.
3. Mở RustySteel và làm theo hướng dẫn trong cửa sổ. App tự biết máy bạn thuộc trường hợp nào:

| Máy của bạn | RustySteel làm gì |
|---|---|
| Chưa có SteelSeries GG lẫn Steam | App đặt hai cách cạnh nhau để bạn chọn. Nên chọn **SteelSeries GG** vì có hơn 400 preset: RustySteel tải từ chính hãng, mở bộ cài, rồi tự lấy driver và preset. Bạn không cần chỉnh gì trong GG. **Steam** cũng được, chỉ thiếu số preset đó: cài xong, đợi cửa sổ đăng nhập hiện ra là đã có driver, không cần tài khoản |
| Có Steam, chưa từng có SteelSeries GG | Vẫn hai lựa chọn đó, và ở đây Steam là nhanh nhất: bấm **Set up channels**, Windows hỏi quyền một lần là xong |
| Đang dùng SteelSeries GG | Tự chép preset. Bạn bấm **Switch to RustySteel** khi sẵn sàng. Mỗi lúc chỉ một app lo được âm thanh, nên RustySteel nhắc bạn thoát GG, tự khởi động cùng Windows, rồi cho bạn chọn: giữ GG và tắt tự khởi động của nó, hoặc gỡ hẳn. Đổi lại được bất cứ lúc nào |
| Đã gỡ SteelSeries GG | Bộ gỡ của GG mang theo cả các kênh âm thanh. RustySteel có giữ bản sao driver, bấm **Set up channels** là các kênh trở lại, preset và âm lượng vẫn còn |
| Chỉ muốn quay game | Không cần gì thêm. Quay, sửa và lưu clip chạy được ngay |

<details>
<summary><b>Các kênh âm thanh lấy từ đâu?</b></summary>

Windows chỉ nhận thiết bị âm thanh mới khi driver của nó được Microsoft ký. Tự viết driver thì cần công ty và chứng chỉ trả tiền hằng năm, còn bảo bạn hạ bảo mật Windows thì không đời nào. Steam vốn đã đặt sẵn trên máy một driver loa ảo có chữ ký để phục vụ phát trực tuyến. RustySteel nhờ Windows dùng driver đó tạo thiết bị riêng: *RustySteel - Game*, *Chat*, *Media*, *Aux* và *Microphone*. Steam không bị sửa gì, và bộ cài không chứa gì của Valve hay SteelSeries. Khi gỡ app, bộ gỡ sẽ hỏi có gỡ luôn các thiết bị này không.
</details>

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
<summary><b>Có app này rồi thì bỏ hẳn SteelSeries GG được chưa?</b></summary>

Về âm thanh và clip thì được. Nếu bạn có chuột, bàn phím hay tai nghe SteelSeries, GG vẫn là nơi chỉnh đèn và nút của chúng. Cài song song được, chỉ nên để một app lo phần âm thanh.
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

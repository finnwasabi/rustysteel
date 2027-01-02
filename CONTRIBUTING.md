# Contributing

Bug reports, ideas and pull requests are welcome, in English or Vietnamese.

- A bug or a clear wish: [open an issue](https://github.com/finnwasabi/rustysteel/issues/new/choose).
- A question or a loose idea: [Discussions](https://github.com/finnwasabi/rustysteel/discussions).
- A security problem: see [SECURITY.md](SECURITY.md), not a public issue.

For anything larger than a small fix, open an issue first, so that nobody works on something that does not fit.

Reports from PCs unlike mine help most. RustySteel is developed on one PC with an AMD graphics card, so NVIDIA and Intel cards, other headsets and Windows 10 have had little testing.

## Build it

You need Windows 10 2004 or newer, [Rust](https://rustup.rs) with the MSVC toolchain, and the C++ build tools of Visual Studio. [Inno Setup 6](https://jrsoftware.org/isinfo.php) is only needed for the installer.

```
cargo build --workspace
cargo test --workspace
```

The tests of the main process run the real executables, so build before you test.

To run your build next to an installed RustySteel, give it a name and a folder of its own:

```powershell
$env:RUSTYSTEEL_INSTANCE = 'dev'
$env:RUSTYSTEEL_DATA = "$env:TEMP\rustysteel-dev"
.\target\debug\rustysteel.exe
```

Two copies cannot both handle the sound channels. Leave the sound switched off in one of them.

[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) shows what is where.

## What makes a change easy to accept

- **It stays light.** Nothing may cost CPU or memory while nobody uses it. For changes in the sound or the recording, say what you measured before and after.
- **It is tested.** Logic has a unit test. What needs ears, eyes or a game is tried on a real PC, and the pull request says how.
- **It is small.** One thing for each pull request.
- **Unsafe code says why it is sound**, in a `SAFETY` comment. Clippy asks for it.
- **The window is plain HTML, CSS and JavaScript** without a build step or packages. Check it in light and in dark, and with the keyboard.
- **Nothing of SteelSeries or Valve goes into the repository**: no driver, preset, picture, sound or decompiled code.
- Comments, commits and texts are in English, in simple words.

By contributing you agree that your work is licensed under the [GPL-3.0 or later](LICENSE), like the rest.


## Translating RustySteel

The app has English, Vietnamese and Turkish locales. See [docs/LOCALIZATION.md](docs/LOCALIZATION.md) for adding or improving a language, preserving message placeholders and running the locale tests. No translation service or online language pack is used.

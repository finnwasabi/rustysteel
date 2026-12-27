# Security

Please report a security problem in private: [report a vulnerability](https://github.com/finnwasabi/rustysteel/security/advisories/new). You get an answer as soon as I can, usually within a week. Only the newest version gets fixes.

## What RustySteel does that matters here

- **It goes online for two things only.** Once a day it asks `api.github.com` for a new version, which you can switch off in Settings. When you ask for SteelSeries GG, it downloads that from `steelseries.com`. Nothing about you or your PC is sent.
- **Updates are signed.** The key is in the release build on GitHub and with the maintainer. RustySteel checks the signature after the download and once more before it starts the installer, and refuses an older version under a new number.
- **The installer of SteelSeries GG** is only started when Windows trusts its signature and the signer is SteelSeries or its owner GN.
- **It runs with your rights.** Only making or removing the sound channels asks for an administrator, and only for that moment. The driver behind them came with Steam or with SteelSeries GG and is signed by Microsoft. RustySteel installs no driver that Windows does not trust, and never asks you to switch a protection of Windows off.
- **It reads the screen and the sound of games** through the public interfaces of Windows. It does not open, change or inject into a game.
- **Recordings stay in memory** until you save a clip, and clips stay on your PC.

## Check a download

Each release has a build attestation, a signature and a checksum:

```
gh attestation verify RustySteel-0.8.0-setup.exe --repo finnwasabi/rustysteel
minisign -Vm RustySteel-0.8.0-setup.exe -p assets/update.pub
```

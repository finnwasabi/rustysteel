# Security

Please report a security problem in private: [report a vulnerability](https://github.com/finnwasabi/rustysteel/security/advisories/new). You get an answer as soon as I can, usually within a week. Only the newest version gets fixes.

## What RustySteel does that matters here

- **Network access is limited to the requested services.** Automatic update checks use the GitHub release API daily and when the window opens, with a cooldown; you can turn them off in Settings or check manually. Update assets are downloaded from GitHub. If you request SteelSeries GG, it is downloaded from SteelSeries or its official CDN. Setup may download the Microsoft WebView2 runtime if missing. Browser sharing and help links open only when requested. Recordings and settings are stored locally.
- **Updates are signed.** The key is in the release build on GitHub and with the maintainer. RustySteel checks the signature after the download and once more before it starts the installer, and refuses an older version under a new number.
- **The installer of SteelSeries GG** is only started when Windows trusts its signature and the signer is SteelSeries or its owner GN.
- **It runs with your rights.** Only making or removing the sound channels asks for an administrator, and only for that moment. The driver behind them came with Steam or with SteelSeries GG and is signed by Microsoft. RustySteel installs no driver that Windows does not trust, and never asks you to switch a protection of Windows off.
- **It captures games or the selected screen and their audio** using public Windows interfaces. Desktop recording is opt-in; temporary desktop capture is explicitly started and stops when requested. It does not inject into a game or install keyboard hooks for the save shortcut.
- **Recordings stay in memory** until you save a clip, and clips stay on your PC.

## Check a download

Each release has a build attestation, a signature and a checksum. On Windows, compare the output of `Get-FileHash .\RustySteel-0.13.5-setup.exe -Algorithm SHA256` with the published `SHA256SUMS.txt`. The updater signature is separate from Authenticode, so an unsigned publisher warning can still appear. Do not disable antivirus protection to run a file.

```
gh attestation verify RustySteel-0.13.5-setup.exe --repo finnwasabi/rustysteel
minisign -Vm RustySteel-0.13.5-setup.exe -p assets/update.pub
```

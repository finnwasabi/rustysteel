# Changelog

Versions follow [Semantic Versioning](https://semver.org). Before 1.0 a new minor version may change how things work.

## [Unreleased]

## [0.7.0] - 2026-12-28

The first public version. It was called RustySteel GG before, and an older installation is updated in place, with its settings and clips.

### Added
- **A start for every PC.** RustySteel sees whether SteelSeries GG runs, is only installed, was uninstalled or was never there, and says what to do next. Without the sound channels it can fetch the official installer of SteelSeries GG, check who signed it, and keep a copy of the driver afterwards.
- **Updates.** Once a day, and only while no game runs, RustySteel looks for a new version and downloads it. It is checked against a signature, and you decide when it is installed.
- Presets of its own for people who bring none from Sonar.
- The installer gets WebView2 from Microsoft when Windows does not have it.

### Changed
- New name for the program, the installer and the folders of a new installation.
- No volume keys are set at the start.
- The C runtime is part of the program, so a fresh Windows needs nothing else.

### Removed
- Copying sounds from Soundpad. Files go onto the soundboard by dropping them there.

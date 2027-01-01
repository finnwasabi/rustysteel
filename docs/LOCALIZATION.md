# Localizing RustySteel

The single source of truth is `apps/rustysteel-ui/web/locales.json` (UTF-8). It has a `languages` registry, a `messages` dictionary per locale for WebView pages, and a smaller `nativeMessages` dictionary per locale for tray/background notifications. Both are embedded during the build; the main process decodes only native messages and the registry, while the WebView requests its catalog locally once before creating the interface. There is no external service, request, dependency, or runtime download.

## Add a locale

1. Add a BCP-47 ID and its native display name to `languages`, e.g. `{"id":"fr","name":"Français"}`. Use a language tag, not a geographic region. The Windows preferred **UI** languages are checked in order by exact tag and then primary language subtag; unsupported preferences fall back to English. Date/number region settings are not used to choose the language.
2. Create `messages.<id>` and `nativeMessages.<id>` by translating every English key. Keep keys stable, and keep every named placeholder (for example `{version}`, `{name}`, `{n}`) unchanged even if their order moves. Translate complete sentences rather than joining word fragments. Use the local writing style, concise button labels and idiomatic gaming/audio vocabulary. Do not translate device names, executable names, identifiers, user-created presets/clip filenames, or brands such as RustySteel, Sonar, ChatMix, Game, Chat, Media, Aux and Mic.
3. Add the language selector smoke test to the existing first-run and locale tests where needed. A fresh installation preselects the Windows UI language and saves the explicit choice when the user continues through Welcome. Old installations with no language preference remain English. Settings → General saves the preference before reloading the **WebView**, not the backend.
4. Run `node --test apps/rustysteel-ui/web-test/localization.test.mjs apps/rustysteel-ui/web-test/settings.test.mjs` and the full window CI tests, `cargo test -p rustysteel-common locale::tests`, and check the pages on Windows at the minimum window size. Check the navigation, all settings sections, audio recovery, update and capture dialogs, editor/sharing, first-run guide and tray menu in the new language.

## Add or change an authored string

Use an explicit semantic key in the page namespace, for example:
```js
import { t as tr } from './i18n.js';
tr('example.update_ready', 'Version {version} is ready.', { version });
```
Put the same English fallback in `messages.en` and translations in all other registered locales. For plural messages use `count` (often alias `trCount` to avoid local variable names) and suffixes `.one`, `.other`; the runtime uses `Intl.PluralRules` and `Intl.NumberFormat`. Languages with additional forms may add their forms consistently, and every language needs `.other`. Static HTML labels use `data-i18n` or `data-i18n-aria`; never automatically translate arbitrary text nodes.

Native code uses `locale::message(&general, "native.example", "English fallback", &[("name", value)])` with keys in `nativeMessages`. Background children can send `Request::TellLocalized` with a `locale::Message` so a currently running recording uses the latest UI preference. Keep old IPC enums and values stable. Logs and underlying OS error details remain unmodified to aid troubleshooting. Installed driver names and saved user data stay unchanged.

## Scope and limitations

Application-authored labels, help text and common notifications have English, Vietnamese and Turkish versions. Native Windows-owned dialogs (including their generic file chooser UI), the Inno Setup installer, OS/driver/server error details and diagnostic logs remain in their original language, as do filenames, game and preset names, technical key names, recorded event metadata and external sharing sites. Existing clip/preset data is not migrated or rewritten when switching languages. Translation is independent of audio/recording settings and no background process is restarted.

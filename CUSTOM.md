# Ardia Custom

A personal fork of [ardia-browser/ardia](https://github.com/ardia-browser/ardia). Only the Rust app (`crates/`) is changed; the engine (`engine/`) is untouched, so builds use the published prebuilt Chromium engine.

## What's different

All of these live in **Settings › Special**.

| Setting | Key | Default |
| --- | --- | --- |
| Copy URL button instead of Bookmark | `copyUrlButton` | off |
| Show the info button in the command bar | `commandBarSiteButton` | on |
| Command bar width (sidebar address field) | `commandBarWidth` | Ardia's width |
| Offer to switch to open tabs | `switchToOpenTabs` | **off** |
| A trailing space means search | `trailingSpaceSearches` | **on** |
| Simple tab hover menu | `simpleTabHoverMenu` | off |
| Open downloads when a download starts | `openDownloadsOnStart` | **off** |

Changed from Ardia (shown in Special › Changed from Ardia and in their usual place):

- **Add new tabs** gains *Above the current tab* (`newTabPosition: "aboveCurrent"`).
- **Sleeping and unloaded tabs** can fade the title, the icon, or both (`fadeSleepingIcons` + `strikeSleepingTabs`).

Also: the Downloads button shows an Arc-style spinning progress badge while something downloads.

## Shares Ardia's data

The fork opens the same data folder as the installed Ardia (`~/Library/Application Support/com.ardia.browser`): tabs, spaces, history, cookies, passwords, extensions and their settings. It also uses the real `Ardia Safe Storage` keychain item instead of the mock key upstream gives unsigned builds, so saved logins stay readable (`crates/ardia-app/src/cli.rs`: `mac_data_folder` and `mock_keychain`).

- Only one of the two runs at a time. If Ardia is already open, launching the fork just brings Ardia forward, and the reverse is also true.
- The first launch of each new build asks for keychain access to "Ardia Safe Storage". Choose **Always Allow**. If Ardia instead says it can't read its Safe Storage key, quit without choosing "start over".
- The fork usually runs newer code than the released Ardia, so switching back and forth can leave the older app reading data that newer code wrote. Treat the fork as a replacement, and keep official Ardia only as a fallback.

## Updating from upstream

```sh
scripts/custom/update.sh
git push --force-with-lease origin main
```

The script rebases onto the newest upstream commit whose prebuilt macOS engine is published, which can be a few commits behind upstream's tip when Ardia has just changed the engine and hasn't published it yet.

Pushing to `main` runs **Custom build** (`.github/workflows/custom-build.yml`), which uploads `Ardia.zip` as an artifact. The app is named "Ardia Dev".

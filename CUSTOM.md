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
| Use “Add new tabs” for links | `linksFollowNewTabPosition` | off |
| Open downloads when a download starts | `openDownloadsOnStart` | **off** |

Changed from Ardia (shown in Special › Changed from Ardia and in their usual place):

- **Add new tabs** gains *Above the current tab* (`newTabPosition: "aboveCurrent"`).
- **Sleeping and unloaded tabs** can fade the title, the icon, or both (`fadeSleepingIcons` + `strikeSleepingTabs`).

In Hover mode, pointing anywhere on the sidebar address bar reveals Copy URL or Bookmark, Site Controls, and pinned extensions. Extra extensions stay in the overflow menu when space is tight.

The Downloads button shows an Arc-style spinning progress badge while something downloads.

The control socket also fully trusts programs signed with Ardia's Team ID (`U5L5T3NGVV`), as official Ardia does, because the fork is signed with a different team. Without it the official `ardia` command is only an approved program and `ardia browse` can't connect (`crates/ardia-app/src/control_peer.rs`: `UPSTREAM_ARDIA_TEAM`).

## Shares Ardia's data

The fork opens the same data folder as the installed Ardia (`~/Library/Application Support/com.ardia.browser`): tabs, spaces, history, cookies, passwords, extensions and their settings. It also uses the real `Ardia Safe Storage` keychain item instead of the mock key upstream gives unsigned builds, so saved logins stay readable (`crates/ardia-app/src/cli.rs`: `mac_data_folder` and `mock_keychain`).

- Only one of the two runs at a time. If Ardia is already open, launching the fork just brings Ardia forward, and the reverse is also true.
- The first launch after switching to the fork asks for keychain access to "Ardia Safe Storage". Choose **Always Allow**. Every release is signed with the same certificate, so later updates keep that permission. If Ardia instead says it can't read its Safe Storage key, quit without choosing "start over".
- The fork usually runs newer code than the released Ardia, so switching back and forth can leave the older app reading data that newer code wrote. Treat the fork as a replacement, and keep official Ardia only as a fallback.

## Updates

**Custom build** (`.github/workflows/custom-build.yml`) keeps the fork current on its own:

- Every Monday it runs `scripts/custom/update.sh`, which rebases `main` onto the newest upstream commit whose prebuilt macOS engine is published. That can be a few commits behind upstream's tip when Ardia has just changed the engine. If the rebase moved `main`, it pushes and builds. A rebase conflict fails the run, and GitHub emails you.
- A push to `main` builds too, and so does running the workflow by hand.
- Each build publishes a full `Ardia-<build>.zip`, `appcast.xml` and signed Sparkle patches from up to three recent builds. The runner verifies each previous archive, applies each patch to a scratch copy and keeps only patches smaller than the full update. Older or incompatible installations use the full ZIP. The 10 newest releases are kept.
- The app checks `releases/latest/download/appcast.xml` with Sparkle, Ardia's built-in updater. Use **Check for Updates…** to check immediately.

Push completed changes directly to the fork's `main` by default. The [live appcast](https://github.com/jakobdkunz/ardia/releases/latest/download/appcast.xml) identifies builds by their UTC timestamp in `sparkle:version`. Consecutive builds can share the same display version.

`scripts/custom/package.sh` adds Sparkle and the feed to the built app, signs it, and writes the appcast. Its inputs live in the repository's Actions secrets:

| Secret | What it is |
| --- | --- |
| `CODESIGN_P12_BASE64`, `CODESIGN_P12_PASSWORD` | The signing identity, a Developer ID Application certificate from your Apple Developer account. The workflow signs with whichever identity is in it. A Developer ID signature is what keeps keychain and privacy permissions across updates: a self-signed one is tied to each build, so every update asks again. |
| `SPARKLE_ED_PRIVATE_KEY` | Signs each update. Its public half is `scripts/custom/sparkle-public-key`. |

Backups of the Sparkle key and the Developer ID identity (`developer-id.key`, `.pem`, `.p12` and its password; team 8SA7Q8D4L3, expires 2028-01-06) are in `~/.config/ardia-custom` on the Mac mini. When the certificate expires, create a new Developer ID Application certificate from a new CSR and replace the two secrets. Losing them means the next build can't update the installed app, and you would have to install it by hand once.

Leave `CUSTOM_BUILD_RUNNER` unset so **Custom build** runs on the self-hosted Mac mini (`ardia-mini`).

- The runner lives in `~/actions-runner`. Its `_work` and `_diag` directories point to the Samsung drive under `~/.work/ardia-runner`. Keep the runner's temporary files and Cargo target there too. The target lives outside the checkout so checkout cleanup preserves compiled dependencies between pushes.
- If the runner stops taking jobs, check the Samsung mount and the runner's removable volume access in its own login session. Check for an existing `Runner.Listener` before restarting it. Keep builds on the mini and all working data on the Samsung.
- The mini has only the Command Line Tools, not Xcode. When there's no Metal compiler, `scripts/build-gpui-macos.sh` builds with `gpui_macos/runtime_shaders`, which compiles the shaders when the app starts, and the icon stays flat because there's no `actool`.
- The login service is configured in `~/Library/LaunchAgents/actions.runner.jakobdkunz-ardia.ardia-mini.plist`. Run the listener at `Nice` 19 so interactive apps have CPU priority.
- Its `PATH` is in `~/actions-runner/.path`.
- Workflows from outside contributors' pull requests need your approval before they run, because they would run on the mini.

The workflow also turns off any upstream workflow that a rebase brings in, because those need runners this fork doesn't have.

To update by hand instead:

```sh
scripts/custom/update.sh
git push --force-with-lease origin main
```

The app is named "Ardia Dev".

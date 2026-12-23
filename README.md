# Leyline Print

Printable A4 proxy sheets for Magic: The Gathering cards, powered by [Scryfall](https://scryfall.com) and [MPC Fill](https://mpcfill.com). Search a card, pick a printing, lay it out on a grid, export a PDF ready to print and cut.

## Features

- **Card search** — type-ahead autocomplete against Scryfall; also search tokens (`type:token`) with colour identity and power/toughness.
- **MPC Fill community art** — second search box over the MPC Fill database (alt arts, borderless, tokens). Two stages like the card search: matching card names first, then that card's artwork in a scrollable grid sized to the window. Clicking an art downloads its original.
- **Bleed-edge trim** — MPC Fill files carry a black bleed border; every imported artwork is automatically cropped and normalised to 1490×2080, matching the default pass of [MPCFILL_Edge_remover](https://github.com/JohnnyEch0/MPCFILL_Edge_remover), before it touches the sheet.
- **Printing picker** — all unique-art printings of a card, newest first, in the same scrollable grid as MPC Fill, with delayed hover previews. Double-faced cards keep both faces.
- **Deck paste** — paste a deck list (`[4x] Name (SET) #168`, Moxfield & co. exports, RTF) and resolve whole lists in one batched request.
- **Deck rows** — quantity stepper on deck cards and on imported artwork (drag-and-dropped files or MPC Fill): `+`/`−` or type a count, and the sheet prints that many copies.
- **Sheet layout** — portrait 3×3 or landscape 2×4, cut lines flush so shared edges don't overlap. Art flattened onto white for print.
- **PDF export** — one click writes a print-ready PDF via an OS save dialog.

## Install

Grab the latest build from the [releases page](https://github.com/BrogliElettorali/LeylinePrint/releases/latest). Existing installs update themselves; see [Auto-update](#auto-update).

| Platform | File | How to run |
|----------|------|------------|
| macOS (Apple Silicon) | `LeylinePrint-1.1.5-macos.dmg` | Open the DMG, drag the app to Applications. The app is not notarized, so on first launch right-click → **Open** to bypass Gatekeeper. |
| Windows x64 | `LeylinePrint-1.1.5-windows-x86_64.zip` | Extract and run `leylineprint.exe`. No installer needed. |

An internet connection is required — card data and images are fetched from Scryfall and MPC Fill at runtime.

## Auto-update

The **Check updates** button at the top right of the window queries GitHub Releases for a newer version. When one exists it turns into **Update to vX.Y.Z**: one click downloads the artifact for your platform (DMG / ZIP / AppImage), replaces the app in place, and relaunches. The repo is public, so the check needs no credentials.

## Command line

There is also a headless CLI:

```
leylineprint-cli [NAMES]... [-f FILE] [-n COPIES] [-s SET] [-o OUTPUT]
```

- `NAMES` — card names to print (latest printing by default)
- `-f, --file` — text file with one card name per line
- `-n, --copies` — copies of each card (default 1)
- `-s, --set` — prefer a set code, e.g. `spa`
- `-o, --out` — output PDF path (default `proxies.pdf`)

Example:

```sh
leylineprint-cli "Counterspell" -n 4 -o proxies.pdf
```

## Build from source

Requires Rust (edition 2024) and, for the macOS `.app`, `cargo-bundle`.

```sh
cargo build --release          # GUI + CLI
cargo bundle --release         # macOS .app + .dmg
cargo build --release --bin leylineprint   # Windows exe
```

Release binaries are built by GitHub Actions and locally — see [Releasing](#releasing).

## Releasing

**The macOS DMG is always built locally; the Windows zip and Linux AppImage come from GitHub Actions.** Don't rely on the workflow's macOS job — it has been cancelled while queued — and if it ever does run after you've uploaded the local DMG, cancel it (or re-upload with `--clobber`) so the local build stays the source of truth.

1. Bump `version` in `Cargo.toml` (all three places) and the filenames in the install table above.
2. Commit, then `git tag v<ver> && git push origin master && git push origin v<ver>` — the `v*` tag triggers the Windows and Linux jobs.
3. Build the DMG locally:
   ```sh
   cargo bundle --release --bin leylineprint
   cp target/release/bundle/dmg/Leyline\ Print.dmg LeylinePrint-<ver>-macos.dmg
   ```
   Verify before uploading: `plutil -extract CFBundleShortVersionString raw -o - target/release/bundle/osx/Leyline\ Print.app/Contents/Info.plist` must print the new version.
4. `gh release upload v<ver> LeylinePrint-<ver>-macos.dmg`

### Pitfalls

Past release failures (runs of 2026-12-22/23) and the icon bug of 2026-12-23 — don't repeat these:

- **`PermissionsExt` (E0599) breaks the Linux build only.** `src/bin/leylineprint/updater.rs` uses `fs::Permissions::from_mode`, which needs `use std::os::unix::fs::PermissionsExt;`. That import lives inside the `#[cfg(target_os = "linux")]` block, so macOS builds never catch a missing import — the error only appears in the Linux CI job. When touching platform-gated code, review it against every target before tagging.
- **Transparent icon padding renders as a grey frame while the app is closed.** The Dock composites a light-grey rounded-rect placeholder under an icns's transparent pixels only when the app is *not* running; running, the same transparency shows the dark Dock background, so the icon appears to change between states. `assets/icon.icns` is therefore fully opaque — the area outside the superellipse is filled with the tile's gradient. Keep it that way.
- **Missing `AppRun` breaks `appimagetool`.** The first AppImage job (commit `73b6578`) put the `.desktop` file at the AppDir root and ran linuxdeploy without `--desktop-file`/`--icon-file`; appimagetool then rejected the AppDir with "AppRun does not exist (or is a broken symlink)". The working layout: desktop entry under `usr/share/applications/`, icon at both the AppDir root and `usr/share/icons/hicolor/256x256/apps/`, and `--desktop-file` + `--icon-file` passed explicitly to linuxdeploy.
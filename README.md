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

The repo is private, so the [releases page](https://github.com/BrogliElettorali/LeylinePrint/releases/latest) needs GitHub access — sign in with an account that can see the repo, or get the file from the maintainer. Existing installs update themselves; see [Auto-update](#auto-update).

| Platform | File | How to run |
|----------|------|------------|
| macOS (Apple Silicon) | `LeylinePrint-1.1.3-macos.dmg` | Open the DMG, drag the app to Applications. The app is not notarized, so on first launch right-click → **Open** to bypass Gatekeeper. |
| Windows x64 | `LeylinePrint-1.1.3-windows-x86_64.zip` | Extract and run `leylineprint.exe`. No installer needed. |

An internet connection is required — card data and images are fetched from Scryfall and MPC Fill at runtime.

## Auto-update

On launch the app checks GitHub Releases for a newer version. When one exists, an **Update to vX.Y.Z** button appears in the sidebar footer: one click downloads the artifact for your platform (DMG / ZIP / AppImage), replaces the app in place, and relaunches.

The repository is private, so release builds embed a fine-grained personal access token (Contents: read-only, scoped to this repo) taken from the `GH_UPDATES_TOKEN` repo secret. Anyone holding a distributed binary can extract that token — keep it read-only and rotate it if a build leaks. A local build without `LEYLINEPRINT_GITHUB_TOKEN` set simply skips the check (it reports the 404 and offers Retry).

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

Release binaries are built by GitHub Actions: push a `v*` tag and the workflow builds the Windows zip, macOS DMG, and Linux AppImage, attaching each to the release.
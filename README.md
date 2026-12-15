# LeylinePrint

Printable A4 proxy sheets for Magic: The Gathering cards, powered by [Scryfall](https://scryfall.com). Search a card, pick a printing, lay it out on a grid, export a PDF ready to print and cut.

## Features

- **Card search** — type-ahead autocomplete against Scryfall; also search tokens (`type:token`) with colour identity and power/toughness.
- **Printing picker** — all unique-art printings of a card, newest first, with thumbnail strips and hover previews. Double-faced cards keep both faces.
- **Deck paste** — paste a deck list (`[4x] Name (SET) #168`, Moxfield & co. exports, RTF) and resolve whole lists in one batched request.
- **Sheet layout** — portrait 3×3 or landscape 2×4, cut lines flush so shared edges don't overlap. Art flattened onto white for print.
- **PDF export** — one click writes a print-ready PDF via an OS save dialog.

## Install

Download from the [releases page](https://github.com/BrogliElettorali/LeylinePrint/releases/latest):

| Platform | File | How to run |
|----------|------|------------|
| macOS (Apple Silicon) | `LeylinePrint-1.0.0-macos.dmg` | Open the DMG, drag the app to Applications. The app is not notarized, so on first launch right-click → **Open** to bypass Gatekeeper. |
| Windows x64 | `LeylinePrint-1.0.0-windows-x86_64.zip` | Extract and run `LeylinePrint-1.0.0.exe`. No installer needed. |

An internet connection is required — card data and images are fetched from Scryfall at runtime.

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
cargo build --release          # CLI
cargo bundle --release         # macOS .app + .dmg
cargo xwin build --release --target x86_64-pc-windows-msvc --bin leylineprint  # Windows exe
```

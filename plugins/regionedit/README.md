# RegionEdit (`regionedit`)

Native Rust cuboid region editor with selections, patterns, masks, clipboard, undo/redo, and Sponge schematics (`regionedit.v1`).

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **WorldEdit** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `regionedit` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore`, `blockaudit` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | `en.yml`, `vi.yml` |

## Features

- Direct compatibility with sibling `../WorldEdit/config.yml` (fallback `data_dir()`).
- Per-player `EditSession` with cuboid selection, clipboard, and bounded undo/redo history.
- Pattern (`stone`, `50%stone,50%cobblestone`, `#clipboard`, blockstates) and Mask (`air`, `!air`, `stone,dirt`, `#solid`, `#existing`, `#liquid`) parsers.
- Tick-budgeted chunked world mutations via `Owner::World` so server TPS remains 20.
- Sponge Schematic v2/v3 `.schem` gzipped NBT save/load/list/delete with JSON fallback.
- Selection wand (`wooden_axe`), navigation wand (`compass`), and `/thru /jumpto /up /ascend /descend /ceil`.
- Versioned C-ABI `regionedit.v1` service exported via `abi_support::service::provide`.

## Commands

- **Main commands:** `//set`, `//replace`, `//copy`, `//paste`, `//schem`
- **Subcommands:** `list`, `save`, `load`, `reload`, `version`, `on`, `off`

## Permissions

| Node |
| :--- |
| `regionedit.*` |
| `regionedit.admin` |
| `regionedit.clipboard.*` |
| `regionedit.generation.*` |
| `regionedit.history.*` |
| `regionedit.navigation.*` |
| `regionedit.region.*` |
| `regionedit.schematic.*` |
| `regionedit.selection.*` |
| `regionedit.wand` |

## Configuration & Data Files

Data directory: `plugins/regionedit/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.toml`, `config.yml`.

## Build & Install

```bash
cargo build --release -p regionedit
```

Copy `target/release/regionedit.dll` (or `libregionedit.so` / `libregionedit.dylib`) and `plugins/regionedit/plugin.toml` into your Soulshale server's `plugins/RegionEdit/` directory, then restart or load the plugin.

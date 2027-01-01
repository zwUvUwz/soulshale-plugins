# StatBoard (`statboard`)

Native Rust player statistics tracker, detail views, chest GUI, and leaderboards.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **PlayerStats** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `statboard` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore`, `placeholderhub` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | `en.yml`, `vi.yml` |

## Features

- Exact 5-table SQLite WAL parity with `../PlayerStats/playerstats.db`: `player_totals`, `player_block_stats`, `player_entity_kills`, `player_interactions`, `player_item_stats`.
- Direct read compatibility with `../PlayerStats/config.yml` (fallback: plugin data dir).
- Commands: `/playerstats` & `/ps` `[player] [detail|gui|top|reload|status]`, `/playerstatshelp` & `/pshelp`.
- Interactive 27-slot Chest GUI via `abi_support::menu::OpenMenuTracker`.
- `%playerstats_*%` placeholder namespace at `ServicePriority::Highest`.
- Versioned `statboard.v1` C-ABI service table for cross-plugin reads.

## Commands

- **Main commands:** `/stb`, `/statboard`, `/stats`
- **Subcommands:** `help`, `reload`, `status`, `top`, `gui`

## Permissions

| Node |
| :--- |
| `playerstats.admin` |
| `playerstats.view.other` |
| `playerstats.view.self` |
| `statboard.admin` |
| `statboard.view.other` |
| `statboard.view.self` |

## Configuration & Data Files

Data directory: `plugins/statboard/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`, `playerstats.db`.

## Build & Install

```bash
cargo build --release -p statboard
```

Copy `target/release/statboard.dll` (or `libstatboard.so` / `libstatboard.dylib`) and `plugins/statboard/plugin.toml` into your Soulshale server's `plugins/StatBoard/` directory, then restart or load the plugin.

# AdminSuite (`adminsuite`)

Native Rust unified server administration, essentials, player-warps, and utility suite for Soulshale.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **CMI, AxPlayerWarps** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `adminsuite` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore`, `vaultcore`, `pointledger`, `placeholderhub` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | `en.yml`, `vi.yml` |

## Features

- Direct compatibility with sibling `../CMI/cmi.sqlite.db` (56-column `users` table plus `inventories`, `playtime`, `playtimereward`) and YAML/text configs (`config.yml`, `Kits.yml`, `Worth.yml`, `Warps.yml`, `Holograms.yml`, `DisabledEnchants.yml`, `Homes.yml`, `Afk.yml`, `Chat.yml`, `ChatFilter.yml`, `Ranks.yml`, `Schedules.yml`, `CustomText/rules.txt`, `CustomAlias.yml`).
- Integrated `AxPlayerWarps` integration (`src/playerwarps/`): direct reading of sibling `../AxPlayerWarps/` configs and all 9 Chest GUIs, multi-currency (`Vault`, `PlayerPoints`, `Level`, `Experience`, custom placeholders), SQLite WAL `playerwarps.db` unified with Server Warps (`is_server_warp`), and auto-import of legacy CMI `Saves/Warps.yml`.
- Upgraded Homes Chest GUI (`src/gui_homes.rs`) + `home_meta` in `adminsuite_ext.db` (never alters `cmi.sqlite.db`), Kits Chest GUI + Kit Preview (`src/gui_kits.rs`), native `text_display` Holograms (`src/holograms.rs`), Ranks + Auto-Rankup (`src/ranks.rs`), and CMI Schedules (`src/schedules.rs`).
- Exports BOTH `adminsuite.v1` and `playerwarps.v1` C-ABI services and BOTH `%cmi_*%` and `%axplayerwarps_*%` placeholders.

## Commands

- **Main commands:** `/users`, `/inventories`, `/playtime`, `/pw`

## Permissions

| Node |
| :--- |
| `adminsuite.admin` |
| `adminsuite.playerwarps.admin` |
| `adminsuite.playerwarps.bypass-access` |
| `adminsuite.playerwarps.create` |
| `adminsuite.playerwarps.delay-bypass` |
| `adminsuite.playerwarps.delete` |
| `adminsuite.playerwarps.edit` |
| `adminsuite.playerwarps.favorite` |
| `adminsuite.playerwarps.info` |
| `adminsuite.playerwarps.list` |
| `adminsuite.playerwarps.rate` |
| `adminsuite.playerwarps.reload` |
| `adminsuite.playerwarps.use` |
| `adminsuite.playerwarps.warp` |
| `adminsuite.playerwarps.warps.*` |

## Configuration & Data Files

Data directory: `plugins/adminsuite/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `Afk.yml`, `Chat.yml`, `ChatFilter.yml`, `CustomAlias.yml`, `DisabledEnchants.yml`, `Holograms.yml`, `Homes.yml`, `Kits.yml`, `Ranks.yml`, `Schedules.yml`, `Warps.yml`, `Worth.yml`, `adminsuite_ext.db`, `blacklist.yml`, `categories.yml`, `config.yml`.

## Build & Install

```bash
cargo build --release -p adminsuite
```

Copy `target/release/adminsuite.dll` (or `libadminsuite.so` / `libadminsuite.dylib`) and `plugins/adminsuite/plugin.toml` into your Soulshale server's `plugins/AdminSuite/` directory, then restart or load the plugin.

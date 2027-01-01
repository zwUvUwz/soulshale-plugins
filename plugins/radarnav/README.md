# RadarNavigator (`radarnav`)

Native Rust 360° compass BossBar/ActionBar radar for ore and player tracking with fuel shop and chest GUIs.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **RadarNavigator** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `radarnav` |
| **Version** | `1.0.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore`, `vaultcore`, `placeholderhub`, `stealthfilter` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | Built-in / config messages |

## Features

- Lossless read/write compatibility with sibling `../RadarNavigator/{config.yml,lang.yml,playerdata.yml}` and `userdata/<uuid>.yml`.
- Interactive Chest GUIs (`OpenMenuTracker` + `LockedSlots::top`) matching exact slots and Vietnamese `lang.yml` titles/lore.
- 360° compass BossBar / ActionBar HUD with distance color tiers, Y-elevation indicators, Nether 8:1 coordinate scaling, and `stealthfilter.v1` vanish respect.
- 1-second energy drain/recharge tick loop, Vault `ECONOMY` fuel shop, ore vein scanner, death coordinate tracking, and `%radar_*%` placeholders.

## Commands

- **Main commands:** `/rn`, `/radarnav`, `/radar`, `/rd`
- **Subcommands:** `version`, `reload`, `clear`, `info`, `debug`, `buyfuel`, `admin`, `toggleprivacy`, `save`, `delwaypoint`, `waypoints`, `share`, `trackloc`, `accepttrack`

## Permissions

| Node |
| :--- |
| `radarnav.admin` |
| `radarnav.use` |

## Configuration & Data Files

Data directory: `plugins/radarnav/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`, `lang.yml`, `playerdata.yml`.

## Build & Install

```bash
cargo build --release -p radarnav
```

Copy `target/release/radarnav.dll` (or `libradarnav.so` / `libradarnav.dylib`) and `plugins/radarnav/plugin.toml` into your Soulshale server's `plugins/RadarNavigator/` directory, then restart or load the plugin.

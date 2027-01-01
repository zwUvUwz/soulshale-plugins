# WorldMgr (`worldmgr`)

Native Rust multi-world creation, loading, teleportation, and portal management plugin.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **MyWorldsStandalone** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `worldmgr` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore`, `placeholderhub` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | Built-in / config messages |

## Features

- Native Rust multi-world creation, loading, teleportation, and portal management plugin.

## Commands

- **Main commands:** `/mw`, `/myworlds`, `/world`, `/tpp`
- **Subcommands:** `nether`, `end`, `ignore`, `silent`

## Permissions

| Node |
| :--- |
| `worldmgr.*` |
| `worldmgr.admin` |
| `worldmgr.command.*` |
| `worldmgr.command.advancements` |
| `worldmgr.command.allowspawn` |
| `worldmgr.command.bedrespawn` |
| `worldmgr.command.create` |
| `worldmgr.command.delete` |
| `worldmgr.command.denyspawn` |
| `worldmgr.command.difficulty` |
| `worldmgr.command.evacuate` |
| `worldmgr.command.gamemode` |
| `worldmgr.command.gui` |
| `worldmgr.command.hunger` |
| `worldmgr.command.info` |
| `worldmgr.command.list` |
| `worldmgr.command.listgenerators` |
| `worldmgr.command.load` |
| `worldmgr.command.portal` |
| `worldmgr.command.pvp` |
| `worldmgr.command.rejoin` |
| `worldmgr.command.reload` |
| `worldmgr.command.rememberlastpos` |
| `worldmgr.command.save` |
| `worldmgr.command.setautoload` |
| `worldmgr.command.setspawn` |
| `worldmgr.command.spawn` |
| `worldmgr.command.spawnloaded` |
| `worldmgr.command.time` |
| `worldmgr.command.tp` |
| `worldmgr.command.tp.others` |
| `worldmgr.command.unload` |
| `worldmgr.command.weather` |
| `worldmgr.keepinventory` |
| `worldmgr.keeplastpos` |
| `worldmgr.portal.*` |
| `worldmgr.portal.create` |
| `worldmgr.portal.sign` |
| `worldmgr.world.*` |

## Configuration & Data Files

Data directory: `plugins/worldmgr/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`, `gui.yml`, `last_positions.yml`, `messages.yml`, `worlds.yml`.

## Build & Install

```bash
cargo build --release -p worldmgr
```

Copy `target/release/worldmgr.dll` (or `libworldmgr.so` / `libworldmgr.dylib`) and `plugins/worldmgr/plugin.toml` into your Soulshale server's `plugins/WorldMgr/` directory, then restart or load the plugin.

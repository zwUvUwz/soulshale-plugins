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
| `myworlds.*` |
| `myworlds.admin` |
| `myworlds.command.*` |
| `myworlds.command.advancements` |
| `myworlds.command.allowspawn` |
| `myworlds.command.bedrespawn` |
| `myworlds.command.create` |
| `myworlds.command.delete` |
| `myworlds.command.denyspawn` |
| `myworlds.command.difficulty` |
| `myworlds.command.evacuate` |
| `myworlds.command.gamemode` |
| `myworlds.command.gui` |
| `myworlds.command.hunger` |
| `myworlds.command.info` |
| `myworlds.command.list` |
| `myworlds.command.listgenerators` |
| `myworlds.command.load` |
| `myworlds.command.portal` |
| `myworlds.command.pvp` |
| `myworlds.command.rejoin` |
| `myworlds.command.reload` |
| `myworlds.command.rememberlastpos` |
| `myworlds.command.save` |
| `myworlds.command.setautoload` |
| `myworlds.command.setspawn` |
| `myworlds.command.spawn` |
| `myworlds.command.spawnloaded` |
| `myworlds.command.time` |
| `myworlds.command.tp` |
| `myworlds.command.tp.others` |
| `myworlds.command.unload` |
| `myworlds.command.weather` |
| `myworlds.keepinventory` |
| `myworlds.keeplastpos` |
| `myworlds.portal.*` |
| `myworlds.portal.create` |
| `myworlds.portal.sign` |
| `myworlds.world.*` |

## Configuration & Data Files

Data directory: `plugins/worldmgr/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`, `gui.yml`, `last_positions.yml`, `messages.yml`, `worlds.yml`.

## Build & Install

```bash
cargo build --release -p worldmgr
```

Copy `target/release/worldmgr.dll` (or `libworldmgr.so` / `libworldmgr.dylib`) and `plugins/worldmgr/plugin.toml` into your Soulshale server's `plugins/WorldMgr/` directory, then restart or load the plugin.

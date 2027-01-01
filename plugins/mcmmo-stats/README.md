# McMmoStats (`mcmmo-stats`)

Native Rust RPG stat allocation, hybrid passive scaling, and milestone progression plugin.

> **Note:** Original native Rust plugin built for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM).

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `mcmmo-stats` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `rpgskills`, `corelib`, `permcore`, `vaultcore`, `placeholderhub` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | Built-in / config messages |

## Features

- Direct YAML compatibility with optional sibling `../McMmoStats/` (`config.yml`, `gui.yml`, `hybrid.yml`, `messages.yml`, `stats.yml`, `lang/vi-vn.yml`, `lang/en-us.yml`).
- SQLite WAL schema storing `mcmmostats_players`, `mcmmostats_stats`, and `mcmmostats_milestones` rows.
- Optional C-ABI consumer for `rpgskills.v1` with graceful degradation when unavailable.
- Exports `mcmmostats.v1` C-ABI service and `%mcmmostats_*%` placeholders.
- Interactive 54-slot Stats Allocation & 27-slot Reset Confirmation Chest GUIs via `abi_support::menu::OpenMenuTracker`.

## Commands

- **Main commands:** `/mcmmostats`, `/mstats`, `/rpgstats`
- **Subcommands:** `help`, `add`, `reset`, `give`, `take`, `set`, `sync`, `syncall`, `info`, `claim`, `reload`, `status`, `version`

## Permissions

| Node |
| :--- |
| `mcmmostats.admin` |
| `mcmmostats.admin.give` |
| `mcmmostats.admin.reload` |
| `mcmmostats.admin.reset` |
| `mcmmostats.admin.set` |
| `mcmmostats.admin.stats` |
| `mcmmostats.admin.sync` |
| `mcmmostats.admin.syncall` |
| `mcmmostats.admin.take` |
| `mcmmostats.bypass.resetcost` |
| `mcmmostats.reset` |
| `mcmmostats.reset.free` |
| `mcmmostats.user` |

## Configuration & Data Files

Data directory: `plugins/mcmmo-stats/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`, `en-us.yml`, `gui.yml`, `hybrid.yml`, `messages.yml`, `player_stats.db`, `plugin.yml`, `stats.yml`, `vi-vn.yml`.

## Build & Install

```bash
cargo build --release -p mcmmo-stats
```

Copy `target/release/mcmmo_stats.dll` (or `libmcmmo_stats.so` / `libmcmmo_stats.dylib`) and `plugins/mcmmo-stats/plugin.toml` into your Soulshale server's `plugins/McMmoStats/` directory, then restart or load the plugin.

# PvPControl (`pvpcontrol`)

Native Rust PvP toggle, combat tagging, anti-combat-log, and PvP management engine.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **PvPManager** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `pvpcontrol` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore`, `vaultcore`, `placeholderhub` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | Built-in / config messages |

## Features

- Direct compatibility with sibling `../PvPManager/` (`config.yml`, `messages.properties`, `plugin-hooks.yml`, `database.db` SQLite WAL with exact `pmr_users`, `pmr_version`, `pmr_worlds` schema).
- Combat tagging with actionbar countdown, command blocking, fly/elytra/gamemode cancellation, block-place/break blocking, and anti-combat-log punishment + `combatlogs.log` logging.
- Per-player `/pvp` toggle with cooldown & per-world `pmr_worlds` (`pvp`/`forcepvp`) rules.
- Persistent newbie protection (`newbie`, `newbie_timeleft`) & `/newbie disable`.
- Kills/deaths/killstreak tracking, KDR calculation, anti-kill-abuse detection, and optional Vault economy reward/penalty via `soulshale_plugin::services::Economy`.
- Full `/pvp`, `/pvpinfo`, `/pvpstatus`, `/newbie`, `/pvptag`, `/pvpoverride`, `/pvplist`, `/pm` suite.
- `%pvpmanager_*%` placeholders & `pvpcontrol.v1` C-ABI service.

## Commands

- **Main commands:** `/pm`, `/pvpmanager`, `/pvpoverride`, `/pvplist`
- **Subcommands:** `disable`, `check`, `add`, `remove`, `reload`, `version`, `status`, `cleanup`, `world`

## Permissions

| Node |
| :--- |
| `pvpcontrol.admin` |
| `pvpcontrol.command.announce` |
| `pvpcontrol.command.pvpglobal` |
| `pvpcontrol.command.pvpgrant` |
| `pvpcontrol.command.pvpungrant` |
| `pvpcontrol.command.soup` |
| `pvpcontrol.command.untag` |
| `pvpcontrol.exempt.*` |
| `pvpcontrol.exempt.blockcmd` |
| `pvpcontrol.exempt.cooldown` |
| `pvpcontrol.exempt.tag` |
| `pvpcontrol.nocombatlog` |
| `pvpcontrol.pvpstatus.change` |
| `pvpcontrol.reload` |
| `pvpcontrol.user` |

## Configuration & Data Files

Data directory: `plugins/pvpcontrol/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`, `database.db`, `plugin-hooks.yml`.

## Build & Install

```bash
cargo build --release -p pvpcontrol
```

Copy `target/release/pvpcontrol.dll` (or `libpvpcontrol.so` / `libpvpcontrol.dylib`) and `plugins/pvpcontrol/plugin.toml` into your Soulshale server's `plugins/PvPControl/` directory, then restart or load the plugin.

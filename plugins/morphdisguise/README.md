# MorphDisguise (`morphdisguise`)

Native Rust mob and entity disguise engine with zero packetevents dependency.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **LibsDisguises** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `morphdisguise` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore`, `skinbridge`, `stealthfilter` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | Built-in / config messages |

## Features

- Direct compatibility reader/writer for sibling `../LibsDisguises/` (fallback `data_dir()`): `configs/libsdisguises.yml`, `configs/disguises.yml`, `configs/self_disguise.yml`, `configs/sounds.yml`, `configs/commands.yml`, `internal/preferences.json`, and `Translations/disguises.yml`.
- Thread-safe `DisguiseRegistry` covering `MobDisguise`, `PlayerDisguise`, and `MiscDisguise` with full option/flag parsing, preset expansion, expiry timers, and self-disguise toggles.
- Native Soulshale outbound PLAY packet hook (`soulshale_plugin::network::listen`) rewriting `add_entity`, `set_entity_data`, `set_equipment`, and `sound_entity`.
- Complete LibsDisguises command suite & `libsdisguises.*` permission nodes.
- Exported `morphdisguise.v1` C-ABI service via `abi_support::service::provide`.

## Commands

- **Main commands:** `/disguise`, `/undisguise`, `/d`, `/u`

## Permissions

| Node |
| :--- |
| `morphdisguise.admin` |
| `morphdisguise.disguise.*` |
| `morphdisguise.disguise.player` |
| `morphdisguise.reload` |
| `morphdisguise.seethrough` |
| `morphdisguise.undisguise` |
| `morphdisguise.viewself` |

## Configuration & Data Files

Data directory: `plugins/morphdisguise/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `commands.yml`, `config.yml`, `disguises.yml`, `libsdisguises.yml`, `self_disguise.yml`, `sounds.yml`.

## Build & Install

```bash
cargo build --release -p morphdisguise
```

Copy `target/release/morphdisguise.dll` (or `libmorphdisguise.so` / `libmorphdisguise.dylib`) and `plugins/morphdisguise/plugin.toml` into your Soulshale server's `plugins/MorphDisguise/` directory, then restart or load the plugin.

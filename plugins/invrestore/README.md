# InvRestore (`invrestore`)

Native Rust inventory snapshot backup and restore suite with SQLite WAL storage and chest GUIs.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **AxInventoryRestore** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `invrestore` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore`, `placeholderhub` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | Built-in / config messages |

## Features

- Direct YAML config compatibility with sibling `../AxInventoryRestore/` (`config.yml`, `messages.yml`, `discord.yml`).
- SQLite WAL snapshot storage (`invrestore.db`) with automatic retention pruning, per-player save limits, and portable JSON/YAML export/import for H2 migration.
- Automatic snapshots on `DEATH`, `JOIN`, `QUIT`, `WORLD_CHANGE`, plus manual `/axir save`.
- Three interactive chest GUIs (`OpenMenuTracker`): Categories, Backup List, and Preview/Restore.
- Exports `invrestore.v1` C-ABI service via `abi_support::service::provide`.

## Commands

- **Main commands:** `/ir`, `/invrestore`, `/restoreinv`

## Configuration & Data Files

Data directory: `plugins/invrestore/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`, `discord.yml`, `invrestore.db`, `messages.yml`.

## Build & Install

```bash
cargo build --release -p invrestore
```

Copy `target/release/invrestore.dll` (or `libinvrestore.so` / `libinvrestore.dylib`) and `plugins/invrestore/plugin.toml` into your Soulshale server's `plugins/InvRestore/` directory, then restart or load the plugin.

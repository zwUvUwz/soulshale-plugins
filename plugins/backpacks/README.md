# Backpacks (`backpacks`)

Native Rust multi-tier backpacks with SQLite WAL persistence, anti-dupe locking, and chest GUIs.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **BackpackPlus** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `backpacks` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore`, `vaultcore` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | `en.yml`, `vi.yml` |

## Features

- Direct sibling config/localization compatibility with `../BackpackPlus/` (`config.yml`, `localization/*.yml`, `backpack.db`, `pack/resourcepack.zip` SHA-1 metadata).
- Exact SQLite WAL schema preserving existing `players`, `backpacks`, and `deaths_items` rows.
- Anti-dupe `is_open` database lock with startup/disable/quit recovery.
- Multi-tier chest GUIs with pagination, blacklist/FILTERED enforcement, and death snapshots.
- Exports the `backpacks.v1` C-ABI service via `abi_support::service::provide`.

## Commands

- **Main commands:** `/bp`, `/backpack`, `/backpacks`
- **Subcommands:** `give`, `open`, `list`, `tier`, `info`, `reload`, `status`, `version`

## Configuration & Data Files

Data directory: `plugins/backpacks/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `backpack.db`, `config.yml`, `eng.yml`.

## Build & Install

```bash
cargo build --release -p backpacks
```

Copy `target/release/backpacks.dll` (or `libbackpacks.so` / `libbackpacks.dylib`) and `plugins/backpacks/plugin.toml` into your Soulshale server's `plugins/Backpacks/` directory, then restart or load the plugin.

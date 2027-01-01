# ShulkerView (`shulkerview`)

Native Rust portable shulker box viewer with strict anti-dupe locking and cooldown controls.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **AxShulkers** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `shulkerview` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | Built-in / config messages |

## Features

- Native Rust portable shulker box viewer with strict anti-dupe locking and cooldown controls.

## Commands

- **Main commands:** `/sv`, `/shulkerview`, `/shulker`
- **Subcommands:** `reload`, `clear`, `status`, `version`, `clearcache`

## Permissions

| Node |
| :--- |
| `shulkerview.admin` |
| `shulkerview.bypass.worlds` |
| `shulkerview.modify` |
| `shulkerview.reload` |
| `shulkerview.use` |

## Configuration & Data Files

Data directory: `plugins/shulkerview/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`, `messages.yml`, `shulkerview.db`, `state.db`.

## Build & Install

```bash
cargo build --release -p shulkerview
```

Copy `target/release/shulkerview.dll` (or `libshulkerview.so` / `libshulkerview.dylib`) and `plugins/shulkerview/plugin.toml` into your Soulshale server's `plugins/ShulkerView/` directory, then restart or load the plugin.

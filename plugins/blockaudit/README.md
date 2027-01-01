# BlockAudit (`blockaudit`)

Native Rust block, container, chat, command, and session audit/rollback engine with SQLite WAL storage.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **CoreProtect** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `blockaudit` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | `en.yml`, `vi.yml` |

## Features

- Exact 18-table SQLite WAL schema parity reading and writing sibling `../CoreProtect/database.db` (fallback `data_dir()/database.db`) with zero data loss.
- High-throughput bounded-channel async batch consumer flushing transactions off the game tick.
- Complete CoreProtect query grammar (`u:`, `t:`, `r:`, `a:`, `i:`, `e:`, `#preview`, `#verbose`, `#silent`, `#count`), inspector mode, tick-budgeted rollback/restore/undo/preview, and purge.
- Exports the `blockaudit.v1` C-ABI service via `abi_support::service::provide`.

## Commands

- **Main commands:** `/ba`, `/blockaudit`
- **Subcommands:** `consumer`, `help`, `inspect`, `lookup`, `page`, `near`, `rollback`, `restore`, `purge`, `status`, `reload`, `version`, `undo`, `apply`, `cancel`, `teleport`

## Permissions

| Node |
| :--- |
| `blockaudit.ba` |
| `blockaudit.consumer` |
| `blockaudit.help` |
| `blockaudit.inspect` |
| `blockaudit.lookup` |
| `blockaudit.purge` |
| `blockaudit.reload` |
| `blockaudit.restore` |
| `blockaudit.rollback` |
| `blockaudit.status` |
| `blockaudit.teleport` |

## Configuration & Data Files

Data directory: `plugins/blockaudit/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.toml`, `config.yml`, `database.db`, `language.yml`.

## Build & Install

```bash
cargo build --release -p blockaudit
```

Copy `target/release/blockaudit.dll` (or `libblockaudit.so` / `libblockaudit.dylib`) and `plugins/blockaudit/plugin.toml` into your Soulshale server's `plugins/BlockAudit/` directory, then restart or load the plugin.

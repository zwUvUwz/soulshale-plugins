# ChunkForge (`chunkforge`)

Native Rust multithreaded chunk pre-generation and region trimming engine with GUI telemetry.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **Chunky** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `chunkforge` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | None |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | `en.yml`, `vi.yml` |

## Features

- Native Rust multithreaded chunk pre-generation and region trimming engine with GUI telemetry.

## Commands

- **Main commands:** `/cf`, `/chunkforge`
- **Subcommands:** `shape`, `pattern`, `trim`, `border`, `start`, `pause`, `continue`, `cancel`, `confirm`, `world`, `worldborder`, `center`, `spawn`, `radius`, `corners`, `selection`, `silent`, `quiet`, `progress`, `reload`, `help`, `gui`, `add`, `remove`

## Permissions

| Node |
| :--- |
| `chunkforge.command` |

## Configuration & Data Files

Data directory: `plugins/chunkforge/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.toml`, `config.yml`.

## Build & Install

```bash
cargo build --release -p chunkforge
```

Copy `target/release/chunkforge.dll` (or `libchunkforge.so` / `libchunkforge.dylib`) and `plugins/chunkforge/plugin.toml` into your Soulshale server's `plugins/ChunkForge/` directory, then restart or load the plugin.

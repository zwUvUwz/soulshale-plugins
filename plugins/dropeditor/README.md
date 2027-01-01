# DropEditor (`dropeditor`)

Native Rust custom mob and block drop table editor with YAML persistence and GUI controls.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **DropEdit2** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `dropeditor` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | Built-in / config messages |

## Features

- Native Rust custom mob and block drop table editor with YAML persistence and GUI controls.

## Commands

- **Main commands:** `/de`, `/dropeditor`, `/drops`
- **Subcommands:** `mob`, `block`, `list`, `reload`, `status`, `version`

## Permissions

| Node |
| :--- |
| `dropeditor.admin` |
| `dropeditor.edit` |
| `dropeditor.reload` |

## Configuration & Data Files

Data directory: `plugins/dropeditor/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`, `ru.yml`.

## Build & Install

```bash
cargo build --release -p dropeditor
```

Copy `target/release/dropeditor.dll` (or `libdropeditor.so` / `libdropeditor.dylib`) and `plugins/dropeditor/plugin.toml` into your Soulshale server's `plugins/DropEditor/` directory, then restart or load the plugin.

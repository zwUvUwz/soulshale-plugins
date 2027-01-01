# CoreLib (`corelib`)

Native Rust shared core utility library and cross-plugin service (`corelib.v1`) for Soulshale.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **CMILib** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `corelib` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | None |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | Built-in / config messages |

## Features

- Native Rust shared core utility library and cross-plugin service (`corelib.v1`) for Soulshale.

## Commands

- **Main commands:** `/corelib`, `/cmil`

## Permissions

| Node |
| :--- |
| `corelib.command` |
| `corelib.command.clearcache` |
| `corelib.command.color` |
| `corelib.command.compatibility` |
| `corelib.command.info` |
| `corelib.command.locale` |
| `corelib.command.reload` |
| `corelib.command.version` |

## Configuration & Data Files

Data directory: `plugins/corelib/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `Locale_EN.yml`, `config.toml`, `config.yml`, `items_EN.yml`, `worldNames.yml`.

## Build & Install

```bash
cargo build --release -p corelib
```

Copy `target/release/corelib.dll` (or `libcorelib.so` / `libcorelib.dylib`) and `plugins/corelib/plugin.toml` into your Soulshale server's `plugins/CoreLib/` directory, then restart or load the plugin.

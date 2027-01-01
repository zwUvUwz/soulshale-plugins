# NoteBlockLib (`noteblocklib`)

Native Rust Note Block Song (NBS v0–v5) decoder and tick-accurate playback service (`noteblocklib.v1`).

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **NoteBlockAPI** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `noteblocklib` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | `en.yml`, `vi.yml` |

## Features

- Native Rust Note Block Song (NBS v0–v5) decoder and tick-accurate playback service (`noteblocklib.v1`).

## Commands

- **Main commands:** `/nbl`, `/noteblocklib`, `/nbs`

## Permissions

| Node |
| :--- |
| `noteblocklib.admin` |

## Configuration & Data Files

Data directory: `plugins/noteblocklib/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`.

## Build & Install

```bash
cargo build --release -p noteblocklib
```

Copy `target/release/noteblocklib.dll` (or `libnoteblocklib.so` / `libnoteblocklib.dylib`) and `plugins/noteblocklib/plugin.toml` into your Soulshale server's `plugins/NoteBlockLib/` directory, then restart or load the plugin.

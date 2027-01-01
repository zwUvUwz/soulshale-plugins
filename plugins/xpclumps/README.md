# XpClumps (`xpclumps`)

Native Rust experience orb merging and streamlined collection engine to reduce entity lag.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **Clumps** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `xpclumps` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | `en.yml`, `vi.yml` |

## Features

- Native Rust experience orb merging and streamlined collection engine to reduce entity lag.

## Commands

- **Main commands:** `/xpc`, `/xpclumps`
- **Subcommands:** `set-merge-radius`, `set-min-xp-to-merge`, `set-merge-interval`, `toggle-merging`, `toggle-xp-boost`, `reload`, `version`

## Permissions

| Node |
| :--- |
| `xpclumps.admin` |
| `xpclumps.reload` |

## Configuration & Data Files

Data directory: `plugins/xpclumps/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`.

## Build & Install

```bash
cargo build --release -p xpclumps
```

Copy `target/release/xpclumps.dll` (or `libxpclumps.so` / `libxpclumps.dylib`) and `plugins/xpclumps/plugin.toml` into your Soulshale server's `plugins/XpClumps/` directory, then restart or load the plugin.

# VillagerRestock (`villagerrestock`)

Native Rust instant villager trade restocking with configurable cooldowns and rules.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **InstantRestock** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `villagerrestock` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | Built-in / config messages |

## Features

- Native Rust instant villager trade restocking with configurable cooldowns and rules.

## Commands

- **Main commands:** `/vr`, `/villagerrestock`
- **Subcommands:** `reload`, `status`, `version`

## Permissions

| Node |
| :--- |
| `villagerrestock.admin` |
| `villagerrestock.reload` |

## Configuration & Data Files

Data directory: `plugins/villagerrestock/` (resolved via `soulshale_plugin::data_dir()`).

No external configuration files required (or configured via defaults).

## Build & Install

```bash
cargo build --release -p villagerrestock
```

Copy `target/release/villagerrestock.dll` (or `libvillagerrestock.so` / `libvillagerrestock.dylib`) and `plugins/villagerrestock/plugin.toml` into your Soulshale server's `plugins/VillagerRestock/` directory, then restart or load the plugin.

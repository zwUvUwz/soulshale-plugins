# MobStats (`mobstats`)

Native Rust configurable mob attribute multiplier engine (health, damage, speed, follow range).

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **Custom Mob Attributes** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `mobstats` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | Built-in / config messages |

## Features

- Direct read compatibility with sibling `../custom-mob-attributes/{config.yml,lang.yml}`.
- `ENTITY_SPAWN` attribute modifier application honoring `adultsAlsoAffectBabies`, `all_mobs`, `all_baby_mobs`, per-mob adult/baby overrides, and optional world/biome/reason filters.
- Commands: `/cma` and `/custommobattributes` (`reload`, `status`, `list`, `info <mob>`, `version`).
- Permissions: `custommobattributes.admin`, `custommobattributes.reload`.

## Commands

- **Main commands:** `/cma`, `/custommobattributes`

## Permissions

| Node |
| :--- |
| `custommobattributes.admin` |
| `custommobattributes.reload` |

## Configuration & Data Files

Data directory: `plugins/mobstats/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`, `lang.yml`.

## Build & Install

```bash
cargo build --release -p mobstats
```

Copy `target/release/mobstats.dll` (or `libmobstats.so` / `libmobstats.dylib`) and `plugins/mobstats/plugin.toml` into your Soulshale server's `plugins/MobStats/` directory, then restart or load the plugin.

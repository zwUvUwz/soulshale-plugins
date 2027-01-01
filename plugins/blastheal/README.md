# BlastHeal (`blastheal`)

Native Rust explosion interception and bottom-up block regeneration engine.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **CreeperGuard** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `blastheal` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | `en.yml`, `vi.yml` |

## Features

- Direct `config.yml` compatibility with sibling `../CreeperGuard/config.yml` (`creeperguard-enabled`, `metrics`) plus optional per-source and regeneration settings.
- Intercepts `EntityExplode` events for configurable sources (creeper, TNT, wither, ghast).
- Schedules bottom-up (ascending Y) block regeneration via `Owner::World` tasks with optional restore sound and particle effects.
- Flushes all pending blocks cleanly on plugin disable so no blast holes remain.
- Exposes `/creeperguard <reload|status|version>` and `creeperguard.admin` / `creeperguard.reload`.

## Commands

- **Main commands:** `/bh`, `/blastheal`

## Permissions

| Node |
| :--- |
| `creeperguard.admin` |
| `creeperguard.reload` |

## Configuration & Data Files

Data directory: `plugins/blastheal/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`.

## Build & Install

```bash
cargo build --release -p blastheal
```

Copy `target/release/blastheal.dll` (or `libblastheal.so` / `libblastheal.dylib`) and `plugins/blastheal/plugin.toml` into your Soulshale server's `plugins/BlastHeal/` directory, then restart or load the plugin.

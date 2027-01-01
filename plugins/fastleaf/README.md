# FastLeaf (`fastleaf`)

Native Rust accelerated natural leaf decay engine with configurable timing and particle effects.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **RHLeafDecay** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `fastleaf` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | `en.yml`, `vi.yml` |

## Features

- Direct `config.yml` compatibility with sibling `../RHLeafDecay/config.yml` (`settings.decay.mode`, `settings.decay.ticks.{break,check}`, `settings.features.{drops,particles,sounds}`, `settings.filters.{whitelist,blacklist}`).
- Triggers accelerated BFS decay checks when logs break (`BlockBreak`) or leaves decay (`LeavesDecay`).
- Strictly ignores persistent player-placed leaves (`persistent=true`).
- Executes in tick-budgeted `Owner::World` tasks keeping TPS at 20.0.
- Spawns vanilla sapling/propagule, stick, and apple drops plus optional particles/sounds.
- Exposes `/rhleafdecay` and `/fastleaf` (`reload`, `status`, `version`) with `rhleafdecay.admin` and `rhleafdecay.reload`.

## Commands

- **Main commands:** `/fl`, `/fastleaf`

## Permissions

| Node |
| :--- |
| `rhleafdecay.admin` |
| `rhleafdecay.reload` |

## Configuration & Data Files

Data directory: `plugins/fastleaf/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`.

## Build & Install

```bash
cargo build --release -p fastleaf
```

Copy `target/release/fastleaf.dll` (or `libfastleaf.so` / `libfastleaf.dylib`) and `plugins/fastleaf/plugin.toml` into your Soulshale server's `plugins/FastLeaf/` directory, then restart or load the plugin.

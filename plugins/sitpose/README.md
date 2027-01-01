# SitPose (`sitpose`)

Native Rust sitting, laying, bellyflopping, spinning, and crawling pose engine.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **GSit** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `sitpose` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | Built-in / config messages |

## Features

- Direct config/lang/DB compatibility with sibling `../GSit/` (`config.yml`, `lang/*.yml`, `data/data.db` with exact `gsit_sit_toggle`, `gsit_player_toggle`, `gsit_crawl_toggle` tables).
- Right-click stair/slab/carpet/snow sitting with configurable tags, offsets, `bottom-part-only`, `empty-hand-only`, `max-distance`, `same-block-rest`, and `center-block`.
- Player-on-player stacking (`PlayerSit`) with `max-stack` and `sneak-ejects`.
- Pose (`/lay`, `/bellyflop`, `/spin`) and crawl (`/crawl` + double-sneak) session tracking.
- Clean session teardown on dismount, quit, death, world change, damage, block break, and disable.
- Exported `sitpose.v1` C-ABI service via `abi_support::service::provide`.

## Commands

- **Main commands:** `/sit`, `/lay`, `/bellyflop`, `/spin`, `/crawl`

## Permissions

| Node |
| :--- |
| `sitpose.admin` |
| `sitpose.bellyflop` |
| `sitpose.crawl` |
| `sitpose.crawltoggle` |
| `sitpose.lay` |
| `sitpose.layback` |
| `sitpose.playersit` |
| `sitpose.playersittoggle` |
| `sitpose.reload` |
| `sitpose.sit` |
| `sitpose.sitclick` |
| `sitpose.sittoggle` |
| `sitpose.spin` |

## Configuration & Data Files

Data directory: `plugins/sitpose/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`, `data.db`.

## Build & Install

```bash
cargo build --release -p sitpose
```

Copy `target/release/sitpose.dll` (or `libsitpose.so` / `libsitpose.dylib`) and `plugins/sitpose/plugin.toml` into your Soulshale server's `plugins/SitPose/` directory, then restart or load the plugin.

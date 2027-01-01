# MobPickup (`mobpickup`)

Native Rust mob pickup and release engine allowing players to carry entities as items.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **ClickMobs** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `mobpickup` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | Built-in / config messages |

## Features

- Direct read-only compatibility with sibling `../ClickMobs/config.yml` and `../ClickMobs/lang/*.json` (full translation parity).
- Full ClickMobs tag predicate grammar (`?all`, `?hostile`, `?baby`, `?tamed`, `?nametagged`, `?silent`, `?mob(...)`, `not`, AND conjunctions), whitelist precedence, world blacklist, and hand-item blacklist (including harnesses).
- Shift+right-click mob capture into PDC-tagged spawn egg items (preserving entity type, custom name, custom name visibility, health, age/baby, silent, tamed).
- Right-click block release respecting `services::may(Action::Place, ...)`.
- Commands: `/clickmobs` (`reload`, `status`, `version`).
- Permissions: `clickmobs.pickup`, `clickmobs.place`, `clickmobs.admin`, `clickmobs.reload`.

## Commands

- **Main commands:** `/clickmobs`

## Permissions

| Node |
| :--- |
| `clickmobs.admin` |
| `clickmobs.config` |
| `clickmobs.pickup` |
| `clickmobs.place` |
| `clickmobs.reload` |

## Configuration & Data Files

Data directory: `plugins/mobpickup/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`, `plugin.yml`.

## Build & Install

```bash
cargo build --release -p mobpickup
```

Copy `target/release/mobpickup.dll` (or `libmobpickup.so` / `libmobpickup.dylib`) and `plugins/mobpickup/plugin.toml` into your Soulshale server's `plugins/MobPickup/` directory, then restart or load the plugin.

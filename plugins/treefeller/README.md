# TreeFeller (`treefeller`)

Native Rust smart whole-tree felling engine with auto-replant, tool rules, and cooldowns.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **TreeFeller** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `treefeller` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore`, `blockaudit`, `rpgskills` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | `en.yml`, `vi.yml` |

## Features

- Direct read-only compatibility with sibling `../TreeFeller/config.yml` (fallback `data_dir`).
- BFS tree detection distinguishing natural trees (`persistent=false` leaves) from player houses (horizontal pillar length, vertical-to-horizontal log ratio, max trunks, banned blocks).
- Protection enforcement via `services::may(Action::Break, ...)`.
- Tool durability deduction honoring `damage-mult`, `prevent-breakage`, `respect-unbreakable`, and vanilla Unbreaking enchantment math.
- Optional sapling replanting on valid ground blocks.
- Per-player toggle (`/treefeller on|off|toggle`) and interactive Chest GUI (`/treefeller config`) powered by `OpenMenuTracker`.
- Commands: `/treefeller` (`/tf`: `on`, `off`, `toggle`, `reload`, `config`, `status`, `version`, `help`).
- Permissions: `treefeller.feller`, `treefeller.toggle`, `treefeller.reload`, `treefeller.config`, `treefeller.admin`.

## Commands

- **Main commands:** `/treefeller`, `/tf`

## Permissions

| Node |
| :--- |
| `treefeller.admin` |
| `treefeller.config` |
| `treefeller.feller` |
| `treefeller.reload` |
| `treefeller.toggle` |

## Configuration & Data Files

Data directory: `plugins/treefeller/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`.

## Build & Install

```bash
cargo build --release -p treefeller
```

Copy `target/release/treefeller.dll` (or `libtreefeller.so` / `libtreefeller.dylib`) and `plugins/treefeller/plugin.toml` into your Soulshale server's `plugins/TreeFeller/` directory, then restart or load the plugin.

# Veinminer (`veinminer`)

Native Rust ore vein mining engine with configurable blocks, tool whitelists, and durability safety.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **Veinminer** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `veinminer` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore`, `vaultcore`, `blockaudit`, `rpgskills` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | `en.yml`, `vi.yml` |

## Features

- Direct `settings.json`, `groups.json`, and `blocks.json` compatibility with sibling `../Veinminer/` (including `#c:ores`, `#minecraft:pickaxes`, overrides, and array/object `blocks.json` formats).
- Stone/deepslate ore equivalence aliases (`coal_ore` <-> `deepslate_coal_ore`, etc.) and custom alias groups from `blocks.json`.
- Activation strategies (`SNEAK`, `STAND`, `ALWAYS`, `NONE`) and vein patterns (`veinminer:expansive` 26-neighbor BFS, `veinminer:tunnel`, `veinminer:staircase_up`, `veinminer:staircase_down`).
- Protection check via `services::may(Action::Break)` per block.
- Hunger exhaustion cost, optional Vault economy cost (`services::Economy`), `repairFriendly` durability guard, and optional item collection at the origin block.
- Full `/veinminer` (`/vm`) command tree and `veinminer.*` permissions.

## Commands

- **Main commands:** `/veinminer`, `/vm`

## Permissions

| Node |
| :--- |
| `veinminer.admin` |
| `veinminer.blocklist.*` |
| `veinminer.mode` |
| `veinminer.pattern` |
| `veinminer.reload` |
| `veinminer.toggle` |
| `veinminer.toollist.*` |
| `veinminer.veinmine.*` |

## Configuration & Data Files

Data directory: `plugins/veinminer/` (resolved via `soulshale_plugin::data_dir()`).

No external configuration files required (or configured via defaults).

## Build & Install

```bash
cargo build --release -p veinminer
```

Copy `target/release/veinminer.dll` (or `libveinminer.so` / `libveinminer.dylib`) and `plugins/veinminer/plugin.toml` into your Soulshale server's `plugins/Veinminer/` directory, then restart or load the plugin.

# MenuCraft (`menucraft`)

Native Rust YAML-driven chest GUI menu builder with actions, requirements, and placeholders.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **DeluxeMenus** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `menucraft` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore`, `placeholderhub`, `vaultcore`, `pointledger` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | `en.yml`, `vi.yml` |

## Features

- Native Rust YAML-driven chest GUI menu builder with actions, requirements, and placeholders.

## Commands

- **Main commands:** `/mc`, `/menucraft`, `/menus`
- **Subcommands:** `open`, `meta`, `help`, `list`, `reload`, `execute`, `dump`, `show`, `remove`, `set`

## Permissions

| Node |
| :--- |
| `menucraft.admin` |
| `menucraft.dump` |
| `menucraft.execute` |
| `menucraft.list` |
| `menucraft.menu.*` |
| `menucraft.meta` |
| `menucraft.open` |
| `menucraft.open.bypass` |
| `menucraft.open.others` |
| `menucraft.reload` |

## Configuration & Data Files

Data directory: `plugins/menucraft/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`, `prio.yml`, `test.yml`.

## Build & Install

```bash
cargo build --release -p menucraft
```

Copy `target/release/menucraft.dll` (or `libmenucraft.so` / `libmenucraft.dylib`) and `plugins/menucraft/plugin.toml` into your Soulshale server's `plugins/MenuCraft/` directory, then restart or load the plugin.

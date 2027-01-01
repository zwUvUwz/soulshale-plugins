# CustomFishing (`customfishing`)

Native Rust custom fishing engine with BossBar minigame, seasonal loot tables, competitions, fish journal, and sell market.

> **Note:** Original native Rust plugin built for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM).

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `customfishing` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `nieko`, `vaultcore`, `permcore`, `placeholderhub` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | `en.yml`, `vi.yml` |

## Features

- Native Rust custom fishing engine with BossBar minigame, seasonal loot tables, competitions, fish journal, and sell market.

## Commands

- **Main commands:** `/fish`, `/customfishing`, `/cfish`

## Permissions

| Node |
| :--- |
| `customfishing.admin` |
| `customfishing.use` |

## Configuration & Data Files

Data directory: `plugins/customfishing/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`, `customfishing.db`.

## Build & Install

```bash
cargo build --release -p customfishing
```

Copy `target/release/customfishing.dll` (or `libcustomfishing.so` / `libcustomfishing.dylib`) and `plugins/customfishing/plugin.toml` into your Soulshale server's `plugins/CustomFishing/` directory, then restart or load the plugin.

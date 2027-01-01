# AnvilColor (`anvilcolor`)

Native Rust anvil item renaming with legacy color codes, hex gradients, and formatting support.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **AnvilColors** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `anvilcolor` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | `en.yml`, `vi.yml` |

## Features

- Direct `config.yml` compatibility with sibling `../AnvilColors/config.yml` (all 5 keys: `require-permissions`, `italics`, `level-cost`, `cost-per-color`, `debug`).
- Legacy `&` color & formatting codes, hex `&#RRGGBB` / `<#RRGGBB>` / `&x&R&R&G&G&B&B`, and MiniMessage tags & `<gradient:...>...</gradient>`.
- Permission enforcement matching `anvilcolors.color.*`, `anvilcolors.color.<code>`, `anvilcolors.color.hex` / `anvilcolors.hex`, `anvilcolors.format.*`, `anvilcolors.format.<code>`, and `anvilcolors.admin`.
- `AnvilPrepare` event hook that applies formatted `minecraft:custom_name` and optional `level-cost` (flat or per-code).
- Commands: `/anvilcolors` and alias `/anvilcolor` (`reload`, `status`, `version`).

## Commands

- **Main commands:** `/anvilcolors`, `/anvilcolor`

## Permissions

| Node |
| :--- |
| `anvilcolors.admin` |
| `anvilcolors.color.*` |
| `anvilcolors.color.hex` |
| `anvilcolors.format.*` |
| `anvilcolors.hex` |
| `anvilcolors.reload` |

## Configuration & Data Files

Data directory: `plugins/anvilcolor/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`, `plugin.yml`.

## Build & Install

```bash
cargo build --release -p anvilcolor
```

Copy `target/release/anvilcolor.dll` (or `libanvilcolor.so` / `libanvilcolor.dylib`) and `plugins/anvilcolor/plugin.toml` into your Soulshale server's `plugins/AnvilColor/` directory, then restart or load the plugin.

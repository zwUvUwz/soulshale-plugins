# ShopGui (`shopgui`)

Native Rust shop GUI with dynamic pricing, stock/sell limits, quick-sell, and SQLite WAL persistence.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **EconomyShopGUI-Premium** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `shopgui` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore`, `vaultcore`, `pointledger`, `placeholderhub` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | Built-in / config messages |

## Features

- Direct compatibility with sibling `../EconomyShopGUI-Premium/` (`config.yml`, `LanguageFiles/lang-*.yml`, all `sections/*.yml`, all `shops/*.yml`).
- Preserves all 11 exact SQLite WAL tables in `database.db`.
- Interactive Chest GUIs (`abi_support::menu::OpenMenuTracker`) for Main Menu, paginated Section Shop, Buy/Sell Quantity Screen, and `/sellgui`.
- Registers `%esgui_*%` placeholders and exports `shopgui.v1` C-ABI service.

## Commands

- **Main commands:** `/shop`, `/market`, `/sellgui`, `/sellall`, `/sg`
- **Subcommands:** `version`, `status`, `reload`, `resetstock`, `dynamicpricing`, `giveitem`

## Configuration & Data Files

Data directory: `plugins/shopgui/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`, `database.db`, `lang-en.yml`.

## Build & Install

```bash
cargo build --release -p shopgui
```

Copy `target/release/shopgui.dll` (or `libshopgui.so` / `libshopgui.dylib`) and `plugins/shopgui/plugin.toml` into your Soulshale server's `plugins/ShopGui/` directory, then restart or load the plugin.

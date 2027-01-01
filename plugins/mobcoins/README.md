# MobCoins (`mobcoins`)

Native Rust physical coin drop, pickup, and withdrawal economy plugin.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **Coins** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `mobcoins` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `vaultcore`, `placeholderhub` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | Built-in / config messages |

## Features

- Native Rust physical coin drop, pickup, and withdrawal economy plugin.

## Commands

- **Main commands:** `/mcoins`, `/mobcoins`, `/coin`, `/withdraw`

## Permissions

| Node |
| :--- |
| `mobcoins.disable` |

## Configuration & Data Files

Data directory: `plugins/mobcoins/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`.

## Build & Install

```bash
cargo build --release -p mobcoins
```

Copy `target/release/mobcoins.dll` (or `libmobcoins.so` / `libmobcoins.dylib`) and `plugins/mobcoins/plugin.toml` into your Soulshale server's `plugins/MobCoins/` directory, then restart or load the plugin.

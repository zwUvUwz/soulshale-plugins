# SafeTrade (`safetrade`)

Native Rust atomic anti-dupe player-to-player trading system with confirmation GUI and logging.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **AxTrade** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `safetrade` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore`, `vaultcore`, `pointledger`, `placeholderhub` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | Built-in / config messages |

## Features

- Native Rust atomic anti-dupe player-to-player trading system with confirmation GUI and logging.

## Commands

- **Main commands:** `/trade`, `/tradeadmin`, `/st`, `/safetrade`
- **Subcommands:** `reload`, `version`, `status`, `toggle`, `force`, `accept`, `deny`

## Permissions

| Node |
| :--- |
| `safetrade.admin` |
| `safetrade.reload` |
| `safetrade.toggle` |
| `safetrade.trade` |

## Configuration & Data Files

Data directory: `plugins/safetrade/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`, `currencies.yml`, `guis.yml`, `lang.yml`, `toggled.yml`.

## Build & Install

```bash
cargo build --release -p safetrade
```

Copy `target/release/safetrade.dll` (or `libsafetrade.so` / `libsafetrade.dylib`) and `plugins/safetrade/plugin.toml` into your Soulshale server's `plugins/SafeTrade/` directory, then restart or load the plugin.

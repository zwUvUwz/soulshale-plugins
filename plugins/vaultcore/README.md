# VaultCore (`vaultcore`)

Native Rust central economy service provider (`vaultcore.v1`) with balance, pay, and admin management.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **Vault** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `vaultcore` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore`, `placeholderhub` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | Built-in / config messages |

## Features

- Native Rust central economy service provider (`vaultcore.v1`) with balance, pay, and admin management.

## Commands

- **Main commands:** `/balance`, `/eco`, `/vaultop`
- **Subcommands:** `give`, `take`

## Permissions

| Node |
| :--- |
| `vault.admin` |
| `vault.balance` |
| `vault.eco` |
| `vault.eco.give` |
| `vault.eco.reset` |
| `vault.eco.set` |
| `vault.eco.take` |
| `vault.loan` |
| `vault.pay` |
| `vault.pay.bypass_max` |
| `vault.pay.bypass_min` |
| `vault.top` |

## Configuration & Data Files

Data directory: `plugins/vaultcore/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `balances.yml`, `config.toml`, `config.yml`, `loans.yml`, `messages_en.yml`, `vaultcore.db`.

## Build & Install

```bash
cargo build --release -p vaultcore
```

Copy `target/release/vaultcore.dll` (or `libvaultcore.so` / `libvaultcore.dylib`) and `plugins/vaultcore/plugin.toml` into your Soulshale server's `plugins/VaultCore/` directory, then restart or load the plugin.

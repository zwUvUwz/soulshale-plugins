# PointLedger (`pointledger`)

Native Rust secondary points currency plugin with SQLite WAL persistence (`pointledger.v1`).

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **PlayerPoints** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `pointledger` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `placeholderhub` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | Built-in / config messages |

## Features

- Native Rust secondary points currency plugin with SQLite WAL persistence (`pointledger.v1`).

## Commands

- **Main commands:** `/pl`, `/pointledger`
- **Subcommands:** `help`, `lead`, `version`

## Permissions

| Node |
| :--- |
| `pointledger.account` |
| `pointledger.broadcast` |
| `pointledger.convert` |
| `pointledger.export` |
| `pointledger.give` |
| `pointledger.giveall` |
| `pointledger.help` |
| `pointledger.import` |
| `pointledger.lead` |
| `pointledger.look` |
| `pointledger.me` |
| `pointledger.pay` |
| `pointledger.reload` |
| `pointledger.reset` |
| `pointledger.set` |
| `pointledger.take` |
| `pointledger.version` |

## Configuration & Data Files

Data directory: `plugins/pointledger/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.toml`, `config.yml`, `en_US.yml`, `playerpoints.db`, `points.yml`, `storage.yml`, `vi_VN.yml`.

## Build & Install

```bash
cargo build --release -p pointledger
```

Copy `target/release/pointledger.dll` (or `libpointledger.so` / `libpointledger.dylib`) and `plugins/pointledger/plugin.toml` into your Soulshale server's `plugins/PointLedger/` directory, then restart or load the plugin.

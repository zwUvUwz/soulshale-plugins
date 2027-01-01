# DiscordSRV (`discordsrv`)

Native Rust Discord Gateway WebSocket/REST bridge with chat/console relay, alerts, and account linking.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **DiscordSRV** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `discordsrv` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `permcore`, `corelib`, `placeholderhub` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | Built-in / config messages |

## Features

- YAML parity loading `../DiscordSRV/{config.yml, linking.yml, messages.yml, alerts.yml}` (fallback `plugins/discordsrv/`). Real `BotToken` is always masked in logs/status.
- SQLite WAL account linking (`discordsrv_links.db`) + read-only `accounts.aof` import.
- Real async Discord REST (`reqwest` rustls) + Gateway WebSocket v10 (`tokio-tungstenite`) with graceful offline mode when token is unset or a placeholder.
- Relays `PlayerJoin`, `PlayerLeave`, `PlayerDeath`, `PlayerAdvancementDone`, `PlayerChat`, plus server start/stop lifecycle notices.
- Registers `/dsrv`, `/discordsrv`, `/discord`, `/link`, `/unlink` with `permcore` metadata.

## Commands

- **Main commands:** `/dsrv`, `/discordsrv`, `/discord`, `/link`, `/unlink`

## Permissions

| Node |
| :--- |
| `discordsrv.admin` |
| `discordsrv.broadcast` |
| `discordsrv.link` |
| `discordsrv.linked` |
| `discordsrv.unlink` |
| `discordsrv.use` |

## Configuration & Data Files

Data directory: `plugins/discordsrv/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `alerts.yml`, `config.yml`, `discordsrv_links.db`, `linking.yml`, `messages.yml`.

## Build & Install

```bash
cargo build --release -p discordsrv
```

Copy `target/release/discordsrv.dll` (or `libdiscordsrv.so` / `libdiscordsrv.dylib`) and `plugins/discordsrv/plugin.toml` into your Soulshale server's `plugins/DiscordSRV/` directory, then restart or load the plugin.

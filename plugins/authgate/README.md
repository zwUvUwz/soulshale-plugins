# AuthGate (`authgate`)

Native Rust offline-mode authentication with hashed passwords, IP sessions, and login protection.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **SparkLogin** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `authgate` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | Built-in / config messages |

## Features

- Exact 2-table SQLite WAL parity (`spark_accounts`, `spark_ip_index`) reading sibling `../SparkLogin/database.db` (fallback `data_dir()/database.db`) with zero data loss.
- Seamless dual password verification for legacy BCrypt (`$2a$/$2b$/$2y$`) and Argon2id (`$argon2id$`), hashing new passwords with Argon2id by default (configurable to BCrypt).
- Reads `../SparkLogin/config.yml` and `../SparkLogin/lang/*.yml` (fallback `data_dir()`).
- Complete pre-auth freeze guard, reminders, timeout kick, session auto-relogin, IP limits.
- Exports the `authgate.v1` C-ABI service via `abi_support::service::provide`.

## Commands

- **Main commands:** `/login`, `/register`, `/changepassword`, `/accounts`

## Permissions

| Node |
| :--- |
| `sparklogin.admin` |
| `sparklogin.player` |

## Configuration & Data Files

Data directory: `plugins/authgate/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.toml`, `config.yml`, `database.db`, `en_US.yml`, `error.db`.

## Build & Install

```bash
cargo build --release -p authgate
```

Copy `target/release/authgate.dll` (or `libauthgate.so` / `libauthgate.dylib`) and `plugins/authgate/plugin.toml` into your Soulshale server's `plugins/AuthGate/` directory, then restart or load the plugin.

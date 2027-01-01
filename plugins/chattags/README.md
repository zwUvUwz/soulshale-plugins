# ChatTags (`chattags`)

Native Rust chat tags, selector GUI, categories, and economy shop (zero ProtocolLib/NBTAPI).

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **AlonsoTagsPro** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `chattags` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore`, `vaultcore`, `pointledger`, `placeholderhub` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | `en.yml`, `vi.yml` |

## Features

- Directly loads sibling `../AlonsoTags/` (`config.yml`, `tags.yml`, `new_tags.yml`, `colors.yml`, `books/defaultbook.txt`) and preserves `database-alonsotags.db` SQLite WAL schema without dropping or corrupting existing player records.
- Native Soulshale 1.3 chest GUIs (`abi_support::menu::OpenMenuTracker`) with `CUSTOM_HEAD` base64 textures (`Profile::textures`) and Vanilla 1.21 `minecraft:banner_patterns`.
- Registers `%alonsotags_*%` placeholders at `ServicePriority::Highest`.
- Exports the versioned `chattags.v1` C-ABI service via `abi_support::service::provide`.

## Commands

- **Main commands:** `/ct`, `/chattags`, `/tags`, `/tag`
- **Subcommands:** `open`, `list`, `search`, `set`, `remove`, `color`, `buy`, `give`, `customtag`, `info`, `reload`, `status`, `version`

## Configuration & Data Files

Data directory: `plugins/chattags/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `colors.yml`, `config.yml`, `database-alonsotags.db`, `new_tags.yml`, `tags.yml`.

## Build & Install

```bash
cargo build --release -p chattags
```

Copy `target/release/chattags.dll` (or `libchattags.so` / `libchattags.dylib`) and `plugins/chattags/plugin.toml` into your Soulshale server's `plugins/ChatTags/` directory, then restart or load the plugin.

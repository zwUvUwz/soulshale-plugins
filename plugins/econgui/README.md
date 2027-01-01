# EconomyGUI (`econgui`)

Native Rust economy management chest GUIs with top balances, transaction history, and admin tools.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **EconomyGUI** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `econgui` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore`, `vaultcore`, `placeholderhub` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | Built-in / config messages |

## Features

- Direct compatibility with sibling `../EconomyGUI/` (`config.yml`, `lang/messages_*.yml`, and `database.db` SQLite WAL table `economy_transactions`).
- Interactive Soulshale 1.3 chest GUIs (`OpenMenuTracker`): Main Dashboard, paginated Top Balances leaderboard, paginated Transaction History, and admin Manage Player Balance menu with preset buttons and chat prompts.
- Exports `econgui.v1` C-ABI service (`log_transaction`, `transaction_count`).

## Commands

- **Main commands:** `/econgui`, `/eg`, `/egui`, `/ecogui`
- **Subcommands:** `top`, `manage`, `give`, `take`, `set`, `massgive`, `masstake`, `reset`, `reload`, `status`, `version`

## Permissions

| Node |
| :--- |
| `economygui.admin` |
| `economygui.history` |
| `economygui.history.others` |
| `economygui.reload` |
| `economygui.top` |
| `economygui.use` |

## Configuration & Data Files

Data directory: `plugins/econgui/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`, `database.db`, `messages_en.yml`.

## Build & Install

```bash
cargo build --release -p econgui
```

Copy `target/release/econgui.dll` (or `libecongui.so` / `libecongui.dylib`) and `plugins/econgui/plugin.toml` into your Soulshale server's `plugins/EconomyGUI/` directory, then restart or load the plugin.

# ScriptCore (`scriptcore`)

Native Rust sandboxed, hot-reloadable Rhai scripting host for server automation with zero JVM overhead.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **Skript** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `scriptcore` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore`, `vaultcore`, `pointledger`, `placeholderhub`, `adminsuite` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | `en.yml`, `vi.yml` |

## Features

- Script discovery in `data_dir()/scripts/*.rhai` (files prefixed with `-` are disabled).
- Compiled `rhai::AST` caching with strict sandboxing (`max_operations = 250_000`, `max_expr_depths = (64, 32)`, `max_call_levels = 32`) and per-script error isolation.
- Persistent key-value storage in SQLite WAL (`data_dir()/variables.db`).
- Event hooks (`join`, `quit`, `chat`, `block_break`, `block_place`, `interact`, `interact_entity`, `damage`, `death`, `respawn`, `move`, `sneak`, `command`, `tick`), dynamic command interception via `register_command`, and periodic `every_ticks` timers.
- Admin commands: `/scriptcore` (`/sc`, `/rs`) with `list`, `reload`, `enable`, `disable`, `info`, `vars`, `varset`, `vardel`, `status`, `version`.

## Commands

- **Main commands:** `/scriptcore`, `/sc`, `/rs`

## Permissions

| Node |
| :--- |
| `scriptcore.admin` |
| `scriptcore.reload` |

## Configuration & Data Files

Data directory: `plugins/scriptcore/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `secret.yml`, `test.yml`, `variables.db`.

## Build & Install

```bash
cargo build --release -p scriptcore
```

Copy `target/release/scriptcore.dll` (or `libscriptcore.so` / `libscriptcore.dylib`) and `plugins/scriptcore/plugin.toml` into your Soulshale server's `plugins/ScriptCore/` directory, then restart or load the plugin.

# PermCore (`permcore`)

Native Rust permissions, groups, tracks, contexts, and self-hosted web editor plugin (`permcore.v1`).

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **LuckPerms** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `permcore` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib` |
| **Host capabilities (`uses`)** | `files`, `network` |
| **i18n (`lang/`)** | `en.yml`, `vi.yml` |

## Features

- Native Rust permissions, groups, tracks, contexts, and self-hosted web editor plugin (`permcore.v1`).

## Commands

- **Main commands:** `/lp`, `/luckperms`, `/perm`, `/perms`
- **Subcommands:** `info`, `help`, `sync`, `reloadconfig`, `listgroups`, `creategroup`, `deletegroup`, `listtracks`, `createtrack`, `deletetrack`, `user`, `group`, `track`, `check`, `search`, `log`, `verbose`, `tree`, `bulkupdate`, `export`, `import`, `editor`, `applyedits`, `trusteditor`

## Configuration & Data Files

Data directory: `plugins/permcore/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.toml`, `luckperms-sqlite.db`, `permcore.db`.

## Build & Install

```bash
cargo build --release -p permcore
```

Copy `target/release/permcore.dll` (or `libpermcore.so` / `libpermcore.dylib`) and `plugins/permcore/plugin.toml` into your Soulshale server's `plugins/PermCore/` directory, then restart or load the plugin.

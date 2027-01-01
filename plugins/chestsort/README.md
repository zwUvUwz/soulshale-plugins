# ChestSort (`chestsort`)

Native Rust automatic inventory and container sorting with stack merging and custom category rules.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **ChestSort** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `chestsort` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | `en.yml`, `vi.yml` |

## Features

- Native Rust automatic inventory and container sorting with stack merging and custom category rules.

## Commands

- **Main commands:** `/sort`, `/chestsort`, `/invsort`
- **Subcommands:** `reload`, `resetplayersettings`, `status`, `version`, `help`, `on`, `off`, `toggle`, `hotbar`, `all`

## Permissions

| Node |
| :--- |
| `chestsort.admin` |
| `chestsort.automatic` |
| `chestsort.hotkey.doubleclick` |
| `chestsort.hotkey.leftclick` |
| `chestsort.hotkey.middleclick` |
| `chestsort.hotkey.outside` |
| `chestsort.hotkey.rightclick` |
| `chestsort.hotkey.shiftclick` |
| `chestsort.hotkey.shiftrightclick` |
| `chestsort.reload` |
| `chestsort.use` |
| `chestsort.use.inventory` |

## Configuration & Data Files

Data directory: `plugins/chestsort/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `chestsort.db`, `config.yml`, `gui.yml`, `self.db`.

## Build & Install

```bash
cargo build --release -p chestsort
```

Copy `target/release/chestsort.dll` (or `libchestsort.so` / `libchestsort.dylib`) and `plugins/chestsort/plugin.toml` into your Soulshale server's `plugins/ChestSort/` directory, then restart or load the plugin.

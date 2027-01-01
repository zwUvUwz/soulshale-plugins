# JukeBoxUI (`jukeboxui`)

Native Rust `.nbs` music player with interactive chest GUI, playlists, and favorites.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **JukeBox** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `jukeboxui` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `noteblocklib`, `corelib`, `permcore` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | Built-in / config messages |

## Features

- Direct YAML compatibility with sibling `../JukeBox/` (`config.yml`, `datas.yml`, `en.yml`) and recursive scanning of `songs/**/*.nbs`.
- Consumes optional C-ABI service `"noteblocklib.v1"` with graceful degradation when absent.
- Interactive 9x6 Music Player Chest GUI powered by `abi_support::menu::OpenMenuTracker`.

## Commands

- **Main commands:** `/jui`, `/jukeboxui`, `/music`
- **Subcommands:** `play`, `stop`, `pause`, `next`, `volume`, `loop`, `shuffle`, `list`, `reload`, `favorites`, `random`, `prev`, `status`, `version`

## Permissions

| Node |
| :--- |
| `jukeboxui.admin` |
| `jukeboxui.command` |
| `jukeboxui.others` |
| `jukeboxui.reload` |

## Configuration & Data Files

Data directory: `plugins/jukeboxui/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`, `datas.yml`, `plugin.yml`.

## Build & Install

```bash
cargo build --release -p jukeboxui
```

Copy `target/release/jukeboxui.dll` (or `libjukeboxui.so` / `libjukeboxui.dylib`) and `plugins/jukeboxui/plugin.toml` into your Soulshale server's `plugins/JukeBoxUI/` directory, then restart or load the plugin.

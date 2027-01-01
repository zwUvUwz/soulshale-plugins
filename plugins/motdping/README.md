# MotdPing (`motdping`)

Native Rust server list MOTD (MiniMessage), player count formatting, and favicon manager.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **MiniMOTD** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `motdping` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `placeholderhub` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | `en.yml`, `vi.yml` |

## Features

- Direct HOCON-compatible parser for `../MiniMOTD/main.conf` & `plugin_settings.conf` (fallback `data_dir()`)
- Strict PNG 64x64 IHDR validation & pre-encoded base64 favicon cache (`icons/*.png`)
- Full MiniMessage (`<rainbow>`, `<gradient>`, `<#rrggbb>`, decorations, `<reset>`) + legacy `&`/`§` rendering
- `<online_players>`, `<max_players>`, and optional `soulshale.services` placeholder resolution
- Zero-allocation hot path on Soulshale's `SERVER_LIST_PING` event for static MOTDs & favicons
- Full player count customization (`max-players`, `just-x-more`, `fake-players`, `allow-exceeding-maximum`, `disable-player-list-hover`, `hide-player-count`)
- `/mp` (`/motdping`, `/motd`) `[reload|about|help]` gated by `motdping.admin`

## Commands

- **Main commands:** `/mp`, `/motdping`, `/motd`

## Permissions

| Node |
| :--- |
| `motdping.admin` |

## Configuration & Data Files

Data directory: `plugins/motdping/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `main.conf`, `plugin_settings.conf`.

## Build & Install

```bash
cargo build --release -p motdping
```

Copy `target/release/motdping.dll` (or `libmotdping.so` / `libmotdping.dylib`) and `plugins/motdping/plugin.toml` into your Soulshale server's `plugins/MotdPing/` directory, then restart or load the plugin.

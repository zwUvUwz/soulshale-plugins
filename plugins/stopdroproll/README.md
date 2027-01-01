# StopDropRoll (`stopdroproll`)

Native Rust stop-drop-and-roll mechanic to extinguish fire by sneaking or rolling.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **DoomsStopDropNRoll** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `stopdroproll` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | `en.yml`, `vi.yml` |

## Features

- Direct `config.yml` compatibility with sibling `../DoomsStopDropNRoll/config.yml`.
- Detects rapid sneak/stop-drop-and-roll while burning and reduces or extinguishes fire ticks.
- Configurable progress bar actionbar feedback (`trying`, `fail`, `success`), plus optional sound and particle feedback.
- Commands: `/sdr` and `/stopdroproll` (`reload`, `status`, `version`).
- Permissions: `stopdroproll.use` (`default: true`), `stopdroproll.admin` (`default: op`).

## Commands

- **Main commands:** `/sdr`, `/stopdroproll`

## Permissions

| Node |
| :--- |
| `stopdroproll.admin` |
| `stopdroproll.use` |

## Configuration & Data Files

Data directory: `plugins/stopdroproll/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`.

## Build & Install

```bash
cargo build --release -p stopdroproll
```

Copy `target/release/stopdroproll.dll` (or `libstopdroproll.so` / `libstopdroproll.dylib`) and `plugins/stopdroproll/plugin.toml` into your Soulshale server's `plugins/StopDropRoll/` directory, then restart or load the plugin.

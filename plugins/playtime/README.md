# PlayTime (`playtime`)

Native Rust playtime tracking, daily streaks, milestone rewards, and leaderboards.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **PlayTime** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `playtime` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore`, `placeholderhub`, `adminsuite` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | Built-in / config messages |

## Features

- Exact YAML compatibility with `../PlayTime/`: `config.yml`, `messages.yml`, `data.yml`, `daily-playtime.yml`, `streaks-data.yml`, `achieved-rewards.yml`, `exclusions.yml`, and `rewards/{constant,daily,session,streaks,unique}.yml`.
- Interactive Chest GUIs (`abi_support::menu::OpenMenuTracker`) for `/pt top` (`topday`, `topmonth`) and `/pt rewards` (claimable/achieved rewards across all 5 categories).
- Registers `%playtime_*%` placeholders at `ServicePriority::Highest`.
- Handles `/playtime` command collision with `adminsuite` gracefully while always registering `/pt`, `/playertime`, `/onlinetime`, `/timeplayed`, and `/ot`.

## Commands

- **Main commands:** `/playtime`, `/pt`, `/onlinetime`
- **Subcommands:** `top`, `topday`, `topmonth`, `rewards`, `streaks`, `clearrewards`, `resetplaytime`, `reload`, `status`, `help`

## Configuration & Data Files

Data directory: `plugins/playtime/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `achieved-rewards.yml`, `config.yml`, `constant.yml`, `daily-playtime.yml`, `daily.yml`, `data.yml`, `exclusions.yml`, `messages.yml`, `session.yml`, `streaks-data.yml`, `streaks.yml`, `unique.yml`.

## Build & Install

```bash
cargo build --release -p playtime
```

Copy `target/release/playtime.dll` (or `libplaytime.so` / `libplaytime.dylib`) and `plugins/playtime/plugin.toml` into your Soulshale server's `plugins/PlayTime/` directory, then restart or load the plugin.

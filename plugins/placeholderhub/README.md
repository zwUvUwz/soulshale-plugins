# PlaceholderHub (`placeholderhub`)

Native Rust placeholder parsing engine and built-in expansion registry (`placeholderhub.v1`).

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **PlaceholderAPI** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `placeholderhub` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | `en.yml`, `vi.yml` |

## Features

- Native Rust placeholder parsing engine and built-in expansion registry (`placeholderhub.v1`).

## Commands

- **Main commands:** `/ph`, `/placeholderhub`, `/papi`

## Configuration & Data Files

Data directory: `plugins/placeholderhub/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`.

## Build & Install

```bash
cargo build --release -p placeholderhub
```

Copy `target/release/placeholderhub.dll` (or `libplaceholderhub.so` / `libplaceholderhub.dylib`) and `plugins/placeholderhub/plugin.toml` into your Soulshale server's `plugins/PlaceholderHub/` directory, then restart or load the plugin.

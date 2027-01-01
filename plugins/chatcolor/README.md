# ChatColor (`chatcolor`)

Native Rust chat message coloring, gradients, groups, and selector GUI.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **ChatColor2** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `chatcolor` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore`, `placeholderhub` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | Built-in / config messages |

## Features

- Reads and writes exact `ChatColor2` YAML files: `config.yml`, `custom-colors.yml`, `groups.yml`, `gui.yml`, `messages.yml`, and `players/<uuid>.yml` (preserving unknown fields).
- Interactive Chest GUI built from `gui.yml` via `abi_support::menu::OpenMenuTracker`.
- Chat formatting listener honoring player color, modifiers, group overrides, custom colors, hex codes, `&g[...]` gradients, `&u[...]` repeating patterns, pause toggle, symbol-prefix bypass, and literal placeholder preservation (`[item]`).
- Registers `%chatcolor_color%`, `%chatcolor_full_color%`, `%chatcolor_modifiers%`, and `%chatcolor_hex%`.

## Commands

- **Main commands:** `/cc`, `/chatcolor`, `/chatcolors`
- **Subcommands:** `gui`, `custom`, `pause`, `reload`, `status`, `version`

## Configuration & Data Files

Data directory: `plugins/chatcolor/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`, `custom-colors.yml`, `groups.yml`, `gui.yml`, `messages.yml`.

## Build & Install

```bash
cargo build --release -p chatcolor
```

Copy `target/release/chatcolor.dll` (or `libchatcolor.so` / `libchatcolor.dylib`) and `plugins/chatcolor/plugin.toml` into your Soulshale server's `plugins/ChatColor/` directory, then restart or load the plugin.

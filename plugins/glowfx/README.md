# GlowFx (`glowfx`)

Native Rust multi-color player glow effects engine with zero packetevents dependency.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **FancyGlow** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `glowfx` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore`, `placeholderhub`, `tablistpro` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | `en.yml`, `vi.yml` |

## Features

- Direct compatibility reader for sibling `../FancyGlow/config.yml` (fallback `data_dir()`).
- SQLite WAL persistence (`glowfx.db`) restoring active player glow across relogs.
- Native Soulshale 1.3 glow engine using `scoreboard::Team` colors + `EntityMut::set_glowing` supporting all 16 Minecraft team colors, `rainbow`, `flashing`, and optional `flashing_rainbow`.
- Disabled-world enforcement on join, world change, and command/GUI activation.
- Interactive 45-slot Glow Selector Chest GUI built with `abi_support::menu::OpenMenuTracker`.
- Full `/glow` (`/fancyglow`, `/fg`, `/eglow`) command suite & `fancyglow.*` permission matrix, including shorthand `/glow <color>` compatibility with DeluxeMenus `GLOWSHOP` menus.
- `%fancyglow_*%` placeholder expansion registered via `soulshale_plugin::services`.
- Exported `glowfx.v1` C-ABI service via `abi_support::service::provide`.

## Commands

- **Main commands:** `/gfx`, `/glowfx`, `/glow`
- **Subcommands:** `color`, `rainbow`, `set`, `disable`, `status`, `gui`, `list`, `reload`, `version`

## Permissions

| Node |
| :--- |
| `fancyglow.admin` |
| `fancyglow.all_colors` |
| `fancyglow.disable` |
| `fancyglow.disable.everyone` |
| `fancyglow.disable.others` |
| `fancyglow.flashing` |
| `fancyglow.gui` |
| `fancyglow.rainbow` |
| `fancyglow.reload` |
| `fancyglow.set` |

## Configuration & Data Files

Data directory: `plugins/glowfx/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`, `glowfx.db`.

## Build & Install

```bash
cargo build --release -p glowfx
```

Copy `target/release/glowfx.dll` (or `libglowfx.so` / `libglowfx.dylib`) and `plugins/glowfx/plugin.toml` into your Soulshale server's `plugins/GlowFx/` directory, then restart or load the plugin.

# RpgSkillsGui (`rpgskills-gui`)

Native Rust chest GUI frontend for `rpgskills` with leaderboards, ability menus, and multi-language support.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **McmmoGuiV2** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `rpgskills-gui` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `rpgskills`, `corelib`, `permcore`, `placeholderhub` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | Built-in / config messages |

## Features

- Direct YAML compatibility with sibling `../McmmoGuiV2/` (`settings.yml`, `data.yml`, `gui/*.yml`, `gui/abilities/*.yml`, `lang/*.yml`).
- Consumes optional `"rpgskills.v1"` C-ABI service exported by `rpgskills`, degrading gracefully when absent.
- Interactive chest GUIs (`abi_support::menu::OpenMenuTracker`): Skill Overview, per-skill Abilities, paginated Player Ranking leaderboard, Fishing Treasures, and Language Selector.

## Commands

- **Main commands:** `/rpggui`, `/rpgskillsgui`, `/skills`, `/skillgui`
- **Subcommands:** `skill`, `fishing`, `lang`, `reload`, `status`, `version`, `ranking`

## Permissions

| Node |
| :--- |
| `rpgskills-gui.admin` |
| `rpgskills-gui.ranking` |
| `rpgskills-gui.reload` |
| `rpgskills-gui.use` |

## Configuration & Data Files

Data directory: `plugins/rpgskills-gui/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `FishingTreasure.yml`, `LanguageSelector.yml`, `PartyCreationDialog.yml`, `PlayerRanking.yml`, `SkillOverview.yml`, `data.yml`, `settings.yml`.

## Build & Install

```bash
cargo build --release -p rpgskills-gui
```

Copy `target/release/rpgskills_gui.dll` (or `librpgskills_gui.so` / `librpgskills_gui.dylib`) and `plugins/rpgskills-gui/plugin.toml` into your Soulshale server's `plugins/RpgSkillsGui/` directory, then restart or load the plugin.

# RpgSkills (`rpgskills`)

Native Rust RPG skills, XP, active abilities, treasures, and party engine (`rpgskills.v1`).

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **mcMMO** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `rpgskills` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore`, `placeholderhub` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | `en.yml`, `vi.yml` |

## Features

- Direct compatibility with sibling `../mcMMO/` (`config.yml`, `experience.yml`, `advanced.yml`, `skillranks.yml`, `party.yml`, `treasures.yml`, `fishing_treasures.yml`, `world_blacklist.txt`, `flatfile/mcmmo.users`, `flatfile/parties.yml`).
- All 18 primary mcMMO skills (+ `Spears` alias), configurable LINEAR/EXPONENTIAL XP curves, level-up chat/title/milestone broadcasts, power level calculation, bonus double drops, super abilities, and party CRUD + XP sharing + `/party chat`.
- Complete command suite (`/mcmmo`, `/mcstats`, `/mctop`, `/mcrank`, `/mcability`, `/addxp`, `/addlevels`, `/mmoedit`, `/party`, and 13 individual skill commands).
- `%mcmmo_*%` placeholders & `rpgskills.v1` C-ABI service matching `rpgskills-gui` and `mcmmo-stats`.

## Commands

- **Main commands:** `/mcability`, `/mining`, `/woodcutting`, ...
- **Subcommands:** `reload`, `save`, `version`, `list`, `create`, `join`, `leave`, `invite`, `kick`, `chat`

## Permissions

| Node |
| :--- |
| `rpgskills.ability.*` |
| `rpgskills.admin` |
| `rpgskills.commands.*` |
| `rpgskills.skills.*` |

## Configuration & Data Files

Data directory: `plugins/rpgskills/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `advanced.yml`, `config.yml`, `experience.yml`, `fishing_treasures.yml`, `formula.yml`, `parties.yml`, `party.yml`, `skillranks.yml`, `treasures.yml`.

## Build & Install

```bash
cargo build --release -p rpgskills
```

Copy `target/release/rpgskills.dll` (or `librpgskills.so` / `librpgskills.dylib`) and `plugins/rpgskills/plugin.toml` into your Soulshale server's `plugins/RpgSkills/` directory, then restart or load the plugin.

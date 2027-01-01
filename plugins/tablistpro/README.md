# TabListPro (`tablistpro`)

Native Rust tablist, scoreboard, bossbar, team sorting, and multi-line text-display nametag plugin.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **TAB, UnlimitedNameTags** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `tablistpro` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore`, `placeholderhub` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | `en.yml`, `vi.yml` |

## Features

- Direct YAML loader for `../TAB/{config.yml, groups.yml, users.yml, animations.yml, messages.yml, playerdata.yml}` (fallback `data_dir()`)
- Multi-design `header-footer` with `display-condition` evaluation
- Per-group (`groups.yml` + `_DEFAULT_`) & per-user (`users.yml`) `tabprefix`, `tabsuffix`, `customtabname`, `tagprefix`, `tagsuffix`, `customtagname`, plus scoreboard team sorting (`GROUPS:<list>`, `GROUP_PERMISSIONS:<list>`, `PLACEHOLDER_A_TO_Z`, `PLACEHOLDER_Z_TO_A`, `PLACEHOLDER_HIGH_TO_LOW`, `PLACEHOLDER_LOW_TO_HIGH`, `ALPHABETICAL`)
- Toggleable per-player sidebar scoreboards with `||` 1.20.3+ fixed right-hand columns and `playerdata.yml` persistence
- Configurable multi-bossbar engine with dynamic color/style/progress/text & toggle command
- Tick-driven `%animation:<name>%` frame engine (`animations.yml`)
- Built-in TAB placeholders + `soulshale.services` placeholder & `Groups` delegation + `corelib-api` hex/gradient color rendering (`<#rrggbb>...<#/rrggbb>`, `<#rrggbb>...</#rrggbb>`, `&#rrggbb`, `#rrggbb`, `&`, `§`)
- Per-player diff cache for near-zero CPU/bandwidth at 50+ players
- Full `/tab` command suite + `/sb` (`/scoreboard`) toggle aliases + exact `tab.*` permissions

## Commands

- **Main commands:** `/tlp`, `/tablistpro`, `/tab`, `/sb`, `/ntd`, `/nametagdisplay`, `/nametag`

## Permissions

| Node |
| :--- |
| `tablistpro.admin` |
| `tablistpro.bossbar.toggle` |
| `tablistpro.bossbar.toggle.other` |
| `tablistpro.change.group` |
| `tablistpro.change.player` |
| `tablistpro.cpu` |
| `tablistpro.debug` |
| `tablistpro.dump` |
| `tablistpro.nametags.debug` |
| `tablistpro.nametags.hide` |
| `tablistpro.nametags.refresh` |
| `tablistpro.nametags.reload` |
| `tablistpro.nametags.show` |
| `tablistpro.nametags.shownametags` |
| `tablistpro.nametags.showownnametag` |
| `tablistpro.parse` |
| `tablistpro.reload` |
| `tablistpro.scoreboard.show` |
| `tablistpro.scoreboard.toggle` |
| `tablistpro.scoreboard.toggle.other` |
| `tablistpro.staff` |

## Configuration & Data Files

Data directory: `plugins/tablistpro/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `animations.yml`, `config.yml`, `groups.yml`, `messages.yml`, `nametags.yml`, `playerdata.yml`, `settings.yml`, `users.yml`.

## Build & Install

```bash
cargo build --release -p tablistpro
```

Copy `target/release/tablistpro.dll` (or `libtablistpro.so` / `libtablistpro.dylib`) and `plugins/tablistpro/plugin.toml` into your Soulshale server's `plugins/TabListPro/` directory, then restart or load the plugin.

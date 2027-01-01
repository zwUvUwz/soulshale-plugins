# StealthFilter (`stealthfilter`)

Native Rust asymmetric player stealth and packet filtering engine (`stealthfilter.v1`, zero ProtocolLib).

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **StealthGuard** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `stealthfilter` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `corelib`, `permcore` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | `en.yml`, `vi.yml` |

## Features

- Direct YAML reader/writer for `../StealthGuard/config.yml` & `data.yml` (fallback `data_dir()`).
- Lock-free `DashMap` asymmetric visibility matrix (`hide`, `all-hidden`, `blind`, `bypass`).
- Native Soulshale player hiding (`PlayerView::hide_entity` / `list_player`) + native network packet filters (`soulshale_plugin::network::listen`) suppressing sounds, particles, entity updates, and tablist entries emitted by hidden players ONLY for viewers who cannot see them.
- Trap-safety & grief mitigation engine (`ITrapSafetyManager`) + hidden-player trigger guards.
- Full StealthGuard command & alias suite + 54-slot Chest GUI via `abi_support::OpenMenuTracker`.
- Exported `stealthfilter.v1` C-ABI service via `abi_support::service::provide`.

## Commands

- **Main commands:** `/hide`, `/show`, `/blind`, `/unblind`, `/hidelist`

## Permissions

| Node |
| :--- |
| `stealthfilter.admin` |
| `stealthfilter.bypass` |
| `stealthfilter.command.blind` |
| `stealthfilter.command.hide` |
| `stealthfilter.command.hidelist` |
| `stealthfilter.command.hidemenu` |
| `stealthfilter.command.reload` |
| `stealthfilter.command.show` |
| `stealthfilter.command.trapsafety` |
| `stealthfilter.command.unblind` |
| `stealthfilter.see` |
| `stealthfilter.user` |
| `stealthfilter.user.all` |

## Configuration & Data Files

Data directory: `plugins/stealthfilter/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `config.yml`, `data.yml`.

## Build & Install

```bash
cargo build --release -p stealthfilter
```

Copy `target/release/stealthfilter.dll` (or `libstealthfilter.so` / `libstealthfilter.dylib`) and `plugins/stealthfilter/plugin.toml` into your Soulshale server's `plugins/StealthFilter/` directory, then restart or load the plugin.

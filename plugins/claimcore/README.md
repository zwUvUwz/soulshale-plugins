# ClaimCore (`claimcore`)

Native Rust land-claim protection suite with 3D/shaped claims, Flag GUI Studio, Admin Setup Studio, BlueMap integration, and migration tools.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **GriefDefender, GriefPrevention, GP3D, GPFlags, GPEasyGUI, GPShop** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `claimcore` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `permcore`, `vaultcore`, `pointledger`, `placeholderhub`, `bluemap`, `pvpcontrol`, `blockaudit`, `regionedit`, `corelib`, `discordsrv`, `mythicmobs`, `mcpets`, `nieko`, `apiculture`, `mobpickup` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | `en.yml`, `vi.yml` |

## Features

- Native Rust land-claim protection suite with 3D/shaped claims, Flag GUI Studio, Admin Setup Studio, BlueMap integration, and migration tools.

## Commands

- **Main commands:** `/claim`, `/claims`, `/trust`, `/untrust`, `/claimflag`, `/claimadmin`

## Permissions

| Node |
| :--- |
| `claimcore.admin` |
| `claimcore.admin.bypass` |
| `claimcore.shop` |
| `claimcore.use` |

## Configuration & Data Files

Data directory: `plugins/claimcore/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `claims.db`, `config.toml`.

## Build & Install

```bash
cargo build --release -p claimcore
```

Copy `target/release/claimcore.dll` (or `libclaimcore.so` / `libclaimcore.dylib`) and `plugins/claimcore/plugin.toml` into your Soulshale server's `plugins/ClaimCore/` directory, then restart or load the plugin.

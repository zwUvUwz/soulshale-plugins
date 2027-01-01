# WildRtpAddons (`wildrtp-addons`)

Native Rust addon pack for `wildrtp` providing portals, effects, and teleport history (zero ProtocolLib).

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **BetterRTPAddons** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `wildrtp-addons` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `wildrtp`, `corelib`, `permcore` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | Built-in / config messages |

## Features

- Direct compatibility with sibling `../BetterRTPAddons/` (`config.yml`, `lang/*.yml`, `data/addon_logger.db`, `data/addon_portals.db`), falling back to `data_dir()`.
- Exact SQLite `BRTP_Data` table parity for both Logger and Portals databases.
- Consumes optional C-ABI service `"wildrtp.v1"` (`WildRtpServiceV1`), degrading gracefully when `wildrtp` is absent.
- Full addon suite: Logger, Portals (AABB + selection), Flashback (countdown + warnings), ExtraCommands, ExtraEffects, MagicStick (PDC-tagged, zero ProtocolLib), FirstJoin, Parties.
- Commands `/rtpa` (`/betterrtpaddons`, `/rtpaddons`) with full permissions.

## Commands

- **Main commands:** `/wrtpa`, `/wildrtpaddons`, `/rtpa`

## Permissions

| Node |
| :--- |
| `wildrtp.addon.portals` |
| `wildrtp.addons.*` |
| `wildrtp.addons.admin` |
| `wildrtp.addons.flashback` |
| `wildrtp.addons.magicstick` |
| `wildrtp.addons.portals` |

## Configuration & Data Files

Data directory: `plugins/wildrtp-addons/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `addon_logger.db`, `addon_portals.db`, `config.toml`, `config.yml`.

## Build & Install

```bash
cargo build --release -p wildrtp-addons
```

Copy `target/release/wildrtp_addons.dll` (or `libwildrtp_addons.so` / `libwildrtp_addons.dylib`) and `plugins/wildrtp-addons/plugin.toml` into your Soulshale server's `plugins/WildRtpAddons/` directory, then restart or load the plugin.

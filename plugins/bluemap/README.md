# BlueMap (`bluemap`)

Native Rust interactive 2D/3D WebGL2 web map with embedded HTTP/WS server, texture atlas, live players, and markers.

> **Reference / Tham khảo:** Independent native Rust implementation inspired by **BlueMap** — built from scratch for [Soulshale](https://github.com/hthoene/soulshale) (zero JVM). Not affiliated with or endorsed by the original plugin authors.

## Overview

| Field | Value |
| :--- | :--- |
| **Plugin ID** | `bluemap` |
| **Version** | `0.1.0` |
| **Soulshale API** | `1.3` |
| **Threading** | `concurrent` |
| **Sleep-safe** | `true` |
| **Depends** | None |
| **Soft-depends** | `permcore`, `corelib` |
| **Host capabilities (`uses`)** | `files` |
| **i18n (`lang/`)** | `en.yml`, `vi.yml` |

## Features

- HOCON `*.conf` parser compatible with `core.conf`, `plugin.conf`, `webapp.conf`, `webserver.conf`, and `maps/*.conf`
- Embedded `axum` + Tokio HTTP/WS server with auto-port (`bind = "auto"` / `"0"`) support
- Zero-CDN embedded interactive HTML5 Canvas map SPA (`web/index.html`) with Dark/Light theme, VI/EN toggle, live player pins, marker CRUD panel, world switcher, zoom/pan
- Throttled `PlayerMove` listener writing into `DashMap` with zero-alloc unchanged fast path
- `/bm` and `/bluemap` command suite + `permcore` bilingual metadata

## Commands

- **Main commands:** `/bm`, `/bluemap`

## Permissions

| Node |
| :--- |
| `bluemap.admin` |
| `bluemap.markers` |
| `bluemap.reload` |
| `bluemap.render` |
| `bluemap.view` |

## Configuration & Data Files

Data directory: `plugins/bluemap/` (resolved via `soulshale_plugin::data_dir()`).

Referenced files: `bluemap_meshes.db`, `bluemap_tiles.db`, `core.conf`, `plugin.conf`, `sql.conf`, `storage.conf`, `webapp.conf`, `webserver.conf`.

## Build & Install

```bash
cargo build --release -p bluemap
```

Copy `target/release/bluemap.dll` (or `libbluemap.so` / `libbluemap.dylib`) and `plugins/bluemap/plugin.toml` into your Soulshale server's `plugins/BlueMap/` directory, then restart or load the plugin.

# Architecture Overview / Tổng quan kiến trúc

## English

### 1. Zero-JVM Native Rust Model
Every plugin in this workspace compiles to a native shared library (`cdylib`: `.dll` on Windows, `.so` on Linux, `.dylib` on macOS) loaded directly by the [Soulshale](https://github.com/hthoene/soulshale) server via its versioned C ABI (`soulshale-abi`, ABI 1.3).

### 2. Workspace Layout
- `crates/abi-support` — Shared FFI safety wrappers (`catch_unwind`, `Str`/`StrBuf`), versioned `#[repr(C)]` service table helpers, `OpenMenuTracker`, `permcore.meta.v1` permission metadata registration, and zero-dependency `I18n` catalog loader.
- `crates/corelib-api` — Shared formatting, color/MiniMessage parsing, and chest GUI helper types used across plugins.
- `plugins/*` — **55** independent native Rust community plugins.

### 3. Cross-Plugin C-ABI Services
Plugins communicate directly through Soulshale's service registry (`soulshale.lifecycle::{provide_service, withdraw_service, find_service}`) using `#[repr(C)]` vtables with versioned headers:

| Service ID | Provider | Typical Consumers |
| :--- | :--- | :--- |
| `corelib.v1` | `corelib` | Shared utility consumers |
| `permcore.v1` / `permcore.meta.v1` | `permcore` | All plugins registering permission metadata |
| `placeholderhub.v1` | `placeholderhub` | `tablistpro` (incl. merged nametags), `menucraft`, `adminsuite`, `scriptcore` |
| `pointledger.v1` | `pointledger` | `shopgui`, `chattags`, `econgui` |
| `noteblocklib.v1` | `noteblocklib` | `jukeboxui` |
| `wildrtp.v1` | `wildrtp` | `wildrtp-addons` |
| `regionedit.v1` | `regionedit` | Selection/schematic consumers |
| `stealthfilter.v1` | `stealthfilter` | Visibility-aware UI/chat plugins |
| `rpgskills.v1` | `rpgskills` | `rpgskills-gui`, `mcmmo-stats` |
| `mcmmostats.v1` | `mcmmo-stats` | `rpgskills-gui`, HUDs |
| `blockaudit.v1` | `blockaudit` | Moderation/inspection plugins |

### 4. Built-in Scripting (`scriptcore`)
`scriptcore` embeds a sandboxed [Rhai](https://rhai.rs/) scripting engine with hot-reload support, replacing Java Skript and its addon ecosystem without needing a JVM.

### 5. Companion Engine Fork (`zwUvUwz/soulshale`)
This plugin suite targets Soulshale `v0.1.0-beta.44+mc26.4.1` (Rust SDK `2.3.0`, C ABI 1.x). For servers generating large amounts of terrain, the companion public fork [`zwUvUwz/soulshale`](https://github.com/zwUvUwz/soulshale) (branch `fork/worldgen-opt`, HEAD `8175297a5b490ed6c7f2df6225614f4e9406dedd`) provides bit-exact SIMD and caching optimizations for `soulshale-worldgen`:
- **`-41.8%`** `terrain_noise_surface` CPU time
- **`+11–22%`** multithreaded (16 threads) median chunk generation throughput
- **`~19.2×`** faster than Vanilla Java 26.4.1

---

## Tiếng Việt

### 1. Mô hình Pure Rust — Không JVM
Toàn bộ plugin trong workspace đều biên dịch ra thư viện động native (`cdylib`: `.dll` trên Windows, `.so` trên Linux, `.dylib` trên macOS) và được máy chủ [Soulshale](https://github.com/hthoene/soulshale) nạp trực tiếp qua C ABI có đánh phiên bản (`soulshale-abi`, ABI 1.3).

### 2. Cấu trúc Workspace
- `crates/abi-support` — Tiện ích an toàn FFI (`catch_unwind`, `Str`/`StrBuf`), helper bảng dịch vụ `#[repr(C)]`, `OpenMenuTracker`, đăng ký metadata phân quyền `permcore.meta.v1`, và loader `I18n` không dependency ngoài.
- `crates/corelib-api` — Tiện ích định dạng, màu sắc/MiniMessage và GUI dùng chung.
- `plugins/*` — **55** plugin cộng đồng native Rust độc lập.

### 3. Dịch vụ C-ABI liên plugin
Các plugin trao đổi trực tiếp qua service registry của Soulshale (`soulshale.lifecycle::{provide_service, withdraw_service, find_service}`) bằng vtable `#[repr(C)]` có header phiên bản (`corelib.v1`, `permcore.v1`, `permcore.meta.v1`, `placeholderhub.v1`, `pointledger.v1`, `noteblocklib.v1`, `wildrtp.v1`, `regionedit.v1`, `stealthfilter.v1`, `rpgskills.v1`, `mcmmostats.v1`, `blockaudit.v1`).

### 4. Engine Fork đồng hành (`zwUvUwz/soulshale`)
Bộ plugin này chạy trên Soulshale `v0.1.0-beta.44+mc26.4.1` (Rust SDK `2.3.0`, C ABI 1.x). Với máy chủ cần tối ưu tốc độ sinh địa hình, fork công khai [`zwUvUwz/soulshale`](https://github.com/zwUvUwz/soulshale) (nhánh `fork/worldgen-opt`, HEAD `8175297a5b490ed6c7f2df6225614f4e9406dedd`) cung cấp các tối ưu SIMD & cache bit-exact cho `soulshale-worldgen`:
- **`-41.8%`** thời gian CPU `terrain_noise_surface`
- **`+11–22%`** tốc độ trung vị đa luồng 16 thread
- **`~19.2×`** nhanh hơn Vanilla Java 26.4.1

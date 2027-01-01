# soulshale-plugins

> **56 native Rust community plugins for the [Soulshale](https://github.com/hthoene/soulshale) Minecraft server — Zero JVM, pure native `cdylib` plugins over C ABI 1.3.**
>
> **56 plugin cộng đồng thuần Rust cho máy chủ Minecraft [Soulshale](https://github.com/hthoene/soulshale) — Không JVM, biên dịch trực tiếp thành thư viện native `cdylib` qua C ABI 1.3.**

[English](#english) · [Tiếng Việt](#tiếng-việt) · [Plugins (56)](#plugin-catalog--danh-mục-56-plugin) · [Architecture](docs/ARCHITECTURE.md) · [i18n Guide](docs/PLUGIN_I18N_GUIDE.md)

---

## English

### Overview

`soulshale-plugins` is an open-source workspace of **56** native Rust plugins and **3** shared crates targeting **[Soulshale](https://github.com/hthoene/soulshale) `v0.1.0-beta.44+mc26.4.1`**. Every plugin compiles directly to a native shared library (`.dll` / `.so` / `.dylib`) loaded by Soulshale's versioned C ABI (`soulshale-abi`, ABI 1.3), with **zero JVM overhead**.

Key highlights:
- **Zero-JVM Architecture:** All gameplay logic, YAML/SQLite storage, chest GUIs, web editors (`permcore`), interactive web maps (`bluemap`), Discord bridge (`discordsrv`), and Rhai scripting (`scriptcore`) run in native Rust.
- **Modular C-ABI Services:** Shared cross-plugin contracts (`corelib.v1`, `permcore.v1`, `permcore.meta.v1`, `placeholderhub.v1`, `pointledger.v1`, `noteblocklib.v1`, `wildrtp.v1`, `regionedit.v1`, `stealthfilter.v1`, `rpgskills.v1`, `mcmmostats.v1`, `blockaudit.v1`) via `crates/abi-support`, `crates/mythic-abi`, `crates/mythic-abi`.
- **Drop-in Data Compatibility:** Reads standard YAML/JSON/SQLite schemas via `soulshale_plugin::data_dir()` (with optional sibling folder compatibility such as `../LuckPerms/`, `../CoreProtect/`, `../DeluxeMenus/`, `../EconomyShopGUI-Premium/`, `../WorldEdit/`, etc.).
- **Hot-Reloadable i18n:** 26 of 56 plugins currently ship embedded `lang/en.yml` + `lang/vi.yml` catalogs powered by `abi_support::i18n::I18n` (zero extra deps, reload without rebuilding). See [docs/PLUGIN_I18N_GUIDE.md](docs/PLUGIN_I18N_GUIDE.md).

### Companion Engine Fork (`zwUvUwz/soulshale`)

This workspace pins SDK dependencies directly to upstream tag `hthoene/soulshale` `v0.1.0-beta.44+mc26.4.1` (Rust SDK `2.3.0`, C ABI 1.x).

For servers generating heavy terrain, we also publish a public performance fork of Soulshale:
- **Repo & Branch:** [`zwUvUwz/soulshale`](https://github.com/zwUvUwz/soulshale) (`fork/worldgen-opt`, HEAD `8175297a5b490ed6c7f2df6225614f4e9406dedd`, merged with `v0.1.0-beta.44+mc26.4.1`)
- **Verified Worldgen Benchmarks (bit-exact vs upstream `v0.1.0-beta.39+mc26.4.1`):**
  - **`-41.8%`** `terrain_noise_surface` CPU time
  - **`+11–22%`** multithreaded (16 threads) median chunk generation throughput
  - **`~19.2×`** faster than Vanilla Java 26.4.1

### Requirements

- **Rust toolchain** supporting `edition = "2024"` / `rust-version = "1.99"` (as required by upstream Soulshale `v0.1.0-beta.44+mc26.4.1`)
- **Soulshale server** `v0.1.0-beta.44+mc26.4.1` (ABI 1.3) — upstream [`hthoene/soulshale`](https://github.com/hthoene/soulshale) or optimized fork [`zwUvUwz/soulshale`](https://github.com/zwUvUwz/soulshale)
- **Git** (Cargo fetches `soulshale-abi`, `soulshale-keys`, and `soulshale-plugin` from GitHub automatically)

### Build & Install

#### Build all 56 plugins
```bash
cargo build --workspace --release
```

#### Build a single plugin
```bash
cargo build -p chunkforge --release
```

#### Using the helper scripts
**Windows (PowerShell):**
```powershell
.\scripts\build_all.ps1
.\scripts\build_all.ps1 -Plugins chunkforge,permcore -TargetDir "C:\path\to\soulshale\plugins"
```

**Linux / macOS (Bash):**
```bash
./scripts/build_all.sh
./scripts/build_all.sh --target /path/to/soulshale/plugins chunkforge permcore
```

#### Manual install
For each plugin `<name>`, copy only `plugin.toml` and the compiled shared library (hyphens become underscores in library filenames):
- Windows: `target/release/<lib>.dll` -> `<server>/plugins/<name>/<lib>.dll`
- Linux: `target/release/lib<lib>.so` -> `<server>/plugins/<name>/lib<lib>.so`
- macOS: `target/release/lib<lib>.dylib` -> `<server>/plugins/<name>/lib<lib>.dylib`
- Manifest: `plugins/<name>/plugin.toml` -> `<server>/plugins/<name>/plugin.toml`

> Existing YAML configs, `lang/*.yml` translations, and SQLite databases are preserved across upgrades.

### Architecture

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the workspace layout and C-ABI service table.

---

## Tiếng Việt

### Giới thiệu

`soulshale-plugins` là workspace mã nguồn mở gồm **55** plugin Rust native và **2** crate dùng chung dành cho máy chủ **[Soulshale](https://github.com/hthoene/soulshale) `v0.1.0-beta.44+mc26.4.1`**. Mỗi plugin biên dịch trực tiếp thành thư viện động native (`.dll` / `.so` / `.dylib`) nạp qua C ABI 1.3 (`soulshale-abi`), **không cần JVM**.

Điểm nổi bật:
- **Thuần Rust — 0 JVM:** Từ kinh tế, phân quyền kèm web editor (`permcore`), bản đồ web (`bluemap`), cầu nối Discord (`discordsrv`), hệ thống kỹ năng RPG (`rpgskills`, `mcmmo-stats`), đến engine script Rhai hot-reload (`scriptcore`) đều chạy native Rust.
- **Kết nối liên plugin qua C-ABI:** Các service versioned `#[repr(C)]` qua `crates/abi-support`, `crates/mythic-abi`, `crates/mythic-abi` giúp tách rời phụ thuộc và an toàn bộ nhớ.
- **Đa ngôn ngữ (i18n):** 26/56 plugin đã tích hợp sẵn `lang/en.yml` + `lang/vi.yml` dùng `abi_support::i18n::I18n` (hot-reload không cần build lại). Xem [docs/PLUGIN_I18N_GUIDE.md](docs/PLUGIN_I18N_GUIDE.md).
- **Engine Fork đồng hành:** [`zwUvUwz/soulshale`](https://github.com/zwUvUwz/soulshale) nhánh `fork/worldgen-opt` (HEAD `8175297a5b490ed6c7f2df6225614f4e9406dedd`, đã merge `v0.1.0-beta.44+mc26.4.1`) tối ưu bit-exact `soulshale-worldgen`: **`-41.8%`** `terrain_noise_surface`, **`+11–22%`** tốc độ trung vị đa luồng 16 thread, **`~19.2×`** nhanh hơn Vanilla Java 26.4.1.

### Cài đặt & Build

```bash
# Build toàn bộ 56 plugin
cargo build --workspace --release

# Build riêng 1 plugin
cargo build -p permcore --release
```

Hoặc dùng script đi kèm (`scripts/build_all.ps1` trên Windows, `scripts/build_all.sh` trên Linux/macOS) để build và copy cặp `{plugin.toml, <lib>.dll/.so/.dylib}` vào thư mục `plugins/` mà không ghi đè config hay database cũ.

---

## Plugin Catalog / Danh mục 56 Plugin

> **i18n legend:** `EN+VI` = embedded `lang/en.yml` + `lang/vi.yml` via `abi_support::i18n::I18n`; `—` = built-in strings / YAML messages.

| # | Plugin | Purpose (EN / VI) | Main Commands | i18n |
| :-: | :--- | :--- | :--- | :-: |
| 1 | [`adminsuite`](plugins/adminsuite/README.md) | Unified admin, essentials & player warps / Quản trị tổng hợp, essentials & player warps | `/users`, `/inventories`, `/playtime`, `/pw` | — |
| 2 | [`anvilcolor`](plugins/anvilcolor/README.md) | Anvil item name colors & formatting / Đổi màu & định dạng tên vật phẩm trong đe | `/anvilcolors`, `/anvilcolor` | EN+VI |
| 3 | [`authgate`](plugins/authgate/README.md) | Offline-mode auth with hashed passwords & sessions / Đăng nhập offline-mode, mã hóa mật khẩu | `/login`, `/register`, `/changepassword`, `/accounts` | — |
| 4 | [`backpacks`](plugins/backpacks/README.md) | Multi-tier backpacks with SQLite WAL & anti-dupe lock / Balo đa cấp chống dupe | `/bp`, `/backpack`, `/backpacks` | EN+VI |
| 5 | [`blastheal`](plugins/blastheal/README.md) | Explosion interception & bottom-up block regen / Hồi phục block bị nổ từ dưới lên | `/bh`, `/blastheal` | EN+VI |
| 6 | [`blockaudit`](plugins/blockaudit/README.md) | Block, container, chat & command audit/rollback / Kiểm toán & rollback block/rương | `/ba`, `/blockaudit` | EN+VI |
| 7 | [`bluemap`](plugins/bluemap/README.md) | Embedded HTTP/WS web map with live players & markers / Bản đồ web trực tiếp | `/bm`, `/bluemap` | EN+VI |
| 8 | [`chatcolor`](plugins/chatcolor/README.md) | Chat message colors & selector GUI / Đổi màu chữ chat & GUI | `/cc`, `/chatcolor`, `/chatcolors` | — |
| 9 | [`chattags`](plugins/chattags/README.md) | Chat tags, GUI selector & economy shop / Tag chat & cửa hàng tag | `/ct`, `/chattags`, `/tags`, `/tag` | EN+VI |
| 10 | [`chestsort`](plugins/chestsort/README.md) | Automatic inventory & container sorting / Tự động sắp xếp rương & túi đồ | `/sort`, `/chestsort`, `/invsort` | EN+VI |
| 11 | [`chunkforge`](plugins/chunkforge/README.md) | Multithreaded chunk pre-generation & trim / Pre-gen & trim chunk đa luồng | `/cf`, `/chunkforge` | EN+VI |
| 12 | [`claimcore`](plugins/claimcore/README.md) | Land-claim protection with 3D/shaped claims, Flag GUI Studio, BlueMap & migration / Bảo vệ đất 3D, GUI flag & BlueMap | `/claim`, `/claims`, `/trust`, `/claimflag`, `/claimadmin` | EN+VI |
| 13 | [`corelib`](plugins/corelib/README.md) | Core utility library & `corelib.v1` service / Thư viện lõi dùng chung | `/corelib`, `/cmil` | — |
| 14 | [`customfishing`](plugins/customfishing/README.md) | Custom fishing BossBar minigame, seasonal loot, competitions & journal / Câu cá tùy chỉnh, mùa vụ & thi đấu | `/fish`, `/customfishing`, `/cfish` | EN+VI |
| 15 | [`discordsrv`](plugins/discordsrv/README.md) | Discord Gateway/REST bridge, chat/console relay & account linking / Cầu nối Discord | `/dsrv`, `/discordsrv`, `/discord`, `/link`, `/unlink` | — |
| 16 | [`dropeditor`](plugins/dropeditor/README.md) | Custom mob & block drop tables / Tùy chỉnh vật phẩm rơi | `/de`, `/dropeditor`, `/drops` | — |
| 17 | [`econgui`](plugins/econgui/README.md) | Economy chest GUI, top balances & history / Giao diện quản lý kinh tế & BXH | `/econgui`, `/eg`, `/egui`, `/ecogui` | — |
| 18 | [`fastleaf`](plugins/fastleaf/README.md) | Accelerated leaf decay / Rụng lá cây nhanh | `/fl`, `/fastleaf` | EN+VI |
| 19 | [`glowfx`](plugins/glowfx/README.md) | Multi-color player glow effects (zero packetevents) / Hiệu ứng phát sáng | `/gfx`, `/glowfx`, `/glow` | EN+VI |
| 20 | [`invrestore`](plugins/invrestore/README.md) | SQLite WAL inventory backups & restore GUIs / Sao lưu & khôi phục túi đồ | `/ir`, `/invrestore`, `/restoreinv` | — |
| 21 | [`jukeboxui`](plugins/jukeboxui/README.md) | `.nbs` music player GUI & favorites / Trình phát nhạc `.nbs` kèm GUI | `/jui`, `/jukeboxui`, `/music` | — |
| 22 | [`mcmmo-stats`](plugins/mcmmo-stats/README.md) | RPG stat allocation, hybrid passive scaling & milestones (`mcmmostats.v1`, `%mcmmostats_*%`) / Cộng điểm chỉ số RPG & passive | `/mcmmostats`, `/mstats`, `/rpgstats` | — |
| 23 | [`menucraft`](plugins/menucraft/README.md) | YAML chest menu builder / Trình tạo menu GUI bằng YAML | `/mc`, `/menucraft`, `/menus` | EN+VI |
| 24 | [`mobcoins`](plugins/mobcoins/README.md) | Physical coin drops from mobs/mining / Rớt xu vật lý khi giết mob | `/mcoins`, `/mobcoins`, `/coin`, `/withdraw` | — |
| 25 | [`mobpickup`](plugins/mobpickup/README.md) | Pick up & release mobs as items / Bắt mob thành vật phẩm mang đi | `/clickmobs` | — |
| 26 | [`mobstats`](plugins/mobstats/README.md) | Configurable mob attribute multipliers / Nhân chỉ số máu/sát thương mob | `/cma`, `/custommobattributes` | — |
| 27 | [`morphdisguise`](plugins/morphdisguise/README.md) | Mob & entity disguises (zero packetevents) / Hóa trang mob/entity | `/disguise`, `/undisguise`, `/d`, `/u` | — |
| 28 | [`motdping`](plugins/motdping/README.md) | Server list MOTD (MiniMessage) & favicon / MOTD & favicon khi ping server | `/mp`, `/motdping`, `/motd` | EN+VI |
| 29 | [`noteblocklib`](plugins/noteblocklib/README.md) | NBS v0–v5 decoder & tick-accurate playback (`noteblocklib.v1`) / Giải mã & phát nhạc NBS | `/nbl`, `/noteblocklib`, `/nbs` | EN+VI |
| 30 | [`permcore`](plugins/permcore/README.md) | Permissions, groups, tracks & self-hosted web editor (`permcore.v1`) / Phân quyền kèm web editor | `/lp`, `/luckperms`, `/perm`, `/perms` | EN+VI |
| 31 | [`placeholderhub`](plugins/placeholderhub/README.md) | Placeholder engine + 25 built-in expansions (`placeholderhub.v1`) / Engine placeholder | `/ph`, `/placeholderhub`, `/papi` | EN+VI |
| 32 | [`playtime`](plugins/playtime/README.md) | Playtime tracking, streaks, rewards & leaderboards / Theo dõi thời gian chơi & thưởng | `/playtime`, `/pt`, `/onlinetime` | — |
| 33 | [`pointledger`](plugins/pointledger/README.md) | Points currency with SQLite WAL (`pointledger.v1`) / Tiền tệ điểm (Points) | `/pl`, `/pointledger` | — |
| 34 | [`pvpcontrol`](plugins/pvpcontrol/README.md) | PvP toggle, combat tagging & anti-combatlog / Bật/tắt PvP & combat tag | `/pm`, `/pvpmanager`, `/pvpoverride`, `/pvplist` | — |
| 35 | [`radarnav`](plugins/radarnav/README.md) | 360° BossBar/ActionBar compass, ore/player radar & fuel shop / La bàn radar 360° | `/rn`, `/radarnav`, `/radar`, `/rd` | — |
| 36 | [`regionedit`](plugins/regionedit/README.md) | Cuboid selections, patterns, masks, undo/redo & Sponge `.schem` (`regionedit.v1`) / Chỉnh sửa vùng & schematic | `//set`, `//replace`, `//copy`, `//paste`, `//schem` | EN+VI |
| 37 | [`rpgskills`](plugins/rpgskills/README.md) | RPG skills, XP, abilities & party engine (`rpgskills.v1`) / Hệ thống kỹ năng RPG | `/mcability`, `/mining`, `/woodcutting`, ... | EN+VI |
| 38 | [`rpgskills-gui`](plugins/rpgskills-gui/README.md) | Chest GUIs & leaderboards for `rpgskills` / Giao diện GUI cho `rpgskills` | `/rpggui`, `/rpgskillsgui`, `/skills`, `/skillgui` | — |
| 39 | [`safetrade`](plugins/safetrade/README.md) | Atomic anti-dupe player-to-player trading / Giao dịch giữa 2 người chơi chống dupe | `/trade`, `/tradeadmin`, `/st`, `/safetrade` | — |
| 40 | [`scriptcore`](plugins/scriptcore/README.md) | Sandboxed hot-reloadable Rhai scripting engine / Engine script Rhai sandbox hot-reload | `/scriptcore`, `/sc`, `/rs` | EN+VI |
| 41 | [`shopgui`](plugins/shopgui/README.md) | Dynamic-pricing shop GUI, stock & sell limits / Cửa hàng GUI giá động & giới hạn | `/shop`, `/market`, `/sellgui`, `/sellall`, `/sg` | — |
| 42 | [`shulkerview`](plugins/shulkerview/README.md) | Open shulker boxes from hand with anti-dupe guards / Mở Shulker trên tay chống dupe | `/sv`, `/shulkerview`, `/shulker` | — |
| 43 | [`sitpose`](plugins/sitpose/README.md) | Sit, lay, bellyflop, spin & crawl / Ngồi, nằm, bò, xoay người | `/sit`, `/lay`, `/bellyflop`, `/spin`, `/crawl` | — |
| 44 | [`skinbridge`](plugins/skinbridge/README.md) | Skin fetching, caching, `/skins` GUI & `/skull` / Tải, cache, GUI `/skins` & `/skull` | `/skin`, `/skins`, `/skull`, `/skinbridge` | — |
| 45 | [`statboard`](plugins/statboard/README.md) | Player statistics, detail views, GUI & leaderboards / Thống kê người chơi & BXH | `/stb`, `/statboard`, `/stats` | EN+VI |
| 46 | [`stealthfilter`](plugins/stealthfilter/README.md) | Asymmetric player stealth & packet filtering (`stealthfilter.v1`) / Ẩn người chơi bất đối xứng | `/hide`, `/show`, `/blind`, `/unblind`, `/hidelist` | EN+VI |
| 47 | [`stopdroproll`](plugins/stopdroproll/README.md) | Extinguish fire by sneaking/rolling / Dập lửa khi đang cháy bằng ngồi/lăn | `/sdr`, `/stopdroproll` | EN+VI |
| 48 | [`tablistpro`](plugins/tablistpro/README.md) | Tablist, scoreboard, bossbar, team sorting & multi-line text-display nametags (`nametagdisplay.v1`, `%unt_*%`) / Tablist, scoreboard, bossbar & nametag nhiều dòng (gộp từ `nametagdisplay`) | `/tlp`, `/tablistpro`, `/tab`, `/sb`, `/ntd`, `/nametagdisplay`, `/nametag` | EN+VI |
| 49 | [`treefeller`](plugins/treefeller/README.md) | Smart whole-tree felling with replant & cooldowns / Chặt cây nguyên thân thông minh | `/treefeller`, `/tf` | EN+VI |
| 50 | [`vaultcore`](plugins/vaultcore/README.md) | Central economy service provider / Hệ thống kinh tế trung tâm | `/balance`, `/eco`, `/vaultop` | — |
| 51 | [`veinminer`](plugins/veinminer/README.md) | Vein-mining for configured ores & tools / Đào cả mạch quặng | `/veinminer`, `/vm` | EN+VI |
| 52 | [`villagerrestock`](plugins/villagerrestock/README.md) | Instant villager trade restocking / Dân làng hồi giao dịch tức thì | `/vr`, `/villagerrestock` | — |
| 53 | [`wildrtp`](plugins/wildrtp/README.md) | Safe random teleportation (`wildrtp.v1`) / Dịch chuyển ngẫu nhiên an toàn | `/wrtp`, `/wildrtp`, `/rtp`, `/wild` | — |
| 54 | [`wildrtp-addons`](plugins/wildrtp-addons/README.md) | Portals, effects & history addons for `wildrtp` / Addon cổng & hiệu ứng cho `wildrtp` | `/wrtpa`, `/wildrtpaddons`, `/rtpa` | — |
| 55 | [`worldmgr`](plugins/worldmgr/README.md) | Multi-world & portal manager / Quản lý đa thế giới & cổng dịch chuyển | `/mw`, `/myworlds`, `/world`, `/tpp` | — |
| 56 | [`xpclumps`](plugins/xpclumps/README.md) | XP orb merging to reduce entity lag / Gom cầu kinh nghiệm XP chống lag | `/xpc`, `/xpclumps` | EN+VI |

---

## Contributing & Disclaimer / Đóng góp & Lưu ý

- All plugins are independent native Rust re-implementations compatible with standard community configuration schemas; this project is not affiliated with Mojang, Microsoft, or upstream third-party plugin authors.
- Pull requests, bug reports, and new `lang/<code>.yml` translations are welcome!

## License / Giấy phép

Dual-licensed under either **MIT** or **Apache-2.0**, at your option. See [LICENSE](LICENSE).

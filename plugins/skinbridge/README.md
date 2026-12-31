# SkinBridge

Native Rust skin management plugin for **Soulshale** (`api = "1.3"`, concurrent, SQLite WAL).

> **Note:** SkinBridge is an independent clean-room Rust implementation. It fetches textures exclusively from public APIs (Mojang, optional Ely.by, and MineSkin v2) and includes an optional importer for migrating existing flat-file skin caches. It is not affiliated with or endorsed by SkinsRestorer.

## Features

- Live player skin updates using Soulshale's native `set_profile` + `refresh` (plus automatic reapply after resource pack events).
- Non-blocking async fetcher on a dedicated Tokio runtime for **Mojang**, **Ely.by** (optional), and **MineSkin v2** direct image URLs.
- Paginated 54-slot **`/skins`** Chest GUI displaying real cached Mojang/MineSkin textures on every player head.
- **`/skull`** command to give signed `minecraft:player_head` stacks (`1..=64`).
- SQLite WAL persistence (`plugins/skinbridge/skinbridge.db`) with TTL caching, `/skin undo` history, cooldowns, and optional legacy flat-file migration (`/skinbridge import`).
- `%skinbridge_*%` placeholder namespace and `skinbridge.v1` C-ABI service table.

## Commands

### Player
| Command | Permission | Description |
| :--- | :--- | :--- |
| `/skin <name>` | `skinbridge.command.set` | Set your skin by Minecraft username |
| `/skin set <name> [classic\|slim]` | `skinbridge.command.set` | Set your skin with optional arm model |
| `/skin url <url> [classic\|slim]` | `skinbridge.command.set.url` | Upload and apply a direct PNG skin URL via MineSkin v2 |
| `/skin clear` | `skinbridge.command.clear` | Reset your skin back to default |
| `/skin update` | `skinbridge.command.update` | Force refresh your current skin |
| `/skin search <query>` | `skinbridge.command.search` | Search cached/recommended skins |
| `/skin random` | `skinbridge.command.random` | Apply a random recommended skin |
| `/skin undo` | `skinbridge.command.undo` | Revert to your previous skin |
| `/skins [query]` | `skinbridge.command.gui` | Open the paginated visual skins selection GUI |
| `/skull [name\|url] [amount]` | `skinbridge.command.skull` (`.other` for other targets) | Give yourself `1..=64` textured player head(s) |

### Admin
| Command | Permission | Description |
| :--- | :--- | :--- |
| `/skinbridge reload` | `skinbridge.admincommand.reload` | Reload `config.yml` and recommendations |
| `/skinbridge status` | `skinbridge.admincommand.status` | Show plugin, storage, and API status |
| `/skinbridge set <player> <skin\|url> [classic\|slim]` | `skinbridge.admincommand.set` | Assign a skin to a player |
| `/skinbridge clear <player>` | `skinbridge.admincommand.clear` | Clear a player's assigned skin |
| `/skinbridge drop <type> <name>` | `skinbridge.admincommand.drop` | Drop cached skin(s) or `playerdata` |
| `/skinbridge purgeolddata <days>` | `skinbridge.admincommand.purgeolddata` | Purge stale cache records and expired cooldowns |
| `/skinbridge applyskin <player>` | `skinbridge.admincommand.applyskin` | Reapply a player's skin |
| `/skinbridge applyskinall` | `skinbridge.admincommand.applyskinall` | Reapply skins for all online players |
| `/skinbridge props <player>` | `skinbridge.admincommand.props` | Inspect decoded texture ID/URL and signing status |
| `/skinbridge import` | `skinbridge.admincommand.import` | Import optional legacy flat-file data from `../SkinsRestorer` |

## Placeholders (`placeholderhub`)

All placeholders live under `%skinbridge_*%`:
- `%skinbridge_skin_name_or_none%`
- `%skinbridge_skin_name_or_player_name%`
- `%skinbridge_texture_id%` / `%skinbridge_texture_id_or_steve%` / `%skinbridge_texture_id_or_alex%`
- `%skinbridge_texture_url%`

## Configuration

Place your YAML configuration at `plugins/skinbridge/config.yml` (optional MineSkin API key, cooldowns, TTLs, URL allowlist, disabled skins, `disable_skin_command`, `disable_gui_command`, `disable_skull_command`, and `enable_sr_placeholder_alias: false`).

## Third-Party APIs & Rate Limits

- Mojang Profile & Session APIs (`api.mojang.com`, `sessionserver.mojang.com`)
- Ely.by API (`skinsystem.ely.by`, disabled by default)
- MineSkin v2 API (`api.mineskin.org/v2/*`, supply your own API key for higher limits)

## License

Dual-licensed under **MIT** OR **Apache-2.0**.

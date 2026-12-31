# WildRtp — Plugin Dịch Chuyển Ngẫu Nhiên Hợp Nhất (All-in-One) cho Soulshale

**`wildrtp`** là plugin Rust gốc (`API 1.3`, `threading = "concurrent"`, `sleep-safe = true`) thay thế 1:1 trọn bộ **`BetterRTP 3.6.13` + `BetterRTPAddons 1.8.10`** trong **một DLL duy nhất** — không cần cài rời addon, không cần `ProtocolLib`, và **loại bỏ hoàn toàn lỗi con trỏ treo C-ABI khi hot-reload**.

> **Tương thích ngược dữ liệu gốc:** `wildrtp` đọc trực tiếp cấu hình YAML và cơ sở dữ liệu SQLite WAL từ thư mục anh em `../BetterRTP/` và `../BetterRTPAddons/` (tự fallback về thư mục dữ liệu riêng `plugins/wildrtp/` nếu không có).

---

## Mục lục

1. [Tổng quan & Điểm nổi bật](#1-tổng-quan--điểm-nổi-bật)
2. [Hệ thống Addon tích hợp sẵn](#2-hệ-thống-addon-tích-hợp-sẵn)
3. [Giao diện GUI `/rtp gui` (54 slot)](#3-giao-diện-gui-rtp-gui-54-slot)
4. [Danh sách lệnh](#4-danh-sách-lệnh)
5. [Hệ thống quyền (Permissions)](#5-hệ-thống-quyền-permissions)
6. [Placeholders (`%betterrtp_*%`)](#6-placeholders-betterrtp_)
7. [Cấu hình & Cấu trúc dữ liệu](#7-cấu-hình--cấu-trúc-dữ-liệu)
8. [Bảo mật, Hiệu năng & Tương thích](#8-bảo-mật-hiệu-năng--tương-thích)
9. [Tích hợp dịch vụ (`wildrtp.v1`)](#9-tích-hợp-dịch-vụ-wildrtpv1)
10. [Khắc phục sự cố nhanh](#10-khắc-phục-sự-cố-nhanh)

---

## 1. Tổng quan & Điểm nổi bật

### Chức năng cốt lõi (tương đương BetterRTP)
- **Tìm điểm an toàn theo hình học:** Hỗ trợ `square` và `circle` (vành khuyên từ `min_radius` đến `max_radius`), tự động giới hạn theo **WorldBorder** trực tiếp trên thế giới.
- **Quét địa hình thông minh theo chiều thế giới:**
  - **Overworld / End:** Quét từ trên xuống tìm mặt đất rắn an toàn kèm 2 block không khí trống phía trên.
  - **Nether:** Quét khoang rỗng bên dưới trần bedrock (`y <= 125`), **không bao giờ** thả người chơi lên nóc Nether.
- **Lọc khối nguy hiểm & Blacklist:** Kết hợp `BlacklistedBlocks` trong `config.yml` (hỗ trợ cả tên cũ lẫn ID 1.21) cùng bộ lọc an toàn mặc định: `water`, `lava`, `fire`, `soul_fire`, `magma_block`, `powder_snow`, `sweet_berry_bush`, `wither_rose`, `cactus`, `campfire`, `soul_campfire`, `pointed_dripstone`, `cobweb`, `kelp`, `seagrass`, `bubble_column`.
- **Hàng đợi điểm an toàn thông minh (`Queue`):**
  - Tự nạp bù nền mỗi 15 giây theo **tỷ lệ người chơi online trong từng thế giới** (`4 + số_người × 2`, trần `24` điểm/thế giới).
  - Lưu kèm cột `biome` trong bảng `Queue` (tự động migrate tương thích file `database.db` cũ) để lấy nhanh đúng điểm theo biome yêu cầu.
- **Warmup, Cooldown & Economy:**
  - Đếm ngược chờ dịch chuyển (hủy khi di chuyển vượt ngưỡng hoặc bị tấn công).
  - Cooldown toàn cục hoặc theo từng thế giới + giới hạn lượt (`lock_after`).
  - Trừ phí qua `vaultcore` (`Economy`), tự **hoàn tiền** nếu `move_to` thất bại; hỗ trợ tiêu hao độ đói (`hunger`).
- **Hiệu ứng sau RTP:** Title/subtitle, âm thanh, particle (`explode` / `scan` / `teleport`), potion effects, thời gian bất tử tạm thời (`invincible`), bảng hiệu (Signs) và tự động RTP khi lần đầu vào / hồi sinh (`rtp_on_first_join`, `rtp_on_death`).

---

## 2. Hệ thống Addon tích hợp sẵn

Tất cả các addon trước đây ở `wildrtp-addons` giờ chạy **trực tiếp trong cùng tiến trình** (`src/addons/`) — không có độ trễ IPC, không còn watchdog retry:

| Addon | Mô tả chức năng |
| --- | --- |
| **Portals** | Tạo cổng vùng AABB (`loc1` → `loc2`) lưu trong `addon_portals.db`. Hỗ trợ chọn thế giới đích hoặc RTP tại thế giới hiện tại, chống spam debounce (`trigger_cooldown_ms`), **hiển thị viền particle `end_rod`** (tối đa 48 điểm) khi chọn đủ 2 góc/tạo cổng, và **chặn đi qua cổng khi đang bị PvP combat-tag** (`%pvpcontrol_in_combat%` / `%pvpmanager_in_combat%`). |
| **Flashback** | Ghi lại vị trí cũ trước khi RTP. Tự động gửi **ActionBar đếm ngược trực tiếp** (`⏱ Flashback: MM:SS \| /rtp back`), bắn cảnh báo theo mốc trong `config.yml`, tự đưa về khi hết giờ; người chơi có thể về sớm bằng `/rtp back` (hoặc `/rtpa flashback`) hoặc hủy bằng `/rtp back cancel`. |
| **Party RTP** | Lập nhóm bạn đi thám hiểm cùng nhau (`/rtp party`). Khi chủ nhóm RTP (bằng lệnh, GUI, Portal hoặc MagicStick), toàn bộ thành viên được **rải an toàn xung quanh ±2..3 block** quanh điểm đáp của chủ nhóm (tìm lại `Y` an toàn bằng `find_nearby_safe_y`). Lời mời tự hết hạn sau 60 giây; tự dọn/giải tán khi thoát game. |
| **MagicStick** | Gậy phép RTP gắn thẻ PersistentDataContainer (`wildrtp-addons:magic_stick`) chống giả mạo, không cần ProtocolLib. Hỗ trợ tặng người chơi mới vào lần đầu (`give_first_join`) hoặc qua `/rtpa magicstick`. **An toàn:** khi `take: true`, gậy **chỉ bị trừ sau khi dịch chuyển thành công** — hủy warmup/di chuyển/lỗi tìm điểm không làm mất gậy. |
| **Logger** | Ghi lịch sử RTP đầy đủ vào SQLite `addon_logger.db` (schema `BRTP_Data` 1:1), file `log.txt`, và tùy chọn in ra console. Tra cứu bằng `/rtpa logger [player] [limit]`. |
| **ExtraCommands** | Thực thi các lệnh console sau khi RTP hoàn tất với placeholder `%player_name%`, `%player%`, `%uuid%`, `%world%`, `%to_world%`, `%from_world%`, `%x%`, `%y%`, `%z%`, `%from_x%`, `%from_y%`, `%from_z%`. |
| **ExtraEffects** | Hiệu ứng cổng `minecraft:portal` và âm thanh `entity.enderman.teleport` bổ sung tại điểm đáp. |
| **FirstJoin** | Tự động tặng MagicStick và/hoặc thực hiện RTP tự động cho người chơi vào server lần đầu. |

---

## 3. Giao diện GUI `/rtp gui` (54 slot)

Mở bằng **`/rtp gui`** hoặc **`/rtp menu`** (alias hoạt động trên mọi lệnh gốc: `/wild gui`, `/wrtp gui`, ...). Giao diện dùng `OpenMenuTracker` có kiểm tra `menu_type()`, `menu_flag::PLUGIN`, chặn drag và dọn session khi đóng/thoát game.

### Sơ đồ bố cục (6 hàng × 9 cột)

```text
Hàng 0: [ G ][ G ][ G ][ G ][ G ][ G ][ G ][ G ][ G ]  ← Viền kính xám (slot 0..8)
Hàng 1: [ G ][ W1][ W2][ W3][ W4][ W5][ W6][ W7][ G ]  ← Thế giới được bật (slot 10..16)
Hàng 2: [ G ][ L1][ L2][ L3][ L4][ L5][ L6][ L7][ G ]  ← Vùng locations.yml (slot 19..25)
Hàng 3: [ G ][ B1][ B2][ B3][ B4][ B5][ B6][ B7][ G ]  ← Biome phổ biến (slot 28..34)
Hàng 4: [ G ][   ][   ][ FB][   ][ PT][   ][   ][ G ]  ← Slot 39: Flashback | Slot 41: Party RTP
Hàng 5: [ G ][ G ][ G ][ G ][ X ][ G ][ G ][ G ][ G ]  ← Slot 49: Đóng menu (Barrier)
```

### Chi tiết từng khu vực
- **Hàng 1 — Thế giới (`10..=16`, tối đa 7 thế giới đang nạp & được phép RTP):**
  - Icon tự nhận diện theo tên thế giới (`grass_block` Overworld, `netherrack` Nether, `end_stone` End, `diamond_pickaxe` Tài nguyên/Farm/Mine).
  - Hiển thị trực tiếp: **Tên thế giới**, **Bán kính & hình dạng** (`square`/`circle`), **Phí dịch chuyển** (hoặc `Miễn phí`), **Trạng thái cooldown** (`Sẵn sàng` / `Chờ ...` / `Đã khóa lượt`), **Số điểm an toàn sẵn trong hàng đợi** (tự bật hiệu ứng phát sáng glint khi queue > 0).
- **Hàng 2 — Vùng đặt tên (`19..=25`, từ `locations.yml`):**
  - Icon `compass`, hiển thị thế giới, bán kính và danh sách biome giới hạn (nếu có).
- **Hàng 3 — Chọn nhanh Biome (`28..=34`):**
  - `plains` (Đồng bằng), `forest` (Rừng sồi), `cherry_grove` (Rừng anh đào), `desert` (Sa mạc), `snowy_plains` (Tuyết nguyên), `jungle` (Rừng rậm), `ocean` (Đại dương).
- **Hàng 4 — Nút ngữ cảnh động:**
  - **Slot `39` (`ender_pearl` — Flashback Quay Về):** Chỉ hiện khi người chơi đang có bộ đếm Flashback; hiển thị số giây còn lại và quay về ngay khi click.
  - **Slot `41` (`beacon` — Party RTP):** Chỉ hiện khi người chơi đang ở trong nhóm; hiển thị tổng số thành viên và click để RTP cả nhóm.
- **Slot `49` (`barrier`):** Đóng menu.

---

## 4. Danh sách lệnh

### Lệnh chính (`WildRtp`)
**Alias gốc:** `/rtp`, `/wrtp`, `/wildrtp`, `/wild`, `/betterrtp`, `/brtp`, `/randomtp`, `/wildtp`

| Lệnh | Mô tả | Quyền |
| --- | --- | --- |
| `/rtp` | Tự dịch chuyển ngẫu nhiên tại thế giới hiện tại | `wildrtp.use` |
| `/rtp gui` \| `/rtp menu` | Mở menu GUI 54 slot chọn thế giới, vùng, biome | `wildrtp.use` |
| `/rtp world <world> [biome]` | RTP sang thế giới chỉ định (tùy chọn lọc biome) | `wildrtp.world` + `wildrtp.world.<world>` |
| `/rtp biome <biome...>` | RTP tìm một hoặc nhiều biome (phân cách bằng dấu phẩy/khoảng trắng) | `wildrtp.biome` |
| `/rtp location <name>` | RTP tới vùng đã cấu hình trong `locations.yml` | `wildrtp.location` (+ quyền location nếu bật) |
| `/rtp back` | Quay về vị trí cũ trước khi RTP ngay lập tức (Flashback) | `wildrtp.addons.flashback` |
| `/rtp back cancel` | Hủy đếm ngược Flashback và ở lại vị trí hiện tại | *(mọi người chơi)* |
| `/rtp party [list]` | Xem thông tin nhóm RTP hiện tại | *(mọi người chơi)* |
| `/rtp party create` | Tạo nhóm RTP mới | *(mọi người chơi)* |
| `/rtp party invite <player>` | Mời người chơi vào nhóm (tự tạo nhóm nếu chưa có; hạn 60s) | *(chủ nhóm)* |
| `/rtp party accept` | Chấp nhận lời mời vào nhóm RTP | *(mọi người chơi)* |
| `/rtp party leave` \| `disband` | Rời nhóm (hoặc giải tán nếu là chủ nhóm) | *(mọi người chơi)* |
| `/rtp party tp [world]` | Chủ nhóm kích hoạt RTP đưa cả nhóm đi cùng | *(chủ nhóm)* + `wildrtp.use` |
| `/rtp player <target> [world] [biome]` | Ép người chơi khác RTP (bỏ qua cooldown/delay/phí) | `wildrtp.player` |
| `/rtp info [worlds\|particles\|shapes\|potion_effects]` | Xem thông tin cấu hình & hỗ trợ | `wildrtp.info` |
| `/rtp edit <...>` | Sửa nhanh cấu hình (`default`, `customworld`, `world`, `override`, `world_type`, `blacklistedblocks`) | `wildrtp.edit` |
| `/rtp test` | Chạy thử hiệu ứng title/sound/particle/potion tại chỗ | `wildrtp.test` |
| `/rtp settings` | Xem/mở thiết lập WildRtp | `wildrtp.settings` |
| `/rtp reload` | Nạp lại toàn bộ cấu hình cốt lõi + addons + portals | `wildrtp.reload` |
| `/rtp version` | Xem phiên bản plugin | `wildrtp.version` |
| `/rtp help` | Xem hướng dẫn sử dụng | `wildrtp.help` |

### Lệnh Addons tích hợp (`WildRtp Addons`)
**Alias gốc:** `/rtpa`, `/wrtpa`, `/wildrtpaddons`, `/betterrtpaddons`, `/rtpaddons`

| Lệnh | Mô tả | Quyền |
| --- | --- | --- |
| `/rtpa list` | Liệt kê trạng thái Bật/Tắt của từng addon | *(công khai)* |
| `/rtpa info` | Xem tổng quan (số portal, số bản ghi log, flashback đang chạy, thư mục config) | *(công khai)* |
| `/rtpa version` | Xem phiên bản WildRtp & trạng thái addons tích hợp | *(công khai)* |
| `/rtpa reload` | Nạp lại riêng cấu hình & portals của phần addons | `wildrtp.addons.admin` |
| `/rtpa flashback` | Quay về vị trí Flashback (tương đương `/rtp back`) | `wildrtp.addons.flashback` |
| `/rtpa logger [player] [limit]` | Tra cứu lịch sử RTP mới nhất (giới hạn `1..=50`) | `wildrtp.addons.admin` |
| `/rtpa magicstick [give] [player]` | Tự nhận hoặc tặng Magic RTP Stick cho người chơi khác | `wildrtp.addons.magicstick` / `admin` (khi tặng người khác) |
| `/rtpa portals loc1` | Đặt góc 1 cho vùng cổng RTP (tự vẽ particle khi đủ 2 góc) | `wildrtp.addons.portals` |
| `/rtpa portals loc2` | Đặt góc 2 cho vùng cổng RTP (tự vẽ particle khi đủ 2 góc) | `wildrtp.addons.portals` |
| `/rtpa portals create <name> [world]` | Tạo và lưu cổng RTP từ vùng đã chọn | `wildrtp.addons.portals` |
| `/rtpa portals remove <name>` | Xóa cổng RTP khỏi cache & SQLite | `wildrtp.addons.portals` |
| `/rtpa portals list` | Liệt kê toàn bộ cổng RTP hiện có | `wildrtp.addons.portals` |

---

## 5. Hệ thống quyền (Permissions)

| Nhóm | Quyền | Mặc định | Ý nghĩa |
| --- | --- | --- | --- |
| **Người chơi** | `wildrtp.use` | `true` | Dùng `/rtp` và `/rtp gui` |
| | `wildrtp.world` / `wildrtp.world.*` | `true` | RTP sang thế giới được phép (hoặc giới hạn `wildrtp.world.<tên>`) |
| | `wildrtp.biome` | `true` | Dùng `/rtp biome` |
| | `wildrtp.location` | `true` | Dùng `/rtp location` |
| | `wildrtp.help`, `wildrtp.version` | `true` | Xem trợ giúp & phiên bản |
| | `wildrtp.addons.flashback` | `true` | Dùng `/rtp back` & `/rtpa flashback` |
| | `wildrtp.addons.magicstick` | `true` | Tự nhận / sử dụng Magic RTP Stick |
| **Bypass** | `wildrtp.bypass.cooldown` | `op` | Bỏ qua thời gian chờ |
| | `wildrtp.bypass.delay` | `op` | Bỏ qua đếm ngược warmup |
| | `wildrtp.bypass.economy` / `wildrtp.eco.bypass` | `op` | Bỏ qua phí dịch chuyển |
| | `wildrtp.bypass.hunger` | `op` | Bỏ qua yêu cầu/trừ độ đói |
| | `wildrtp.bypass.location` | `op` | Bỏ qua giới hạn location |
| **Quản trị** | `wildrtp.admin` | `op` | Toàn quyền WildRtp |
| | `wildrtp.player` | `op` | RTP người chơi khác |
| | `wildrtp.reload`, `wildrtp.edit`, `wildrtp.info`, `wildrtp.test`, `wildrtp.settings` | `op` | Nhóm lệnh quản trị lõi |
| | `wildrtp.addons.*`, `wildrtp.addons.admin` | `op` | Toàn quyền addons (logger, reload, tặng gậy cho người khác) |
| | `wildrtp.addons.portals` / `wildrtp.addon.portals` | `op` | Tạo, xóa, liệt kê cổng RTP |

---

## 6. Placeholders (`%wildrtp_*%`)

Đăng ký qua dịch vụ placeholder của Soulshale (dùng trực tiếp trong `tablistpro`, `menucraft`, `placeholderhub`, ...). **Tương thích ngược:** alias cũ `%betterrtp_*%` vẫn được giữ song song cho các menu/scoreboard cũ.

| Placeholder | Kết quả |
| --- | --- |
| `%wildrtp_count%` | Tổng số lần người chơi đã RTP |
| `%wildrtp_cooldown%` / `%wildrtp_cooldown_<world>%` | Thời gian cooldown còn lại (hoặc `zero_all` nếu sẵn sàng / `infinite` nếu bị khóa) |
| `%wildrtp_cooldowntime%` / `%wildrtp_cooldowntime_<world>%` | Tổng thời gian cooldown cấu hình của thế giới |
| `%wildrtp_price%` / `%wildrtp_price_<world>%` | Giá tiền RTP của thế giới |
| `%wildrtp_canrtp%` / `%wildrtp_canrtp_<world>%` | Kiểm tra tổng hợp (quyền + cooldown + phí + độ đói) |
| `%wildrtp_canrtpcooldown%` / `%wildrtp_canrtpcooldown_<world>%` | Chỉ kiểm tra điều kiện cooldown |
| `%wildrtp_canrtpprice%` / `%wildrtp_canrtpprice_<world>%` | Chỉ kiểm tra điều kiện số dư |
| `%wildrtp_canrtphunger%` / `%wildrtp_canrtphunger_<world>%` | Chỉ kiểm tra điều kiện độ đói |

---

## 7. Cấu hình & Cấu trúc dữ liệu

```text
plugins/
├── wildrtp/
│   ├── plugin.toml          # Metadata plugin (id = "wildrtp", api = "1.3")
│   ├── config.toml          # Tùy chọn ghi đè đường dẫn betterrtp_dir / addons_dir
│   └── wildrtp.dll          # DLL duy nhất (đã gộp trọn wildrtp-addons)
├── BetterRTP/               # Đọc trực tiếp nếu tồn tại (tương thích 1:1)
│   ├── config.yml           # Settings, Respect, Cooldown, Delay, Queue, CustomWorlds, Overrides...
│   ├── economy.yml          # Phí kinh tế & độ đói
│   ├── effects.yml          # Sounds, Titles, Particles, Invincible, Potions
│   ├── locations.yml        # Vùng RTP đặt tên
│   ├── placeholders.yml     # Định dạng thời gian & trạng thái CanRTP
│   ├── signs.yml            # Bảng hiệu RTP
│   ├── lang/*.yml           # Đa ngôn ngữ (en.yml, vi.yml, ...)
│   └── data/database.db     # SQLite WAL: Players, ChunkData, Queue (+ cột biome), <world>
└── BetterRTPAddons/         # Đọc trực tiếp nếu tồn tại (tương thích 1:1)
    ├── config.yml           # Flashback, Logger, Portals, ExtraEffects, MagicStick, Commands, Parties...
    ├── lang/*.yml           # Ngôn ngữ riêng của addons
    ├── log.txt              # File nhật ký RTP dạng văn bản
    └── data/
        ├── addon_logger.db  # SQLite WAL (bảng BRTP_Data)
        └── addon_portals.db # SQLite WAL (bảng BRTP_Data)
```

Ví dụ ghi đè đường dẫn trong `plugins/wildrtp/config.toml`:
```toml
# betterrtp_dir = "../BetterRTP"
# addons_dir = "../BetterRTPAddons"
```

---

## 8. Bảo mật, Hiệu năng & Tương thích

- **Chống leo thang quyền lệnh:** Chỉ `Sender::Console` có toàn quyền mặc định; `CommandBlock`, `Entity` và các sender khác bị từ chối mặc định (`default-deny`).
- **Bảo vệ vùng Fail-Closed:** Khi bật bất kỳ cờ `Respect` nào trong `config.yml`, lời gọi `services::may(..., Action::Enter, ...)` dùng `.unwrap_or(false)` — nếu plugin claim gặp lỗi/chưa sẵn sàng sẽ tự động tìm điểm khác thay vì thả người chơi vào vùng cấm.
- **Chống mất vật phẩm & hoàn tiền:** MagicStick chỉ trừ sau khi teleport thành công; tiền RTP được hoàn lại ngay nếu `player.move_to` trả về lỗi.
- **An toàn SQLite & Dọn bộ nhớ:** Toàn bộ database dùng `PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;`. Tên bảng thế giới được kiểm duyệt chặt qua `sanitize_world_table_name`. Khi `PlayerLeave` hoặc `disable()`, toàn bộ task warmup, scheduler ticker, GUI session, cache `first_seen_uuids`, Flashback, Party và invite hết hạn đều được hủy/dọn sạch.
- **Phụ thuộc mềm (soft-depends):** `corelib`, `permcore`, `vaultcore`, `placeholderhub` (tất cả đều tự xuống cấp an toàn nếu chưa cài).

---

## 9. Tích hợp dịch vụ (`wildrtp.v1`)

Plugin vẫn cung cấp bảng hàm C-ABI `wildrtp.v1` (phiên bản `1`) cho các plugin gốc khác của Soulshale nếu cần tra cứu hoặc kích hoạt RTP:
- `is_world_enabled`
- `get_cooldown_remaining_secs`
- `get_player_rtp_count`
- `record_rtp_event`
- `register_listener`
- `trigger_rtp`

*(Các addon nội bộ như Portals, Flashback, Logger, MagicStick, Party **không** đi qua bảng này nữa mà gọi trực tiếp trong cùng tiến trình Rust.)*

---

## 10. Khắc phục sự cố nhanh

- **Chuyển từ bản tách rời `wildrtp` + `wildrtp-addons` cũ:** Di chuyển thư mục `plugins/wildrtp-addons/` sang `plugins_retired/wildrtp-addons/` để tránh nạp trùng lệnh `/rtpa`. **Giữ nguyên** thư mục dữ liệu `plugins/BetterRTPAddons/` và `plugins/BetterRTP/`.
- **Người chơi vào cổng RTP nhưng không dịch chuyển:** Kiểm tra `Portals.Enabled: true` trong `BetterRTPAddons/config.yml`, kiểm tra người chơi không bị PvP combat-tag, và kiểm tra thế giới đích có nằm trong `DisabledWorlds` hay không.
- **Flashback không hiện đếm ngược ActionBar:** Đảm bảo `Flashback.Enabled: true` và `Delay > 0` trong `BetterRTPAddons/config.yml`.
- **Nạp lại cấu hình sau khi chỉnh sửa YAML:** Dùng `/rtp reload` (nạp cả phần lõi lẫn addons và portals).
- **Biên dịch & kiểm thử:**
  ```powershell
  cargo test -p wildrtp --lib
  cargo clippy -p wildrtp --all-targets -- -W clippy::all
  cargo build --release -p wildrtp
  ```

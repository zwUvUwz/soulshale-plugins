//! Command registration, permission nodes, and dispatchers for `adminsuite`.

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Invocation, Load, PermissionDefault, Sender};

use crate::AdminSuite;

pub mod essentials;
pub mod moderation;
pub mod player_admin;
pub mod suite;

/// Permission node prefix matching CMI conventions.
pub const PERM_ADMIN: &str = "cmi.admin";

/// Registers all `cmi.*` permission nodes with Bukkit/CMI defaults.
pub fn register_permissions(load: &mut Load<AdminSuite, Concurrent>) -> Result<()> {
    // Player-facing essentials
    for node in [
        "cmi.command.home",
        "cmi.command.sethome",
        "cmi.command.delhome",
        "cmi.command.homes",
        "cmi.command.spawn",
        "cmi.command.warp",
        "cmi.command.warps",
        "cmi.command.back",
        "cmi.command.dback",
        "cmi.command.tpa",
        "cmi.command.tpahere",
        "cmi.command.tpaccept",
        "cmi.command.tpdeny",
        "cmi.command.tpcancel",
        "cmi.command.msg",
        "cmi.command.reply",
        "cmi.command.ignore",
        "cmi.command.mail",
        "cmi.command.rules",
        "cmi.command.afk",
        "cmi.command.afk.auto",
        "cmi.command.playtime",
        "cmi.command.kit",
        "cmi.command.kits",
        "cmi.command.worth",
        "cmi.command.sell",
        "cmi.command.bal",
        "cmi.command.suicide",
        "cmi.command.rankup",
        "cmi.command.ranks",
        "cmi.command.rankinfo",
        "cmi.command.ranklist",
    ] {
        load.permission(node, PermissionDefault::True)?;
    }

    // Staff / admin commands
    for node in [
        PERM_ADMIN,
        "cmi.command.*",
        "cmi.command.setspawn",
        "cmi.command.setwarp",
        "cmi.command.delwarp",
        "cmi.command.tp",
        "cmi.command.tphere",
        "cmi.command.top",
        "cmi.command.fly",
        "cmi.command.god",
        "cmi.command.heal",
        "cmi.command.feed",
        "cmi.command.speed",
        "cmi.command.gm",
        "cmi.command.nick",
        "cmi.command.invsee",
        "cmi.command.ender",
        "cmi.command.clear",
        "cmi.command.repair",
        "cmi.command.hat",
        "cmi.command.workbench",
        "cmi.command.anvil",
        "cmi.command.trash",
        "cmi.command.seen",
        "cmi.command.whois",
        "cmi.command.ptime",
        "cmi.command.pweather",
        "cmi.command.ban",
        "cmi.command.tempban",
        "cmi.command.unban",
        "cmi.command.kick",
        "cmi.command.mute",
        "cmi.command.tempmute",
        "cmi.command.unmute",
        "cmi.command.warn",
        "cmi.command.jail",
        "cmi.command.unjail",
        "cmi.command.vanish",
        "cmi.command.vanish.see",
        "cmi.command.broadcast",
        "cmi.command.clearchat",
        "cmi.command.sethome.unlimited",
        "cmi.chatfilter.bypass",
        "cmi.chatfilter.capbypass",
        "cmi.chatfilter.inform",
        "cmi.command.reload",
        "cmi.command.status",
        "cmi.command.gc",
        "cmi.command.tps",
        "cmi.command.info",
        "cmi.command.hologram",
        "cmi.command.schedule",
        "cmi.command.rankset",
    ] {
        load.permission(node, PermissionDefault::Op)?;
    }

    crate::playerwarps::commands::register_permissions(load)?;
    Ok(())
}

/// Registers metadata for all `adminsuite` (`cmi.*` + `axplayerwarps.*`) permission nodes with `permcore`.
pub fn register_perm_meta() {
    use abi_support::perms::register_perm_meta as reg;

    // Player-facing essentials (default = true -> 1)
    for (node, vi, en, cmd) in [
        ("cmi.command.home", "Dịch chuyển về nhà", "Teleport to your home", "/home"),
        ("cmi.command.sethome", "Đặt vị trí nhà", "Set a home location", "/sethome"),
        ("cmi.command.delhome", "Xóa vị trí nhà", "Delete a home location", "/delhome"),
        ("cmi.command.homes", "Xem danh sách nhà", "List your homes", "/homes"),
        ("cmi.command.spawn", "Dịch chuyển về spawn", "Teleport to spawn", "/spawn"),
        ("cmi.command.warp", "Dịch chuyển tới warp", "Teleport to a warp", "/warp"),
        ("cmi.command.warps", "Xem danh sách warp", "List server warps", "/warps"),
        ("cmi.command.back", "Quay lại vị trí trước", "Return to previous location", "/back"),
        ("cmi.command.dback", "Quay lại nơi vừa chết", "Return to death location", "/dback"),
        ("cmi.command.tpa", "Gửi yêu cầu dịch chuyển tới người chơi", "Request to teleport to a player", "/tpa"),
        ("cmi.command.tpahere", "Mời người chơi dịch chuyển tới bạn", "Request a player to teleport to you", "/tpahere"),
        ("cmi.command.tpaccept", "Chấp nhận yêu cầu dịch chuyển", "Accept a teleport request", "/tpaccept"),
        ("cmi.command.tpdeny", "Từ chối yêu cầu dịch chuyển", "Deny a teleport request", "/tpdeny"),
        ("cmi.command.tpcancel", "Hủy yêu cầu dịch chuyển", "Cancel a teleport request", "/tpcancel"),
        ("cmi.command.msg", "Gửi tin nhắn riêng", "Send a private message", "/msg"),
        ("cmi.command.reply", "Trả lời tin nhắn riêng", "Reply to the last private message", "/reply"),
        ("cmi.command.ignore", "Chặn tin nhắn từ người chơi", "Ignore a player", "/ignore"),
        ("cmi.command.mail", "Quản lý hộp thư", "Read and send mail", "/mail"),
        ("cmi.command.rules", "Xem luật máy chủ", "View server rules", "/rules"),
        ("cmi.command.afk", "Bật/tắt trạng thái AFK", "Toggle AFK status", "/afk"),
        ("cmi.command.afk.auto", "Tự động đánh dấu AFK", "Allow automatic AFK detection", "/afk"),
        ("cmi.command.playtime", "Xem thời gian chơi", "View playtime", "/playtime"),
        ("cmi.command.kit", "Nhận bộ kit", "Claim a kit", "/kit"),
        ("cmi.command.kits", "Xem danh sách kit", "List available kits", "/kits"),
        ("cmi.command.worth", "Xem giá trị vật phẩm", "Check item worth", "/worth"),
        ("cmi.command.sell", "Bán vật phẩm", "Sell items", "/sell"),
        ("cmi.command.bal", "Xem số dư tiền", "Check balance", "/bal"),
        ("cmi.command.suicide", "Tự sát", "Commit suicide", "/suicide"),
        ("cmi.command.rankup", "Thăng hạng", "Rank up", "/rankup"),
        ("cmi.command.ranks", "Xem danh sách hạng", "List ranks", "/ranks"),
        ("cmi.command.rankinfo", "Xem thông tin hạng", "View rank info", "/rankinfo"),
        ("cmi.command.ranklist", "Xem bảng xếp hạng rank", "List all ranks", "/ranklist"),
    ] {
        reg(node, vi, en, cmd, 1);
    }

    // Staff / admin commands (default = op -> 2)
    for (node, vi, en, cmd) in [
        (PERM_ADMIN, "Toàn quyền quản trị AdminSuite", "Full AdminSuite administrator access", "/as"),
        ("cmi.command.*", "Sử dụng tất cả lệnh AdminSuite", "Use all AdminSuite commands", "/as"),
        ("cmi.command.setspawn", "Đặt vị trí spawn", "Set spawn location", "/setspawn"),
        ("cmi.command.setwarp", "Tạo warp máy chủ", "Create a server warp", "/setwarp"),
        ("cmi.command.delwarp", "Xóa warp máy chủ", "Delete a server warp", "/delwarp"),
        ("cmi.command.tp", "Dịch chuyển tới người chơi/tọa độ", "Teleport to a player or coordinates", "/tp"),
        ("cmi.command.tphere", "Kéo người chơi tới vị trí bạn", "Teleport a player to you", "/tphere"),
        ("cmi.command.top", "Dịch chuyển lên đỉnh khối", "Teleport to highest block", "/top"),
        ("cmi.command.fly", "Bật/tắt chế độ bay", "Toggle flight mode", "/fly"),
        ("cmi.command.god", "Bật/tắt bất tử", "Toggle god mode", "/god"),
        ("cmi.command.heal", "Hồi đầy máu", "Heal a player", "/heal"),
        ("cmi.command.feed", "Hồi đầy độ đói", "Feed a player", "/feed"),
        ("cmi.command.speed", "Chỉnh tốc độ di chuyển/bay", "Set walk or fly speed", "/speed"),
        ("cmi.command.gm", "Đổi chế độ chơi", "Change game mode", "/gm"),
        ("cmi.command.nick", "Đổi biệt danh", "Change nickname", "/nick"),
        ("cmi.command.invsee", "Xem túi đồ người chơi", "Inspect a player inventory", "/invsee"),
        ("cmi.command.ender", "Mở rương ender", "Open ender chest", "/ender"),
        ("cmi.command.clear", "Xóa sạch túi đồ", "Clear inventory", "/clear"),
        ("cmi.command.repair", "Sửa chữa vật phẩm", "Repair held item", "/repair"),
        ("cmi.command.hat", "Đội vật phẩm lên đầu", "Wear held item as hat", "/hat"),
        ("cmi.command.workbench", "Mở bàn chế tạo ảo", "Open virtual workbench", "/workbench"),
        ("cmi.command.anvil", "Mở đe ảo", "Open virtual anvil", "/anvil"),
        ("cmi.command.trash", "Mở thùng rác", "Open trash bin", "/trash"),
        ("cmi.command.seen", "Xem lần đăng nhập cuối", "Check when a player was last seen", "/seen"),
        ("cmi.command.whois", "Xem thông tin người chơi", "Inspect player info", "/whois"),
        ("cmi.command.ptime", "Chỉnh giờ cá nhân", "Set personal time", "/ptime"),
        ("cmi.command.pweather", "Chỉnh thời tiết cá nhân", "Set personal weather", "/pweather"),
        ("cmi.command.ban", "Cấm người chơi", "Ban a player", "/ban"),
        ("cmi.command.tempban", "Cấm người chơi tạm thời", "Temporarily ban a player", "/tempban"),
        ("cmi.command.unban", "Bỏ cấm người chơi", "Unban a player", "/unban"),
        ("cmi.command.kick", "Đuổi người chơi", "Kick a player", "/kick"),
        ("cmi.command.mute", "Cấm chat người chơi", "Mute a player", "/mute"),
        ("cmi.command.tempmute", "Cấm chat tạm thời", "Temporarily mute a player", "/tempmute"),
        ("cmi.command.unmute", "Bỏ cấm chat người chơi", "Unmute a player", "/unmute"),
        ("cmi.command.warn", "Cảnh cáo người chơi", "Warn a player", "/warn"),
        ("cmi.command.jail", "Bỏ tù người chơi", "Jail a player", "/jail"),
        ("cmi.command.unjail", "Thả người chơi khỏi tù", "Unjail a player", "/unjail"),
        ("cmi.command.vanish", "Bật/tắt tàng hình", "Toggle vanish mode", "/vanish"),
        ("cmi.command.vanish.see", "Nhìn thấy người chơi tàng hình", "See vanished players", "/vanish"),
        ("cmi.command.broadcast", "Gửi thông báo toàn server", "Broadcast a message", "/broadcast"),
        ("cmi.command.clearchat", "Xóa khung chat", "Clear chat", "/clearchat"),
        ("cmi.command.sethome.unlimited", "Đặt không giới hạn số nhà", "Set unlimited homes", "/sethome"),
        ("cmi.chatfilter.bypass", "Bỏ qua bộ lọc chat", "Bypass chat filter", "/as"),
        ("cmi.chatfilter.capbypass", "Bỏ qua giới hạn chữ in hoa", "Bypass caps filter", "/as"),
        ("cmi.chatfilter.inform", "Nhận cảnh báo lọc chat", "Receive chat filter alerts", "/as"),
        ("cmi.command.reload", "Tải lại cấu hình AdminSuite", "Reload AdminSuite config", "/as"),
        ("cmi.command.status", "Xem trạng thái AdminSuite", "View AdminSuite status", "/as"),
        ("cmi.command.gc", "Xem/dọn bộ nhớ máy chủ", "Inspect server memory", "/gc"),
        ("cmi.command.tps", "Xem TPS máy chủ", "View server TPS", "/tps"),
        ("cmi.command.info", "Xem thông tin AdminSuite", "View AdminSuite info", "/as"),
        ("cmi.command.hologram", "Quản lý hologram", "Manage holograms", "/holo"),
        ("cmi.command.schedule", "Quản lý lịch tác vụ", "Manage scheduled tasks", "/as"),
        ("cmi.command.rankset", "Gán hạng cho người chơi", "Set a player rank", "/as"),
    ] {
        reg(node, vi, en, cmd, 2);
    }

    // Player warps (axplayerwarps.*)
    for (node, vi, en, cmd, default_val) in [
        ("axplayerwarps.use", "Sử dụng hệ thống Player Warps", "Use Player Warps", "/pw", 1),
        ("axplayerwarps.create", "Tạo warp người chơi", "Create a player warp", "/pw", 1),
        ("axplayerwarps.delete", "Xóa warp người chơi", "Delete a player warp", "/pw", 1),
        ("axplayerwarps.edit", "Chỉnh sửa warp người chơi", "Edit a player warp", "/pw", 1),
        ("axplayerwarps.warp", "Dịch chuyển tới warp người chơi", "Teleport to a player warp", "/pw", 1),
        ("axplayerwarps.rate", "Đánh giá warp người chơi", "Rate a player warp", "/pw", 1),
        ("axplayerwarps.favorite", "Đánh dấu warp yêu thích", "Favorite a player warp", "/pw", 1),
        ("axplayerwarps.info", "Xem thông tin warp người chơi", "View player warp info", "/pw", 1),
        ("axplayerwarps.list", "Xem danh sách warp người chơi", "List player warps", "/pw", 1),
        ("axplayerwarps.delay-bypass", "Bỏ qua thời gian chờ dịch chuyển warp", "Bypass player warp teleport delay", "/pw", 2),
        ("axplayerwarps.bypass-access", "Bỏ qua giới hạn truy cập warp", "Bypass player warp access restrictions", "/pw", 2),
        ("axplayerwarps.reload", "Tải lại cấu hình Player Warps", "Reload Player Warps config", "/pwadmin", 2),
        ("axplayerwarps.admin", "Quản trị toàn bộ Player Warps", "Full Player Warps admin access", "/pwadmin", 2),
        ("axplayerwarps.warps.*", "Toàn quyền tạo/số lượng warp người chơi", "Wildcard player warp limit and access", "/pw", 2),
    ] {
        reg(node, vi, en, cmd, default_val);
    }
}

/// Registers every standalone CMI alias, AxPlayerWarps aliases, plus `/cmi <subcmd>`.
pub fn register_all(load: &mut Load<AdminSuite, Concurrent>, state: &std::sync::Arc<crate::state::AdminState>) -> Result<()> {
    essentials::register(load)?;
    player_admin::register(load)?;
    moderation::register(load)?;
    suite::register(load)?;
    crate::playerwarps::commands::register_commands(load, &state.playerwarps)?;
    Ok(())
}

/// Checks if the command sender holds `perm` (or `cmi.admin` / `cmi.command.*`). Console always passes.
#[must_use]
pub fn has_perm(inv: &Invocation<'_>, perm: &str) -> bool {
    match inv.sender() {
        Sender::Player(uuid) => {
            let p = Player::new(uuid);
            p.has_permission(perm).unwrap_or(false)
                || p.has_permission("cmi.command.*").unwrap_or(false)
                || p.has_permission(PERM_ADMIN).unwrap_or(false)
        }
        _ => true,
    }
}

/// Replies with a legacy-colored message.
pub fn reply_msg(inv: &Invocation<'_>, msg: &str) {
    let _ = inv.reply(&Text::legacy(msg));
}

/// Registers a simple command literal supporting optional greedy arguments.
pub fn register_alias(
    load: &mut Load<AdminSuite, Concurrent>,
    name: &str,
    handler: fn(&AdminSuite, &Ctx<'_>, &Invocation<'_>, &str),
) {
    let cmd = Command::<AdminSuite, Concurrent>::literal(name)
        .executes(move |plugin, ctx, inv| {
            handler(plugin, ctx, inv, "");
            Ok(1)
        })
        .then(
            Command::<AdminSuite, Concurrent>::argument("args", ArgType::GreedyString)
                .executes(move |plugin, ctx, inv| {
                    let raw = inv.string("args").unwrap_or("");
                    handler(plugin, ctx, inv, raw);
                    Ok(1)
                }),
        );
    if let Err(e) = load.command(cmd) {
        soulshale_plugin::warn!("adminsuite: skipped command '/{name}': {e}");
    }
}

/// Resolves an online player UUID by exact or case-insensitive name.
#[must_use]
pub fn resolve_online_player(state: &crate::state::AdminState, name: &str) -> Option<(soulshale_plugin::abi::Uuid, String)> {
    if let Ok(p) = Player::find(name) {
        let actual_name = p.name().unwrap_or_else(|_| name.to_owned());
        return Some((p.uuid(), actual_name));
    }
    let key = name.to_ascii_lowercase();
    let uuid = state.online_names.get(&key).map(|e| *e.value())?;
    let actual_name = state
        .sessions
        .get(&uuid.to_u128())
        .map(|s| s.username.clone())
        .unwrap_or_else(|| name.to_owned());
    Some((uuid, actual_name))
}

/// Requires sender to be a player, otherwise replies with an error.
pub fn require_player(inv: &Invocation<'_>) -> Option<soulshale_plugin::abi::Uuid> {
    match inv.sender() {
        Sender::Player(u) => Some(u),
        _ => {
            reply_msg(inv, "&cOnly players can run this command.");
            None
        }
    }
}

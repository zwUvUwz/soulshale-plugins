//! Command registration, permission nodes, and dispatchers for `adminsuite`.

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Invocation, Load, PermissionDefault, Sender};

use crate::AdminSuite;

pub mod essentials;
pub mod moderation;
pub mod player_admin;
pub mod suite;

/// Permission node prefix matching CMI conventions.
pub const PERM_ADMIN: &str = "adminsuite.admin";

/// Registers all `cmi.*` permission nodes with Bukkit/CMI defaults.
pub fn register_permissions(load: &mut Load<AdminSuite, Concurrent>) -> Result<()> {
    // Player-facing essentials
    for node in [
        "adminsuite.command.home",
        "adminsuite.command.sethome",
        "adminsuite.command.delhome",
        "adminsuite.command.homes",
        "adminsuite.command.spawn",
        "adminsuite.command.warp",
        "adminsuite.command.warps",
        "adminsuite.command.back",
        "adminsuite.command.dback",
        "adminsuite.command.tpa",
        "adminsuite.command.tpahere",
        "adminsuite.command.tpaccept",
        "adminsuite.command.tpdeny",
        "adminsuite.command.tpcancel",
        "adminsuite.command.msg",
        "adminsuite.command.reply",
        "adminsuite.command.ignore",
        "adminsuite.command.mail",
        "adminsuite.command.rules",
        "adminsuite.command.afk",
        "adminsuite.command.afk.auto",
        "adminsuite.command.playtime",
        "adminsuite.command.kit",
        "adminsuite.command.kits",
        "adminsuite.command.worth",
        "adminsuite.command.sell",
        "adminsuite.command.bal",
        "adminsuite.command.suicide",
        "adminsuite.command.rankup",
        "adminsuite.command.ranks",
        "adminsuite.command.rankinfo",
        "adminsuite.command.ranklist",
    ] {
        load.permission(node, PermissionDefault::True)?;
    }

    // Staff / admin commands
    for node in [
        PERM_ADMIN,
        "adminsuite.command.*",
        "adminsuite.command.setspawn",
        "adminsuite.command.setwarp",
        "adminsuite.command.delwarp",
        "adminsuite.command.tp",
        "adminsuite.command.tphere",
        "adminsuite.command.top",
        "adminsuite.command.fly",
        "adminsuite.command.god",
        "adminsuite.command.heal",
        "adminsuite.command.feed",
        "adminsuite.command.speed",
        "adminsuite.command.gm",
        "adminsuite.command.nick",
        "adminsuite.command.invsee",
        "adminsuite.command.ender",
        "adminsuite.command.clear",
        "adminsuite.command.repair",
        "adminsuite.command.hat",
        "adminsuite.command.workbench",
        "adminsuite.command.anvil",
        "adminsuite.command.trash",
        "adminsuite.command.seen",
        "adminsuite.command.whois",
        "adminsuite.command.ptime",
        "adminsuite.command.pweather",
        "adminsuite.command.ban",
        "adminsuite.command.tempban",
        "adminsuite.command.unban",
        "adminsuite.command.kick",
        "adminsuite.command.mute",
        "adminsuite.command.tempmute",
        "adminsuite.command.unmute",
        "adminsuite.command.warn",
        "adminsuite.command.jail",
        "adminsuite.command.setjail",
        "adminsuite.command.jailedit",
        "adminsuite.command.jaillist",
        "adminsuite.command.unjail",
        "adminsuite.command.vanish",
        "adminsuite.command.vanish.see",
        "adminsuite.command.broadcast",
        "adminsuite.command.clearchat",
        "adminsuite.command.sethome.unlimited",
        "adminsuite.chatfilter.bypass",
        "adminsuite.chatfilter.capbypass",
        "adminsuite.chatfilter.inform",
        "adminsuite.command.reload",
        "adminsuite.command.status",
        "adminsuite.command.gc",
        "adminsuite.command.tps",
        "adminsuite.command.info",
        "adminsuite.command.hologram",
        "adminsuite.command.schedule",
        "adminsuite.command.rankset",
    ] {
        load.permission(node, PermissionDefault::Op)?;
    }

    crate::playerwarps::commands::register_permissions(load)?;
    Ok(())
}

/// Registers metadata for all `adminsuite` (`cmi.*` + `adminsuite.playerwarps.*`) permission nodes with `permcore`.
pub fn register_perm_meta() {
    use abi_support::perms::register_perm_meta as reg;

    // Player-facing essentials (default = true -> 1)
    for (node, vi, en, cmd) in [
        ("adminsuite.command.home", "Dịch chuyển về nhà", "Teleport to your home", "/home"),
        ("adminsuite.command.sethome", "Đặt vị trí nhà", "Set a home location", "/sethome"),
        ("adminsuite.command.delhome", "Xóa vị trí nhà", "Delete a home location", "/delhome"),
        ("adminsuite.command.homes", "Xem danh sách nhà", "List your homes", "/homes"),
        ("adminsuite.command.spawn", "Dịch chuyển về spawn", "Teleport to spawn", "/spawn"),
        ("adminsuite.command.warp", "Dịch chuyển tới warp", "Teleport to a warp", "/warp"),
        ("adminsuite.command.warps", "Xem danh sách warp", "List server warps", "/warps"),
        ("adminsuite.command.back", "Quay lại vị trí trước", "Return to previous location", "/back"),
        ("adminsuite.command.dback", "Quay lại nơi vừa chết", "Return to death location", "/dback"),
        ("adminsuite.command.tpa", "Gửi yêu cầu dịch chuyển tới người chơi", "Request to teleport to a player", "/tpa"),
        ("adminsuite.command.tpahere", "Mời người chơi dịch chuyển tới bạn", "Request a player to teleport to you", "/tpahere"),
        ("adminsuite.command.tpaccept", "Chấp nhận yêu cầu dịch chuyển", "Accept a teleport request", "/tpaccept"),
        ("adminsuite.command.tpdeny", "Từ chối yêu cầu dịch chuyển", "Deny a teleport request", "/tpdeny"),
        ("adminsuite.command.tpcancel", "Hủy yêu cầu dịch chuyển", "Cancel a teleport request", "/tpcancel"),
        ("adminsuite.command.msg", "Gửi tin nhắn riêng", "Send a private message", "/msg"),
        ("adminsuite.command.reply", "Trả lời tin nhắn riêng", "Reply to the last private message", "/reply"),
        ("adminsuite.command.ignore", "Chặn tin nhắn từ người chơi", "Ignore a player", "/ignore"),
        ("adminsuite.command.mail", "Quản lý hộp thư", "Read and send mail", "/mail"),
        ("adminsuite.command.rules", "Xem luật máy chủ", "View server rules", "/rules"),
        ("adminsuite.command.afk", "Bật/tắt trạng thái AFK", "Toggle AFK status", "/afk"),
        ("adminsuite.command.afk.auto", "Tự động đánh dấu AFK", "Allow automatic AFK detection", "/afk"),
        ("adminsuite.command.playtime", "Xem thời gian chơi", "View playtime", "/playtime"),
        ("adminsuite.command.kit", "Nhận bộ kit", "Claim a kit", "/kit"),
        ("adminsuite.command.kits", "Xem danh sách kit", "List available kits", "/kits"),
        ("adminsuite.command.worth", "Xem giá trị vật phẩm", "Check item worth", "/worth"),
        ("adminsuite.command.sell", "Bán vật phẩm", "Sell items", "/sell"),
        ("adminsuite.command.bal", "Xem số dư tiền", "Check balance", "/bal"),
        ("adminsuite.command.suicide", "Tự sát", "Commit suicide", "/suicide"),
        ("adminsuite.command.rankup", "Thăng hạng", "Rank up", "/rankup"),
        ("adminsuite.command.ranks", "Xem danh sách hạng", "List ranks", "/ranks"),
        ("adminsuite.command.rankinfo", "Xem thông tin hạng", "View rank info", "/rankinfo"),
        ("adminsuite.command.ranklist", "Xem bảng xếp hạng rank", "List all ranks", "/ranklist"),
    ] {
        reg(node, vi, en, cmd, 1);
    }

    // Staff / admin commands (default = op -> 2)
    for (node, vi, en, cmd) in [
        (PERM_ADMIN, "Toàn quyền quản trị AdminSuite", "Full AdminSuite administrator access", "/as"),
        ("adminsuite.command.*", "Sử dụng tất cả lệnh AdminSuite", "Use all AdminSuite commands", "/as"),
        ("adminsuite.command.setspawn", "Đặt vị trí spawn", "Set spawn location", "/setspawn"),
        ("adminsuite.command.setwarp", "Tạo warp máy chủ", "Create a server warp", "/setwarp"),
        ("adminsuite.command.delwarp", "Xóa warp máy chủ", "Delete a server warp", "/delwarp"),
        ("adminsuite.command.tp", "Dịch chuyển tới người chơi/tọa độ", "Teleport to a player or coordinates", "/tp"),
        ("adminsuite.command.tphere", "Kéo người chơi tới vị trí bạn", "Teleport a player to you", "/tphere"),
        ("adminsuite.command.top", "Dịch chuyển lên đỉnh khối", "Teleport to highest block", "/top"),
        ("adminsuite.command.fly", "Bật/tắt chế độ bay", "Toggle flight mode", "/fly"),
        ("adminsuite.command.god", "Bật/tắt bất tử", "Toggle god mode", "/god"),
        ("adminsuite.command.heal", "Hồi đầy máu", "Heal a player", "/heal"),
        ("adminsuite.command.feed", "Hồi đầy độ đói", "Feed a player", "/feed"),
        ("adminsuite.command.speed", "Chỉnh tốc độ di chuyển/bay", "Set walk or fly speed", "/speed"),
        ("adminsuite.command.gm", "Đổi chế độ chơi", "Change game mode", "/gm"),
        ("adminsuite.command.nick", "Đổi biệt danh", "Change nickname", "/nick"),
        ("adminsuite.command.invsee", "Xem túi đồ người chơi", "Inspect a player inventory", "/invsee"),
        ("adminsuite.command.ender", "Mở rương ender", "Open ender chest", "/ender"),
        ("adminsuite.command.clear", "Xóa sạch túi đồ", "Clear inventory", "/clear"),
        ("adminsuite.command.repair", "Sửa chữa vật phẩm", "Repair held item", "/repair"),
        ("adminsuite.command.hat", "Đội vật phẩm lên đầu", "Wear held item as hat", "/hat"),
        ("adminsuite.command.workbench", "Mở bàn chế tạo ảo", "Open virtual workbench", "/workbench"),
        ("adminsuite.command.anvil", "Mở đe ảo", "Open virtual anvil", "/anvil"),
        ("adminsuite.command.trash", "Mở thùng rác", "Open trash bin", "/trash"),
        ("adminsuite.command.seen", "Xem lần đăng nhập cuối", "Check when a player was last seen", "/seen"),
        ("adminsuite.command.whois", "Xem thông tin người chơi", "Inspect player info", "/whois"),
        ("adminsuite.command.ptime", "Chỉnh giờ cá nhân", "Set personal time", "/ptime"),
        ("adminsuite.command.pweather", "Chỉnh thời tiết cá nhân", "Set personal weather", "/pweather"),
        ("adminsuite.command.ban", "Cấm người chơi", "Ban a player", "/ban"),
        ("adminsuite.command.tempban", "Cấm người chơi tạm thời", "Temporarily ban a player", "/tempban"),
        ("adminsuite.command.unban", "Bỏ cấm người chơi", "Unban a player", "/unban"),
        ("adminsuite.command.kick", "Đuổi người chơi", "Kick a player", "/kick"),
        ("adminsuite.command.mute", "Cấm chat người chơi", "Mute a player", "/mute"),
        ("adminsuite.command.tempmute", "Cấm chat tạm thời", "Temporarily mute a player", "/tempmute"),
        ("adminsuite.command.unmute", "Bỏ cấm chat người chơi", "Unmute a player", "/unmute"),
        ("adminsuite.command.warn", "Cảnh cáo người chơi", "Warn a player", "/warn"),
        ("adminsuite.command.jail", "Bỏ tù người chơi", "Jail a player", "/jail"),
        ("adminsuite.command.setjail", "Đặt vị trí nhà tù", "Set a jail location", "/setjail"),
        ("adminsuite.command.jailedit", "Chỉnh sửa danh sách nhà tù", "Edit jail locations", "/jailedit"),
        ("adminsuite.command.jaillist", "Xem danh sách nhà tù", "List configured jails", "/jaillist"),
        ("adminsuite.command.unjail", "Thả người chơi khỏi tù", "Unjail a player", "/unjail"),
        ("adminsuite.command.vanish", "Bật/tắt tàng hình", "Toggle vanish mode", "/vanish"),
        ("adminsuite.command.vanish.see", "Nhìn thấy người chơi tàng hình", "See vanished players", "/vanish"),
        ("adminsuite.command.broadcast", "Gửi thông báo toàn server", "Broadcast a message", "/broadcast"),
        ("adminsuite.command.clearchat", "Xóa khung chat", "Clear chat", "/clearchat"),
        ("adminsuite.command.sethome.unlimited", "Đặt không giới hạn số nhà", "Set unlimited homes", "/sethome"),
        ("adminsuite.chatfilter.bypass", "Bỏ qua bộ lọc chat", "Bypass chat filter", "/as"),
        ("adminsuite.chatfilter.capbypass", "Bỏ qua giới hạn chữ in hoa", "Bypass caps filter", "/as"),
        ("adminsuite.chatfilter.inform", "Nhận cảnh báo lọc chat", "Receive chat filter alerts", "/as"),
        ("adminsuite.command.reload", "Tải lại cấu hình AdminSuite", "Reload AdminSuite config", "/as"),
        ("adminsuite.command.status", "Xem trạng thái AdminSuite", "View AdminSuite status", "/as"),
        ("adminsuite.command.gc", "Xem/dọn bộ nhớ máy chủ", "Inspect server memory", "/gc"),
        ("adminsuite.command.tps", "Xem TPS máy chủ", "View server TPS", "/tps"),
        ("adminsuite.command.info", "Xem thông tin AdminSuite", "View AdminSuite info", "/as"),
        ("adminsuite.command.hologram", "Quản lý hologram", "Manage holograms", "/holo"),
        ("adminsuite.command.schedule", "Quản lý lịch tác vụ", "Manage scheduled tasks", "/as"),
        ("adminsuite.command.rankset", "Gán hạng cho người chơi", "Set a player rank", "/as"),
    ] {
        reg(node, vi, en, cmd, 2);
    }

    // Player warps (axplayerwarps.*)
    for (node, vi, en, cmd, default_val) in [
        ("adminsuite.playerwarps.use", "Sử dụng hệ thống Player Warps", "Use Player Warps", "/pw", 1),
        ("adminsuite.playerwarps.create", "Tạo warp người chơi", "Create a player warp", "/pw", 1),
        ("adminsuite.playerwarps.delete", "Xóa warp người chơi", "Delete a player warp", "/pw", 1),
        ("adminsuite.playerwarps.edit", "Chỉnh sửa warp người chơi", "Edit a player warp", "/pw", 1),
        ("adminsuite.playerwarps.warp", "Dịch chuyển tới warp người chơi", "Teleport to a player warp", "/pw", 1),
        ("adminsuite.playerwarps.rate", "Đánh giá warp người chơi", "Rate a player warp", "/pw", 1),
        ("adminsuite.playerwarps.favorite", "Đánh dấu warp yêu thích", "Favorite a player warp", "/pw", 1),
        ("adminsuite.playerwarps.info", "Xem thông tin warp người chơi", "View player warp info", "/pw", 1),
        ("adminsuite.playerwarps.list", "Xem danh sách warp người chơi", "List player warps", "/pw", 1),
        ("adminsuite.playerwarps.delay-bypass", "Bỏ qua thời gian chờ dịch chuyển warp", "Bypass player warp teleport delay", "/pw", 2),
        ("adminsuite.playerwarps.bypass-access", "Bỏ qua giới hạn truy cập warp", "Bypass player warp access restrictions", "/pw", 2),
        ("adminsuite.playerwarps.reload", "Tải lại cấu hình Player Warps", "Reload Player Warps config", "/pwadmin", 2),
        ("adminsuite.playerwarps.admin", "Quản trị toàn bộ Player Warps", "Full Player Warps admin access", "/pwadmin", 2),
        ("adminsuite.playerwarps.warps.*", "Toàn quyền tạo/số lượng warp người chơi", "Wildcard player warp limit and access", "/pw", 2),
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
                || p.has_permission("adminsuite.command.*").unwrap_or(false)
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
pub fn register_alias_with_suggest<F>(
    load: &mut Load<AdminSuite, Concurrent>,
    name: &str,
    handler: fn(&AdminSuite, &Ctx<'_>, &Invocation<'_>, &str),
    suggest: F,
) where
    F: Fn(&AdminSuite, &Ctx<'_>, &soulshale_plugin::SuggestRequest<'_>) -> Result<Vec<String>>
        + Send
        + Sync
        + 'static,
{
    let cmd = Command::<AdminSuite, Concurrent>::literal(name)
        .executes(move |plugin, ctx, inv| {
            handler(plugin, ctx, inv, "");
            Ok(1)
        })
        .then(
            Command::<AdminSuite, Concurrent>::argument("mode", ArgType::Word)
                .suggests(suggest)
                .executes(move |plugin, ctx, inv| {
                    let raw = inv.string("mode").unwrap_or("");
                    handler(plugin, ctx, inv, raw);
                    Ok(1)
                })
                .then(
                    Command::<AdminSuite, Concurrent>::argument("target", ArgType::Word)
                        .suggests(crate::commands::essentials::suggest_online_players_pub)
                        .executes(move |plugin, ctx, inv| {
                            let mode = inv.string("mode").unwrap_or("");
                            let target = inv.string("target").unwrap_or("");
                            handler(plugin, ctx, inv, &format!("{mode} {target}"));
                            Ok(1)
                        }),
                ),
        );
    if let Err(e) = load.command(cmd) {
        soulshale_plugin::warn!("adminsuite: skipped command '/{name}': {e}");
    }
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

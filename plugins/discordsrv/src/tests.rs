//! Unit tests for `discordsrv`: YAML parsing (no real secrets), `accounts.aof` import,
//! SQLite link/unlink/TTL code round-trip, message formatting, and Gateway JSON parsing.

use serde_yaml::Value;

use crate::config::{
    DiscordSrvConfig, EmbedTemplate, escape_discord_md, extract_plain_text, is_placeholder_token,
    mask_token, parse_color,
};
use crate::discord::{build_embed_json, parse_gateway_payload, parse_message_create};
use crate::store::LinkStore;

#[test]
fn config_yaml_parsing_and_token_masking() {
    let config_yaml: Value = serde_yaml::from_str(
        r#"
BotToken: "DUMMY_PLACEHOLDER_TOKEN_1234567890"
Channels: {"global": "111111111111111111", "deaths": "222222222222222222"}
DiscordConsoleChannelId: "333333333333333333"
DiscordInviteLink: "https://discord.gg/example"
Timezone: "Asia/Saigon"
DiscordChatChannelConsoleCommandEnabled: true
DiscordChatChannelConsoleCommandPrefix: "!c"
DiscordChatChannelListCommandEnabled: true
DiscordChatChannelListCommandMessage: "playerlist"
DiscordConsoleChannelBlacklistedCommands: ["stop", "op", "deop"]
"#,
    )
    .expect("valid config yaml");

    let linking_yaml: Value = serde_yaml::from_str(
        r#"
Require linked account to play:
  Enabled: false
  Bypass names: ["Alice", "Bob"]
  Whitelisted players bypass check: true
  Must be in Discord server: true
"#,
    )
    .expect("valid linking yaml");

    let alerts_yaml: Value = serde_yaml::from_str(
        r##"
Alerts:
  - Trigger: PlayerDeath
    Channel: deaths
    Embed:
      Enabled: true
      Color: "#ff0000"
      Author:
        Name: "{username} died"
"##,
    )
    .expect("valid alerts yaml");

    let mut cfg = DiscordSrvConfig::default();
    cfg.apply_config_yaml(&config_yaml);
    cfg.apply_linking_yaml(&linking_yaml);
    cfg.apply_alerts_yaml(&alerts_yaml);

    assert_eq!(cfg.resolve_channel_id("global"), Some("111111111111111111"));
    assert_eq!(cfg.resolve_channel_id("deaths"), Some("222222222222222222"));
    // Falls back to global for unmapped logical key.
    assert_eq!(cfg.resolve_channel_id("awards"), Some("111111111111111111"));
    assert!(cfg.is_console_channel("333333333333333333"));
    assert_eq!(cfg.is_chat_channel("222222222222222222"), Some("deaths".to_owned()));
    assert_eq!(cfg.alerts.len(), 1);
    assert_eq!(cfg.alerts[0].embed_color, 0xFF0000);
    assert_eq!(cfg.linking.bypass_names, vec!["Alice", "Bob"]);

    // Token must be masked in Debug and masked_token().
    let debug_out = format!("{cfg:?}");
    assert!(!debug_out.contains("DUMMY_PLACEHOLDER_TOKEN_1234567890"));
    assert_eq!(mask_token(""), "<unset>");
    assert!(is_placeholder_token("BOTTOKEN"));
    assert_eq!(mask_token("BOTTOKEN"), "<placeholder>");
    assert_eq!(mask_token("abcd1234wxyz"), "<configured>");
}

#[test]
fn aof_import_skips_invalid_and_duplicates() {
    let store = LinkStore::open_in_memory().expect("in-memory sqlite");
    let aof = r#"
# comment line
123456789012345678 550e8400-e29b-41d4-a716-446655440000
123456789012345678 550e8400-e29b-41d4-a716-446655440000
bad_discord_id 660e8400-e29b-41d4-a716-446655440001
987654321098765432 not-a-uuid
987654321098765432 660e8400-e29b-41d4-a716-446655440001
"#;
    let stats = store.import_aof_str(aof).expect("import ok");
    assert_eq!(stats.imported, 2);
    assert_eq!(stats.skipped_existing, 1);
    assert_eq!(stats.ignored_lines, 2);
    assert_eq!(store.link_count().expect("count"), 2);

    let rec = store
        .find_by_discord("123456789012345678")
        .expect("query")
        .expect("record exists");
    assert_eq!(rec.mc_uuid, "550e8400-e29b-41d4-a716-446655440000");
    assert_eq!(rec.source, "aof");
}

#[test]
fn sqlite_link_unlink_and_ttl_code_round_trip() {
    let store = LinkStore::open_in_memory().expect("in-memory sqlite");
    let mc_uuid = "11111111-2222-3333-4444-555555555555";
    let discord_id = "999888777666555444";

    // Expired code must fail redemption (default is 4-digit numeric code).
    let expired = store
        .create_pending_code_at(mc_uuid, "Steve", 1000, 60)
        .expect("create expired code");
    assert_eq!(expired.code.len(), 4);
    assert!(expired.code.bytes().all(|b| b.is_ascii_digit()));
    let res = store
        .redeem_pending_code_at(&expired.code, discord_id, 1061)
        .expect("redeem expired");
    assert!(res.is_none());
    assert!(store.find_by_mc(mc_uuid).expect("find").is_none());

    // Custom 8-char alphanumeric format still supported when configured.
    let alpha8 = store
        .create_pending_code_at_with_format(mc_uuid, "Steve", 1500, 60, 8, false)
        .expect("create 8-char code");
    assert_eq!(alpha8.code.len(), 8);
    assert!(alpha8.code.bytes().all(|b| b.is_ascii_alphanumeric()));

    // Valid code links both sides.
    let valid = store
        .create_pending_code_at(mc_uuid, "Steve", 2000, 300)
        .expect("create valid code");
    let redeemed = store
        .redeem_pending_code_at(&valid.code, discord_id, 2100)
        .expect("redeem valid")
        .expect("should succeed");
    assert_eq!(redeemed.player_name, "Steve");
    assert_eq!(
        store
            .find_by_mc(mc_uuid)
            .expect("find mc")
            .expect("linked")
            .discord_id,
        discord_id
    );
    assert_eq!(
        store
            .find_by_discord(discord_id)
            .expect("find discord")
            .expect("linked")
            .mc_uuid,
        mc_uuid
    );

    // Unlink removes it cleanly.
    assert!(store.unlink_by_mc(mc_uuid).expect("unlink"));
    assert!(!store.unlink_by_mc(mc_uuid).expect("unlink again"));
    assert_eq!(store.link_count().expect("count"), 0);
}

#[test]
fn message_formatting_and_embed_rendering() {
    let cfg = DiscordSrvConfig::default();
    assert_eq!(escape_discord_md("Steve_Pro*1"), r"Steve\_Pro\*1");
    assert_eq!(
        cfg.format_mc_to_discord("Steve_1", "Steve_1", Some("VIP"), "world", "hi!"),
        r"**VIP** Steve\_1 » hi!"
    );
    assert_eq!(
        cfg.format_mc_to_discord("Steve_1", "Steve_1", None, "world", "hi!"),
        r"Steve\_1 » hi!"
    );

    let dc_msg = cfg.format_discord_to_mc(
        "Toka",
        "toka_dev",
        "42",
        "global",
        Some("Admin"),
        Some("Alex"),
        "hello",
    );
    assert!(dc_msg.contains("Admin"));
    assert!(dc_msg.contains("Toka"));
    assert!(dc_msg.contains("reply Alex"));
    assert!(dc_msg.contains("hello"));
    let rendered_dc = soulshale_plugin::Text::mini(&dc_msg);
    let rendered_json = rendered_dc.as_str();
    assert!(!rendered_json.contains("<aqua>"), "raw <aqua> leaked: {rendered_json}");
    assert!(!rendered_json.contains("</aqua>"), "raw </aqua> leaked: {rendered_json}");
    assert!(!rendered_json.contains("<reset>"), "raw <reset> leaked: {rendered_json}");
    assert!(rendered_json.contains("Discord"), "missing Discord label: {rendered_json}");

    // Ensure raw advancement/death translation JSON never leaks into Discord embeds.
    let adv_json = r#"{"translate":"chat.type.advancement.task","with":[{"text":"FDxMinh","click_event":{"command":"/tell FDxMinh ","action":"suggest_command"},"hover_event":{"id":"minecraft:player","uuid":[-1191357111,631910586,-2120345349,-686081]}},{"translate":"chat.square_brackets","with":[{"translate":"advancements.story.mine_diamond.title"}]}]}"#;
    let adv_title = crate::config::extract_advancement_title(adv_json, "minecraft:story/mine_diamond");
    assert_eq!(adv_title, "Mine Diamond");
    let death_json = r#"{"translate":"death.attack.mob","with":[{"text":"Alex"},{"text":"Zombie"}]}"#;
    assert_eq!(crate::config::extract_plain_text(death_json), "Alex was slain by Zombie");

    // Verify Toka BEOS Vietnamese defaults & lifecycle embeds (no HTTP 400 empty/invalid fields).
    assert!(cfg.messages.server_startup_message.contains("Máy chủ đã khởi động"));
    assert!(cfg.messages.server_shutdown_message.contains("Máy chủ đã dừng"));
    assert!(cfg.messages.join_message.author_name.contains("đã tham gia máy chủ"));
    assert!(cfg.messages.leave_message.author_name.contains("đã rời máy chủ"));
    let avatar = cfg.player_avatar_url("ngaonghiep", "00000000-0000-3000-8000-000000000001");
    assert!(avatar.starts_with("https://mc-heads.net/avatar/ngaonghiep/"));
    let start_embed = crate::discord::build_lifecycle_embed(&cfg.messages.server_startup_message, 0x00FF00);
    assert!(start_embed["description"].as_str().unwrap_or("").contains("✅"));
    let stop_embed = crate::discord::build_lifecycle_embed(&cfg.messages.server_shutdown_message, 0xFF0000);
    assert!(stop_embed["description"].as_str().unwrap_or("").contains("🛑"));
    let mut bad_embed = serde_json::json!({
        "color": 0x00FF00,
        "author": { "name": "   ", "icon_url": "not-a-url" },
        "title": "",
        "description": "   "
    });
    assert!(!crate::discord::sanitize_embed_payload(&mut bad_embed));

    let tpl = EmbedTemplate {
        color: parse_color(Some(&Value::String("#ffd700".to_owned())), 0),
        author_name: "%username% joined".to_owned(),
        author_icon_url: "https://example.com/a.png".to_owned(),
        ..EmbedTemplate::default()
    };
    let embed = build_embed_json(&tpl, &[("%username%", "Alex")]);
    assert_eq!(embed["color"], 0xFFD700);
    assert_eq!(embed["author"]["name"], "Alex joined");
    assert_eq!(embed["author"]["icon_url"], "https://example.com/a.png");

    let plain = extract_plain_text(r#"{"text":"Alex ","extra":[{"text":"died"}]}"#);
    assert_eq!(plain, "Alex died");
}

#[test]
fn gateway_payload_parsing() {
    let raw = r#"{
        "op": 0,
        "s": 12,
        "t": "MESSAGE_CREATE",
        "d": {
            "channel_id": "111111111111111111",
            "guild_id": "222222222222222222",
            "content": "hello server",
            "author": {
                "id": "333333333333333333",
                "username": "toka",
                "global_name": "Toka",
                "bot": false
            },
            "member": {
                "nick": "TokaMC"
            },
            "referenced_message": {
                "author": {
                    "username": "alex"
                }
            }
        }
    }"#;

    let payload = parse_gateway_payload(raw).expect("valid gateway json");
    assert_eq!(payload.op, 0);
    assert_eq!(payload.s, Some(12));
    assert_eq!(payload.t.as_deref(), Some("MESSAGE_CREATE"));

    let msg = parse_message_create(&payload.d).expect("valid message create");
    assert_eq!(msg.channel_id, "111111111111111111");
    assert_eq!(msg.author_display_name, "TokaMC");
    assert_eq!(msg.author_username, "toka");
    assert!(!msg.author_is_bot);
    assert_eq!(msg.content, "hello server");
    assert_eq!(msg.reply_to_name.as_deref(), Some("alex"));
}

#[test]
fn console_auth_is_default_deny_and_strips_command_namespaces() {
    use crate::discord::{escape_minimessage, is_console_sender_authorized, normalize_console_base_command};

    let mut cfg = DiscordSrvConfig::default();
    assert!(!is_console_sender_authorized(&cfg, "123", &[]));
    assert!(!is_console_sender_authorized(&cfg, "123", &["role_admin".to_owned()]));

    cfg.console_allowed_users.push("999".to_owned());
    cfg.chat_console_roles_allowed.push("role_op".to_owned());
    assert!(is_console_sender_authorized(&cfg, "999", &[]));
    assert!(is_console_sender_authorized(&cfg, "123", &["role_op".to_owned()]));
    assert!(!is_console_sender_authorized(&cfg, "123", &["role_member".to_owned()]));

    assert_eq!(normalize_console_base_command("minecraft:op Steve"), "op");
    assert_eq!(normalize_console_base_command("BUKKIT:STOP"), "stop");
    assert_eq!(normalize_console_base_command("say hi"), "say");
    assert_eq!(escape_minimessage("<click:run_command:'/op me'>hi"), "\\<click:run_command:'/op me'>hi");
}

#[test]
fn dm_link_code_filter_and_config_overrides() {
    use crate::discord::is_link_code_dm;

    // Default 4-digit numeric mode ignores regular DM chat completely.
    assert!(is_link_code_dm("1234", 4, true));
    assert!(is_link_code_dm("0042", 4, true));
    assert!(!is_link_code_dm("123", 4, true));
    assert!(!is_link_code_dm("12345", 4, true));
    assert!(!is_link_code_dm("hello", 4, true));
    assert!(!is_link_code_dm("help", 4, true));
    assert!(!is_link_code_dm("menu", 4, true));
    assert!(!is_link_code_dm("12ab", 4, true));
    assert!(!is_link_code_dm("ABCD", 4, true));

    // Alphanumeric mode accepts exact length only.
    assert!(is_link_code_dm("AB12CD34", 8, false));
    assert!(!is_link_code_dm("AB12", 8, false));
    assert!(!is_link_code_dm("hello world", 8, false));

    let mut cfg = DiscordSrvConfig::default();
    assert!(cfg.linking.dm_linking_enabled);
    assert_eq!(cfg.linking.code_length, 4);
    assert!(cfg.linking.digits_only);
    assert!(cfg.linking.ignore_non_code_dms);

    let yml: serde_yaml::Value = serde_yaml::from_str(
        r#"
DiscordLinkDmEnabled: true
DiscordLinkCodeLength: 6
DiscordLinkDigitsOnly: false
DiscordLinkIgnoreNonCodeDms: true
"#,
    )
    .expect("yaml");
    cfg.apply_config_yaml(&yml);
    assert_eq!(cfg.linking.code_length, 6);
    assert!(!cfg.linking.digits_only);
    assert!(cfg.linking.ignore_non_code_dms);

    let linking_yml: serde_yaml::Value = serde_yaml::from_str(
        r#"
DM linking enabled: false
Code length: 4
Digits only: true
Ignore non-code DMs: true
"#,
    )
    .expect("linking yaml");
    cfg.apply_linking_yaml(&linking_yml);
    assert!(!cfg.linking.dm_linking_enabled);
    assert_eq!(cfg.linking.code_length, 4);
    assert!(cfg.linking.digits_only);
    assert!(cfg.linking.ignore_non_code_dms);
}

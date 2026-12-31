//! `skinbridge` — native Rust skin management plugin for Soulshale.
//!
//! Features:
//! - Configurable via `data_dir()/config.yml` (with optional `../SkinsRestorer/config.yml` fallback)
//! - SQLite WAL persistence (`plugins/skinbridge/skinbridge.db`) + optional legacy flat-file importer
//! - Non-blocking async Mojang, Ely.by, and MineSkin v2 fetcher on a dedicated Tokio runtime
//! - Native Soulshale `set_profile` + `refresh` live skin updates & resource-pack fix
//! - Clean commands: `/skin`, `/skins`, `/skull`, and `/skinbridge`
//! - `%skinbridge_*%` placeholders (optional legacy alias flag) and `skinbridge.v1` C-ABI service

pub mod commands;
pub mod config;
pub mod engine;
pub mod fetcher;
pub mod gui;
pub mod migrate;
pub mod model;
pub mod service;
pub mod storage;

use std::sync::Arc;

use abi_support::menu::OpenMenuTracker;
use soulshale_plugin::prelude::*;

use crate::engine::SkinEngine;
use crate::gui::SkinsGuiSession;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "skinbridge";

/// Main concurrent plugin state.
#[derive(Debug)]
pub struct SkinBridge {
    pub(crate) engine: Arc<SkinEngine>,
    pub(crate) gui_menus: Arc<OpenMenuTracker<SkinsGuiSession>>,
}

impl ConcurrentPlugin for SkinBridge {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let data_dir = soulshale_plugin::data_dir()
            .unwrap_or_else(|_| std::path::PathBuf::from("plugins/skinbridge"));
        let engine = Arc::new(SkinEngine::open(&data_dir).map_err(Error::msg)?);
        let cfg = engine.config();
        let gui_menus = Arc::new(OpenMenuTracker::new());

        // Register permissions for /skin, /skins, /skull, and /skinbridge.
        commands::register_permissions(load, &cfg)?;

        // Register `skinbridge.v1` C-ABI service & `%skinbridge_*%` placeholders.
        service::register_all(Arc::clone(&engine));

        // Register /skin, /skins (GUI), /skull, and admin /skinbridge command trees.
        if !cfg.disable_skin_command {
            load.command(commands::build_skin_command())?;
        }
        if !cfg.disable_gui_command {
            load.command(commands::build_skins_gui_command())?;
        }
        if !cfg.disable_skull_command {
            load.command(commands::build_skull_command())?;
        }
        for alias in commands::ADMIN_ALIASES {
            load.command(commands::build_admin_command(alias))?;
        }

        // Register GUI click/drag/close handlers.
        gui::register_events(load)?;

        // Apply stored/default/own skin on join (non-blocking).
        load.on::<event::PlayerJoin>().handle(|this, ctx, e| {
            this.engine.on_player_join(ctx, e.player(), e.name());
            Ok(())
        })?;

        load.on::<event::PlayerLeave>().handle(|this, _ctx, e| {
            this.gui_menus.close(e.player());
            this.engine.on_player_leave(e.player());
            Ok(())
        })?;

        // Reapply skin after resource pack load/fail when server.resourcePackFix is enabled.
        load.on::<event::PlayerResourcePack>().handle(|this, ctx, e| {
            this.engine.on_resource_pack_event(ctx, e.player());
            Ok(())
        })?;

        Ok(Self { engine, gui_menus })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        register_permission_meta();
        let (stats, recs) = self.engine.status_counts().unwrap_or_default();
        soulshale_plugin::info!(
            "{PLUGIN_ID} enabled ({} players, {} skins, {} uuid_cache, {} recommendations)",
            stats.players,
            stats.skins,
            stats.uuid_cache,
            recs
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        service::withdraw_all();
        self.gui_menus.clear();
        self.engine.shutdown();
        soulshale_plugin::info!("{PLUGIN_ID} disabled cleanly");
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent SkinBridge);


/// Submits permission metadata to `permcore.meta.v1` when available.
pub(crate) fn register_permission_meta() {
    const META: &[(&str, &str, &str, &str, u32)] = &[
        ("skinbridge.player", "Quyền người chơi cơ bản dùng SkinBridge", "Basic player access to SkinBridge", "/skin", 1),
        ("skinbridge.command", "Sử dụng lệnh chính /skin", "Use the base /skin command", "/skin", 1),
        ("skinbridge.command.set", "Đặt skin theo tên người chơi", "Set skin by player name", "/skin set", 1),
        ("skinbridge.command.set.url", "Đặt skin từ URL hình ảnh", "Set skin from image URL", "/skin url", 1),
        ("skinbridge.command.clear", "Xóa skin tùy chỉnh về mặc định", "Clear custom skin to default", "/skin clear", 1),
        ("skinbridge.command.update", "Cập nhật skin từ Mojang", "Update skin from Mojang", "/skin update", 1),
        ("skinbridge.command.search", "Tìm kiếm skin", "Search skins", "/skin search", 1),
        ("skinbridge.command.random", "Chọn skin ngẫu nhiên", "Apply a random skin", "/skin random", 1),
        ("skinbridge.command.undo", "Hoàn tác skin trước đó", "Undo to previous skin", "/skin undo", 1),
        ("skinbridge.command.gui", "Mở giao diện chọn skin (/skins)", "Open the skins selection GUI (/skins)", "/skins", 1),
        ("skinbridge.command.skull", "Nhận đầu nhân vật có skin (/skull)", "Give yourself a textured player head (/skull)", "/skull", 1),
        ("skinbridge.command.skull.other", "Lấy đầu của người chơi/skin khác (/skull <tên>)", "Request another player/skin's head (/skull <name>)", "/skull", 2),
        ("skinbridge.ownskin", "Đặt skin giống tên tài khoản của chính mình", "Set own account skin", "/skin", 1),
        ("skinbridge.bypasscooldown", "Bỏ qua thời gian chờ đổi skin", "Bypass skin change cooldown", "/skin", 2),
        ("skinbridge.bypassdisabled", "Bỏ qua danh sách skin bị cấm", "Bypass disabled skins list", "/skin", 2),
        ("skinbridge.admincommand", "Quyền truy cập lệnh quản trị SkinBridge", "Access SkinBridge admin command", "/skinbridge", 2),
        ("skinbridge.admincommand.reload", "Tải lại cấu hình SkinBridge", "Reload SkinBridge configuration", "/skinbridge reload", 2),
        ("skinbridge.admincommand.status", "Xem trạng thái SkinBridge", "View SkinBridge status", "/skinbridge status", 2),
        ("skinbridge.admincommand.set", "Đặt skin cho người chơi khác", "Set another player's skin", "/skinbridge set", 2),
        ("skinbridge.admincommand.clear", "Xóa skin của người chơi khác", "Clear another player's skin", "/skinbridge clear", 2),
        ("skinbridge.admincommand.drop", "Xóa dữ liệu skin khỏi bộ nhớ đệm", "Drop cached skin data", "/skinbridge drop", 2),
        ("skinbridge.admincommand.purgeolddata", "Dọn dẹp dữ liệu skin cũ", "Purge old skin data", "/skinbridge purgeolddata", 2),
        ("skinbridge.admincommand.applyskin", "Áp dụng lại skin cho người chơi", "Re-apply skin to a player", "/skinbridge applyskin", 2),
        ("skinbridge.admincommand.applyskinall", "Áp dụng lại skin cho tất cả người chơi", "Re-apply skins to all players", "/skinbridge applyskinall", 2),
        ("skinbridge.admincommand.props", "Xem thuộc tính texture skin của người chơi", "Inspect player skin texture properties", "/skinbridge props", 2),
        ("skinbridge.admincommand.import", "Nhập dữ liệu skin", "Import skin data", "/skinbridge import", 2),
    ];
    for &(node, desc_vi, desc_en, command, default_val) in META {
        abi_support::perms::register_perm_meta(node, desc_vi, desc_en, command, default_val);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::c_void;
    use std::path::PathBuf;

    use abi_support::service::{ServiceTable as _, validate_table_header};
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64_STD;
    use soulshale_plugin::abi::{Str, StrBuf, status};

    use crate::commands::execute_admin;
    use crate::config::SkinBridgeConfig;
    use crate::fetcher::extract_mineskin_texture;
    use crate::migrate::import_from_skinsrestorer_dir;
    use crate::model::{
        PlayerSkinRecord, SkinData, SkinType, SkinVariant, decode_texture_value,
        encode_profile_properties, extract_textures_from_properties_json, format_abi_uuid,
        make_skin_key, now_epoch_secs, parse_abi_uuid,
    };
    use crate::service::{
        SERVICE_SKINBRIDGE_V1, SERVICE_V1, SkinBridgeServiceV1, bind_engine_for_ffi,
        resolve_placeholder,
    };
    use crate::storage::SkinStorage;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "skinbridge_test_{name}_{}",
            uuid::Uuid::new_v4()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    fn sample_texture_value(profile_name: &str, hash: &str, slim: bool) -> String {
        let json = if slim {
            serde_json::json!({
                "timestamp": 1_798_036_833_243i64,
                "profileId": "1d0101f11ad54aee98d5116a49040eec",
                "profileName": profile_name,
                "signatureRequired": true,
                "textures": {
                    "SKIN": {
                        "url": format!("http://textures.minecraft.net/texture/{hash}"),
                        "metadata": { "model": "slim" }
                    }
                }
            })
        } else {
            serde_json::json!({
                "timestamp": 1_798_036_833_243i64,
                "profileId": "1d0101f11ad54aee98d5116a49040eec",
                "profileName": profile_name,
                "signatureRequired": true,
                "textures": {
                    "SKIN": {
                        "url": format!("http://textures.minecraft.net/texture/{hash}")
                    }
                }
            })
        };
        BASE64_STD.encode(json.to_string().as_bytes())
    }

    #[test]
    fn plugin_id_matches_manifest() {
        assert_eq!(PLUGIN_ID, "skinbridge");
    }

    #[test]
    fn parse_real_skinsrestorer_config_yml_readonly() {
        let real_cfg_path =
            PathBuf::from(r"d:\MC\MC_Soulshale_Test\run\plugins\SkinsRestorer\config.yml");
        assert!(
            real_cfg_path.is_file(),
            "expected real SkinsRestorer/config.yml at {}",
            real_cfg_path.display()
        );
        let cfg = SkinBridgeConfig::from_file(&real_cfg_path).expect("parse real config.yml");
        assert!(
            !cfg.locale.is_empty(),
            "SkinsRestorer locale must be non-empty"
        );
        assert!(!cfg.disable_prefix);
        assert!(cfg.skin_without_perm);
        assert_eq!(cfg.skin_change_cooldown_secs, 30);
        assert_eq!(cfg.skin_error_cooldown_secs, 5);
        assert_eq!(cfg.skin_expires_after_mins, 15);
        assert_eq!(cfg.uuid_expires_after_mins, 60);
        assert!(!cfg.disallow_auto_update_skin);
        assert!(!cfg.default_skins.enabled);
        assert!(!cfg.default_skins.apply_for_premium);
        assert!(
            !cfg.default_skins.list.is_empty(),
            "default_skins.list should be non-empty"
        );
        assert!(!cfg.disabled_skins.enabled);
        assert_eq!(cfg.disabled_skins.list, vec!["steve", "owner"]);
        assert!(!cfg.per_skin_permissions);
        assert!(cfg.allow_mineskin_api);
        // Placeholder `"key"` in real config must be treated as None.
        assert_eq!(cfg.mineskin_api_key, None);
        assert!(cfg.resource_pack_fix);
        assert_eq!(
            cfg.parsed_sound(),
            Some(("minecraft:entity.player.teleport".to_owned(), 0.7))
        );
    }

    #[test]
    fn texture_base64_decoding_and_profile_properties_roundtrip() {
        let hash = "5ba45a80b7abed8623b079392547a09a62576c4c2e58e07d31a1de65791d0afa";
        let val_slim = sample_texture_value("FDxMinh", hash, true);
        let decoded = decode_texture_value(&val_slim).expect("decode slim texture");
        assert_eq!(decoded.profile_name.as_deref(), Some("FDxMinh"));
        assert_eq!(decoded.texture_id.as_deref(), Some(hash));
        assert_eq!(
            decoded.texture_url.as_deref(),
            Some("http://textures.minecraft.net/texture/5ba45a80b7abed8623b079392547a09a62576c4c2e58e07d31a1de65791d0afa")
        );
        assert_eq!(decoded.variant, SkinVariant::Slim);

        let val_classic = sample_texture_value("Notch", hash, false);
        let decoded_c = decode_texture_value(&val_classic).expect("decode classic texture");
        assert_eq!(decoded_c.variant, SkinVariant::Classic);

        let props_json = encode_profile_properties(&val_slim, "SIG_DATA_123");
        let (v2, s2) =
            extract_textures_from_properties_json(&props_json).expect("extract textures prop");
        assert_eq!(v2, val_slim);
        assert_eq!(s2, "SIG_DATA_123");

        // Exact Java UUID.nameUUIDFromBytes("OfflinePlayer:Notch") parity
        assert_eq!(
            crate::model::offline_player_uuid("Notch"),
            "b50ad385-829d-3141-a216-7e7d7539ba7f"
        );

        // Also test MineSkin v2 JSON extraction
        let ms_v2 = serde_json::json!({
            "skin": {
                "texture": {
                    "data": { "value": val_classic, "signature": "MS_SIG" }
                }
            }
        });
        assert_eq!(
            extract_mineskin_texture(&ms_v2),
            Some((val_classic, "MS_SIG".to_owned()))
        );
    }

    #[test]
    fn sqlite_wal_cache_ttl_expiry_cooldowns_history_and_purge() {
        let dir = temp_dir("sqlite");
        let db = SkinStorage::open(&dir.join("skinbridge.db")).expect("open sqlite");
        let now = 1_750_000_000i64;
        let ttl = 900i64; // 15 minutes

        let val = sample_texture_value("Steve", "abc123", false);
        let skin = SkinData {
            skin_key: make_skin_key(SkinType::Player, "Steve", None),
            skin_type: SkinType::Player,
            display_name: "Steve".to_owned(),
            variant: Some(SkinVariant::Classic),
            value: val.clone(),
            signature: "SIG".to_owned(),
            fetched_at: now - 300, // 5 mins old
        };
        db.upsert_skin(&skin).expect("upsert player skin");

        // Fresh within 15m TTL
        assert!(
            db.get_fresh_skin(&skin.skin_key, now, ttl, false)
                .expect("fresh check")
                .is_some()
        );
        // Expired after 20m when auto-update is allowed
        assert!(
            db.get_fresh_skin(&skin.skin_key, now + 1_200, ttl, false)
                .expect("expired check")
                .is_none()
        );
        // Still returned when disallowAutoUpdateSkin = true
        assert!(
            db.get_fresh_skin(&skin.skin_key, now + 1_200, ttl, true)
                .expect("disallow auto update")
                .is_some()
        );
        // TTL = 0 forces re-fetch
        assert!(
            db.get_fresh_skin(&skin.skin_key, now, 0, false)
                .expect("ttl=0")
                .is_none()
        );

        // Cooldowns
        let u = "11111111-2222-3333-4444-555555555555";
        assert_eq!(db.remaining_cooldown(u, "skin", now).expect("cd 0"), 0);
        db.set_cooldown(u, "skin", now + 30).expect("set cd");
        assert_eq!(db.remaining_cooldown(u, "skin", now + 10).expect("cd 20"), 20);
        assert_eq!(db.remaining_cooldown(u, "skin", now + 35).expect("cd exp"), 0);

        // History push & pop with max_len=2
        db.push_history(u, SkinType::Player, "first", None, now, 2)
            .expect("h1");
        db.push_history(u, SkinType::Player, "second", None, now + 1, 2)
            .expect("h2");
        db.push_history(u, SkinType::Player, "third", None, now + 2, 2)
            .expect("h3");
        assert_eq!(
            db.pop_history(u).expect("pop1").map(|h| h.skin_identifier),
            Some("third".to_owned())
        );
        assert_eq!(
            db.pop_history(u).expect("pop2").map(|h| h.skin_identifier),
            Some("second".to_owned())
        );
        assert!(db.pop_history(u).expect("pop3").is_none());

        // Purge old player skins & expired cooldowns
        let (purged_skins, _, purged_cd) = db
            .purge_old_data(now, now + 40)
            .expect("purge_old_data");
        assert_eq!(purged_skins, 1);
        assert_eq!(purged_cd, 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn disabled_skins_filter_url_restriction_and_default_skins_picker() {
        let yaml = r#"
commands:
  disabledSkins:
    enabled: true
    list:
      - Steve
      - Owner
  restrictSkinUrls:
    enabled: true
    list:
      - https://i.imgur.com
      - https://textures.minecraft.net
storage:
  defaultSkins:
    enabled: true
    applyForPremium: false
    random: false
    list:
      - xknat
      - pistonmaster
"#;
        let mut cfg = SkinBridgeConfig::from_yaml_str(yaml).expect("parse yaml");

        // Disabled skins filter (case-insensitive)
        assert!(cfg.is_skin_disabled("steve"));
        assert!(cfg.is_skin_disabled("OWNER"));
        assert!(!cfg.is_skin_disabled("Notch"));

        // URL whitelist
        assert!(cfg.is_url_allowed("https://i.imgur.com/abc.png"));
        assert!(!cfg.is_url_allowed("https://evil.example.com/skin.png"));

        // Default skins picker: skipped for premium when applyForPremium = false
        assert_eq!(cfg.pick_default_skin(true), None);
        assert_eq!(cfg.pick_default_skin(false), Some("xknat".to_owned()));

        // Random picker when random = true and applyForPremium = true
        cfg.default_skins.apply_for_premium = true;
        cfg.default_skins.random = true;
        for _ in 0..10 {
            let picked = cfg.pick_default_skin(true).expect("picked default skin");
            assert!(picked == "xknat" || picked == "pistonmaster");
        }
    }

    #[test]
    fn direct_importer_reads_v15_and_legacy_skinsrestorer_files_and_real_dir() {
        let dir = temp_dir("import");
        let sr = dir.join("SkinsRestorer");
        std::fs::create_dir_all(sr.join("players")).expect("players dir");
        std::fs::create_dir_all(sr.join("skins")).expect("skins dir");
        std::fs::create_dir_all(sr.join("cache")).expect("cache dir");
        std::fs::create_dir_all(sr.join("cooldowns")).expect("cooldowns dir");

        let val = sample_texture_value("FDxMinh", "deadbeef01", false);

        // v15 .player JSON
        std::fs::write(
            sr.join("players/1d0101f1-1ad5-4aee-98d5-116a49040eec.player"),
            r#"{"uniqueId":"1d0101f1-1ad5-4aee-98d5-116a49040eec","lastKnownName":"FDxMinh","skinIdentifier":{"identifier":"FDxMinh","skinType":"PLAYER"}}"#,
        )
        .expect("write v15 player");

        // Legacy v14 .player plain text
        std::fs::write(sr.join("players/LegacyUser.player"), "Notch\n").expect("write legacy player");

        // v15 .playerskin JSON
        std::fs::write(
            sr.join("skins/1d0101f1-1ad5-4aee-98d5-116a49040eec.playerskin"),
            serde_json::json!({
                "uniqueId": "1d0101f1-1ad5-4aee-98d5-116a49040eec",
                "lastKnownName": "FDxMinh",
                "value": val,
                "signature": "SIG_V15",
                "timestamp": 1_798_036_833i64
            })
            .to_string(),
        )
        .expect("write playerskin");

        // Legacy 3-line .skin
        std::fs::write(
            sr.join("skins/vipskin.skin"),
            format!("{val}\nSIG_LEGACY\n1798036833000\n"),
        )
        .expect("write legacy skin");

        // .mojangcache
        std::fs::write(
            sr.join("cache/FDxMinh.mojangcache"),
            r#"{"uniqueId":"1d0101f1-1ad5-4aee-98d5-116a49040eec","timestamp":1798036833}"#,
        )
        .expect("write mojangcache");

        // cooldown JSON
        std::fs::write(
            sr.join("cooldowns/1d0101f1-1ad5-4aee-98d5-116a49040eec.json"),
            format!(
                r#"{{"owner":"1d0101f1-1ad5-4aee-98d5-116a49040eec","groupName":"skin","creationTime":{},"durationSeconds":60}}"#,
                now_epoch_secs()
            ),
        )
        .expect("write cooldown");

        let db = SkinStorage::open(&dir.join("skinbridge.db")).expect("open db");
        let (rep, _) = import_from_skinsrestorer_dir(&sr, &db, 36).expect("import synthetic sr");
        assert_eq!(rep.players_imported, 2);
        assert_eq!(rep.skins_imported, 2);
        assert_eq!(rep.uuid_cache_imported, 1);
        assert_eq!(rep.cooldowns_imported, 1);

        let rec = db
            .get_player_skin("1d0101f1-1ad5-4aee-98d5-116a49040eec")
            .expect("get player")
            .expect("player exists");
        assert_eq!(rec.skin_identifier, "FDxMinh");
        assert!(db.find_skin_by_name("vipskin").expect("legacy").is_some());

        // Read-only import verification against real MC_Soulshale_Test SkinsRestorer folder
        let real_sr = PathBuf::from(r"d:\MC\MC_Soulshale_Test\run\plugins\SkinsRestorer");
        if real_sr.is_dir() {
            let db2 = SkinStorage::open(&dir.join("real_import.db")).expect("open db2");
            let (real_rep, recs) =
                import_from_skinsrestorer_dir(&real_sr, &db2, 36).expect("import real sr");
            assert!(real_rep.skins_imported >= 1, "expected at least 1 real .playerskin");
            assert!(real_rep.uuid_cache_imported >= 1, "expected real .mojangcache entries");
            assert!(!recs.is_empty(), "expected recommendations.json entries");

            // Verify v15 `"type": "CUSTOM"` / `"type": "URL"` alias fixed mis-typed player rows
            let school = db2
                .get_player_skin("00000000-0000-0000-0009-01f1670e4f15")
                .expect("query school")
                .expect("school player exists");
            assert_eq!(school.skin_type, SkinType::Custom);
            let url_rec = db2
                .get_player_skin("00000000-0000-0000-0009-01f18d2571dc")
                .expect("query url player")
                .expect("url player exists");
            assert_eq!(url_rec.skin_type, SkinType::Url);
            assert_eq!(url_rec.skin_variant, Some(SkinVariant::Slim));

            // Verify search_skins orders custom -> player -> url
            let listed = db2.search_skins("", 200).expect("search_skins");
            assert!(listed.len() >= 100);
            let first_url = listed.iter().position(|s| s.skin_type == SkinType::Url);
            let last_custom = listed.iter().rposition(|s| s.skin_type == SkinType::Custom);
            if let (Some(fu), Some(lc)) = (first_url, last_custom) {
                assert!(lc < fu, "custom skins must precede url skins in /skins GUI");
            }
        }

        // Verify GUI head profile builder attaches signed texture & produces valid ItemMeta SNBT
        let gui_skin = SkinData {
            skin_key: make_skin_key(SkinType::Custom, "Knight", None),
            skin_type: SkinType::Custom,
            display_name: "Knight".to_owned(),
            variant: Some(SkinVariant::Classic),
            value: val.clone(),
            signature: "SIG_TEST".to_owned(),
            fetched_at: now_epoch_secs(),
        };
        let prof = crate::gui::build_head_profile(&gui_skin).expect("head profile");
        let meta = ItemMeta::new().profile(&prof);
        let comps = meta.components();
        let (_, prof_snbt) = comps
            .iter()
            .find(|(k, _)| k == "profile" || k == "minecraft:profile")
            .expect("profile component present");
        assert!(prof_snbt.contains("\"properties\":"));
        assert!(prof_snbt.contains("textures"));
        assert!(prof_snbt.contains(&val));
        assert!(prof_snbt.contains("SIG_TEST"));

        // Empty value yields None
        let empty_skin = SkinData {
            value: String::new(),
            ..gui_skin
        };
        assert!(crate::gui::build_head_profile(&empty_skin).is_none());

        // URL GUI label strips query params cleanly
        let eng = Arc::new(SkinEngine::open(&dir).expect("open eng for label"));
        let url_skin = SkinData {
            skin_key: make_skin_key(
                SkinType::Url,
                "https://cdn.discordapp.com/a/b/Toki-3.0.png?ex=123&hm=456",
                Some(SkinVariant::Classic),
            ),
            skin_type: SkinType::Url,
            display_name: "https://cdn.discordapp.com/a/b/Toki-3.0.png?ex=123&hm=456".to_owned(),
            variant: Some(SkinVariant::Classic),
            value: val,
            signature: "SIG".to_owned(),
            fetched_at: now_epoch_secs(),
        };
        assert_eq!(crate::gui::format_gui_label(&eng, &url_skin), "Toki-3.0.png");
        eng.shutdown();

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn skinbridge_v1_ffi_service_and_placeholders_end_to_end() {
        let dir = temp_dir("ffi");
        let engine = Arc::new(SkinEngine::open(&dir).expect("open engine"));
        bind_engine_for_ffi(Some(Arc::clone(&engine)));

        // Validate C-ABI service header via abi-support
        assert_eq!(SkinBridgeServiceV1::NAME, SERVICE_SKINBRIDGE_V1);
        assert_eq!(SkinBridgeServiceV1::VERSION, 1);
        let ptr = (&raw const SERVICE_V1).cast::<c_void>();
        // SAFETY: `SERVICE_V1` is a valid `'static` `#[repr(C)]` service table.
        let tbl = unsafe { validate_table_header::<SkinBridgeServiceV1>(ptr, 1, 1) }
            .expect("valid skinbridge.v1 table");

        let player =
            parse_abi_uuid("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee").expect("valid test uuid");
        let hash = "cafebabe0123456789abcdef0123456789abcdef0123456789abcdef01234567";
        let val = sample_texture_value("HeroSkin", hash, true);

        // Before assignment: placeholders return defaults, FFI returns NOT_FOUND
        assert_eq!(
            resolve_placeholder(&engine, Some(player), "skin_name_or_none").as_deref(),
            Some("None")
        );
        let mut raw_buf = [0u8; 256];
        let mut sbuf = StrBuf {
            ptr: raw_buf.as_mut_ptr(),
            cap: raw_buf.len(),
            len: 0,
        };
        // SAFETY: `sbuf` points to valid stack buffer.
        assert_eq!(unsafe { (tbl.get_skin_name)(player, &raw mut sbuf) }, status::NOT_FOUND);

        // Assign raw skin via `skinbridge.v1::set_skin_raw`
        // SAFETY: All `Str` slices borrow live local strings for the call.
        let st = unsafe {
            (tbl.set_skin_raw)(
                player,
                Str::new("HeroSkin"),
                Str::new(&val),
                Str::new("SIGNED_BYTES"),
            )
        };
        assert_eq!(st, status::OK);

        // Read back skin name, texture ID, and texture URL through FFI
        let read_ffi = |f: unsafe extern "C" fn(soulshale_plugin::abi::Uuid, *mut StrBuf) -> soulshale_plugin::abi::Status| -> String {
            let mut b = vec![0u8; 2048];
            let mut sb = StrBuf {
                ptr: b.as_mut_ptr(),
                cap: b.len(),
                len: 0,
            };
            // SAFETY: `sb` points to valid heap buffer `b`.
            let rc = unsafe { f(player, &raw mut sb) };
            assert_eq!(rc, status::OK);
            String::from_utf8(b[..sb.len].to_vec()).expect("utf8")
        };

        assert_eq!(read_ffi(tbl.get_skin_name), "HeroSkin");
        assert_eq!(read_ffi(tbl.get_texture_value), val);
        assert_eq!(read_ffi(tbl.get_texture_signature), "SIGNED_BYTES");
        assert_eq!(read_ffi(tbl.get_texture_id), hash);
        assert_eq!(
            read_ffi(tbl.get_texture_url),
            format!("http://textures.minecraft.net/texture/{hash}")
        );

        // Verify all required `%skinsrestorer_*%` placeholders
        assert_eq!(
            resolve_placeholder(&engine, Some(player), "skin_name_or_none").as_deref(),
            Some("HeroSkin")
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(player), "skin_name_or_player_name").as_deref(),
            Some("HeroSkin")
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(player), "texture_id").as_deref(),
            Some(hash)
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(player), "texture_url").as_deref(),
            Some(format!("http://textures.minecraft.net/texture/{hash}").as_str())
        );

        // Verify `/sr status`, `/sr props`, `/sr drop`, `/sr purgeolddata`, `/sr clear`
        assert!(execute_admin(&engine, &["status".into()]).contains("SkinBridge v0.1.0"));
        assert!(
            execute_admin(&engine, &["props".into(), format_abi_uuid(player)]).contains(hash)
        );

        // Clear via FFI
        // SAFETY: `clear_skin` takes a plain UUID by value.
        assert_eq!(unsafe { (tbl.clear_skin)(player) }, status::OK);
        assert_eq!(
            resolve_placeholder(&engine, Some(player), "skin_name_or_none").as_deref(),
            Some("None")
        );

        // Clean up global FFI slot & runtime
        bind_engine_for_ffi(None);
        engine.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn admin_commands_set_clear_drop_and_purge() {
        let dir = temp_dir("admin");
        let engine = Arc::new(SkinEngine::open(&dir).expect("open engine"));
        let u_str = "22222222-3333-4444-5555-666666666666";
        let val = sample_texture_value("Knight", "1234567890abcdef", false);

        engine
            .storage()
            .upsert_skin(&SkinData {
                skin_key: make_skin_key(SkinType::Custom, "Knight", None),
                skin_type: SkinType::Custom,
                display_name: "Knight".to_owned(),
                variant: Some(SkinVariant::Classic),
                value: val,
                signature: "SIG".to_owned(),
                fetched_at: now_epoch_secs(),
            })
            .expect("seed custom skin");

        engine
            .storage()
            .set_player_skin(&PlayerSkinRecord {
                uuid: u_str.to_owned(),
                last_known_name: "Bob".to_owned(),
                skin_type: SkinType::Custom,
                skin_identifier: "Knight".to_owned(),
                skin_variant: Some(SkinVariant::Classic),
                updated_at: now_epoch_secs(),
            })
            .expect("seed player");

        let set_out = execute_admin(&engine, &["set".into(), "Bob".into(), "Knight".into()]);
        assert!(set_out.contains("Knight"), "unexpected set output: {set_out}");

        // Verify clean standalone command & placeholder defaults + /skull cache hit.
        assert_eq!(crate::commands::ADMIN_ALIASES, &["skinbridge"]);
        assert!(!SkinBridgeConfig::default().enable_sr_placeholder_alias);
        let p_id = soulshale_plugin::abi::Uuid { hi: 1, lo: 7 };
        let skull_out = engine
            .give_skull(p_id, "Knight".into(), 5)
            .expect("cached skull should succeed");
        assert!(skull_out.contains("5x head"), "unexpected skull msg: {skull_out}");

        let clear_out = execute_admin(&engine, &["clear".into(), "Bob".into()]);
        assert!(clear_out.contains("Cleared"), "unexpected clear output: {clear_out}");

        let drop_out = execute_admin(&engine, &["drop".into(), "custom".into(), "Knight".into()]);
        assert!(drop_out.contains("1"), "unexpected drop output: {drop_out}");

        let purge_out = execute_admin(&engine, &["purgeolddata".into(), "30".into()]);
        assert!(purge_out.contains("Purged"), "unexpected purge output: {purge_out}");

        engine.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

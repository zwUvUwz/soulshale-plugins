//! `permcore` — 1:1 native Rust replacement for `LuckPerms-Bukkit-5.5.53.jar`
//! with lock-free compiled permission tree, 6-table SQLite WAL storage,
//! zero-loss importers (`.json.gz`, SQLite, YAML), self-hosted Web Editor,
//! in-game `/lp gui`, `GroupsSpec`, `luckperms` placeholders, and `permcore.v1` service.

pub mod commands;
pub mod config;
pub mod engine;
pub mod eval;
pub mod gui;
pub mod migrate;
pub mod model;
pub mod service;
pub mod storage;
pub mod web_editor;

use std::sync::Arc;

use abi_support::i18n::I18n;
use parking_lot::Mutex;
use soulshale_plugin::prelude::*;

use crate::engine::PermEngine;
use crate::gui::GuiManager;
use crate::web_editor::WebEditorHandle;

const EN_YML: &str = include_str!("../lang/en.yml");
const VI_YML: &str = include_str!("../lang/vi.yml");

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "permcore";

/// Main concurrent plugin state.
#[derive(Debug)]
pub struct PermCore {
    pub(crate) engine: Arc<PermEngine>,
    pub(crate) gui: Arc<GuiManager>,
    pub(crate) i18n: Arc<I18n>,
    web_handle: Mutex<Option<WebEditorHandle>>,
}

impl ConcurrentPlugin for PermCore {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let data_dir = soulshale_plugin::data_dir()
            .unwrap_or_else(|_| std::path::PathBuf::from("plugins/permcore"));
        let i18n = Arc::new(I18n::load(&data_dir, "vi", &[("en", EN_YML), ("vi", VI_YML)]));
        let engine = Arc::new(PermEngine::open(&data_dir).map_err(Error::msg)?);
        let gui = Arc::new(GuiManager::new());

        // Register permcore's own permission nodes.
        for (node, _, _, _, _) in service::OWN_PERMISSION_META {
            load.permission(node, PermissionDefault::Op)?;
        }

        // Register permission slot, permcore.v1 & permcore.meta.v1 C-ABI services, GroupsSpec, and placeholders.
        service::register_all(Arc::clone(&engine));

        // Register /lp and all LuckPerms aliases.
        for alias in commands::COMMAND_ALIASES {
            load.command(commands::build_command(alias))?;
        }

        // Player join/leave tracking (UUID cache + online GUI list).
        load.on::<event::PlayerJoin>().handle(|this, _ctx, e| {
            this.engine.on_player_join(e.player(), e.name());
            Ok(())
        })?;
        load.on::<event::PlayerLeave>().handle(|this, _ctx, e| {
            this.engine.on_player_leave(e.player());
            Ok(())
        })?;

        // In-game /pc gui click/close handlers.
        load.on::<event::InventoryClick>().handle(|this, ctx, e| {
            this.gui.on_click(ctx, &this.gui, &this.engine, e)
        })?;
        load.on::<event::InventoryClose>().handle(|this, _ctx, e| {
            this.gui.on_close(e);
            Ok(())
        })?;

        Ok(Self {
            engine,
            gui,
            i18n,
            web_handle: Mutex::new(None),
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        let cfg = self.engine.config();
        if cfg.web_editor.enabled {
            match web_editor::spawn(Arc::clone(&self.engine), &cfg.web_editor.bind) {
                Ok(handle) => {
                    let public_base = cfg.web_editor.resolve_public_url(handle.local_addr());
                    self.engine.set_active_web_url(public_base.clone());
                    soulshale_plugin::info!(
                        "{PLUGIN_ID}: self-hosted Web Editor listening on http://{} (public: {public_base})",
                        handle.local_addr(),
                    );
                    *self.web_handle.lock() = Some(handle);
                }
                Err(e) => {
                    soulshale_plugin::warn!("{PLUGIN_ID}: failed to start Web Editor: {e}");
                }
            }
        }
        soulshale_plugin::info!(
            "{PLUGIN_ID} enabled (rev {}, {} groups, {} users)",
            self.engine.revision(),
            self.engine.snapshot().groups.len(),
            self.engine.snapshot().users.len()
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        if let Some(handle) = self.web_handle.lock().take() {
            handle.shutdown();
        }
        service::withdraw_all();
        soulshale_plugin::info!("{PLUGIN_ID} disabled cleanly");
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent PermCore);

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64_STD;
    use ed25519_dalek::{Signer, SigningKey};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    use crate::commands::execute_lp;
    use crate::config::PermCoreConfig;
    use crate::engine::{Actor, ChangeSet, EditOperation, HolderKind};
    use crate::eval::{CompiledSnapshot, Tristate, make_group, make_user};
    use crate::migrate;
    use crate::model::{ContextSet, Node, SnapshotData, TrackRecord, now_epoch_secs};
    use crate::storage::Storage;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("permcore_test_{name}_{}", uuid::Uuid::new_v4()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn plugin_id_matches_manifest() {
        assert_eq!(PLUGIN_ID, "permcore");
    }

    #[test]
    fn eval_inheritance_weights_wildcards_negation_regex_shorthand_and_expiry() {
        let mut raw = SnapshotData::default();
        let now = 1_700_000_000i64;

        raw.groups.insert(
            "default".to_owned(),
            make_group(
                "default",
                vec![
                    Node::new("weight.10", true),
                    Node::new("essentials.home", true),
                    Node::new("essentials.(spawn|warp)", true),
                    Node::new("prefix.10.&7[Member] ", true),
                    Node::new("meta.tier.free", true),
                ],
            ),
        );
        raw.groups.insert(
            "vip".to_owned(),
            make_group(
                "vip",
                vec![
                    Node::new("weight.50", true),
                    Node::new("group.default", true),
                    Node::new("chat.*", true),
                    Node::new("chat.spam", false),
                    Node::new("r=^kits\\.vip\\.[1-3]$", true),
                    Node::new("prefix.50.<#55ff55>[VIP] ", true),
                    Node::with_meta("temp.boost", true, Some(now + 60), ContextSet::global()),
                    Node::with_meta("temp.expired", true, Some(now - 5), ContextSet::global()),
                ],
            ),
        );
        raw.groups.insert(
            "admin".to_owned(),
            make_group(
                "admin",
                vec![
                    Node::new("weight.100", true),
                    Node::new("group.vip", true),
                    Node::new("*", true),
                    Node::new("suffix.100.&c ★", true),
                ],
            ),
        );

        let uuid = "11111111-2222-3333-4444-555555555555";
        raw.users.insert(
            uuid.to_owned(),
            make_user(
                uuid,
                "alice",
                "default",
                vec![
                    Node::new("group.vip", true),
                    Node::new("essentials.warp", false), // direct negation overrides inherited shorthand
                ],
            ),
        );

        let cfg = PermCoreConfig::default();
        let snap = CompiledSnapshot::compile(raw, &cfg, 1);
        let ctx = ContextSet::global();

        assert_eq!(snap.check_user(uuid, "essentials.home", &ctx, now), Tristate::True);
        assert_eq!(snap.check_user(uuid, "essentials.spawn", &ctx, now), Tristate::True);
        assert_eq!(snap.check_user(uuid, "essentials.warp", &ctx, now), Tristate::False);
        assert_eq!(snap.check_user(uuid, "chat.color", &ctx, now), Tristate::True);
        assert_eq!(snap.check_user(uuid, "chat.spam", &ctx, now), Tristate::False);
        assert_eq!(snap.check_user(uuid, "kits.vip.2", &ctx, now), Tristate::True);
        assert_eq!(snap.check_user(uuid, "kits.vip.9", &ctx, now), Tristate::Undefined);
        assert_eq!(snap.check_user(uuid, "temp.boost", &ctx, now), Tristate::True);
        assert_eq!(snap.check_user(uuid, "temp.expired", &ctx, now), Tristate::Undefined);

        // Primary group by weight & prefix/meta resolution
        assert_eq!(snap.user_primary_group(uuid, &ctx, now), "vip");
        assert_eq!(snap.user_prefix(uuid, &ctx, now).as_deref(), Some("<#55ff55>[VIP] "));
        assert_eq!(snap.user_meta(uuid, "tier", &ctx, now).as_deref(), Some("free"));

        // Admin wildcard + suffix
        assert_eq!(snap.check_group_verbose("admin", "anything.at.all", &ctx, now).result, Tristate::True);
        assert_eq!(snap.group_suffix("admin", &ctx, now).as_deref(), Some("&c ★"));
    }

    #[test]
    fn eval_multidimensional_contexts_at_least_one_value_per_key() {
        let mut raw = SnapshotData::default();
        let mut req = ContextSet::global();
        req.insert("server", "survival");
        req.insert("world", "world_nether");
        req.insert("world", "world_the_end");
        req.insert("gamemode", "survival");

        raw.groups.insert(
            "default".to_owned(),
            make_group(
                "default",
                vec![Node::with_meta("fly.allow", true, None, req)],
            ),
        );
        let cfg = PermCoreConfig {
            server: "survival".to_owned(),
            ..PermCoreConfig::default()
        };
        let snap = CompiledSnapshot::compile(raw, &cfg, 1);
        let uuid = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";

        // Matching one of the two worlds + gamemode + config server=survival
        let mut q1 = ContextSet::global();
        q1.insert("world", "world_the_end");
        q1.insert("gamemode", "survival");
        assert_eq!(snap.check_user(uuid, "fly.allow", &q1, 100), Tristate::True);

        // Wrong world
        let mut q2 = ContextSet::global();
        q2.insert("world", "world");
        q2.insert("gamemode", "survival");
        assert_eq!(snap.check_user(uuid, "fly.allow", &q2, 100), Tristate::Undefined);

        // Missing gamemode
        let mut q3 = ContextSet::global();
        q3.insert("world", "world_nether");
        assert_eq!(snap.check_user(uuid, "fly.allow", &q3, 100), Tristate::Undefined);
    }

    #[test]
    fn sqlite_wal_and_json_gz_yaml_roundtrip_parity_checksum() {
        let dir = temp_dir("parity");
        let db_path = dir.join("permcore.db");
        let gz_path = dir.join("export.json.gz");
        let yaml_dir = dir.join("yaml-storage");

        let mut raw = SnapshotData::default();
        let mut ctx = ContextSet::global();
        ctx.insert("server", "lobby");
        ctx.insert("world", "spawn");
        ctx.insert("gamemode", "adventure");

        raw.groups.insert(
            "default".to_owned(),
            make_group("default", vec![Node::with_meta("chat.use", true, None, ctx)]),
        );
        raw.tracks.insert(
            "staff".to_owned(),
            TrackRecord {
                name: "staff".to_owned(),
                groups: vec!["default".to_owned(), "mod".to_owned(), "admin".to_owned()],
            },
        );
        raw.users.insert(
            "00000000-0000-0000-0000-000000000042".to_owned(),
            make_user(
                "00000000-0000-0000-0000-000000000042",
                "bob",
                "default",
                vec![Node::new("group.default", true)],
            ),
        );

        let expected_sha = raw.parity_checksum();

        // 1. SQLite WAL round-trip
        let mut st = Storage::open(&db_path, false).unwrap();
        st.replace_snapshot(&raw).unwrap();
        let from_sql = st.load_snapshot().unwrap();
        assert_eq!(from_sql.parity_checksum(), expected_sha);

        // 2. Direct external SQLite importer
        let (fmt_sql, ext_sql) = migrate::load_from_path(&db_path).unwrap();
        assert_eq!(fmt_sql, "sqlite");
        assert_eq!(ext_sql.parity_checksum(), expected_sha);

        // 3. .json.gz export + import parity
        let rep = migrate::export_json_file(&raw, &gz_path, "test").unwrap();
        assert_eq!(rep.sha256, expected_sha);
        let (fmt_gz, from_gz) = migrate::load_from_path(&gz_path).unwrap();
        assert_eq!(fmt_gz, "json.gz");
        assert_eq!(from_gz.parity_checksum(), expected_sha);

        // 4. YAML folder export + import parity
        let y_rep = migrate::export_yaml_dir(&raw, &yaml_dir).unwrap();
        assert_eq!(y_rep.sha256, expected_sha);
        let (fmt_y, from_y) = migrate::load_from_path(&yaml_dir).unwrap();
        assert_eq!(fmt_y, "yaml");
        assert_eq!(from_y.parity_checksum(), expected_sha);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn command_suite_tracks_promote_demote_bulkupdate_and_dry_run_import() {
        let dir = temp_dir("cmds");
        let engine = Arc::new(PermEngine::open(&dir).unwrap());
        let console = Actor::console();

        assert!(execute_lp(&engine, &console, &["creategroup".into(), "vip".into()]).contains("Created"));
        assert!(execute_lp(&engine, &console, &["creategroup".into(), "admin".into()]).contains("Created"));
        assert!(execute_lp(&engine, &console, &["createtrack".into(), "rank".into()]).contains("Created"));
        assert!(execute_lp(&engine, &console, &["track".into(), "rank".into(), "append".into(), "vip".into()]).contains("Appended"));
        assert!(execute_lp(&engine, &console, &["track".into(), "rank".into(), "append".into(), "admin".into()]).contains("Appended"));

        let u = "12345678-1234-1234-1234-1234567890ab";
        assert!(execute_lp(&engine, &console, &["user".into(), u.into(), "promote".into(), "rank".into()]).contains("vip"));
        assert!(execute_lp(&engine, &console, &["user".into(), u.into(), "promote".into(), "rank".into()]).contains("admin"));
        assert!(execute_lp(&engine, &console, &["user".into(), u.into(), "demote".into(), "rank".into()]).contains("vip"));

        assert!(execute_lp(&engine, &console, &["group".into(), "vip".into(), "permission".into(), "set".into(), "fly.use".into(), "true".into()]).contains("Set"));
        assert!(execute_lp(&engine, &console, &["check".into(), u.into(), "fly.use".into()]).contains("True"));
        assert!(execute_lp(&engine, &console, &["bulkupdate".into(), "groups".into(), "delete".into(), "fly.use".into()]).contains("1 node(s)"));
        assert!(execute_lp(&engine, &console, &["check".into(), u.into(), "fly.use".into()]).contains("Undefined"));

        // Export & dry-run import
        assert!(execute_lp(&engine, &console, &["export".into(), "snap.json.gz".into()]).contains("Exported"));
        let dry = execute_lp(&engine, &console, &["import".into(), "snap.json.gz".into(), "--dry-run".into()]);
        assert!(dry.contains("DRY-RUN") && dry.contains("Parity SHA-256"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    async fn http_req(
        addr: std::net::SocketAddr,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: Option<&str>,
    ) -> (u16, String) {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let auth = token
            .map(|t| format!("Authorization: Bearer {t}\r\n"))
            .unwrap_or_default();
        let b = body.unwrap_or("");
        let req = format!(
            "{method} {path} HTTP/1.1\r\nHost: {addr}\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",
            b.len()
        );
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut resp = String::new();
        stream.read_to_string(&mut resp).await.unwrap();
        let (head, body_part) = resp.split_once("\r\n\r\n").unwrap_or((&resp, ""));
        let code = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(0);
        (code, body_part.to_owned())
    }

    #[test]
    fn web_editor_http_token_stage_applyedits_conflict_and_ed25519_trusteditor() {
        let dir = temp_dir("webeditor");
        let engine = Arc::new(PermEngine::open(&dir).unwrap());
        let handle = web_editor::spawn(Arc::clone(&engine), "127.0.0.1:0").unwrap();
        let addr = handle.local_addr();

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            // 1. Unauthenticated /health works, /api/state rejects with 401
            let (code, health) = http_req(addr, "GET", "/health", None, None).await;
            assert_eq!(code, 200);
            assert!(health.contains("\"ok\":true"));

            let (code, _) = http_req(addr, "GET", "/api/state", None, None).await;
            assert_eq!(code, 401);

            // 2. Embedded HTML SPA loads with zero external CDN URLs
            let (code, html) = http_req(addr, "GET", "/", None, None).await;
            assert_eq!(code, 200);
            assert!(html.contains("PermCore Web Suite"));
            assert!(!html.contains("luckperms.net"));

            // 3. Mint 256-bit CSPRNG token & fetch state (with registered_permissions metadata)
            engine.register_perm_meta(
                "customplug.fly",
                "Cho phép bay",
                "Allow flying",
                "/cp fly",
                2,
            );
            let sess = engine.create_editor_session(&Actor::console(), None);
            assert_eq!(sess.token.len(), 64); // 32 bytes hex
            let (code, state_json) =
                http_req(addr, "GET", "/api/state", Some(&sess.token), None).await;
            assert_eq!(code, 200);
            let parsed: serde_json::Value = serde_json::from_str(&state_json).unwrap();
            let base_rev = parsed["revision"].as_u64().unwrap();
            let reg = parsed["registered_permissions"].as_array().unwrap();
            assert!(reg.iter().any(|r| {
                r["key"] == "customplug.fly"
                    && r["desc_vi"] == "Cho phép bay"
                    && r["desc_en"] == "Allow flying"
                    && r["command"] == "/cp fly"
                    && r["default_val"] == 2
            }));
            assert!(
                parsed["suggestions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|s| s == "customplug.fly")
            );

            // 4. Stage diff via POST /api/stage -> apply via /lp applyedits
            let cs = ChangeSet {
                base_revision: base_rev,
                operations: vec![
                    EditOperation::CreateGroup {
                        name: "moderator".to_owned(),
                    },
                    EditOperation::SetNode {
                        holder_type: HolderKind::Group,
                        holder_id: "moderator".to_owned(),
                        node: Node::new("mod.kick", true),
                    },
                ],
            };
            let (code, stage_json) = http_req(
                addr,
                "POST",
                "/api/stage",
                Some(&sess.token),
                Some(&serde_json::to_string(&cs).unwrap()),
            )
            .await;
            assert_eq!(code, 200);
            let staged: serde_json::Value = serde_json::from_str(&stage_json).unwrap();
            let apply_code = staged["code"].as_str().unwrap().to_owned();
            assert_eq!(staged["diff"].as_array().unwrap().len(), 2);

            let applied = engine.apply_staged_edit(&apply_code, &Actor::console()).unwrap();
            assert_eq!(applied, 2);
            assert_eq!(
                engine
                    .snapshot()
                    .check_group_verbose("moderator", "mod.kick", &ContextSet::global(), now_epoch_secs())
                    .result,
                Tristate::True
            );

            // 5. Optimistic concurrency conflict check (stale base_rev -> 409 Conflict)
            let (code, err_body) = http_req(
                addr,
                "POST",
                "/api/stage",
                Some(&sess.token),
                Some(&serde_json::to_string(&cs).unwrap()),
            )
            .await;
            assert_eq!(code, 409);
            assert!(err_body.contains("conflict"));

            // 6. Ed25519 trusteditor verification (/api/apply_signed)
            let signing_key = SigningKey::from_bytes(&[7u8; 32]);
            let pub_b64 = BASE64_STD.encode(signing_key.verifying_key().to_bytes());
            engine
                .trust_editor_key("lab-key-1", &pub_b64, "Integration Test Key")
                .unwrap();

            let signed_cs = ChangeSet {
                base_revision: engine.revision(),
                operations: vec![EditOperation::SetNode {
                    holder_type: HolderKind::Group,
                    holder_id: "moderator".to_owned(),
                    node: Node::new("mod.ban", true),
                }],
            };
            let payload_json = serde_json::to_string(&signed_cs).unwrap();
            let sig = signing_key.sign(payload_json.as_bytes());
            let bad_req = serde_json::json!({
                "key_id": "lab-key-1",
                "payload_json": payload_json,
                "signature_b64": BASE64_STD.encode([0u8; 64]),
            });
            let (code, _) = http_req(
                addr,
                "POST",
                "/api/apply_signed",
                Some(&sess.token),
                Some(&bad_req.to_string()),
            )
            .await;
            assert_eq!(code, 403);

            let good_req = serde_json::json!({
                "key_id": "lab-key-1",
                "payload_json": payload_json,
                "signature_b64": BASE64_STD.encode(sig.to_bytes()),
            });
            let (code, ok_body) = http_req(
                addr,
                "POST",
                "/api/apply_signed",
                Some(&sess.token),
                Some(&good_req.to_string()),
            )
            .await;
            assert_eq!(code, 200);
            assert!(ok_body.contains("\"applied\":1"));
            assert_eq!(
                engine
                    .snapshot()
                    .check_group_verbose("moderator", "mod.ban", &ContextSet::global(), now_epoch_secs())
                    .result,
                Tristate::True
            );
        });

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn revision_persists_across_reopen_and_blocks_traversal() {
        let dir = std::env::temp_dir().join(format!("permcore_sec_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let rev_before = {
            let engine = PermEngine::open(&dir).unwrap();
            engine.create_group("vip", &Actor::console()).unwrap();
            engine
                .set_node(
                    HolderKind::Group,
                    "vip",
                    Node::new("test.perm", true),
                    &Actor::console(),
                )
                .unwrap();
            assert!(engine.export_to("../escape.json", "test").is_err());
            assert!(
                engine
                    .import_from("../escape.json", true, &Actor::console())
                    .is_err()
            );
            engine.revision()
        };

        let reopened = PermEngine::open(&dir).unwrap();
        assert!(
            reopened.revision() >= rev_before,
            "revision regressed on restart: {} < {}",
            reopened.revision(),
            rev_before
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

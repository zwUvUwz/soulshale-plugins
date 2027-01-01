//! Comprehensive unit and integration tests for `authgate`.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::Arc;

use abi_support::ffi::uuid_from_bytes;
use abi_support::service::validate_table_header;
use soulshale_plugin::abi::status;
use soulshale_plugin::{Location, Vec3, WorldHandle};
use uuid::Uuid as StdUuid;

use crate::commands::{
    LoginOutcome, RegisterOutcome, execute_admin_reset_password, execute_change_password,
    execute_login, execute_register, format_account_info, query_accounts_for_ip,
};
use crate::config::{CacheConfig, PluginConfig, SparkLoginConfig};
use crate::crypto::{
    HashAlgorithm, StoredHashKind, detect_hash_kind, hash_password, needs_rehash, verify_password,
};
use crate::error::AuthGateError;
use crate::guard::is_position_change;
use crate::locale::LocaleRegistry;
use crate::service::{
    AUTHGATE_SERVICE_V1, AuthGateServiceV1, AuthServiceState, SERVICE_AUTHGATE_V1,
    SERVICE_VERSION, clear_global_state, set_global_state,
};
use crate::session::{
    SessionManager, TickAction, can_auto_relogin, is_command_allowed_pre_auth, normalize_ip,
};
use crate::storage::AuthStorage;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "authgate_test_{label}_{}_{}",
        std::process::id(),
        StdUuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn fast_config() -> SparkLoginConfig {
    let mut cfg = SparkLoginConfig::default();
    cfg.security.bcrypt_cost_factor = 4; // fast for unit tests
    cfg.security.brute_force_delay_ms = 1000;
    cfg.security.max_login_attempts = 3;
    cfg.security.login_timeout_seconds = 30;
    cfg.security.reminder_interval_seconds = 5;
    cfg.registration.min_password_length = 6;
    cfg.registration.max_password_length = 32;
    cfg.registration.max_accounts_per_ip = 2;
    cfg.registration.kick_on_limit = true;
    cfg.session.enabled = true;
    cfg.session.duration_hours = 12;
    cfg.session.persistent = true;
    cfg
}

#[test]
fn real_sparklogin_config_lang_and_db_schema_read_only() {
    let spark_dir = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\SparkLogin");
    if !spark_dir.is_dir() {
        // Environment without local test server directory: skip gracefully.
        return;
    }

    // 1. Parse real SparkLogin/config.yml
    let (cfg, src, warn) = SparkLoginConfig::load_with_fallback(spark_dir, spark_dir);
    assert!(warn.is_none(), "unexpected config warning: {warn:?}");
    assert_eq!(src.as_deref(), Some(spark_dir.join("config.yml").as_path()));
    assert_eq!(cfg.database.db_type, "SQLITE");
    assert_eq!(cfg.database.file, "database.db");
    assert_eq!(cfg.security.bcrypt_cost_factor, 12);
    assert_eq!(cfg.security.max_login_attempts, 3);
    assert_eq!(cfg.security.brute_force_delay_ms, 1500);
    assert!(cfg.security.require_login_on_ip_change);
    assert_eq!(cfg.registration.min_password_length, 6);
    assert_eq!(cfg.registration.max_password_length, 64);
    assert!(cfg.registration.require_confirmation_field);
    assert!(
        matches!(
            (cfg.registration.max_accounts_per_ip, cfg.registration.kick_on_limit),
            (0, false) | (3, true)
        ),
        "unexpected registration IP limit policy: max_accounts_per_ip={}, kick_on_limit={}",
        cfg.registration.max_accounts_per_ip,
        cfg.registration.kick_on_limit
    );
    assert!(cfg.session.enabled);
    assert!(
        matches!(cfg.session.duration_hours, 3 | 12),
        "unexpected session.duration_hours: {}",
        cfg.session.duration_hours
    );
    assert!(cfg.session.persistent);
    assert_eq!(cfg.hash_algorithm(), HashAlgorithm::Argon2id);

    // 2. Parse real SparkLogin/lang/en_US.yml
    let locale = LocaleRegistry::load(spark_dir, spark_dir, "en_US");
    assert_eq!(
        locale.source_path(),
        Some(spark_dir.join("lang").join("en_US.yml").as_path())
    );
    assert!(locale.raw("login.dialog.title").contains("SparkLogin"));
    assert!(locale.raw("session.restored").contains("restored"));
    assert!(locale.raw("register.error.ip-limit").contains("Too many accounts"));
    assert!(locale.raw("general.reload-success").contains("reloaded"));

    // 3. Open real SparkLogin/database.db strictly read-only and verify 2-table schema + rows
    let db_path = spark_dir.join("database.db");
    if db_path.is_file() {
        let storage = AuthStorage::open_read_only(&db_path).expect("open real db read-only");
        let accounts = storage.list_all_accounts().expect("read spark_accounts");
        assert!(!accounts.is_empty(), "expected at least one account in SparkLogin DB");
        let first = &accounts[0];
        assert!(!first.uuid.is_empty());
        assert!(!first.username.is_empty());
        assert!(
            matches!(
                detect_hash_kind(&first.password_hash),
                StoredHashKind::Bcrypt | StoredHashKind::Argon2
            ),
            "unexpected hash prefix: {}",
            first.password_hash
        );
        if let Some(ref ip) = first.registration_ip {
            let ip_rows = storage.list_accounts_for_ip(ip).expect("read spark_ip_index");
            assert!(
                ip_rows.iter().any(|r| r.username.eq_ignore_ascii_case(&first.username)),
                "expected {} in spark_ip_index for IP {}",
                first.username,
                ip
            );
        }
    }
}

#[test]
fn sibling_directory_resolution_prefers_sparklogin_then_falls_back() {
    let root = temp_dir("sibling");
    let plugins_dir = root.join("plugins");
    let spark_dir = plugins_dir.join("SparkLogin");
    let data_dir = plugins_dir.join("authgate");
    std::fs::create_dir_all(&spark_dir).expect("mkdir SparkLogin");
    std::fs::create_dir_all(&data_dir).expect("mkdir authgate");

    let pcfg = PluginConfig::default();
    assert_eq!(pcfg.resolve_sparklogin_dir(&data_dir), spark_dir);
    assert_eq!(
        pcfg.resolve_db_path(&spark_dir, &data_dir, "database.db"),
        spark_dir.join("database.db")
    );

    // Without sibling SparkLogin, falls back to data_dir
    std::fs::remove_dir_all(&spark_dir).expect("rm SparkLogin");
    assert_eq!(pcfg.resolve_sparklogin_dir(&data_dir), data_dir);
    assert_eq!(
        pcfg.resolve_db_path(&data_dir, &data_dir, "database.db"),
        data_dir.join("database.db")
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn crypto_verifies_argon2id_and_legacy_bcrypt_variants() {
    // Argon2id default
    let (a2_hash, a2_type) = hash_password("S3cur3!Pass#99", HashAlgorithm::Argon2id, 4)
        .expect("argon2id hash");
    assert_eq!(a2_type, "ARGON2ID");
    assert!(a2_hash.starts_with("$argon2id$"));
    assert_eq!(detect_hash_kind(&a2_hash), StoredHashKind::Argon2);
    assert!(verify_password("S3cur3!Pass#99", &a2_hash).expect("verify a2 ok"));
    assert!(!verify_password("wrong", &a2_hash).expect("verify a2 wrong"));
    assert!(!needs_rehash(&a2_hash, HashAlgorithm::Argon2id));
    assert!(needs_rehash(&a2_hash, HashAlgorithm::Bcrypt));

    // BCrypt ($2b$, $2a$, $2y$)
    let (bc_hash, bc_type) =
        hash_password("LegacyPass!42", HashAlgorithm::Bcrypt, 4).expect("bcrypt hash");
    assert_eq!(bc_type, "BCRYPT");
    assert_eq!(detect_hash_kind(&bc_hash), StoredHashKind::Bcrypt);
    assert!(verify_password("LegacyPass!42", &bc_hash).expect("verify 2b"));
    assert!(!verify_password("nope", &bc_hash).expect("verify 2b wrong"));

    // Verify Java BCrypt $2a$ and PHP/OpenBSD $2y$ prefixes seamlessly
    let as_2a = format!("$2a${}", &bc_hash[4..]);
    let as_2y = format!("$2y${}", &bc_hash[4..]);
    assert!(verify_password("LegacyPass!42", &as_2a).expect("verify 2a"));
    assert!(verify_password("LegacyPass!42", &as_2y).expect("verify 2y"));
    assert!(needs_rehash(&as_2a, HashAlgorithm::Argon2id));

    // Unknown hash returns Ok(false) without panicking
    assert!(!verify_password("anything", "not-a-valid-hash").expect("unknown safe"));
}

#[test]
fn session_auto_relogin_respects_ip_ttl_and_persistence() {
    let dir = temp_dir("relogin");
    let storage = AuthStorage::open(&dir.join("database.db"), CacheConfig::default())
        .expect("open db");
    let sessions = SessionManager::with_boot_time(10_000);
    let mut cfg = fast_config();
    let uid = StdUuid::new_v4();

    let reg = execute_register(
        &storage,
        &sessions,
        &cfg,
        uid,
        "Alice",
        "10.0.0.5",
        "StrongPass123",
        Some("StrongPass123"),
        20_000,
    )
    .expect("register");
    assert_eq!(reg, RegisterOutcome::Success { ip_limit_warning: false });

    let acc = storage.get_by_uuid(uid).expect("query").expect("account");
    assert!(acc.session_token.is_some());

    // Valid same IP within 12h TTL
    assert!(can_auto_relogin(&acc, "10.0.0.5", &cfg, 10_000, 20_000 + 60_000));

    // Different IP rejected when require_login_on_ip_change = true
    assert!(!can_auto_relogin(&acc, "10.0.0.99", &cfg, 10_000, 20_000 + 60_000));

    // Different IP allowed when require_login_on_ip_change = false
    cfg.security.require_login_on_ip_change = false;
    assert!(can_auto_relogin(&acc, "10.0.0.99", &cfg, 10_000, 20_000 + 60_000));
    cfg.security.require_login_on_ip_change = true;

    // Expired after 12h + 1ms
    let expired_ms = 20_000 + 12 * 3_600_000 + 1;
    assert!(!can_auto_relogin(&acc, "10.0.0.5", &cfg, 10_000, expired_ms));

    // Non-persistent session invalidated after server reboot (boot_ms > session_last)
    cfg.session.persistent = false;
    assert!(!can_auto_relogin(&acc, "10.0.0.5", &cfg, 25_000, 30_000));
    assert!(can_auto_relogin(&acc, "10.0.0.5", &cfg, 15_000, 30_000));

    // Disabled sessions
    cfg.session.enabled = false;
    assert!(!can_auto_relogin(&acc, "10.0.0.5", &cfg, 15_000, 30_000));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn brute_force_pair_tracking_survives_session_disconnect() {
    let sessions = SessionManager::with_boot_time(1_000);
    assert_eq!(sessions.record_pair_failure("10.0.0.1", "Alice", 5_000), 1);
    assert!(sessions.is_pair_in_cooldown("10.0.0.1", "alice", 1_500, 5_500));
    assert!(!sessions.is_pair_in_cooldown("10.0.0.1", "alice", 1_500, 7_000));
    // Simulated disconnect removes player session, but pair counter persists!
    sessions.remove(StdUuid::new_v4());
    assert_eq!(sessions.record_pair_failure("10.0.0.1", "ALICE", 7_100), 2);
    sessions.clear_pair_failures("10.0.0.1", "Alice");
    assert_eq!(sessions.record_pair_failure("10.0.0.1", "Alice", 7_200), 1);
}

#[test]
fn bedrock_forms_build_valid_json_and_parse_responses() {
    use crate::bedrock::{
        BedrockFormKind, ParsedBedrockResponse, PendingBedrockForm, build_login_form_json,
        build_register_form_json, build_reset_form_json, format_bedrock_text,
        parse_bedrock_form_response,
    };

    let locale = LocaleRegistry::from_yaml_str("en_US", "").expect("default locale");
    let cfg = fast_config();

    // MiniMessage tags stripped cleanly and legacy `&` converted to `§`.
    assert_eq!(format_bedrock_text("<gold><bold>Hello</bold></gold> &aWorld"), "Hello §aWorld");

    // 1. Login custom_form JSON
    let login_raw = build_login_form_json(&locale, "Steve", Some("<red>Wrong password</red>"));
    assert!(login_raw.len() < soulshale_plugin::abi::bedrock::form_limits::MAX_FORM_JSON as usize);
    let login_json: serde_json::Value = serde_json::from_str(&login_raw).expect("valid login JSON");
    assert_eq!(login_json["type"], "custom_form");
    let login_content = login_json["content"].as_array().expect("login content array");
    assert_eq!(login_content.len(), 3);
    assert_eq!(login_content[0]["type"], "label");
    assert_eq!(login_content[1]["type"], "label");
    assert_eq!(login_content[2]["type"], "input");

    // 2. Register custom_form JSON with confirm field
    let reg_raw = build_register_form_json(&locale, "Alex", &cfg, None);
    let reg_json: serde_json::Value = serde_json::from_str(&reg_raw).expect("valid register JSON");
    assert_eq!(reg_json["type"], "custom_form");
    let reg_content = reg_json["content"].as_array().expect("reg content array");
    assert_eq!(reg_content.len(), 3);
    assert_eq!(reg_content[0]["type"], "label");
    assert_eq!(reg_content[1]["type"], "input");
    assert_eq!(reg_content[2]["type"], "input");

    // 3. Reset notice modal JSON
    let reset_raw = build_reset_form_json(&locale, "Alex");
    let reset_json: serde_json::Value = serde_json::from_str(&reset_raw).expect("valid reset JSON");
    assert_eq!(reset_json["type"], "modal");
    assert!(reset_json["button1"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(reset_json["button2"].as_str().is_some_and(|s| !s.is_empty()));

    // 4. Response parsing (custom_form label slots yield null)
    assert_eq!(
        parse_bedrock_form_response(BedrockFormKind::Login, true, true, ""),
        Some(ParsedBedrockResponse::Closed)
    );
    assert_eq!(
        parse_bedrock_form_response(BedrockFormKind::Login, true, false, "null"),
        Some(ParsedBedrockResponse::Closed)
    );
    assert_eq!(
        parse_bedrock_form_response(BedrockFormKind::Login, true, false, r#"[null,"Secret123"]"#),
        Some(ParsedBedrockResponse::Login {
            password: "Secret123".to_owned(),
        })
    );
    assert_eq!(
        parse_bedrock_form_response(
            BedrockFormKind::Register,
            true,
            false,
            r#"[null,"Pass1!","Pass1!"]"#,
        ),
        Some(ParsedBedrockResponse::Register {
            password: "Pass1!".to_owned(),
            confirm: Some("Pass1!".to_owned()),
        })
    );
    assert_eq!(
        parse_bedrock_form_response(BedrockFormKind::Register, false, false, r#"[null,"Pass1!"]"#),
        Some(ParsedBedrockResponse::Register {
            password: "Pass1!".to_owned(),
            confirm: None,
        })
    );
    assert_eq!(
        parse_bedrock_form_response(BedrockFormKind::ResetNotice, true, false, "true"),
        Some(ParsedBedrockResponse::ResetChoice { accepted: true })
    );
    assert_eq!(
        parse_bedrock_form_response(BedrockFormKind::ResetNotice, true, false, "false"),
        Some(ParsedBedrockResponse::ResetChoice { accepted: false })
    );
    assert_eq!(
        parse_bedrock_form_response(BedrockFormKind::ResetNotice, true, false, "not-json"),
        None
    );

    // 5. SessionManager pending Bedrock form tracking & cleanup
    let sessions = SessionManager::new();
    let uid = StdUuid::new_v4();
    sessions.insert_pending_bedrock_form(PendingBedrockForm {
        form_id: 7,
        uuid: uid,
        username: "BedrockUser".to_owned(),
        ip: "127.0.0.1".to_owned(),
        kind: BedrockFormKind::Login,
        require_confirm: true,
        busy: false,
    });
    assert!(sessions.get_pending_bedrock_form(7).is_some());
    // inspired by form for same player drops prior form id cleanly.
    sessions.insert_pending_bedrock_form(PendingBedrockForm {
        form_id: 8,
        uuid: uid,
        username: "BedrockUser".to_owned(),
        ip: "127.0.0.1".to_owned(),
        kind: BedrockFormKind::Register,
        require_confirm: true,
        busy: false,
    });
    assert!(sessions.get_pending_bedrock_form(7).is_none());
    assert!(sessions.try_mark_bedrock_form_busy(8));
    assert!(!sessions.try_mark_bedrock_form_busy(8));
    sessions.remove(uid);
    assert!(sessions.get_pending_bedrock_form(8).is_none());
}

#[test]
fn ip_account_limit_enforces_kick_and_warn_modes() {
    let dir = temp_dir("iplimit");
    let storage = AuthStorage::open(&dir.join("database.db"), CacheConfig::default())
        .expect("open db");
    let sessions = SessionManager::new();
    let mut cfg = fast_config();
    cfg.registration.max_accounts_per_ip = 2;
    cfg.registration.kick_on_limit = true;

    let ip = "192.168.1.50";
    for (idx, name) in ["UserOne", "UserTwo"].iter().enumerate() {
        let uid = StdUuid::new_v4();
        let res = execute_register(
            &storage,
            &sessions,
            &cfg,
            uid,
            name,
            ip,
            "MyPass123!",
            Some("MyPass123!"),
            1000 + i64::try_from(idx).unwrap_or(0),
        )
        .expect("register within limit");
        assert_eq!(res, RegisterOutcome::Success { ip_limit_warning: false });
    }

    // 3rd account with kick_on_limit = true must kick
    let third = StdUuid::new_v4();
    let kicked = execute_register(
        &storage,
        &sessions,
        &cfg,
        third,
        "UserThree",
        ip,
        "MyPass123!",
        Some("MyPass123!"),
        2000,
    )
    .expect("limit decision");
    assert_eq!(kicked, RegisterOutcome::KickIpLimit);
    assert!(!sessions.is_authenticated(third));

    // With kick_on_limit = false, 3rd account registers with warning
    cfg.registration.kick_on_limit = false;
    let warned = execute_register(
        &storage,
        &sessions,
        &cfg,
        third,
        "UserThree",
        ip,
        "MyPass123!",
        Some("MyPass123!"),
        3000,
    )
    .expect("warn allow");
    assert_eq!(warned, RegisterOutcome::Success { ip_limit_warning: true });

    let listed = query_accounts_for_ip(&storage, ip).expect("list accounts");
    assert_eq!(listed.len(), 3);
    assert_eq!(listed[0].username, "UserOne");
    assert_eq!(listed[2].username, "UserThree");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pre_auth_guard_commands_movement_and_watchdog_timeout() {
    let cfg = fast_config();
    let allowed = &cfg.security.allowed_commands;

    // Allowed commands (with/without slash, uppercase, namespaced)
    assert!(is_command_allowed_pre_auth("login secret", allowed));
    assert!(is_command_allowed_pre_auth("/L secret", allowed));
    assert!(is_command_allowed_pre_auth("register pass pass", allowed));
    assert!(is_command_allowed_pre_auth("/reg pass pass", allowed));
    assert!(is_command_allowed_pre_auth("authgate:login secret", allowed));
    assert!(is_command_allowed_pre_auth("sparklogin:reg a a", allowed));

    // Blocked commands
    assert!(!is_command_allowed_pre_auth("spawn", allowed));
    assert!(!is_command_allowed_pre_auth("/op Steve", allowed));
    assert!(!is_command_allowed_pre_auth("changepassword a b b", allowed));
    assert!(!is_command_allowed_pre_auth("", allowed));

    // IP normalization
    assert_eq!(normalize_ip("/127.0.0.1:54321"), "127.0.0.1");
    assert_eq!(normalize_ip("10.20.30.40:25565"), "10.20.30.40");
    assert_eq!(normalize_ip("[::1]:54321"), "::1");
    assert_eq!(normalize_ip("2001:db8::1"), "2001:db8::1");
    assert_eq!(normalize_ip(""), "unknown");

    // Movement predicate: pure rotation allowed, XYZ move blocked
    let loc_a = Location {
        world: WorldHandle::NONE,
        pos: Vec3 {
            x: 10.0,
            y: 64.0,
            z: -5.0,
        },
        yaw: 0.0,
        pitch: 0.0,
    };
    let loc_rot = Location {
        yaw: 90.0,
        pitch: 45.0,
        ..loc_a
    };
    let loc_moved = Location {
        pos: Vec3 {
            x: 10.1,
            y: 64.0,
            z: -5.0,
        },
        ..loc_a
    };
    assert!(!is_position_change(loc_a, loc_rot));
    assert!(is_position_change(loc_a, loc_moved));

    // Watchdog reminder and timeout kick
    let sessions = SessionManager::new();
    let uid = StdUuid::new_v4();
    let mob_uid = StdUuid::new_v4();
    sessions.mark_unauthenticated(uid, "Bob".to_owned(), "1.2.3.4".to_owned(), true, false, 1000);
    assert!(sessions.is_frozen(uid));
    assert!(!sessions.is_authenticated(uid));
    assert!(!sessions.is_frozen(mob_uid)); // non-player entity not frozen

    // At +4s (< 5s reminder interval): no action
    assert!(sessions.collect_tick_actions(&cfg, 5000).is_empty());

    // At +6s: reminder fired with 24s remaining
    let actions = sessions.collect_tick_actions(&cfg, 7000);
    assert_eq!(
        actions,
        vec![TickAction::Remind {
            uuid: uid,
            username: "Bob".to_owned(),
            registered: true,
            requires_reset: false,
            remaining_seconds: 24,
        }]
    );

    // At +31s (>= 30s timeout): TimeoutKick fired
    let kick_actions = sessions.collect_tick_actions(&cfg, 32_000);
    assert_eq!(
        kick_actions,
        vec![TickAction::TimeoutKick {
            uuid: uid,
            timeout_seconds: 30,
        }]
    );
}

#[test]
fn commands_full_lifecycle_login_attempts_changepass_admin_and_migrate() {
    let dir = temp_dir("lifecycle");
    let db_a = dir.join("active.db");
    let db_b = dir.join("legacy_sparklogin.db");

    // Seed legacy DB with a BCrypt $2a$ account
    let legacy = AuthStorage::open(&db_b, CacheConfig::default()).expect("open legacy");
    let legacy_uid = StdUuid::new_v4();
    let (bc, _) = hash_password("OldSecret!1", HashAlgorithm::Bcrypt, 4).expect("bc hash");
    let bc_2a = format!("$2a${}", &bc[4..]);
    legacy
        .register_account(legacy_uid, "LegacyPlayer", &bc_2a, "BCRYPT", "8.8.8.8", 500, None)
        .expect("seed legacy");
    drop(legacy);

    // Active DB migrates from legacy DB
    let storage = AuthStorage::open(&db_a, CacheConfig::default()).expect("open active");
    let report = storage.migrate_from_external(&db_b).expect("migrate");
    assert!(!report.already_same_db);
    assert_eq!(report.accounts_imported, 1);
    assert_eq!(report.ip_entries_imported, 1);
    assert_eq!(report.bcrypt_accounts, 1);
    assert_eq!(report.argon2_accounts, 0);

    let sessions = SessionManager::new();
    let cfg = fast_config();
    sessions.mark_unauthenticated(
        legacy_uid,
        "LegacyPlayer".to_owned(),
        "8.8.8.8".to_owned(),
        true,
        false,
        1000,
    );

    // Wrong password attempt 1
    let r1 = execute_login(
        &storage,
        &sessions,
        &cfg,
        legacy_uid,
        "LegacyPlayer",
        "8.8.8.8",
        "wrong1",
        2000,
    )
    .expect("attempt 1");
    assert_eq!(
        r1,
        LoginOutcome::WrongPassword {
            attempts: 1,
            max_attempts: 3
        }
    );

    // Immediate retry hits brute-force cooldown (1000ms)
    let cooled = execute_login(
        &storage,
        &sessions,
        &cfg,
        legacy_uid,
        "LegacyPlayer",
        "8.8.8.8",
        "OldSecret!1",
        2500,
    );
    assert!(matches!(cooled, Err(AuthGateError::BruteForceCooldown)));

    // Correct password after cooldown authenticates against legacy $2a$ BCrypt hash!
    let ok = execute_login(
        &storage,
        &sessions,
        &cfg,
        legacy_uid,
        "LegacyPlayer",
        "8.8.8.8",
        "OldSecret!1",
        3500,
    )
    .expect("login ok");
    assert_eq!(ok, LoginOutcome::Success);
    assert!(sessions.is_authenticated(legacy_uid));
    assert!(!sessions.is_frozen(legacy_uid));

    // Change password upgrades hash to Argon2id
    execute_change_password(
        &storage,
        &sessions,
        &cfg,
        legacy_uid,
        "OldSecret!1",
        "NewArgon2!Pass",
        "NewArgon2!Pass",
    )
    .expect("changepassword");
    let updated = storage
        .get_by_uuid(legacy_uid)
        .expect("get")
        .expect("account");
    assert_eq!(updated.hash_type, "ARGON2ID");
    assert!(updated.password_hash.starts_with("$argon2id$"));
    assert!(format_account_info(&updated, true).contains("ARGON2ID"));

    // Admin resetpassword
    let (acc, algo) =
        execute_admin_reset_password(&storage, &cfg, "legacyplayer", "AdminReset!99")
            .expect("resetpassword");
    assert_eq!(acc.username, "LegacyPlayer");
    assert_eq!(algo, "ARGON2ID");
    let after_reset = storage
        .get_by_uuid(legacy_uid)
        .expect("get")
        .expect("account");
    assert!(after_reset.session_token.is_none());
    assert!(verify_password("AdminReset!99", &after_reset.password_hash).expect("verify reset"));

    // Exceed max login attempts -> KickTooManyAttempts
    sessions.mark_unauthenticated(
        legacy_uid,
        "LegacyPlayer".to_owned(),
        "8.8.8.8".to_owned(),
        true,
        false,
        10_000,
    );
    let _ = execute_login(&storage, &sessions, &cfg, legacy_uid, "LegacyPlayer", "8.8.8.8", "bad", 12_000);
    let _ = execute_login(&storage, &sessions, &cfg, legacy_uid, "LegacyPlayer", "8.8.8.8", "bad", 14_000);
    let kick = execute_login(&storage, &sessions, &cfg, legacy_uid, "LegacyPlayer", "8.8.8.8", "bad", 16_000)
        .expect("attempt 3");
    assert_eq!(kick, LoginOutcome::KickTooManyAttempts);

    // Admin unregister removes both spark_accounts and spark_ip_index
    let removed = storage
        .unregister_by_username("LegacyPlayer")
        .expect("unregister");
    assert!(removed.is_some());
    assert_eq!(storage.account_count().expect("count"), 0);
    assert_eq!(storage.count_accounts_for_ip("8.8.8.8").expect("ip count"), 0);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn abi_service_v1_header_validation_and_callbacks() {
    let dir = temp_dir("service");
    let storage = Arc::new(
        AuthStorage::open(&dir.join("database.db"), CacheConfig::default()).expect("open db"),
    );
    let sessions = Arc::new(SessionManager::new());

    set_global_state(Arc::new(AuthServiceState {
        sessions: Arc::clone(&sessions),
        storage: Arc::clone(&storage),
    }));

    // Validate header via abi_support::service::validate_table_header
    let raw_ptr = (&raw const AUTHGATE_SERVICE_V1).cast::<c_void>();
    // SAFETY: `AUTHGATE_SERVICE_V1` is a static valid `AuthGateServiceV1` table.
    let table = unsafe {
        validate_table_header::<AuthGateServiceV1>(raw_ptr, SERVICE_VERSION, SERVICE_VERSION)
    }
    .expect("valid authgate.v1 table");
    assert_eq!(SERVICE_AUTHGATE_V1, "authgate.v1");

    let uid = StdUuid::new_v4();
    let abi_id = uuid_from_bytes(*uid.as_bytes());

    // Null output pointers safely return INVALID_ARGUMENT
    assert_eq!((table.is_authenticated)(abi_id, ptr::null_mut()), status::INVALID_ARGUMENT);
    assert_eq!((table.is_registered)(abi_id, ptr::null_mut()), status::INVALID_ARGUMENT);
    assert_eq!((table.authenticated_count)(ptr::null_mut()), status::INVALID_ARGUMENT);

    // Unauthenticated & unregistered
    let mut authed = 99u8;
    let mut reg = 99u8;
    let mut count = 99u32;
    assert_eq!((table.is_authenticated)(abi_id, &raw mut authed), status::OK);
    assert_eq!((table.is_registered)(abi_id, &raw mut reg), status::OK);
    assert_eq!((table.authenticated_count)(&raw mut count), status::OK);
    assert_eq!(authed, 0);
    assert_eq!(reg, 0);
    assert_eq!(count, 0);

    // Register + authenticate
    let cfg = fast_config();
    execute_register(
        &storage,
        &sessions,
        &cfg,
        uid,
        "ServiceUser",
        "127.0.0.1",
        "ServicePass1!",
        Some("ServicePass1!"),
        1000,
    )
    .expect("register");

    assert_eq!((table.is_authenticated)(abi_id, &raw mut authed), status::OK);
    assert_eq!((table.is_registered)(abi_id, &raw mut reg), status::OK);
    assert_eq!((table.authenticated_count)(&raw mut count), status::OK);
    assert_eq!(authed, 1);
    assert_eq!(reg, 1);
    assert_eq!(count, 1);

    clear_global_state();
    assert_eq!((table.is_authenticated)(abi_id, &raw mut authed), status::NOT_FOUND);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dialog_builders_match_sparklogin_screens_and_action_ids() {
    let locale = LocaleRegistry::from_yaml_str("en_US", "").expect("default locale");
    let cfg = fast_config();

    // 1. Login dialog: multi_action, 1 text input (password), login_submit/login_cancel, no escape
    let login = crate::dialog::build_login_dialog(&locale, "Steve", &cfg, None);
    let inner = login.get("dialog").and_then(|n| n.as_compound()).expect("dialog compound");
    assert_eq!(inner.get("type").and_then(|n| n.as_str()), Some("minecraft:multi_action"));
    assert_eq!(inner.get("can_close_with_escape").and_then(|n| n.as_bool()), Some(false));
    assert_eq!(inner.get("after_action").and_then(|n| n.as_str()), Some("wait_for_response"));
    let inputs = inner.get("inputs").and_then(|n| n.as_list()).expect("inputs list");
    assert_eq!(inputs.len(), 1);
    assert_eq!(
        inputs[0].as_compound().and_then(|c| c.get("key")).and_then(|n| n.as_str()),
        Some("password")
    );
    let actions = inner.get("actions").and_then(|n| n.as_list()).expect("actions list");
    assert_eq!(actions.len(), 2);
    assert_eq!(
        actions[0].as_compound().and_then(|c| c.get("action")).and_then(|n| n.as_compound()).and_then(|a| a.get("type")).and_then(|n| n.as_str()),
        Some("minecraft:dynamic/custom")
    );
    assert_eq!(
        actions[0].as_compound().and_then(|c| c.get("action")).and_then(|n| n.as_compound()).and_then(|a| a.get("id")).and_then(|n| n.as_str()),
        Some(crate::dialog::ACTION_LOGIN_SUBMIT)
    );
    assert_eq!(
        actions[1].as_compound().and_then(|c| c.get("action")).and_then(|n| n.as_compound()).and_then(|a| a.get("id")).and_then(|n| n.as_str()),
        Some(crate::dialog::ACTION_LOGIN_CANCEL)
    );

    // 2. Register dialog with confirmation field enabled -> 2 inputs (password, confirm_password)
    let reg = crate::dialog::build_register_dialog(&locale, "Alex", &cfg, None);
    let reg_inner = reg.get("dialog").and_then(|n| n.as_compound()).expect("reg compound");
    let reg_inputs = reg_inner.get("inputs").and_then(|n| n.as_list()).expect("reg inputs");
    assert_eq!(reg_inputs.len(), 2);
    assert_eq!(
        reg_inputs[1].as_compound().and_then(|c| c.get("key")).and_then(|n| n.as_str()),
        Some("confirm_password")
    );

    // 3. Reset notice dialog -> minecraft:notice, 1 continue button
    let reset = crate::dialog::build_reset_dialog(&locale, "Alex");
    let reset_inner = reset.get("dialog").and_then(|n| n.as_compound()).expect("reset compound");
    assert_eq!(reset_inner.get("type").and_then(|n| n.as_str()), Some("minecraft:notice"));
    assert_eq!(
        reset_inner.get("action").and_then(|n| n.as_compound()).and_then(|c| c.get("action")).and_then(|n| n.as_compound()).and_then(|a| a.get("id")).and_then(|n| n.as_str()),
        Some(crate::dialog::ACTION_RESET_CONTINUE)
    );

    // 4. Parse raw Configuration serverbound custom_click_action packet with nameless network NBT compound
    let payload_named = soulshale_plugin::nbt::Compound::new()
        .with("password", "Secret123!")
        .with("confirm_password", "Secret123!")
        .to_bytes();
    // Convert named root [10, 0, 0, ...] to nameless network root [10, ...]
    let mut payload_net = Vec::with_capacity(payload_named.len() - 2);
    payload_net.push(payload_named[0]);
    payload_net.extend_from_slice(&payload_named[3..]);

    let mut pkt = vec![0x08u8]; // example VarInt packet id
    let id_bytes = crate::dialog::ACTION_REGISTER_SUBMIT.as_bytes();
    pkt.push(u8::try_from(id_bytes.len()).expect("len fits u8"));
    pkt.extend_from_slice(id_bytes);
    pkt.push(u8::try_from(payload_net.len()).expect("payload fits u8"));
    pkt.extend_from_slice(&payload_net);

    let parsed = crate::dialog::parse_custom_click_packet(&pkt).expect("parse custom click");
    assert_eq!(parsed.id, crate::dialog::ACTION_REGISTER_SUBMIT);
    assert_eq!(crate::dialog::payload_text(parsed.payload.as_ref(), "password"), Some("Secret123!"));
    assert_eq!(
        crate::dialog::payload_text(parsed.payload.as_ref(), "confirm_password"),
        Some("Secret123!")
    );
}

#[test]
fn sparklogin_reset_flag_marks_requires_registration() {
    let dir = temp_dir("reset_flag");
    let storage = AuthStorage::open(&dir.join("database.db"), CacheConfig::default()).expect("open db");
    let sessions = SessionManager::new();
    let cfg = fast_config();
    let uid = StdUuid::new_v4();

    execute_register(&storage, &sessions, &cfg, uid, "ResetMe", "10.0.0.1", "OldPass123", Some("OldPass123"), 1000)
        .expect("register");
    let flagged = storage.reset_account_for_reregistration("resetme").expect("reset").expect("found");
    assert_eq!(flagged.username, "ResetMe");

    let reloaded = storage.get_by_uuid(uid).expect("get").expect("account");
    assert!(reloaded.requires_registration);
    assert!(reloaded.password_hash.is_empty());
    assert!(reloaded.session_token.is_none());

    let _ = std::fs::remove_dir_all(&dir);
}

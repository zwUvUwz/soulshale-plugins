//! Comprehensive unit test suite for `wildrtp`.

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::{offset_of, size_of};
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use abi_support::service::{ServiceHeader, ServiceTable, validate_table_header};
use parking_lot::RwLock;
use rand::SeedableRng;
use rand::rngs::StdRng;
use uuid::Uuid;

use crate::RuntimeSnapshot;
use crate::commands::apply_edit_tokens;
use crate::config::{BetterRtpBundle, RtpShape, RtpWorldType};
use crate::locale::{LocaleRegistry, format_duration};
use crate::placeholders::{PlaceholderEnv, resolve_placeholder};
use crate::sampler::{
    BlacklistMatcher, EffectiveBounds, WorldBorderBounds, biome_matches, find_safe_y,
    normalize_particle_id, normalize_sound_id, sample_xz,
};
use crate::service::{
    RtpServiceState, SERVICE_VERSION, SERVICE_WILDRTP_V1, WILDRTP_SERVICE_V1, WildRtpServiceV1,
    clear_global_state, set_global_state,
};
use crate::storage::{CooldownStatus, RtpStorage, sanitize_world_table_name};

const LAB_BETTERRTP_DIR: &str = r"d:\MC\MC_Soulshale_Test\run\plugins\BetterRTP";

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("wildrtp_test_{label}_{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

#[test]
fn load_real_lab_betterrtp_configs_and_database_readonly() {
    let lab = PathBuf::from(LAB_BETTERRTP_DIR);
    if !lab.is_dir() {
        return;
    }
    let (bundle, warning) = BetterRtpBundle::load_with_fallback(&lab, &lab);
    assert!(warning.is_none(), "unexpected YAML warning: {warning:?}");

    // Verify config.yml parsed fields match real lab file.
    assert_eq!(bundle.main.language_file, "en.yml");
    assert_eq!(bundle.main.settings.max_attempts, 32);
    assert_eq!(bundle.main.settings.preload_radius, 5);
    assert!(bundle.main.settings.cooldown.enabled);
    assert_eq!(bundle.main.settings.cooldown.time_secs, 600);
    assert!(!bundle.main.settings.cooldown.per_world);
    assert!(bundle.main.settings.delay.enabled);
    assert_eq!(bundle.main.settings.delay.time_secs, 5);
    assert!(bundle.main.settings.delay.cancel_on_move);
    assert!(bundle.main.settings.queue_enabled);

    assert_eq!(bundle.main.default_world.max_radius, 1000);
    assert_eq!(bundle.main.default_world.min_radius, 10);
    assert_eq!(bundle.main.default_world.shape, RtpShape::Square);
    assert_eq!(bundle.main.default_world.max_y, 320);
    assert_eq!(bundle.main.default_world.min_y, 0);

    assert!(bundle.main.blacklisted_blocks.iter().any(|b| b == "lava"));
    assert!(bundle.main.blacklisted_blocks.iter().any(|b| b == "bedrock"));
    assert!(bundle.main.blacklisted_blocks.iter().any(|b| b == "kelp"));

    assert!(!bundle.is_world_enabled("prison"));
    assert!(!bundle.is_world_enabled("creative"));
    assert!(bundle.is_world_enabled("world"));
    assert_eq!(bundle.resolve_override_world("master_world"), "world");
    assert!(bundle.is_world_enabled("master_world"));

    assert_eq!(bundle.world_type_for("world"), RtpWorldType::Normal);
    assert_eq!(bundle.world_type_for("world_nether"), RtpWorldType::Nether);
    assert_eq!(bundle.world_type_for("world_the_end"), RtpWorldType::Normal);

    let cw1 = bundle.resolve_world_params("custom_world_1", &[], None);
    assert_eq!(cw1.min_radius, 100);
    assert_eq!(cw1.max_radius, 1000);
    assert_eq!(cw1.cooldown_secs, 60);

    let cw2 = bundle.resolve_world_params("other_custom_world", &[], None);
    assert_eq!(cw2.shape, RtpShape::Circle);
    assert_eq!(cw2.center_x, 123);
    assert_eq!(cw2.center_z, -123);
    assert!(cw2.rtp_on_death);
    assert_eq!(cw2.biomes, vec!["desert", "forest"]);

    // Verify economy.yml
    assert!(!bundle.economy.enabled);
    assert!((bundle.economy.default_price - 500.0).abs() < 1e-6);
    assert!(!bundle.economy.hunger_enabled);
    assert_eq!(bundle.economy.hunger_honches, 4);
    assert_eq!(bundle.economy.custom_world_prices.get("world"), Some(&50.0));
    assert_eq!(bundle.economy.custom_world_prices.get("world_end"), Some(&0.0));

    // Verify effects.yml
    assert!(bundle.effects.sounds_enabled);
    assert_eq!(bundle.effects.sound_delay, "entity_tnt_primed");
    assert_eq!(bundle.effects.sound_success, "entity_generic_explode");
    assert!(bundle.effects.titles_enabled);
    assert!(bundle.effects.particles_enabled);
    assert_eq!(bundle.effects.particle_types.len(), 2);
    assert!(bundle.effects.invincible_enabled);
    assert_eq!(bundle.effects.invincible_seconds, 5);
    assert!(bundle.effects.potions_enabled);
    assert_eq!(bundle.effects.potions.len(), 2);
    assert_eq!(bundle.effects.potions[0].key, "minecraft:blindness");
    assert_eq!(bundle.effects.potions[1].key, "minecraft:invisibility");

    // Verify locations.yml
    assert!(!bundle.locations.enabled);
    let main_loc = bundle.find_location("main_loc").expect("main_loc present");
    assert_eq!(main_loc.world, "world_name");
    assert_eq!(main_loc.center_x, 100);
    assert_eq!(main_loc.center_z, 150);
    assert_eq!(main_loc.cooldown_secs, Some(300));

    // Verify placeholders.yml & signs.yml & lang/en.yml
    assert_eq!(bundle.placeholders.time_format.zero_all, "None");
    assert_eq!(bundle.placeholders.time_format.infinite, "Inf");
    assert_eq!(bundle.placeholders.can_rtp.success, "&aYes");
    assert!(!bundle.signs.enabled);
    assert_eq!(bundle.signs.title, "[RTP]");

    let locale = LocaleRegistry::load(&lab, &lab, &bundle.main.language_file);
    assert_eq!(locale.language_file(), "en.yml");
    assert!(locale.raw("Messages.Prefix").contains("BetterRTP"));
    assert!(locale.raw("Messages.Cooldown").contains("%time%"));

    // Read-only verification of real lab data/database.db
    let db_path = lab.join("data").join("database.db");
    if db_path.is_file() {
        let storage = RtpStorage::open_readonly(&db_path).expect("open lab database read-only");
        let tables = storage.list_tables().expect("list lab tables");
        assert!(tables.iter().any(|t| t == "Players"));
        assert!(tables.iter().any(|t| t == "ChunkData"));
        assert!(tables.iter().any(|t| t == "Queue"));
        assert!(tables.iter().any(|t| t == "world"));
        let queued = storage.peek_queue(None, 50).expect("peek lab queue");
        assert!(!queued.is_empty(), "expected pre-populated queue rows in lab DB");
    }
}

#[test]
fn square_and_circle_geometry_strictly_obey_bounds() {
    let mut rng = StdRng::seed_from_u64(0xCAFE_BABE);

    let sq = EffectiveBounds {
        center_x: 120,
        center_z: -80,
        min_radius: 50,
        max_radius: 500,
        shape: RtpShape::Square,
        min_y: 0,
        max_y: 320,
        world_type: RtpWorldType::Normal,
    };
    for _ in 0..2000 {
        let (x, z) = sample_xz(sq, &mut rng);
        let cheb = (x - sq.center_x).abs().max((z - sq.center_z).abs());
        assert!(
            cheb >= sq.min_radius && cheb <= sq.max_radius,
            "square sample ({x},{z}) chebyshev={cheb} out of [{}..={}]",
            sq.min_radius,
            sq.max_radius
        );
    }

    let circ = EffectiveBounds {
        center_x: -45,
        center_z: 310,
        min_radius: 100,
        max_radius: 400,
        shape: RtpShape::Circle,
        min_y: 0,
        max_y: 320,
        world_type: RtpWorldType::Normal,
    };
    let min_sq = i64::from(circ.min_radius) * i64::from(circ.min_radius);
    let max_sq = i64::from(circ.max_radius) * i64::from(circ.max_radius);
    for _ in 0..2000 {
        let (x, z) = sample_xz(circ, &mut rng);
        let dx = i64::from(x - circ.center_x);
        let dz = i64::from(z - circ.center_z);
        let d2 = dx * dx + dz * dz;
        assert!(
            d2 >= min_sq && d2 <= max_sq,
            "circle sample ({x},{z}) dist^2={d2} out of [{min_sq}..={max_sq}]"
        );
    }

    // World border clamping test.
    let mut bundle = BetterRtpBundle::default();
    bundle.main.default_world.use_world_border = true;
    bundle.main.default_world.max_radius = 10_000;
    let params = bundle.resolve_world_params("world", &[], None);
    let eff = EffectiveBounds::from_params(
        &params,
        Some(WorldBorderBounds {
            center_x: 500.0,
            center_z: -250.0,
            diameter: 400.0,
        }),
        -64,
        320,
    );
    assert_eq!(eff.center_x, 500);
    assert_eq!(eff.center_z, -250);
    assert_eq!(eff.max_radius, 198);
}

#[test]
fn blacklist_and_overworld_vs_nether_y_scanner() {
    let blacklist = BlacklistMatcher::new(&crate::config::default_blacklisted_blocks());
    assert!(blacklist.is_blacklisted("minecraft:water"));
    assert!(blacklist.is_blacklisted("minecraft:lava"));
    assert!(blacklist.is_blacklisted("minecraft:spruce_leaves")); // via legacy `leaves`
    assert!(blacklist.is_blacklisted("minecraft:bedrock"));
    assert!(blacklist.is_blacklisted("minecraft:cactus"));
    assert!(!blacklist.is_safe_ground("minecraft:air"));
    assert!(!blacklist.is_safe_ground("minecraft:water"));
    assert!(!blacklist.is_safe_ground("minecraft:magma_block"));
    assert!(blacklist.is_safe_ground("minecraft:grass_block"));
    assert!(blacklist.is_safe_ground("minecraft:netherrack"));

    // Overworld column: stone at 63, grass_block at 64, air above.
    let y_ok = find_safe_y(RtpWorldType::Normal, 0, 128, &blacklist, |y| {
        Some(match y {
            ..=63 => "minecraft:stone".to_owned(),
            64 => "minecraft:grass_block".to_owned(),
            _ => "minecraft:air".to_owned(),
        })
    });
    assert_eq!(y_ok, Some(65));

    // Overworld column topped by ocean water -> unsafe (None).
    let y_water = find_safe_y(RtpWorldType::Normal, 0, 128, &blacklist, |y| {
        Some(match y {
            ..=50 => "minecraft:sand".to_owned(),
            51..=62 => "minecraft:water".to_owned(),
            _ => "minecraft:air".to_owned(),
        })
    });
    assert_eq!(y_water, None);

    // Nether column: bedrock roof at 127..128 (air above!), solid netherrack ceiling 90..126,
    // cavity at 71..72 standing on netherrack at 70. MUST pick 71 and NEVER 129!
    let y_nether = find_safe_y(RtpWorldType::Nether, 0, 256, &blacklist, |y| {
        Some(match y {
            127..=128 => "minecraft:bedrock".to_owned(),
            73..=126 => "minecraft:netherrack".to_owned(),
            71..=72 => "minecraft:air".to_owned(),
            70 => "minecraft:netherrack".to_owned(),
            1..=69 => "minecraft:lava".to_owned(),
            0 => "minecraft:bedrock".to_owned(),
            _ => "minecraft:air".to_owned(),
        })
    });
    assert_eq!(y_nether, Some(71));

    // Nether column with only 1-block cavity (no head clearance) -> None.
    let y_nether_tight = find_safe_y(RtpWorldType::Nether, 0, 256, &blacklist, |y| {
        Some(match y {
            71 => "minecraft:air".to_owned(),
            0..=127 => "minecraft:netherrack".to_owned(),
            _ => "minecraft:air".to_owned(),
        })
    });
    assert_eq!(y_nether_tight, None);

    assert!(biome_matches("minecraft:plains", &[]));
    assert!(biome_matches("minecraft:desert", &["DESERT".to_owned(), "forest".to_owned()]));
    assert!(!biome_matches("minecraft:ocean", &["desert".to_owned()]));

    assert_eq!(normalize_sound_id("entity_tnt_primed"), "minecraft:entity.tnt.primed");
    assert_eq!(normalize_sound_id("entity_generic_explode"), "minecraft:entity.generic.explode");
    assert_eq!(normalize_particle_id("EXPLOSION_NORMAL"), "minecraft:poof");
    assert_eq!(normalize_particle_id("CRIT"), "minecraft:crit");
}

#[test]
fn sqlite_wal_roundtrip_cooldowns_queue_and_chunkdata() {
    let dir = temp_dir("sqlite");
    let db_path = dir.join("data").join("database.db");
    let storage = RtpStorage::open(&db_path).expect("open WAL db");

    assert!(sanitize_world_table_name("world_nether").is_ok());
    assert!(sanitize_world_table_name("bad; DROP TABLE Players;--").is_err());

    let p = Uuid::new_v4();
    assert_eq!(storage.get_player_rtp_count(p).expect("count"), 0);

    let t0 = 1_700_000_000_000i64;
    let c1 = storage.record_player_rtp(p, "world", t0).expect("record 1");
    assert_eq!(c1, 1);

    // Global cooldown (per_world = false) blocks both world and world_nether.
    let st_global = storage
        .check_cooldown(p, "world_nether", true, 600, false, 0, t0 + 100_000)
        .expect("check global");
    assert_eq!(st_global, CooldownStatus::CoolingDown(500));

    // Per-world cooldown allows world_nether while blocking world.
    let st_pw_nether = storage
        .check_cooldown(p, "world_nether", true, 600, true, 0, t0 + 100_000)
        .expect("check per-world nether");
    assert_eq!(st_pw_nether, CooldownStatus::Ready);

    let st_pw_world = storage
        .check_cooldown(p, "world", true, 600, true, 0, t0 + 100_000)
        .expect("check per-world world");
    assert_eq!(st_pw_world, CooldownStatus::CoolingDown(500));

    // Expired cooldown becomes Ready.
    let st_expired = storage
        .check_cooldown(p, "world", true, 600, true, 0, t0 + 600_000)
        .expect("check expired");
    assert_eq!(st_expired, CooldownStatus::Ready);

    // LockAfter enforcement.
    let c2 = storage.record_player_rtp(p, "world_nether", t0 + 700_000).expect("record 2");
    assert_eq!(c2, 2);
    let st_locked = storage
        .check_cooldown(p, "world", true, 600, false, 2, t0 + 9_000_000)
        .expect("check lock_after");
    assert_eq!(st_locked, CooldownStatus::Locked);

    // Queue FIFO roundtrip.
    storage.enqueue_location("world", 100, -200, t0).expect("enqueue 1");
    storage.enqueue_location("world", 300, 400, t0 + 10).expect("enqueue 2");
    assert_eq!(storage.queue_count(Some("world")).expect("q count"), 2);
    let q1 = storage.pop_queued_location("world").expect("pop 1").expect("some 1");
    assert_eq!((q1.x, q1.z), (100, -200));
    let q2 = storage.pop_queued_location("world").expect("pop 2").expect("some 2");
    assert_eq!((q2.x, q2.z), (300, 400));
    assert!(storage.pop_queued_location("world").expect("pop empty").is_none());

    // ChunkData roundtrip.
    storage.save_chunk_data("world", 12, -7, "minecraft:plains", 67).expect("save chunk");
    let rec = storage
        .find_chunk_data("world", 12, -7)
        .expect("find chunk")
        .expect("chunk exists");
    assert_eq!(rec.biome, "minecraft:plains");
    assert_eq!(rec.max_y, 67);

    let _ = std::fs::remove_dir_all(&dir);
}

struct MockPlaceholderEnv {
    world: String,
    perms: Vec<String>,
    balance: Option<f64>,
    food: Option<i64>,
}

impl PlaceholderEnv for MockPlaceholderEnv {
    fn current_world(&self, _uuid: Uuid) -> Option<String> {
        Some(self.world.clone())
    }
    fn has_permission(&self, _uuid: Uuid, node: &str) -> bool {
        self.perms.iter().any(|p| p == node)
    }
    fn economy_balance(&self, _uuid: Uuid) -> Option<f64> {
        self.balance
    }
    fn food_level(&self, _uuid: Uuid) -> Option<i64> {
        self.food
    }
}

#[test]
fn placeholders_and_edit_mutations() {
    let dir = temp_dir("placeholders");
    let storage = RtpStorage::open(&dir.join("data").join("database.db")).expect("open db");
    let mut bundle = BetterRtpBundle::default();
    bundle.economy.enabled = true;
    bundle.economy.default_price = 250.0;
    bundle.economy.hunger_enabled = true;
    bundle.economy.hunger_honches = 6;

    // Test `/rtp edit` mutations.
    assert!(apply_edit_tokens(&mut bundle, &["default", "max", "2500"]).is_ok());
    assert_eq!(bundle.main.default_world.max_radius, 2500);
    assert!(apply_edit_tokens(&mut bundle, &["default", "shape", "circle"]).is_ok());
    assert_eq!(bundle.main.default_world.shape, RtpShape::Circle);
    assert!(apply_edit_tokens(&mut bundle, &["override", "hub", "world"]).is_ok());
    assert_eq!(bundle.resolve_override_world("hub"), "world");
    assert!(apply_edit_tokens(&mut bundle, &["world_type", "nether2", "NETHER"]).is_ok());
    assert_eq!(bundle.world_type_for("nether2"), RtpWorldType::Nether);
    assert!(apply_edit_tokens(&mut bundle, &["blacklistedblocks", "add", "magma_block"]).is_ok());
    assert!(bundle.main.blacklisted_blocks.iter().any(|b| b == "magma_block"));

    let locale = Arc::new(LocaleRegistry::load(&dir, &dir, "en.yml"));
    let rt = RuntimeSnapshot {
        betterrtp_dir: dir.clone(),
        db_path: dir.join("data").join("database.db"),
        bundle: bundle.clone(),
        locale,
        load_warning: None,
    };

    let p = Uuid::new_v4();
    let t0 = 1_700_000_000_000i64;
    storage.record_player_rtp(p, "world", t0).expect("record");

    let env = MockPlaceholderEnv {
        world: "world".to_owned(),
        perms: vec!["wildrtp.use".to_owned(), "wildrtp.world.*".to_owned()],
        balance: Some(100.0),
        food: Some(4),
    };

    assert_eq!(
        resolve_placeholder(&rt, &storage, &env, Some(p), "count", t0 + 10_000),
        Some("1".to_owned())
    );
    assert_eq!(
        resolve_placeholder(&rt, &storage, &env, Some(p), "price", t0 + 10_000),
        Some("250".to_owned())
    );
    assert_eq!(
        resolve_placeholder(&rt, &storage, &env, Some(p), "canrtpcooldown", t0 + 10_000),
        Some("&fCooling Down".to_owned())
    );
    assert_eq!(
        resolve_placeholder(&rt, &storage, &env, Some(p), "canrtpprice", t0 + 700_000),
        Some("&cNo. &7Reason: &eBankrupt".to_owned())
    );
    assert_eq!(
        resolve_placeholder(&rt, &storage, &env, Some(p), "canrtphunger", t0 + 700_000),
        Some("&cNo. &7Reason: &3Starvation".to_owned())
    );
    assert_eq!(
        format_duration(90_065, &bundle.placeholders.time_format),
        "1 Day(s), 1 Hour(s), 1 Min(s) and 5 Secs"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wildrtp_v1_c_abi_layout_and_listener_fanout() {
    assert_eq!(WildRtpServiceV1::NAME, SERVICE_WILDRTP_V1);
    assert_eq!(WildRtpServiceV1::VERSION, SERVICE_VERSION);
    assert_eq!(offset_of!(WildRtpServiceV1, header), 0);
    assert_eq!(
        WILDRTP_SERVICE_V1.header,
        ServiceHeader::for_table::<WildRtpServiceV1>(1)
    );
    assert_eq!(WILDRTP_SERVICE_V1.header.size as usize, size_of::<WildRtpServiceV1>());
    assert_eq!(WILDRTP_SERVICE_V1.header.version, 1);

    let table_ptr = (&raw const WILDRTP_SERVICE_V1).cast::<c_void>();
    // SAFETY: `WILDRTP_SERVICE_V1` is a valid `'static` `#[repr(C)]` service table.
    let validated = unsafe { validate_table_header::<WildRtpServiceV1>(table_ptr, 1, 1) }
        .expect("WildRtpServiceV1 must pass abi_support::service validation");

    let dir = temp_dir("abi");
    let db_path = dir.join("data").join("database.db");
    let storage = Arc::new(RtpStorage::open(&db_path).expect("open abi test db"));
    let mut bundle = BetterRtpBundle::default();
    bundle.main.disabled_worlds = vec!["prison".to_owned()];
    let locale = Arc::new(LocaleRegistry::load(&dir, &dir, "en.yml"));
    let rt = Arc::new(RwLock::new(Arc::new(RuntimeSnapshot {
        betterrtp_dir: dir.clone(),
        db_path,
        bundle,
        locale,
        load_warning: None,
    })));

    let triggered = Arc::new(AtomicUsize::new(0));
    let triggered_cl = Arc::clone(&triggered);
    let state = Arc::new(RtpServiceState::new(
        rt,
        storage,
        Some(Arc::new(move |_u, _w, _cd, _cost| {
            triggered_cl.fetch_add(1, Ordering::SeqCst);
            true
        })),
    ));
    set_global_state(state);

    let w_ok = b"world";
    let w_bad = b"prison";
    assert_eq!((validated.is_world_enabled)(validated.ctx, w_ok.as_ptr(), w_ok.len()), 1);
    assert_eq!((validated.is_world_enabled)(validated.ctx, w_bad.as_ptr(), w_bad.len()), 0);
    assert_eq!((validated.is_world_enabled)(validated.ctx, ptr::null(), 5), 0);

    // Register a listener and verify fan-out on `record_rtp_event`.
    type CapturedEvents = Arc<Mutex<HashMap<String, (f64, f64, f64)>>>;
    let captured: CapturedEvents = Arc::new(Mutex::new(HashMap::new()));
    let cb_ctx = Arc::as_ptr(&captured).cast::<c_void>();

    #[allow(clippy::too_many_arguments)]
    extern "C" fn test_on_rtp(
        cb_ctx: *const c_void,
        _uuid_bytes: *const u8,
        _name_ptr: *const u8,
        _name_len: usize,
        _from_world_ptr: *const u8,
        _from_world_len: usize,
        _from_x: f64,
        _from_y: f64,
        _from_z: f64,
        to_world_ptr: *const u8,
        to_world_len: usize,
        to_x: f64,
        to_y: f64,
        to_z: f64,
    ) {
        // SAFETY: `cb_ctx` points to `captured` alive for the entire test; `to_world_ptr` is valid UTF-8.
        let map = unsafe { &*cb_ctx.cast::<Mutex<HashMap<String, (f64, f64, f64)>>>() };
        // SAFETY: `to_world_ptr` and `to_world_len` come from `notify_listeners`.
        let to_world = unsafe {
            std::str::from_utf8(std::slice::from_raw_parts(to_world_ptr, to_world_len))
                .unwrap_or_default()
        };
        map.lock().expect("lock").insert(to_world.to_owned(), (to_x, to_y, to_z));
    }

    assert_eq!(
        (validated.register_listener)(validated.ctx, cb_ctx, test_on_rtp),
        1
    );

    let player = Uuid::new_v4();
    let uuid_bytes = *player.as_bytes();
    assert_eq!(
        (validated.get_player_rtp_count)(validated.ctx, uuid_bytes.as_ptr()),
        0
    );
    assert_eq!(
        (validated.get_cooldown_remaining_secs)(
            validated.ctx,
            uuid_bytes.as_ptr(),
            w_ok.as_ptr(),
            w_ok.len()
        ),
        0
    );

    let from_w = b"world";
    let to_w = b"world_nether";
    assert_eq!(
        (validated.record_rtp_event)(
            validated.ctx,
            uuid_bytes.as_ptr(),
            from_w.as_ptr(),
            from_w.len(),
            1.0,
            64.0,
            2.0,
            to_w.as_ptr(),
            to_w.len(),
            150.5,
            72.0,
            -88.5,
        ),
        1
    );

    assert_eq!(
        (validated.get_player_rtp_count)(validated.ctx, uuid_bytes.as_ptr()),
        1
    );
    let rem = (validated.get_cooldown_remaining_secs)(
        validated.ctx,
        uuid_bytes.as_ptr(),
        to_w.as_ptr(),
        to_w.len(),
    );
    assert!(rem > 0 && rem <= 600, "expected active cooldown, got {rem}");

    let rec = captured
        .lock()
        .expect("lock")
        .get("world_nether")
        .copied()
        .expect("listener must receive RTP event");
    assert_eq!(rec, (150.5, 72.0, -88.5));

    // Trigger hook & null safety.
    assert_eq!(
        (validated.trigger_rtp)(validated.ctx, uuid_bytes.as_ptr(), w_ok.as_ptr(), w_ok.len(), 1, 1),
        1
    );
    assert_eq!(triggered.load(Ordering::SeqCst), 1);
    assert_eq!((validated.get_player_rtp_count)(validated.ctx, ptr::null()), -1);

    clear_global_state();
    let _ = std::fs::remove_dir_all(&dir);
}

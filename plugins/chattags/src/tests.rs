//! Comprehensive unit & read-only real-lab integration tests for `chattags`.

use std::collections::HashSet;
use std::ffi::c_void;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use abi_support::ffi::uuid_from_bytes;
use abi_support::service::{ServiceHeader, ServiceTable, validate_table_header};
use parking_lot::RwLock;
use soulshale_plugin::abi::{Str, StrBuf, status};
use uuid::Uuid;

use crate::PLUGIN_ID;
use crate::config::{CostType, CustomTagConfig, LoadedBundle};
use crate::gui::{TagFilter, TagSort, filter_and_sort_tags, paginate_indices};
use crate::items::{parse_banner_patterns_to_snbt, resolve_material_and_profile};
use crate::placeholders::{
    PermissionChecker, player_has_color, player_has_tag, resolve_placeholder,
    resolve_placeholder_no_player,
};
use crate::service::{
    CHATTAGS_SERVICE_V1, ChatTagsServiceV1, SERVICE_CHATTAGS_V1, SERVICE_VERSION, ServiceBackend,
    clear_global_backend, set_global_backend,
};
use crate::storage::{
    CUSTOM_TAG_SENTINEL, NO_TAG_SENTINEL, TagStorage, decode_purchased_tags, encode_purchased_tags,
};
use crate::text::{
    CustomTagValidation, apply_tag_color, format_price, map_alonso_sound, normalize_hex_for_legacy,
    parse_sound_spec, strip_color_codes, validate_custom_tag,
};

struct MockPerms(HashSet<String>);

impl MockPerms {
    fn empty() -> Self {
        Self(HashSet::new())
    }

    fn with(nodes: &[&str]) -> Self {
        Self(nodes.iter().map(|s| (*s).to_owned()).collect())
    }
}

impl PermissionChecker for MockPerms {
    fn has_permission(&self, node: &str) -> bool {
        self.0.contains(node)
    }
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(label: &str) -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "chattags_test_{label}_{}_{}",
            std::process::id(),
            id
        ));
        std::fs::create_dir_all(&dir).expect("create temp test dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn lab_dir() -> &'static Path {
    Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\AlonsoTags")
}

fn sample_bundle_in_temp() -> (TempDirGuard, LoadedBundle) {
    let tmp = TempDirGuard::new("bundle");
    std::fs::write(
        tmp.path().join("tags.yml"),
        r##"
Tags:
  new-tag:
    Material: CUSTOM_HEAD
    Texture: "eyJ0ZXh0dXJlcyI6e319"
    Dyeable: true
    Default-color: "&6"
    Tag: "{COLOR}[NEW]"
    Displayname: "&7&l{COLOR}Starter Tag"
    Recognition-title: "&f{COLOR}Newbie"
    Permission: "none"
    Price: 0
    Description:
      - "&7Free starter tag."
  vip-tag:
    Material: NAME_TAG
    Dyeable: true
    Default-color: "&e"
    Tag: "{COLOR}[VIP]"
    Displayname: "&e{COLOR}VIP Tag"
    Permission: "chattags.tag.vip"
    Price: 0
  rich-tag:
    Material: DIAMOND
    Dyeable: false
    Default-color: "&b"
    Tag: "#ff0844&l[RICH]"
    Displayname: "&bRich Tag"
    Permission: "none"
    Price: 10000
    Cost:
      Type: "VAULT"
  points-tag:
    Material: NETHER_STAR
    Dyeable: true
    Default-color: "&d"
    Tag: "{COLOR}[PTS]"
    Displayname: "&dPoints Tag"
    Permission: "none"
    Price: 500
    Cost:
      Type: "PLAYER_POINTS"
"##,
    )
    .expect("write tags.yml");

    std::fs::write(
        tmp.path().join("colors.yml"),
        r##"
Colors:
  default:
    Enabled: true
    Slot: 11
    Name: "&fDefault"
    Permission: "none"
    Color: "none"
  red:
    Enabled: true
    Slot: 12
    Name: "&cRed"
    Permission: "chattags.color.red"
    Color: "&c"
  brown:
    Enabled: true
    Slot: 33
    Name: "#874600Brown"
    Permission: "chattags.color.brown"
    Color: "#874600"
"##,
    )
    .expect("write colors.yml");

    let bundle = LoadedBundle::load_from_dir(tmp.path()).expect("load temp bundle");
    (tmp, bundle)
}

#[test]
fn plugin_id_and_manifest_constants_match() {
    assert_eq!(PLUGIN_ID, "chattags");
    assert_eq!(SERVICE_CHATTAGS_V1, "chattags.v1");
    assert_eq!(SERVICE_VERSION, 1);
}

#[test]
fn reads_all_real_lab_alonsotags_files_readonly_if_present() {
    let dir = lab_dir();
    if !dir.join("tags.yml").is_file() {
        return;
    }

    let bundle = LoadedBundle::load_from_dir(dir).expect("load real lab AlonsoTags bundle");
    assert!(
        bundle.warnings.is_empty(),
        "unexpected parse warnings on real lab configs: {:?}",
        bundle.warnings
    );

    // Exact verified counts from d:\MC\MC_Soulshale_Test\run\plugins\AlonsoTags\
    assert_eq!(bundle.tags.len(), 46, "expected all 46 tags from tags.yml");
    assert_eq!(
        bundle.new_tags.len(),
        19,
        "expected all 19 tags from new_tags.yml"
    );
    assert_eq!(
        bundle.colors.len(),
        17,
        "expected all 17 colors from colors.yml"
    );

    // Verify book template parsed cleanly
    let book = bundle
        .default_book
        .as_ref()
        .expect("books/defaultbook.txt parsed");
    assert!(book.raw_line.starts_with("/give @p written_book"));
    assert_eq!(book.title, "§6§lNews!");
    assert_eq!(book.author, "http://alonsoaliaga.com/discord");

    // Verify config.yml fields
    assert_eq!(bundle.config.tags_rows, 6);
    assert_eq!(bundle.config.tags_slots.len(), 28);
    assert_eq!(bundle.config.colors_rows, 5);
    assert_eq!(bundle.config.database.table, "alonsotags");
    assert_eq!(bundle.config.database.file, "database-alonsotags");
    assert_eq!(bundle.config.allowed_worlds.len(), 3);

    // Spot-check special tags in real tags.yml
    let starter = bundle.get_tag("new-tag").expect("new-tag exists");
    assert!(starter.is_free_for_all());
    assert!(starter.dyeable);
    assert!(!starter.texture.is_empty());
    assert!(!starter.pattern.is_empty());
    assert_eq!(starter.purchase_commands.len(), 1);
    assert_eq!(starter.select_commands.pre.len(), 1);
    assert_eq!(starter.select_commands.post.len(), 1);

    let banner = bundle
        .get_tag("dyeable-heart-banner-tag")
        .expect("banner tag exists");
    assert_eq!(banner.material, "WHITE_BANNER");
    assert_eq!(banner.price, 100_000.0);
    let snbt = parse_banner_patterns_to_snbt(&banner.pattern).expect("banner pattern parsed");
    assert!(snbt.contains("minecraft:flower"));
    assert!(snbt.contains("minecraft:rhombus"));

    let ph_tag = bundle
        .get_tag("love-placeholder-tag")
        .expect("placeholder currency tag exists");
    assert_eq!(ph_tag.cost.kind, CostType::Placeholder);
    assert_eq!(ph_tag.cost.balance_placeholder, "%gemsplugin_balance%");
    assert_eq!(ph_tag.price, 100.0);

    let brown = bundle.get_color("brown").expect("brown color exists");
    assert_eq!(brown.color, "#874600");
    assert_eq!(brown.slot, 33);

    // Strictly READ-ONLY open of real lab database-alonsotags.db (zero writes!)
    let db_path = dir.join("database-alonsotags.db");
    if db_path.is_file() {
        let ro_storage =
            TagStorage::open_readonly(&db_path, &bundle.config.database.table)
                .expect("read-only open of database-alonsotags.db");
        assert_eq!(
            ro_storage.player_count(),
            21,
            "expected all 21 real player rows from database-alonsotags.db"
        );
        let fdx = ro_storage
            .find_uuid_by_name("FDxMinh")
            .expect("FDxMinh present in lab DB");
        let row = ro_storage.get_cached(fdx);
        assert_eq!(row.playername, "FDxMinh");
        assert_eq!(row.selected_color, "default");
    }
}

#[test]
fn hex_normalization_stripping_and_custom_tag_validation() {
    assert_eq!(
        normalize_hex_for_legacy("#ff0844&lI&#00ff00&l❤§cHi"),
        "&#ff0844&lI&#00ff00&l❤&cHi"
    );
    assert_eq!(
        strip_color_codes("#ff0844&l[KING] &#123456&oHello &x&f&f&0&0&a&aWorld"),
        "[KING] Hello World"
    );
    assert_eq!(apply_tag_color("{COLOR}[NEW]", "&6"), "&6[NEW]");
    assert_eq!(apply_tag_color("{COLOR}[NEW]", "none"), "[NEW]");
    assert_eq!(format_price(10000.0), "10000");
    assert_eq!(format_price(12.5), "12.50");

    let cfg = CustomTagConfig::default();
    assert_eq!(
        validate_custom_tag("&6[Hero]", &cfg),
        CustomTagValidation::Valid("&6[Hero]".to_owned())
    );
    assert_eq!(
        validate_custom_tag("{{PREFIX}} &aStar", &cfg),
        CustomTagValidation::Valid("%luckperms_prefix% &aStar".to_owned())
    );
    assert!(matches!(
        validate_custom_tag("%player_name%", &cfg),
        CustomTagValidation::BlockedWords(ref w) if !w.is_empty()
    ));
    assert!(matches!(
        validate_custom_tag("&a&l", &cfg),
        CustomTagValidation::InvalidLength(0)
    ));
}

#[test]
fn item_material_head_and_banner_pattern_resolution() {
    let (id, prof) = resolve_material_and_profile("CUSTOM_HEAD", "eyJ0ZXh0dXJlcyI6e319", "Steve");
    assert_eq!(id, "minecraft:player_head");
    assert!(prof.is_some());

    let (id2, prof2) = resolve_material_and_profile("PLAYER", "", "FDxMinh");
    assert_eq!(id2, "minecraft:player_head");
    assert!(prof2.is_some());

    assert_eq!(
        resolve_material_and_profile("ITEMS_ADDER:glasses", "", "").0,
        "minecraft:name_tag"
    );
    assert_eq!(
        resolve_material_and_profile("INK_SAC:14", "", "").0,
        "minecraft:ink_sac"
    );

    let raw = r#"{BlockEntityTag:{Patterns:[{Color:11,Pattern:"flo"},{Color:15,Pattern:"mr"},{Color:1,Pattern:"mc"}]}}"#;
    let snbt = parse_banner_patterns_to_snbt(raw).expect("valid banner snbt");
    assert_eq!(
        snbt,
        r#"[{color:"blue",pattern:"minecraft:flower"},{color:"black",pattern:"minecraft:rhombus"},{color:"orange",pattern:"minecraft:circle"}]"#
    );

    assert_eq!(
        parse_sound_spec("EXP_ORB,1.2,0.9"),
        Some(("minecraft:entity.experience_orb.pickup".to_owned(), 1.2, 0.9))
    );
    assert_eq!(map_alonso_sound("CLICK_ON"), "minecraft:ui.button.click");
}

#[test]
fn temp_sqlite_db_selection_purchase_color_custom_and_reload_roundtrip() {
    let tmp = TempDirGuard::new("sqlite_roundtrip");
    let db_path = tmp.path().join("database-alonsotags.db");
    let player = Uuid::new_v4();

    {
        let storage = TagStorage::open(&db_path, "alonsotags").expect("open temp WAL DB");
        let joined = storage
            .ensure_player_join(player, "Alice")
            .expect("ensure join");
        assert_eq!(joined.selected_tag, NO_TAG_SENTINEL);
        assert_eq!(joined.selected_color, "default");

        storage
            .add_purchased_tag(player, Some("Alice"), "rich-tag")
            .expect("add purchase 1");
        storage
            .add_purchased_tag(player, Some("Alice"), "rich-tag")
            .expect("idempotent purchase");
        storage
            .add_purchased_tag(player, Some("Alice"), "points-tag")
            .expect("add purchase 2");

        storage
            .set_selected_tag(player, Some("Alice"), "new-tag", Some("red"))
            .expect("set tag & color");
        storage
            .set_selected_filter(player, Some("Alice"), 1)
            .expect("set filter");

        let cur = storage.get_cached(player);
        assert_eq!(cur.selected_tag, "new-tag");
        assert_eq!(cur.selected_color, "red");
        assert_eq!(cur.selected_filter, 1);
        assert_eq!(cur.purchased_tags, vec!["rich-tag", "points-tag"]);
    }

    // Reopen from disk to prove persistence across restarts
    {
        let reopened = TagStorage::open(&db_path, "alonsotags").expect("reopen temp WAL DB");
        assert_eq!(reopened.player_count(), 1);
        assert_eq!(reopened.find_uuid_by_name("alice"), Some(player));
        let row = reopened.get_cached(player);
        assert_eq!(row.selected_tag, "new-tag");
        assert_eq!(row.selected_color, "red");
        assert_eq!(row.selected_filter, 1);
        assert!(row.has_purchased("RICH-TAG"));
        assert!(row.has_purchased("points-tag"));

        // Custom tag & clear round-trip
        reopened
            .set_custom_tag(player, Some("Alice"), "&d[Custom]", Some("&7Legend"))
            .expect("set custom tag");
        let custom = reopened.get_cached(player);
        assert_eq!(custom.selected_tag, CUSTOM_TAG_SENTINEL);
        assert!(custom.is_using_custom_tag());
        assert_eq!(custom.custom_tag, "&d[Custom]");
        assert_eq!(custom.custom_recognition_title, "&7Legend");

        reopened
            .clear_selected_tag(player, Some("Alice"))
            .expect("clear tag");
        assert!(!reopened.get_cached(player).has_active_tag());
    }

    assert_eq!(
        decode_purchased_tags("a;b,c|A; ;"),
        vec!["a", "b", "c"]
    );
    assert_eq!(
        encode_purchased_tags(&["a".to_owned(), "b".to_owned()]),
        "a;b"
    );
}

#[test]
fn placeholders_output_all_alonsotags_variants_accurately() {
    let (_tmp, bundle) = sample_bundle_in_temp();
    let db_dir = TempDirGuard::new("ph_db");
    let storage = TagStorage::open(&db_dir.path().join("db.db"), "alonsotags").expect("open db");
    let player = Uuid::new_v4();

    // No-player static lookups
    assert_eq!(
        resolve_placeholder_no_player(&bundle, "total"),
        Some("4".to_owned())
    );
    assert_eq!(
        resolve_placeholder_no_player(&bundle, "has_tag"),
        Some("false".to_owned())
    );

    // Player with no tag selected, no extra perms
    let empty_perms = MockPerms::empty();
    let data0 = storage.get_cached(player);
    assert_eq!(
        resolve_placeholder(&bundle, &data0, &empty_perms, "has_tag"),
        Some("false".to_owned())
    );
    assert_eq!(
        resolve_placeholder(&bundle, &data0, &empty_perms, "tag_chat"),
        Some(String::new())
    );
    assert_eq!(
        resolve_placeholder(&bundle, &data0, &empty_perms, "tag_raw"),
        Some(String::new())
    );
    assert_eq!(
        resolve_placeholder(&bundle, &data0, &empty_perms, "unlocked"),
        Some("1".to_owned())
    );
    assert_eq!(
        resolve_placeholder(&bundle, &data0, &empty_perms, "total"),
        Some("4".to_owned())
    );
    assert_eq!(
        resolve_placeholder(&bundle, &data0, &empty_perms, "has_new-tag"),
        Some("true".to_owned())
    );
    assert_eq!(
        resolve_placeholder(&bundle, &data0, &empty_perms, "has_vip-tag"),
        Some("false".to_owned())
    );
    assert_eq!(
        resolve_placeholder(&bundle, &data0, &empty_perms, "has_rich-tag"),
        Some("false".to_owned())
    );

    // Equip dyeable `new-tag` with `brown` hex color + purchase `rich-tag` + grant `vip` perm
    storage
        .add_purchased_tag(player, Some("Bob"), "rich-tag")
        .expect("purchase rich-tag");
    storage
        .set_selected_tag(player, Some("Bob"), "new-tag", Some("brown"))
        .expect("select new-tag");
    let vip_perms = MockPerms::with(&["chattags.tag.vip", "chattags.color.brown"]);
    let data1 = storage.get_cached(player);

    assert_eq!(
        resolve_placeholder(&bundle, &data1, &vip_perms, "has_tag"),
        Some("true".to_owned())
    );
    assert_eq!(
        resolve_placeholder(&bundle, &data1, &vip_perms, "tag"),
        Some("#874600[NEW]".to_owned())
    );
    assert_eq!(
        resolve_placeholder(&bundle, &data1, &vip_perms, "tag_chat"),
        Some("#874600[NEW] ".to_owned())
    );
    assert_eq!(
        resolve_placeholder(&bundle, &data1, &vip_perms, "tag_tab"),
        Some(" #874600[NEW]".to_owned())
    );
    assert_eq!(
        resolve_placeholder(&bundle, &data1, &vip_perms, "tag_raw"),
        Some("[NEW]".to_owned())
    );
    assert_eq!(
        resolve_placeholder(&bundle, &data1, &vip_perms, "tag_id"),
        Some("new-tag".to_owned())
    );
    assert_eq!(
        resolve_placeholder(&bundle, &data1, &vip_perms, "tag_name"),
        Some("&7&l#874600Starter Tag".to_owned())
    );
    assert_eq!(
        resolve_placeholder(&bundle, &data1, &vip_perms, "color"),
        Some("#874600".to_owned())
    );
    assert_eq!(
        resolve_placeholder(&bundle, &data1, &vip_perms, "color_id"),
        Some("brown".to_owned())
    );
    assert_eq!(
        resolve_placeholder(&bundle, &data1, &vip_perms, "unlocked"),
        Some("3".to_owned())
    );
    assert_eq!(
        resolve_placeholder(&bundle, &data1, &vip_perms, "has_rich-tag"),
        Some("true".to_owned())
    );
    assert_eq!(
        resolve_placeholder(&bundle, &data1, &vip_perms, "has_vip-tag"),
        Some("true".to_owned())
    );
    assert!(player_has_color(
        bundle.get_color("brown").expect("brown"),
        &vip_perms
    ));
    assert!(!player_has_color(
        bundle.get_color("red").expect("red"),
        &vip_perms
    ));
}

#[test]
fn gui_filtering_sorting_searching_and_pagination() {
    let (_tmp, bundle) = sample_bundle_in_temp();
    let db_dir = TempDirGuard::new("gui_db");
    let storage = TagStorage::open(&db_dir.path().join("db.db"), "alonsotags").expect("open db");
    let player = Uuid::new_v4();
    storage
        .add_purchased_tag(player, Some("Tester"), "points-tag")
        .expect("grant points-tag");
    let data = storage.get_cached(player);
    let perms = MockPerms::empty();

    assert!(player_has_tag(
        bundle.get_tag("new-tag").expect("new"),
        &data,
        &perms
    ));
    assert!(player_has_tag(
        bundle.get_tag("points-tag").expect("pts"),
        &data,
        &perms
    ));
    assert!(!player_has_tag(
        bundle.get_tag("rich-tag").expect("rich"),
        &data,
        &perms
    ));

    let all = filter_and_sort_tags(
        &bundle.tags,
        &data,
        &perms,
        TagFilter::All,
        TagSort::ConfigOrder,
        None,
    );
    assert_eq!(all, vec![0, 1, 2, 3]);

    let unlocked = filter_and_sort_tags(
        &bundle.tags,
        &data,
        &perms,
        TagFilter::Unlocked,
        TagSort::ConfigOrder,
        None,
    );
    assert_eq!(unlocked, vec![0, 3]);

    let locked = filter_and_sort_tags(
        &bundle.tags,
        &data,
        &perms,
        TagFilter::Locked,
        TagSort::ConfigOrder,
        None,
    );
    assert_eq!(locked, vec![1, 2]);

    let by_price = filter_and_sort_tags(
        &bundle.tags,
        &data,
        &perms,
        TagFilter::All,
        TagSort::PriceAsc,
        None,
    );
    // Free (0, 1) -> 500 (3) -> 10000 (2)
    assert_eq!(by_price, vec![0, 1, 3, 2]);

    let searched = filter_and_sort_tags(
        &bundle.tags,
        &data,
        &perms,
        TagFilter::All,
        TagSort::NameAsc,
        Some("rich"),
    );
    assert_eq!(searched, vec![2]);

    // Pagination boundary checks
    let (p0, pages, slice0) = paginate_indices(&all, 0, 2);
    assert_eq!((p0, pages, slice0), (0, 2, &[0, 1][..]));
    let (p1, pages1, slice1) = paginate_indices(&all, 1, 2);
    assert_eq!((p1, pages1, slice1), (1, 2, &[2, 3][..]));
    // Overshoot page clamps to last page
    let (p_hi, _, slice_hi) = paginate_indices(&all, 99, 2);
    assert_eq!((p_hi, slice_hi), (1, &[2, 3][..]));
}

#[test]
fn chattags_v1_c_abi_service_layout_and_callbacks() {
    assert_eq!(
        CHATTAGS_SERVICE_V1.header.size as usize,
        size_of::<ChatTagsServiceV1>()
    );
    assert_eq!(CHATTAGS_SERVICE_V1.header.version, SERVICE_VERSION);
    assert_eq!(ChatTagsServiceV1::NAME, "chattags.v1");
    assert_eq!(size_of::<ServiceHeader>(), 16);

    let table_ptr = (&raw const CHATTAGS_SERVICE_V1).cast::<c_void>();
    // SAFETY: `CHATTAGS_SERVICE_V1` is a valid static `#[repr(C)]` table with `ServiceHeader` at offset 0.
    let validated = unsafe { validate_table_header::<ChatTagsServiceV1>(table_ptr, 1, 1) }
        .expect("chattags.v1 header validates");

    let (_tmp, bundle) = sample_bundle_in_temp();
    let db_dir = TempDirGuard::new("abi_db");
    let storage = Arc::new(
        TagStorage::open(&db_dir.path().join("db.db"), "alonsotags").expect("open abi db"),
    );
    set_global_backend(Arc::new(ServiceBackend {
        bundle: RwLock::new(Arc::new(bundle)),
        storage: Arc::clone(&storage),
    }));

    // 1. tag_count
    let mut count = 0u32;
    assert_eq!((validated.tag_count)(&raw mut count), status::OK);
    assert_eq!(count, 4);
    assert_eq!(
        (validated.tag_count)(ptr::null_mut()),
        status::INVALID_ARGUMENT
    );

    // 2. set_active_tag + get_active_tag + get_active_tag_id
    let std_uuid = Uuid::new_v4();
    let abi_uuid = uuid_from_bytes(*std_uuid.as_bytes());

    assert_eq!(
        (validated.set_active_tag)(abi_uuid, Str::new("does-not-exist")),
        status::NOT_FOUND
    );
    assert_eq!(
        (validated.set_active_tag)(abi_uuid, Str::new("new-tag")),
        status::OK
    );

    // Buffer-too-small check
    let mut tiny = [0u8; 2];
    let mut tiny_buf = StrBuf {
        ptr: tiny.as_mut_ptr(),
        cap: tiny.len(),
        len: 0,
    };
    assert_eq!(
        (validated.get_active_tag)(abi_uuid, &raw mut tiny_buf),
        status::BUFFER_TOO_SMALL
    );
    assert_eq!(tiny_buf.len, "&6[NEW]".len());

    // Sufficient buffer read
    let mut tag_bytes = [0u8; 64];
    let mut tag_buf = StrBuf {
        ptr: tag_bytes.as_mut_ptr(),
        cap: tag_bytes.len(),
        len: 0,
    };
    assert_eq!(
        (validated.get_active_tag)(abi_uuid, &raw mut tag_buf),
        status::OK
    );
    assert_eq!(&tag_bytes[..tag_buf.len], b"&6[NEW]");

    let mut id_bytes = [0u8; 64];
    let mut id_buf = StrBuf {
        ptr: id_bytes.as_mut_ptr(),
        cap: id_bytes.len(),
        len: 0,
    };
    assert_eq!(
        (validated.get_active_tag_id)(abi_uuid, &raw mut id_buf),
        status::OK
    );
    assert_eq!(&id_bytes[..id_buf.len], b"new-tag");

    // Clear via empty string
    assert_eq!(
        (validated.set_active_tag)(abi_uuid, Str::new("")),
        status::OK
    );
    assert_eq!(
        (validated.get_active_tag_id)(abi_uuid, &raw mut id_buf),
        status::OK
    );
    assert_eq!(id_buf.len, 0);

    // Null output pointer checks
    assert_eq!(
        (validated.get_active_tag)(abi_uuid, ptr::null_mut()),
        status::INVALID_ARGUMENT
    );
    assert_eq!(
        (validated.get_active_tag_id)(abi_uuid, ptr::null_mut()),
        status::INVALID_ARGUMENT
    );

    clear_global_backend();
}

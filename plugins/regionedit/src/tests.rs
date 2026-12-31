//! Comprehensive unit tests for `regionedit`.

use std::mem::{offset_of, size_of};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use abi_support::service::{ServiceHeader, ServiceTable};
use dashmap::DashMap;
use parking_lot::Mutex;
use rand::SeedableRng;
use rand::rngs::StdRng;
use soulshale_plugin::abi::{Uuid, status};
use soulshale_plugin::nbt::{Compound, Nbt};

use crate::bulk::{
    DiffBuilder, SectionKey, decode_diff_payload, encode_diff_payload, group_edits_by_chunk,
};
use crate::clipboard::Clipboard;
use crate::config::{WorldEditConfig, normalize_id};
use crate::editor::{PlannedEdit, check_block_limit, check_disallowed_blocks};
use crate::geometry::{
    Cuboid, Direction, SelectionMode, Vec3i, cylinder_positions, line_positions,
    point_in_convex_hull_3d, point_in_cylinder, point_in_ellipsoid, point_in_polygon_xz,
    point_in_sphere, pyramid_positions, rotate_blockstate_props, sphere_positions,
};
use crate::pattern::{Mask, Pattern};
use crate::schematic::{
    decode_sponge_nbt, delete_schematic, list_schematics, load_schematic, sanitize_schem_name,
    save_schematic,
};
use crate::service::{
    ClipboardStatsV1, REGIONEDIT_SERVICE_V1, RegionEditServiceState, RegionEditServiceV1,
    SERVICE_REGIONEDIT_V1, SERVICE_VERSION, SelectionBoxV1, clear_global_state, set_global_state,
};
use crate::session::EditSession;
use crate::tools::{
    BrushBinding, BrushKind, SuperPickaxeMode, format_cui_cuboid, parse_brush_args,
    parse_super_pickaxe_args,
};

fn single_diff(world: &str, label: &str, x: i32, y: i32, z: i32, old_s: &str, new_s: &str) -> crate::bulk::CompressedDiff {
    let mut b = DiffBuilder::new();
    let (key, idx) = SectionKey::from_pos(Vec3i::new(x, y, z));
    b.record(key, idx as u16, old_s, new_s);
    b.finish(world.to_owned(), label.to_owned()).expect("non-empty diff")
}

fn temp_test_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("regionedit_test_{tag}_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn real_lab_worldedit_config_parses_read_only() {
    let lab_dir = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\WorldEdit");
    if !lab_dir.join("config.yml").is_file() {
        return;
    }
    let (cfg, src, warn) = WorldEditConfig::load_with_fallback(lab_dir, lab_dir);
    assert!(warn.is_none(), "unexpected warning: {warn:?}");
    assert!(src.is_some());
    assert_eq!(cfg.wand_item, "minecraft:wooden_axe");
    assert_eq!(cfg.history.size, 15);
    assert_eq!(cfg.navigation_wand.item, "minecraft:compass");
    assert_eq!(cfg.navigation_wand.max_distance, 100);
    assert_eq!(cfg.saving.dir, "schematics");
    assert_eq!(cfg.limits.max_brush_radius, 5);
    assert_eq!(cfg.limits.max_super_pickaxe_size, 5);
    assert_eq!(cfg.limits.max_polygonal_points.maximum, 20);
    assert!(cfg.disallowed_set().contains("minecraft:bedrock"));
    assert!(cfg.disallowed_set().contains("minecraft:tnt"));
}

#[test]
fn config_fallback_and_sanitization() {
    let tmp = temp_test_dir("cfg");
    let yaml = r#"
limits:
  max-blocks-changed:
    default: 500
    maximum: 1000
  disallowed-blocks:
    - tnt
    - minecraft:BEDROCK
wand-item: golden_axe
history:
  size: 25
navigation-wand:
  item: compass
  max-distance: 9999
saving:
  dir: custom_schems
"#;
    std::fs::write(tmp.join("config.yml"), yaml).expect("write config.yml");
    let (cfg, src, warn) = WorldEditConfig::load_with_fallback(&tmp, &tmp);
    assert!(warn.is_none());
    assert_eq!(src, Some(tmp.join("config.yml")));
    assert_eq!(cfg.wand_item, "minecraft:golden_axe");
    assert_eq!(cfg.history.size, 25);
    assert_eq!(cfg.navigation_wand.max_distance, 512);
    assert_eq!(cfg.limits.effective_max_blocks(), Some(500));
    assert!(cfg.disallowed_set().contains("minecraft:tnt"));
    assert!(cfg.disallowed_set().contains("minecraft:bedrock"));
    assert_eq!(cfg.schematics_dir(&tmp), tmp.join("custom_schems"));
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn pattern_parsing_weighted_and_clipboard() {
    let single = Pattern::parse("oak_log[axis=x]").expect("parse single");
    assert_eq!(single.explicit_blocks(), vec!["minecraft:oak_log"]);
    let mut rng = StdRng::seed_from_u64(42);
    assert_eq!(
        single
            .sample(Vec3i::new(0, 0, 0), None, &mut rng)
            .expect("sample"),
        "minecraft:oak_log[axis=x]"
    );

    let mix = Pattern::parse("50%stone,50%cobblestone").expect("parse mix");
    assert_eq!(mix.entries().len(), 2);
    let mut stones = 0usize;
    let mut cobbles = 0usize;
    for i in 0..1000 {
        let s = mix
            .sample(Vec3i::new(i, 0, 0), None, &mut rng)
            .expect("sample");
        if s == "minecraft:stone" {
            stones += 1;
        } else if s == "minecraft:cobblestone" {
            cobbles += 1;
        }
    }
    assert!(stones > 400 && cobbles > 400);

    let cb_pat = Pattern::parse("#clipboard").expect("parse clipboard pattern");
    assert!(cb_pat.uses_clipboard());
    assert!(cb_pat.sample(Vec3i::new(0, 0, 0), None, &mut rng).is_err());

    let cb = Clipboard::from_states(
        Vec3i::new(0, 0, 0),
        2,
        1,
        1,
        Vec3i::new(0, 0, 0),
        &["minecraft:stone".to_owned(), "minecraft:gold_block".to_owned()],
    );
    assert_eq!(
        cb_pat
            .sample(Vec3i::new(3, 0, 0), Some(&cb), &mut rng)
            .expect("tiled sample"),
        "minecraft:gold_block"
    );

    assert!(Pattern::parse("").is_err());
    assert!(Pattern::parse("-5%stone").is_err());
    assert!(Pattern::parse("#unknown").is_err());
}

#[test]
fn mask_parsing_and_matching() {
    let air = Mask::parse("air").expect("air");
    assert!(air.matches("minecraft:air"));
    assert!(!air.matches("minecraft:stone"));

    let not_air = Mask::parse("!air").expect("!air");
    assert!(!not_air.matches("minecraft:air"));
    assert!(not_air.matches("minecraft:stone"));

    let multi = Mask::parse("stone,dirt,oak_log[axis=y]").expect("multi");
    assert!(multi.matches("minecraft:stone"));
    assert!(multi.matches("minecraft:dirt"));
    assert!(multi.matches("minecraft:oak_log[axis=y]"));
    assert!(!multi.matches("minecraft:oak_log[axis=x]"));

    let solid = Mask::parse("#solid").expect("#solid");
    assert!(solid.matches("minecraft:stone"));
    assert!(!solid.matches("minecraft:air"));
    assert!(!solid.matches("minecraft:water"));
    assert!(!solid.matches("minecraft:torch"));

    let liquid = Mask::parse("#liquid").expect("#liquid");
    assert!(liquid.matches("minecraft:water[level=0]"));
    assert!(liquid.matches("minecraft:lava"));
    assert!(!liquid.matches("minecraft:stone"));

    assert!(Mask::parse("").is_err());
    assert!(Mask::parse("!").is_err());
    assert!(Mask::parse("#bogus").is_err());
}

#[test]
fn cuboid_selection_math_and_shapes() {
    let c = Cuboid::from_corners(Vec3i::new(10, 5, 10), Vec3i::new(0, 0, 0));
    assert_eq!(c.dimensions(), (11, 6, 11));
    assert_eq!(c.volume(), 726);
    assert_eq!(c.center(), Vec3i::new(5, 2, 5));

    let exp = c.expand(Direction::Up, 4, 2);
    assert_eq!(exp.min.y, -2);
    assert_eq!(exp.max.y, 9);

    let con = exp.contract(Direction::Up, 4, 2);
    assert_eq!(con, c);

    let shifted = c.shift(Direction::East, 5);
    assert_eq!(shifted.min.x, 5);
    assert_eq!(shifted.max.x, 15);

    let out = Cuboid::from_corners(Vec3i::new(0, 0, 0), Vec3i::new(4, 4, 4)).outset(1, true);
    assert_eq!(out.dimensions(), (7, 5, 7));
    let ins = out.inset(1, true);
    assert_eq!(ins.dimensions(), (5, 5, 5));

    let box3 = Cuboid::from_corners(Vec3i::new(0, 0, 0), Vec3i::new(2, 2, 2));
    assert_eq!(box3.face_positions().len(), 26); // 27 - 1 center block
    assert_eq!(box3.wall_positions().len(), 24); // 8 perimeter * 3 height

    // Cylinder / Sphere / Pyramid / Line geometry invariants.
    let cyl = cylinder_positions(Vec3i::new(0, 0, 0), 3.0, 3.0, 2, false);
    let hcyl = cylinder_positions(Vec3i::new(0, 0, 0), 3.0, 3.0, 2, true);
    assert!(cyl.len() > hcyl.len() && !hcyl.is_empty());

    let sph = sphere_positions(Vec3i::new(0, 10, 0), 4.0, 4.0, 4.0, false);
    let hsph = sphere_positions(Vec3i::new(0, 10, 0), 4.0, 4.0, 4.0, true);
    assert!(sph.len() > hsph.len() && !hsph.is_empty());
    assert!(sph.contains(&Vec3i::new(0, 10, 0)));
    assert!(!hsph.contains(&Vec3i::new(0, 10, 0)));

    let pyr = pyramid_positions(Vec3i::new(0, 0, 0), 4, false);
    // 7*7 + 5*5 + 3*3 + 1*1 = 49 + 25 + 9 + 1 = 84
    assert_eq!(pyr.len(), 84);
    let hpyr = pyramid_positions(Vec3i::new(0, 0, 0), 4, true);
    assert!(hpyr.len() < pyr.len());

    let line = line_positions(Vec3i::new(0, 0, 0), Vec3i::new(10, 0, 0), 0);
    assert_eq!(line.len(), 11);
    assert_eq!(line.first(), Some(&Vec3i::new(0, 0, 0)));
    assert_eq!(line.last(), Some(&Vec3i::new(10, 0, 0)));
}

#[test]
fn clipboard_copy_rotate_flip_paste_math() {
    // 2x1x1 bar: x=0 is oak_stairs[facing=north], x=1 is air; origin at (0,0,0), min=(1,0,0).
    let cb = Clipboard::from_states(
        Vec3i::new(1, 0, 0),
        2,
        1,
        1,
        Vec3i::new(0, 0, 0),
        &[
            "minecraft:oak_stairs[facing=north]".to_owned(),
            "minecraft:air".to_owned(),
        ],
    );
    assert_eq!(cb.volume(), 2);
    assert_eq!(cb.non_air_count(), 1);
    assert_eq!(cb.offset, Vec3i::new(1, 0, 0));

    // Rotate 90° clockwise around Y: (1,0,0) -> (0,0,1), (2,0,0) -> (0,0,2), facing north -> east.
    let rot90 = cb.rotated(90);
    assert_eq!((rot90.width, rot90.height, rot90.length), (1, 1, 2));
    assert_eq!(rot90.offset, Vec3i::new(0, 0, 1));
    assert_eq!(rot90.get(0, 0, 0), Some("minecraft:oak_stairs[facing=east]"));

    // Rotate 360° restores original orientation.
    let rot360 = cb.rotated(90).rotated(90).rotated(90).rotated(90);
    assert_eq!(rot360.offset, cb.offset);
    assert_eq!(rot360.get(0, 0, 0), cb.get(0, 0, 0));

    // Blockstate axis rotation helper.
    assert_eq!(
        rotate_blockstate_props("minecraft:oak_log[axis=x]", 90),
        "minecraft:oak_log[axis=z]"
    );

    // Flip East-West: (1,0,0) -> (-1,0,0), (2,0,0) -> (-2,0,0).
    let flipped = cb.flipped(Direction::East);
    assert_eq!(flipped.offset, Vec3i::new(-2, 0, 0));
    assert_eq!(
        flipped.get(1, 0, 0),
        Some("minecraft:oak_stairs[facing=north]")
    );

    // Paste with skip_air (-a) drops air blocks.
    let all = cb.paste_entries(Vec3i::new(10, 64, 10), false);
    assert_eq!(all.len(), 2);
    let no_air = cb.paste_entries(Vec3i::new(10, 64, 10), true);
    assert_eq!(no_air.len(), 1);
    assert_eq!(no_air[0].0, Vec3i::new(11, 64, 10));
}

#[test]
fn undo_redo_history_limit_enforcement() {
    let mut session = EditSession::new();
    let max_history = 3;

    for i in 0..5 {
        session.push_history(
            single_diff(
                "world",
                &format!("op-{i}"),
                i,
                64,
                0,
                "minecraft:air",
                "minecraft:stone",
            ),
            max_history,
        );
    }

    assert_eq!(session.undo_stack.len(), 3);
    assert_eq!(session.undo_stack.front().map(|e| e.label.as_str()), Some("op-2"));
    assert_eq!(session.undo_stack.back().map(|e| e.label.as_str()), Some("op-4"));

    // Undo 2 operations -> moved to redo stack.
    let undone = session.pop_undo(2);
    assert_eq!(undone.len(), 2);
    assert_eq!(undone[0].label, "op-4");
    assert_eq!(undone[1].label, "op-3");
    for e in undone {
        session.push_redo(e, max_history);
    }
    assert_eq!(session.undo_stack.len(), 1);
    assert_eq!(session.redo_stack.len(), 2);

    // Redo 1 operation -> restores op-3 onto undo stack.
    let redone = session.pop_redo(1);
    assert_eq!(redone.len(), 1);
    assert_eq!(redone[0].label, "op-3");
    session.restore_undo(redone.into_iter().next().expect("entry"), max_history);
    assert_eq!(session.undo_stack.len(), 2);
    assert_eq!(session.redo_stack.len(), 1);

    // Pushing a brand new edit clears redo stack.
    session.push_history(
        single_diff(
            "world",
            "op-new",
            9,
            64,
            0,
            "minecraft:air",
            "minecraft:dirt",
        ),
        max_history,
    );
    assert!(session.redo_stack.is_empty());
    assert_eq!(session.undo_stack.len(), 3);
}

#[test]
fn limit_and_disallowed_blocks_guards() {
    let mut cfg = WorldEditConfig::default();
    cfg.limits.max_blocks_changed.default = 100;
    cfg.limits.disallowed_blocks = vec!["minecraft:tnt".to_owned(), "minecraft:bedrock".to_owned()];

    assert!(check_block_limit(&cfg, 100, false).is_ok());
    assert!(check_block_limit(&cfg, 101, false).is_err());
    assert!(check_block_limit(&cfg, 9999, true).is_ok());

    assert!(check_disallowed_blocks(&cfg, &["minecraft:stone"], false).is_ok());
    assert!(check_disallowed_blocks(&cfg, &["tnt"], false).is_err());
    assert!(check_disallowed_blocks(&cfg, &["minecraft:bedrock"], false).is_err());
    assert!(check_disallowed_blocks(&cfg, &["minecraft:bedrock"], true).is_ok());
    assert_eq!(normalize_id("Stone"), "minecraft:stone");
}

#[test]
fn schematic_dos_guards_and_default_limits() {
    // Default LimitPair must be finite positive (not unlimited -1).
    let def_cfg = WorldEditConfig::default();
    assert!(def_cfg.limits.max_blocks_changed.default > 0);
    assert!(def_cfg.limits.max_blocks_changed.maximum > 0);

    // Crafted Sponge v2 NBT with huge palette ID must be rejected before allocating vector.
    use soulshale_plugin::nbt::{Compound, Nbt};
    let mut palette = Compound::new();
    palette.insert("minecraft:stone".to_owned(), Nbt::Int(100_000));
    let nbt = Compound::new()
        .with("Version", Nbt::Int(2))
        .with("Width", Nbt::Short(1))
        .with("Height", Nbt::Short(1))
        .with("Length", Nbt::Short(1))
        .with("Palette", Nbt::Compound(palette))
        .with("BlockData", Nbt::ByteArray(vec![0]))
        .to_bytes();
    assert!(crate::schematic::decode_sponge_nbt(&nbt).is_err());

    // Huge volume must be rejected before decoding BlockData.
    let mut small_pal = Compound::new();
    small_pal.insert("minecraft:air".to_owned(), Nbt::Int(0));
    let big_nbt = Compound::new()
        .with("Version", Nbt::Int(2))
        .with("Width", Nbt::Short(1000))
        .with("Height", Nbt::Short(100))
        .with("Length", Nbt::Short(100))
        .with("Palette", Nbt::Compound(small_pal))
        .with("BlockData", Nbt::ByteArray(vec![0]))
        .to_bytes();
    assert!(crate::schematic::decode_sponge_nbt(&big_nbt).is_err());
}

#[test]
fn schematic_save_load_list_delete_and_v3_decode() {
    let dir = temp_test_dir("schem");
    let cb = Clipboard::from_states(
        Vec3i::new(5, 64, -3),
        3,
        2,
        2,
        Vec3i::new(5, 64, -3),
        &[
            "minecraft:stone".to_owned(),
            "minecraft:oak_planks".to_owned(),
            "minecraft:air".to_owned(),
            "minecraft:oak_log[axis=y]".to_owned(),
            "minecraft:glass".to_owned(),
            "minecraft:stone".to_owned(),
            "minecraft:air".to_owned(),
            "minecraft:air".to_owned(),
            "minecraft:gold_block".to_owned(),
            "minecraft:diamond_block".to_owned(),
            "minecraft:oak_planks".to_owned(),
            "minecraft:stone".to_owned(),
        ],
    );

    let saved = save_schematic(&dir, "tower_01", &cb).expect("save .schem");
    assert!(saved.is_file());
    let listed = list_schematics(&dir).expect("list");
    assert_eq!(listed, vec!["tower_01".to_owned()]);

    let loaded = load_schematic(&dir, "tower_01").expect("load .schem");
    assert_eq!((loaded.width, loaded.height, loaded.length), (3, 2, 2));
    assert_eq!(loaded.offset, cb.offset);
    for y in 0..2 {
        for z in 0..2 {
            for x in 0..3 {
                assert_eq!(loaded.get(x, y, z), cb.get(x, y, z));
            }
        }
    }

    // Path traversal rejected.
    assert!(sanitize_schem_name("../evil").is_err());
    assert!(sanitize_schem_name("a/b").is_err());

    // Sponge v3 nested Schematic.Blocks format decoding test.
    let v3_pal = Compound::new()
        .with("minecraft:air", Nbt::Int(0))
        .with("minecraft:emerald_block", Nbt::Int(1));
    let v3_blocks = Compound::new()
        .with("Palette", Nbt::Compound(v3_pal))
        .with("Data", Nbt::ByteArray(vec![1i8, 0i8]));
    let v3_inner = Compound::new()
        .with("Version", Nbt::Int(3))
        .with("Width", Nbt::Short(2))
        .with("Height", Nbt::Short(1))
        .with("Length", Nbt::Short(1))
        .with("Offset", Nbt::IntArray(vec![0, 0, 0]))
        .with("Blocks", Nbt::Compound(v3_blocks));
    let v3_root = Compound::new().with("Schematic", Nbt::Compound(v3_inner));
    let decoded_v3 = decode_sponge_nbt(&v3_root.to_bytes()).expect("decode Sponge v3");
    assert_eq!(decoded_v3.get(0, 0, 0), Some("minecraft:emerald_block"));
    assert_eq!(decoded_v3.get(1, 0, 0), Some("minecraft:air"));

    // Delete schematic.
    delete_schematic(&dir, "tower_01").expect("delete");
    assert!(list_schematics(&dir).expect("list after del").is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn regionedit_v1_abi_layout_and_callbacks() {
    assert_eq!(offset_of!(RegionEditServiceV1, header), 0);
    assert_eq!(RegionEditServiceV1::NAME, SERVICE_REGIONEDIT_V1);
    assert_eq!(RegionEditServiceV1::VERSION, SERVICE_VERSION);
    assert_eq!(
        REGIONEDIT_SERVICE_V1.header,
        ServiceHeader::for_table::<RegionEditServiceV1>(SERVICE_VERSION)
    );
    assert_eq!(
        REGIONEDIT_SERVICE_V1.header.size as usize,
        size_of::<RegionEditServiceV1>()
    );

    let sessions = Arc::new(DashMap::new());
    let std_id = uuid::Uuid::from_u128(0x0123_4567_89ab_cdef_fedc_ba98_7654_3210);
    let raw_id = Uuid::from_u128(std_id.as_u128());

    let mut s = EditSession::new();
    s.set_pos1("world", Vec3i::new(0, 64, 0));
    s.set_pos2("world", Vec3i::new(3, 66, 2));
    s.clipboard = Some(Clipboard::from_states(
        Vec3i::new(0, 0, 0),
        2,
        1,
        1,
        Vec3i::new(0, 0, 0),
        &["minecraft:stone".to_owned(), "minecraft:air".to_owned()],
    ));
    s.push_history(
        single_diff("world", "//set", 0, 64, 0, "minecraft:air", "minecraft:stone"),
        15,
    );
    sessions.insert(std_id, Arc::new(Mutex::new(s)));

    set_global_state(Arc::new(RegionEditServiceState {
        sessions: Arc::clone(&sessions),
    }));

    // Null output pointers rejected safely.
    assert_eq!(
        (REGIONEDIT_SERVICE_V1.get_selection)(raw_id, std::ptr::null_mut()),
        status::INVALID_ARGUMENT
    );
    assert_eq!(
        (REGIONEDIT_SERVICE_V1.get_clipboard_stats)(raw_id, std::ptr::null_mut()),
        status::INVALID_ARGUMENT
    );

    let mut sel = SelectionBoxV1::default();
    assert_eq!((REGIONEDIT_SERVICE_V1.get_selection)(raw_id, &mut sel), status::OK);
    assert_eq!(sel.min_x, 0);
    assert_eq!(sel.max_x, 3);
    assert_eq!(sel.volume, 4 * 3 * 3);

    let mut stats = ClipboardStatsV1::default();
    assert_eq!(
        (REGIONEDIT_SERVICE_V1.get_clipboard_stats)(raw_id, &mut stats),
        status::OK
    );
    assert_eq!(stats.width, 2);
    assert_eq!(stats.volume, 2);
    assert_eq!(stats.non_air, 1);
    assert_eq!(stats.palette_size, 2);

    let mut undo_depth = 0u32;
    assert_eq!(
        (REGIONEDIT_SERVICE_V1.get_undo_depth)(raw_id, &mut undo_depth),
        status::OK
    );
    assert_eq!(undo_depth, 1);

    let mut active = 0u32;
    assert_eq!(
        (REGIONEDIT_SERVICE_V1.active_sessions)(&mut active),
        status::OK
    );
    assert_eq!(active, 1);

    clear_global_state();
}

#[test]
fn selection_modes_poly_ellipsoid_sphere_cyl_convex_and_extend() {
    assert_eq!(SelectionMode::parse("cuboid"), Some(SelectionMode::Cuboid));
    assert_eq!(SelectionMode::parse("ext"), Some(SelectionMode::Extend));
    assert_eq!(SelectionMode::parse("poly2d"), Some(SelectionMode::Poly));
    assert_eq!(SelectionMode::parse("ellipsoid"), Some(SelectionMode::Ellipsoid));
    assert_eq!(SelectionMode::parse("sph"), Some(SelectionMode::Sphere));
    assert_eq!(SelectionMode::parse("cylinder"), Some(SelectionMode::Cyl));
    assert_eq!(SelectionMode::parse("hull"), Some(SelectionMode::Convex));
    assert_eq!(SelectionMode::parse("bogus"), None);

    // Concave L-shaped polygon in XZ.
    let poly = vec![
        Vec3i::new(0, 0, 0),
        Vec3i::new(10, 0, 0),
        Vec3i::new(10, 0, 4),
        Vec3i::new(4, 0, 4),
        Vec3i::new(4, 0, 10),
        Vec3i::new(0, 0, 10),
    ];
    assert!(point_in_polygon_xz(2, 2, &poly));
    assert!(point_in_polygon_xz(2, 8, &poly));
    assert!(point_in_polygon_xz(8, 2, &poly));
    assert!(point_in_polygon_xz(0, 0, &poly)); // vertex on boundary
    assert!(point_in_polygon_xz(4, 7, &poly)); // edge on boundary
    assert!(!point_in_polygon_xz(8, 8, &poly)); // concave cutout

    // Ellipsoid inscribed in [0..10, 0..6, 0..10].
    let ell_box = Cuboid::from_corners(Vec3i::new(0, 0, 0), Vec3i::new(10, 6, 10));
    assert!(point_in_ellipsoid(Vec3i::new(5, 3, 5), ell_box));
    assert!(point_in_ellipsoid(Vec3i::new(10, 3, 5), ell_box));
    assert!(!point_in_ellipsoid(Vec3i::new(0, 0, 0), ell_box));

    // Sphere centered at (0, 64, 0), radius 5.
    assert!(point_in_sphere(Vec3i::new(0, 64, 0), Vec3i::new(0, 64, 0), Vec3i::new(5, 64, 0)));
    assert!(point_in_sphere(Vec3i::new(3, 68, 0), Vec3i::new(0, 64, 0), Vec3i::new(5, 64, 0)));
    assert!(!point_in_sphere(Vec3i::new(5, 69, 0), Vec3i::new(0, 64, 0), Vec3i::new(5, 64, 0)));

    // Cylinder centered at (0, 64, 0), radius 4, Y in [64..70].
    assert!(point_in_cylinder(Vec3i::new(4, 67, 0), Vec3i::new(0, 64, 0), Vec3i::new(4, 70, 0)));
    assert!(!point_in_cylinder(Vec3i::new(0, 71, 0), Vec3i::new(0, 64, 0), Vec3i::new(4, 70, 0)));
    assert!(!point_in_cylinder(Vec3i::new(4, 67, 4), Vec3i::new(0, 64, 0), Vec3i::new(4, 70, 0)));

    // 3D Convex hull: tetrahedron (0,0,0), (6,0,0), (0,6,0), (0,0,6).
    let tetra = vec![
        Vec3i::new(0, 0, 0),
        Vec3i::new(6, 0, 0),
        Vec3i::new(0, 6, 0),
        Vec3i::new(0, 0, 6),
    ];
    assert!(point_in_convex_hull_3d(Vec3i::new(1, 1, 1), &tetra));
    assert!(point_in_convex_hull_3d(Vec3i::new(2, 2, 2), &tetra)); // on face x+y+z=6
    assert!(!point_in_convex_hull_3d(Vec3i::new(3, 3, 3), &tetra));
    assert!(!point_in_convex_hull_3d(Vec3i::new(-1, 1, 1), &tetra));

    // EditSession Extend widens box.
    let mut s = EditSession::new();
    s.set_selection_mode(SelectionMode::Extend);
    s.set_pos1("world", Vec3i::new(0, 60, 0));
    s.set_pos2("world", Vec3i::new(5, 65, 5));
    let widened = s.set_pos2("world", Vec3i::new(-3, 70, 2)).expect("cuboid");
    assert_eq!(widened.min, Vec3i::new(-3, 60, 0));
    assert_eq!(widened.max, Vec3i::new(5, 70, 5));

    // EditSession Poly filters selected_positions through 2D polygon.
    s.set_selection_mode(SelectionMode::Poly);
    s.set_pos1("world", Vec3i::new(0, 64, 0));
    s.set_pos2("world", Vec3i::new(4, 64, 0));
    s.set_pos2("world", Vec3i::new(0, 64, 4));
    assert!(s.selection_contains(Vec3i::new(1, 64, 1)));
    assert!(!s.selection_contains(Vec3i::new(4, 64, 4)));
    assert_eq!(s.selected_positions().expect("poly").len(), 15); // 5+4+3+2+1

    // EditSession Convex filters through 3D hull.
    s.set_selection_mode(SelectionMode::Convex);
    s.set_pos1("world", Vec3i::new(0, 0, 0));
    s.set_pos2("world", Vec3i::new(4, 0, 0));
    s.set_pos2("world", Vec3i::new(0, 4, 0));
    s.set_pos2("world", Vec3i::new(0, 0, 4));
    assert!(s.selection_contains(Vec3i::new(1, 1, 1)));
    assert!(!s.selection_contains(Vec3i::new(3, 3, 3)));
}

#[test]
fn bulk_diff_negative_coords_and_one_million_blocks_compression() {
    // Negative Euclidean division / remainder indexing check.
    let (neg_key, neg_idx) = SectionKey::from_pos(Vec3i::new(-1, -64, -17));
    assert_eq!(neg_key, SectionKey { cx: -1, cz: -2, sy: -4 });
    // lx = 15, ly = 0, lz = 15 -> (0 << 8) | (15 << 4) | 15 = 255
    assert_eq!(neg_idx, 255);

    let grouped = group_edits_by_chunk(vec![
        PlannedEdit {
            pos: Vec3i::new(-1, -64, -17),
            state: "minecraft:stone".to_owned(),
        },
        PlannedEdit {
            pos: Vec3i::new(0, 0, 0),
            state: "minecraft:dirt".to_owned(),
        },
    ]);
    assert_eq!(grouped.len(), 2);
    assert_eq!(grouped[&(-1, -2)][&-4][0].0, 255);
    assert_eq!(grouped[&(0, 0)][&0][0].0, 0);

    // Build and roundtrip a 1,000,000-block edit (100 x 100 x 100) using palette + gzip.
    let mut builder = DiffBuilder::new();
    for y in 0..100 {
        for z in 0..100 {
            for x in 0..100 {
                let (key, idx) = SectionKey::from_pos(Vec3i::new(x, y, z));
                let new_st = if (x + y + z) % 2 == 0 {
                    "minecraft:stone"
                } else {
                    "minecraft:cobblestone"
                };
                builder.record(key, idx as u16, "minecraft:air", new_st);
            }
        }
    }
    assert_eq!(builder.changed_blocks(), 1_000_000);
    let diff = builder
        .finish("world".to_owned(), "//set".to_owned())
        .expect("compressed diff");
    assert_eq!(diff.changed_blocks, 1_000_000);
    // 100x100x100 spans 7*7*7 = 343 sections.
    assert_eq!(diff.section_count, 343);
    // Naive Vec<BlockChange> would be ~72+ MiB of heap Strings/structs; gzipped palette diff should be < 2 MiB.
    assert!(
        diff.gzip_payload.len() < 2 * 1024 * 1024,
        "compressed payload unexpectedly large: {} bytes",
        diff.gzip_payload.len()
    );
    eprintln!(
        "[regionedit bench] 1,000,000-block diff: {} sections, gzip={} bytes ({:.2} B/block)",
        diff.section_count,
        diff.gzip_payload.len(),
        diff.gzip_payload.len() as f64 / 1_000_000.0
    );

    let decoded = decode_diff_payload(&diff.gzip_payload).expect("decode gzip diff");
    assert_eq!(decoded.palette.len(), 3);
    assert_eq!(decoded.sections.len(), 343);
    let total_decoded: usize = decoded.sections.iter().map(|s| s.changes.len()).sum();
    assert_eq!(total_decoded, 1_000_000);

    // Spot-check roundtrip of encode -> decode on a mixed multi-state section.
    let mut small = DiffBuilder::new();
    let (k, i0) = SectionKey::from_pos(Vec3i::new(1, 64, 2));
    small.record(k, i0 as u16, "minecraft:oak_log[axis=y]", "minecraft:glass");
    let small_diff = small.finish("world".to_owned(), "//replace".to_owned()).expect("diff");
    let reencoded = encode_diff_payload(&decode_diff_payload(&small_diff.gzip_payload).expect("dec"));
    let redecoded = decode_diff_payload(&reencoded).expect("redec");
    assert_eq!(redecoded.palette, vec!["minecraft:oak_log[axis=y]", "minecraft:glass"]);
    assert_eq!(redecoded.sections[0].changes, vec![(i0 as u16, 0, 1)]);
}

#[test]
fn brush_super_pickaxe_and_cui_helpers() {
    let sph = parse_brush_args("sphere -h stone,cobblestone 9", 5).expect("sphere brush");
    assert_eq!(
        sph,
        Some(BrushKind::Sphere {
            pattern: "stone,cobblestone".to_owned(),
            radius: 5, // clamped to max_radius
            hollow: true,
        })
    );
    let mut binding = BrushBinding {
        kind: sph.expect("some"),
        mask: None,
    };
    assert_eq!(binding.radius(), 5);
    assert!(binding.set_radius(3));
    assert_eq!(binding.radius(), 3);
    assert!(binding.set_pattern("50%glass,50%air".to_owned()));

    let cyl = parse_brush_args("cyl oak_planks 4 7", 6).expect("cyl brush");
    assert_eq!(
        cyl,
        Some(BrushKind::Cylinder {
            pattern: "oak_planks".to_owned(),
            radius: 4,
            height: 7,
            hollow: false,
        })
    );
    let smooth = parse_brush_args("smooth 4 9", 6).expect("smooth");
    assert_eq!(smooth, Some(BrushKind::Smooth { radius: 4, iterations: 5 }));
    let cb_br = parse_brush_args("clipboard -a", 5).expect("clipboard");
    assert_eq!(cb_br, Some(BrushKind::Clipboard { skip_air: true }));
    assert_eq!(parse_brush_args("none", 5).expect("unbind"), None);
    assert!(parse_brush_args("invalid", 5).is_err());

    assert_eq!(parse_super_pickaxe_args("single", 5).expect("single"), SuperPickaxeMode::Single);
    assert_eq!(parse_super_pickaxe_args("area 10", 5).expect("area"), SuperPickaxeMode::Area(5));
    assert_eq!(
        parse_super_pickaxe_args("recursive 3", 5).expect("recursive"),
        SuperPickaxeMode::Recursive(3)
    );
    assert_eq!(parse_super_pickaxe_args("off", 5).expect("off"), SuperPickaxeMode::Off);
    assert!(parse_super_pickaxe_args("bogus", 5).is_err());

    let frames = format_cui_cuboid(Some(Vec3i::new(1, 64, -2)), Some(Vec3i::new(5, 70, 8)));
    assert_eq!(
        frames,
        vec![
            "s|cuboid".to_owned(),
            "p|0|1|64|-2|0".to_owned(),
            "p|1|5|70|8|0".to_owned(),
        ]
    );
}

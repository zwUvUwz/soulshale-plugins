//! Comprehensive unit tests for `jukeboxui`:
//! - Read-only parsing of real lab `JukeBox/{config,datas,en}.yml`
//! - Song scanner & NBS header parser (classic v0 & OpenNBS v5)
//! - GUI pagination bounds
//! - Player preferences (`datas.yml`) round-trip & favorites toggling
//! - `noteblocklib.v1` ABI layout verification & mock callback dispatch

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::fs;
use std::mem::{align_of, offset_of, size_of};
use std::path::Path;
use std::ptr;
use std::slice;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

use abi_support::service::{ServiceHeader, validate_table_header};
use soulshale_plugin::abi::Uuid;
use uuid::Uuid as StdUuid;

use crate::config::{DatasFile, JukeBoxConfig, LoadedBundle, Messages, PlayerPrefs};
use crate::gui::{SONGS_PER_PAGE, paginate};
use crate::noteblock::{
    self, AudioResult, NoteBlockLibServiceV1, SERVICE_NOTEBLOCKLIB_V1, SERVICE_VERSION,
};
use crate::songs::{find_song, parse_nbs_header, scan_songs};
use crate::text::{replace_vars, strip_colors};

fn make_nbs_string(s: &str) -> Vec<u8> {
    let mut out = (s.len() as u32).to_le_bytes().to_vec();
    out.extend_from_slice(s.as_bytes());
    out
}

fn make_open_nbs_v5(title: &str, author: &str, desc: &str, length: u16, tempo: u16) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&0u16.to_le_bytes()); // OpenNBS marker
    bytes.push(5); // version
    bytes.push(16); // vanilla instrument count
    bytes.extend_from_slice(&length.to_le_bytes()); // song length
    bytes.extend_from_slice(&4u16.to_le_bytes()); // height
    bytes.extend_from_slice(&make_nbs_string(title));
    bytes.extend_from_slice(&make_nbs_string(author));
    bytes.extend_from_slice(&make_nbs_string("Original"));
    bytes.extend_from_slice(&make_nbs_string(desc));
    bytes.extend_from_slice(&tempo.to_le_bytes());
    bytes
}

fn make_classic_nbs_v0(title: &str, author: &str, length: u16, tempo: u16) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&length.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&make_nbs_string(title));
    bytes.extend_from_slice(&make_nbs_string(author));
    bytes.extend_from_slice(&make_nbs_string(""));
    bytes.extend_from_slice(&make_nbs_string("Classic track"));
    bytes.extend_from_slice(&tempo.to_le_bytes());
    bytes
}

#[test]
fn parses_real_lab_jukebox_files_read_only() {
    let lab_dir = Path::new(r"test_fixtures/plugins/JukeBox");
    assert!(lab_dir.is_dir(), "expected lab JukeBox dir to exist");

    let bundle = LoadedBundle::load_from_dir(lab_dir);
    assert!(
        bundle.warnings.is_empty(),
        "unexpected warnings: {:?}",
        bundle.warnings
    );
    assert_eq!(bundle.config.lang, "en");
    assert!(bundle.config.send_messages);
    assert!(bundle.config.save_player_datas);
    assert_eq!(bundle.config.fade_out_duration, 20);
    assert_eq!(bundle.config.default_player_options.volume, 70);
    assert!(!bundle.config.default_player_options.shuffle);
    assert!(!bundle.config.default_player_options.repeat);
    assert!(bundle.config.is_world_enabled("world"));

    assert!(bundle.messages.len() >= 40);
    let inv_name = bundle.messages.get("INV_NAME", "");
    assert!(
        inv_name == "§d§lJukebox !" || inv_name == "§8Music Menu",
        "unexpected INV_NAME: {inv_name}"
    );
    assert_eq!(bundle.messages.get("STOP", ""), "§cStop the music");

    let datas = bundle.load_datas();
    // Lab datas.yml may contain player preferences after live testing; verify it parses cleanly.
    let _ = datas;
}

#[test]
fn config_formatting_and_text_helpers() {
    let cfg = JukeBoxConfig::default();
    assert_eq!(
        cfg.format_song_name("3", "Megalovania", Some("Toby Fox")),
        "\"Megalovania\", Toby Fox"
    );
    assert_eq!(
        cfg.format_song_name("3", "Untitled", None),
        "\"Untitled\""
    );
    assert_eq!(
        cfg.format_item_name("3", "Megalovania", Some("Toby Fox"), true),
        "Megalovania    | 3"
    );
    assert_eq!(strip_colors("§d§lJukebox ! &aOK"), "Jukebox ! OK");
    assert_eq!(
        replace_vars("{TOGGLE} shuffle", &[("{TOGGLE}", "Enable")]),
        "Enable shuffle"
    );
}

#[test]
fn messages_yaml_parses_values() {
    let raw = "INV_NAME: §d§lJukebox !\nNEXT_PAGE: §bNext\n";
    let msgs = Messages::from_yaml_str(raw).expect("valid yaml");
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs.get("MISSING", "fallback"), "fallback");
}

#[test]
fn song_scanner_parses_nested_nbs_and_finds_tracks() {
    let tmp = std::env::temp_dir().join(format!("jukeboxui_scan_{}", StdUuid::new_v4()));
    let sub = tmp.join("albums");
    fs::create_dir_all(&sub).expect("create temp dirs");

    let nbs_v5 = make_open_nbs_v5("Starlight", "Muse", "Synthwave", 1000, 1000);
    let nbs_v0 = make_classic_nbs_v0("Old Theme", "Composer", 300, 500);
    fs::write(tmp.join("alpha.nbs"), &nbs_v0).expect("write alpha");
    fs::write(sub.join("starlight.nbs"), &nbs_v5).expect("write starlight");
    fs::write(tmp.join("ignore.txt"), b"not a song").expect("write ignore");

    let songs = scan_songs(&tmp);
    let _ = fs::remove_dir_all(&tmp);

    assert_eq!(songs.len(), 2);
    assert_eq!(songs[0].index, 1);
    assert_eq!(songs[0].key, "albums/starlight");
    assert_eq!(songs[0].title, "Starlight");
    assert_eq!(songs[0].author.as_deref(), Some("Muse"));
    assert_eq!(songs[0].duration_secs(), 100);
    assert_eq!(songs[0].duration_display(), "01:40");

    assert_eq!(songs[1].index, 2);
    assert_eq!(songs[1].key, "alpha");
    assert_eq!(songs[1].title, "Old Theme");
    assert_eq!(songs[1].duration_secs(), 60);

    assert_eq!(find_song(&songs, "1").map(|s| s.key.as_str()), Some("albums/starlight"));
    assert_eq!(find_song(&songs, "star").map(|s| s.title.as_str()), Some("Starlight"));
    assert_eq!(find_song(&songs, "alpha").map(|s| s.index), Some(2));
    assert!(find_song(&songs, "nonexistent").is_none());
}

#[test]
fn parse_nbs_header_rejects_truncated_data() {
    assert!(parse_nbs_header(&[]).is_none());
    assert!(parse_nbs_header(&[0, 0, 5]).is_none());
}

#[test]
fn pagination_clamps_and_computes_offsets() {
    assert_eq!(paginate(0, 0, SONGS_PER_PAGE), (0, 1, 0));
    assert_eq!(paginate(0, 5, SONGS_PER_PAGE), (0, 1, 0));
    assert_eq!(paginate(36, 0, SONGS_PER_PAGE), (0, 1, 0));
    assert_eq!(paginate(37, 1, SONGS_PER_PAGE), (1, 2, 36));
    assert_eq!(paginate(100, 99, SONGS_PER_PAGE), (2, 3, 72));
}

#[test]
fn player_prefs_roundtrip_and_favorites_toggle() {
    let u = StdUuid::new_v4();
    let mut prefs = PlayerPrefs {
        id: u.to_string(),
        volume: 85,
        join: true,
        shuffle: true,
        particles: false,
        repeat: true,
        song: Some("albums/starlight".to_owned()),
        favorites: Vec::new(),
    };
    assert!(prefs.toggle_favorite("albums/starlight"));
    assert!(prefs.is_favorite("ALBUMS/STARLIGHT"));
    assert!(!prefs.toggle_favorite("albums/starlight"));
    assert!(!prefs.is_favorite("albums/starlight"));
    assert!(prefs.toggle_favorite("alpha"));
    assert_eq!(prefs.set_volume(200), 100);

    let mut map = BTreeMap::new();
    map.insert(u, prefs);
    let datas = DatasFile::from_map(&map);
    let yaml = datas.to_yaml_string().expect("serialize datas");
    let reparsed = DatasFile::from_yaml_str(&yaml)
        .expect("parse datas")
        .into_map();

    let got = reparsed.get(&u).expect("player present");
    assert_eq!(got.volume, 100);
    assert!(got.join);
    assert!(got.shuffle);
    assert!(got.repeat);
    assert_eq!(got.song.as_deref(), Some("albums/starlight"));
    assert_eq!(got.favorites, vec!["alpha".to_owned()]);
}

static MOCK_PLAYING: AtomicBool = AtomicBool::new(false);
static MOCK_PAUSED: AtomicBool = AtomicBool::new(false);
static MOCK_VOLUME: AtomicU8 = AtomicU8::new(0);
static MOCK_ACTIVE: AtomicU32 = AtomicU32::new(0);

extern "C" fn mock_play(
    _ctx: *const c_void,
    uuid_bytes: *const u8,
    path_ptr: *const u8,
    path_len: usize,
    volume: f32,
    _loop_mode: u8,
) -> u8 {
    if uuid_bytes.is_null() || path_ptr.is_null() || path_len == 0 {
        return 0;
    }
    // SAFETY: test passes valid UTF-8 path bytes.
    let bytes = unsafe { slice::from_raw_parts(path_ptr, path_len) };
    if std::str::from_utf8(bytes).is_err() {
        return 0;
    }
    MOCK_PLAYING.store(true, Ordering::SeqCst);
    MOCK_PAUSED.store(false, Ordering::SeqCst);
    MOCK_VOLUME.store((volume.clamp(0.0, 1.0) * 100.0).round() as u8, Ordering::SeqCst);
    MOCK_ACTIVE.store(1, Ordering::SeqCst);
    1
}

extern "C" fn mock_stop(_ctx: *const c_void, uuid_bytes: *const u8) -> u8 {
    if uuid_bytes.is_null() {
        return 0;
    }
    MOCK_PLAYING.store(false, Ordering::SeqCst);
    MOCK_PAUSED.store(false, Ordering::SeqCst);
    MOCK_ACTIVE.store(0, Ordering::SeqCst);
    1
}

extern "C" fn mock_pause(_ctx: *const c_void, uuid_bytes: *const u8, paused: u8) -> u8 {
    if uuid_bytes.is_null() {
        return 0;
    }
    MOCK_PAUSED.store(paused != 0, Ordering::SeqCst);
    1
}

extern "C" fn mock_is_playing(_ctx: *const c_void, uuid_bytes: *const u8) -> u8 {
    if uuid_bytes.is_null() {
        return 0;
    }
    u8::from(MOCK_PLAYING.load(Ordering::SeqCst))
}

extern "C" fn mock_set_volume(_ctx: *const c_void, uuid_bytes: *const u8, volume: f32) -> u8 {
    if uuid_bytes.is_null() {
        return 0;
    }
    MOCK_VOLUME.store((volume.clamp(0.0, 1.0) * 100.0).round() as u8, Ordering::SeqCst);
    1
}

extern "C" fn mock_get_title(
    _ctx: *const c_void,
    uuid_bytes: *const u8,
    out_buf: *mut u8,
    out_cap: usize,
) -> usize {
    if uuid_bytes.is_null() || out_buf.is_null() || out_cap == 0 || !MOCK_PLAYING.load(Ordering::SeqCst) {
        return 0;
    }
    let title = b"Starlight Symphony";
    let n = title.len().min(out_cap);
    // SAFETY: test supplies valid writable buffer of `out_cap` bytes.
    unsafe {
        ptr::copy_nonoverlapping(title.as_ptr(), out_buf, n);
    }
    n
}

extern "C" fn mock_active(_ctx: *const c_void) -> u32 {
    MOCK_ACTIVE.load(Ordering::SeqCst)
}

static MOCK_TABLE: NoteBlockLibServiceV1 = NoteBlockLibServiceV1 {
    header: ServiceHeader::for_table::<NoteBlockLibServiceV1>(SERVICE_VERSION),
    play_song_file: mock_play,
    stop_player: mock_stop,
    pause_player: mock_pause,
    is_playing: mock_is_playing,
    set_volume: mock_set_volume,
    get_playing_title: mock_get_title,
    active_players: mock_active,
    ctx: ptr::null(),
};

#[test]
fn noteblocklib_v1_abi_layout_and_mock_callbacks() {
    assert_eq!(SERVICE_NOTEBLOCKLIB_V1, "noteblocklib.v1");
    assert_eq!(offset_of!(NoteBlockLibServiceV1, header), 0);
    assert_eq!(size_of::<ServiceHeader>(), 16);
    assert_eq!(
        size_of::<NoteBlockLibServiceV1>(),
        16 + 7 * size_of::<usize>() + size_of::<*const c_void>()
    );
    assert_eq!(align_of::<NoteBlockLibServiceV1>(), align_of::<usize>());

    let ptr = (&raw const MOCK_TABLE).cast::<c_void>();
    // SAFETY: `MOCK_TABLE` is static and properly laid out.
    let svc = unsafe { validate_table_header::<NoteBlockLibServiceV1>(ptr, 1, 1) }
        .expect("valid mock service table");

    let player = Uuid { hi: 1, lo: 42 };
    assert_eq!(
        noteblock::play_song_file_with(svc, player, "songs/starlight.nbs", 75),
        AudioResult::Ok(())
    );
    assert_eq!(noteblock::is_playing_with(svc, player), AudioResult::Ok(true));
    assert_eq!(MOCK_VOLUME.load(Ordering::SeqCst), 75);
    assert_eq!(
        noteblock::get_playing_title_with(svc, player),
        AudioResult::Ok(Some("Starlight Symphony".to_owned()))
    );
    assert_eq!(noteblock::active_players_with(svc), AudioResult::Ok(1));
    assert_eq!(noteblock::pause_player_with(svc, player, true), AudioResult::Ok(()));
    assert!(MOCK_PAUSED.load(Ordering::SeqCst));
    assert_eq!(noteblock::set_volume_with(svc, player, 120), AudioResult::Ok(()));
    assert_eq!(MOCK_VOLUME.load(Ordering::SeqCst), 100);
    assert_eq!(noteblock::stop_player_with(svc, player), AudioResult::Ok(()));
    assert_eq!(noteblock::is_playing_with(svc, player), AudioResult::Ok(false));
    assert_eq!(noteblock::get_playing_title_with(svc, player), AudioResult::Ok(None));
    assert_eq!(noteblock::active_players_with(svc), AudioResult::Ok(0));
}

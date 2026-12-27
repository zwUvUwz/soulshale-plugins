//! Interactive Music Player Chest GUI (`abi_support::menu::OpenMenuTracker`).
//!
//! Layout (9x6 = 54 slots):
//! - Rows 0..=4 (slots 0..=44): paginated song library (45 songs per page).
//!   - Left-click: play song
//!   - Right-click (or Shift-click): toggle favorite
//! - Row 5 (control bar, slots 45..=53):
//!   - 45: Previous page
//!   - 46: Volume -10%
//!   - 47: Previous song
//!   - 48: Play / Pause / Now Playing indicator
//!   - 49: Stop music
//!   - 50: Next song
//!   - 51: Volume +10%
//!   - 52: Favorites filter / Shuffle / Repeat cycle (or dedicated buttons)
//!   - 53: Next page
//!
//! Wait: we also expose dedicated Shuffle, Repeat, and Favorites toggles via a clean 2nd row
//! options bar or inside the 9x6 bottom row:
//! - 36..=44: Settings strip? Better: keep 36 song slots (rows 0..=3) so row 4 has toggles and
//!   row 5 has transport controls + pagination!
//!
//! Final crisp 9x6 layout:
//! - Slots 0..=35 (4 rows, 36 songs/page): Song discs (glowing if currently playing, ★ if favorite)
//! - Row 4 (slots 36..=44): Options & Modes strip
//!   - 36: Previous Page
//!   - 38: Shuffle toggle
//!   - 39: Repeat / Loop toggle
//!   - 40: Favorites filter toggle (All Songs / Favorites)
//!   - 41: Auto-play on join toggle
//!   - 42: Random song
//!   - 44: Next Page
//! - Row 5 (slots 45..=53): Transport & Volume bar
//!   - 45: Volume -10%
//!   - 47: Previous track
//!   - 48: Now Playing / Play-Pause toggle
//!   - 49: Stop
//!   - 50: Next track
//!   - 51: Volume +10%
//!   - 53: Close

use std::collections::HashMap;
use std::sync::Arc;

use soulshale_plugin::abi::events::menu_flag;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{
    Concurrent, ItemMeta, ItemStack, Load, LockedSlots, Menu, Player, Uuid, event, raw,
};

use crate::config::LoadedBundle;
use crate::noteblock::{self, AudioResult};
use crate::runtime::RuntimeState;
use crate::songs::SongEntry;
use crate::text::to_text;

/// Number of song slots per GUI page (rows 0..=3).
pub const SONGS_PER_PAGE: usize = 36;

/// Menu type identifier for the 9x6 music player chest GUI.
pub const MENU_TYPE: &str = "minecraft:generic_9x6";

/// Vanilla music discs cycled for song icons when `songItems` is empty.
const DEFAULT_DISCS: &[&str] = &[
    "minecraft:music_disc_13",
    "minecraft:music_disc_cat",
    "minecraft:music_disc_blocks",
    "minecraft:music_disc_chirp",
    "minecraft:music_disc_far",
    "minecraft:music_disc_mall",
    "minecraft:music_disc_mellohi",
    "minecraft:music_disc_stal",
    "minecraft:music_disc_strad",
    "minecraft:music_disc_ward",
    "minecraft:music_disc_11",
    "minecraft:music_disc_wait",
    "minecraft:music_disc_pigstep",
    "minecraft:music_disc_otherside",
    "minecraft:music_disc_5",
    "minecraft:music_disc_relic",
];

/// Clickable actions bound to slots inside the JukeBox chest GUI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SlotAction {
    /// Play a song or (on right-click) toggle favorite.
    Song(String),
    /// Go to the specified 0-based page.
    Page(usize),
    /// Toggle shuffle mode.
    ToggleShuffle,
    /// Toggle repeat/loop mode.
    ToggleRepeat,
    /// Toggle between all songs and favorites-only view.
    ToggleFavoritesFilter,
    /// Toggle auto-play on join preference.
    ToggleJoinMusic,
    /// Play a random song.
    PlayRandom,
    /// Pause or resume playback.
    TogglePause,
    /// Stop playback.
    Stop,
    /// Play previous song.
    PrevTrack,
    /// Play next song.
    NextTrack,
    /// Adjust volume by delta (e.g. `-10` or `+10`).
    AdjustVolume(i16),
    /// Close the GUI.
    Close,
}

/// Per-player open GUI session state tracked in `OpenMenuTracker`.
#[derive(Clone, Debug)]
pub struct JukeBoxMenuSession {
    /// Current 0-based page index.
    pub page: usize,
    /// Whether the GUI is currently filtered to favorite songs only.
    pub favorites_only: bool,
    /// Slot -> action bindings for the currently rendered page.
    pub slot_actions: HashMap<u32, SlotAction>,
}

/// Pure pagination helper returning `(clamped_page, total_pages, offset)`.
#[must_use]
pub fn paginate(total_items: usize, page: usize, per_page: usize) -> (usize, usize, usize) {
    let per = per_page.max(1);
    let total_pages = total_items.div_ceil(per).max(1);
    let clamped = page.min(total_pages - 1);
    (clamped, total_pages, clamped * per)
}

/// Opens (or refreshes) the interactive 9x6 JukeBox Music Player GUI for `viewer`.
pub fn open_music_gui(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    viewer: Uuid,
    page: usize,
    favorites_only: bool,
) -> Result<()> {
    let bundle = state.bundle();
    let prefs = state.get_prefs(viewer);
    let playback = state.playback_of(viewer);
    let is_admin_item = raw::commands::has_permission(viewer, "music.adminItem").unwrap_or(false)
        || raw::commands::has_permission(viewer, "music.admin").unwrap_or(false);
    let nbl_available = noteblock::is_available();

    let all_songs = state.songs();
    let filtered: Vec<&SongEntry> = if favorites_only {
        all_songs
            .iter()
            .filter(|s| prefs.is_favorite(&s.key))
            .collect()
    } else {
        all_songs.iter().collect()
    };

    let (clamped, total_pages, offset) = paginate(filtered.len(), page, SONGS_PER_PAGE);
    let slice = &filtered[offset..(offset + SONGS_PER_PAGE).min(filtered.len())];

    let base_title = bundle.messages.get("INV_NAME", "§d§lJukebox !");
    let mode_tag = if favorites_only { " §4[★]" } else { "" };
    let title = format!("{base_title}{mode_tag} §7({}/{})", clamped + 1, total_pages);

    let mut menu = Menu::chest(6, to_text(&title));
    let mut slot_actions = HashMap::new();

    // Slots 0..=35: Song discs
    if slice.is_empty() {
        let msg = if favorites_only {
            "§cNo favorite songs yet."
        } else {
            "§cNo .nbs songs found in songs/."
        };
        if let Some(item) = make_item(
            "minecraft:barrier",
            msg,
            &[
                "§7Place .nbs files inside §fplugins/JukeBox/songs/".to_owned(),
                "§7Then run §e/music reload".to_owned(),
            ],
            false,
        ) {
            menu = menu.set(13, item);
        }
    } else {
        for (idx, song) in slice.iter().enumerate() {
            let slot = idx as u32;
            let is_playing_this = playback.current_key.as_deref() == Some(song.key.as_str());
            let is_fav = prefs.is_favorite(&song.key);
            let mat = pick_song_material(&bundle, song.index - 1);
            let raw_name = bundle.config.format_item_name(
                &song.index.to_string(),
                &song.title,
                song.author.as_deref(),
                is_admin_item,
            );
            let prefix = match (is_playing_this, is_fav) {
                (true, true) => "§a▶ §6★ §f",
                (true, false) => "§a▶ §f",
                (false, true) => "§6★ §e",
                (false, false) => "§b",
            };
            let mut lore = Vec::new();
            if let Some(ref author) = song.author {
                lore.push(format!("§7Author: §f{author}"));
            }
            if let Some(ref desc) = song.description {
                let formatted = bundle
                    .config
                    .description_format_without_author
                    .replace("{DESCRIPTION}", desc)
                    .replace("{NAME}", &song.title)
                    .replace("{ID}", &song.index.to_string());
                lore.push(formatted);
            }
            if song.length_ticks > 0 {
                lore.push(format!("§7Duration: §f{}", song.duration_display()));
            }
            if is_playing_this {
                lore.push(if playback.paused {
                    "§eStatus: Paused".to_owned()
                } else {
                    "§aStatus: Playing".to_owned()
                });
            }
            lore.push("§eLeft-click: §7Play".to_owned());
            lore.push(if is_fav {
                "§eRight-click: §cRemove favorite".to_owned()
            } else {
                "§eRight-click: §6Add favorite".to_owned()
            });

            if let Some(item) = make_item(mat, &format!("{prefix}{raw_name}"), &lore, is_playing_this)
            {
                menu = menu.set(slot, item);
                slot_actions.insert(slot, SlotAction::Song(song.key.clone()));
            }
        }
    }

    // Subtle glass divider for empty option slots in row 4
    if let Some(filler) = make_item("minecraft:gray_stained_glass_pane", " ", &[], false) {
        for slot in [37u32, 43, 46, 52] {
            if let Ok(copy) = filler.try_clone() {
                menu = menu.set(slot, copy);
            }
        }
    }

    // Row 4: Pagination + mode toggles
    if clamped > 0 {
        let label = bundle.messages.get("LATER_PAGE", "§bPrevious page");
        if let Some(item) = make_item("minecraft:arrow", label, &[], false) {
            menu = menu.set(36, item);
            slot_actions.insert(36, SlotAction::Page(clamped - 1));
        }
    }
    let shuffle_label = format!(
        "§eShuffle: {}",
        if prefs.shuffle { "§aON" } else { "§cOFF" }
    );
    if let Some(item) = make_item(
        if prefs.shuffle {
            "minecraft:lime_dye"
        } else {
            "minecraft:gray_dye"
        },
        &shuffle_label,
        &["§7Click to toggle shuffle mode.".to_owned()],
        prefs.shuffle,
    ) {
        menu = menu.set(38, item);
        slot_actions.insert(38, SlotAction::ToggleShuffle);
    }
    let repeat_label = format!(
        "§eRepeat/Loop: {}",
        if prefs.repeat { "§aON" } else { "§cOFF" }
    );
    if let Some(item) = make_item(
        if prefs.repeat {
            "minecraft:cyan_dye"
        } else {
            "minecraft:gray_dye"
        },
        &repeat_label,
        &["§7Click to toggle repeat mode.".to_owned()],
        prefs.repeat,
    ) {
        menu = menu.set(39, item);
        slot_actions.insert(39, SlotAction::ToggleRepeat);
    }
    let fav_label = if favorites_only {
        format!("{} §7(Showing Favorites)", bundle.messages.get("FAVORITES", "§4Favorites"))
    } else {
        format!("{} §7(Showing All)", bundle.messages.get("PLAYLIST", "§5Playlist"))
    };
    if let Some(item) = make_item(
        if favorites_only {
            "minecraft:nether_star"
        } else {
            "minecraft:book"
        },
        &fav_label,
        &[
            format!("§7Favorites saved: §f{}", prefs.favorites.len()),
            "§eClick to switch All / Favorites.".to_owned(),
        ],
        favorites_only,
    ) {
        menu = menu.set(40, item);
        slot_actions.insert(40, SlotAction::ToggleFavoritesFilter);
    }
    let join_label = format!(
        "§eJoin Music: {}",
        if prefs.join { "§aON" } else { "§cOFF" }
    );
    if let Some(item) = make_item(
        if prefs.join {
            "minecraft:emerald"
        } else {
            "minecraft:coal"
        },
        &join_label,
        &["§7Click to toggle music on join.".to_owned()],
        prefs.join,
    ) {
        menu = menu.set(41, item);
        slot_actions.insert(41, SlotAction::ToggleJoinMusic);
    }
    let random_label = bundle.messages.get("RANDOM_MUSIC", "§3Random music");
    if let Some(item) = make_item(
        "minecraft:ender_pearl",
        random_label,
        &["§7Click to play a random track.".to_owned()],
        false,
    ) {
        menu = menu.set(42, item);
        slot_actions.insert(42, SlotAction::PlayRandom);
    }
    if clamped + 1 < total_pages {
        let label = bundle.messages.get("NEXT_PAGE", "§bNext page");
        if let Some(item) = make_item("minecraft:arrow", label, &[], false) {
            menu = menu.set(44, item);
            slot_actions.insert(44, SlotAction::Page(clamped + 1));
        }
    }

    // Row 5: Transport & Volume controls
    let vol_prefix = bundle.messages.get("VOLUME", "§9Music volume : §b");
    if let Some(item) = make_item(
        "minecraft:orange_concrete",
        &format!("§cVolume -10% §7({}%)", prefs.volume),
        &[format!("{vol_prefix}{}%", prefs.volume)],
        false,
    ) {
        menu = menu.set(45, item);
        slot_actions.insert(45, SlotAction::AdjustVolume(-10));
    }
    if let Some(item) = make_item(
        "minecraft:spectral_arrow",
        "§ePrevious track",
        &["§7Click to play previous song.".to_owned()],
        false,
    ) {
        menu = menu.set(47, item);
        slot_actions.insert(47, SlotAction::PrevTrack);
    }
    let now_title = playback
        .current_title
        .as_deref()
        .unwrap_or_else(|| bundle.messages.get("NONE", "§cnone"));
    let mut now_lore = vec![
        format!("§7Now playing: §f{now_title}"),
        format!("§7Volume: §b{}%", prefs.volume),
        format!(
            "§7State: {}",
            if playback.current_key.is_none() {
                "§7Stopped"
            } else if playback.paused {
                "§ePaused"
            } else {
                "§aPlaying"
            }
        ),
        "§eClick to pause/resume.".to_owned(),
    ];
    if !nbl_available {
        now_lore.push("§cNoteBlockLib audio engine offline.".to_owned());
    }
    if let Some(item) = make_item(
        "minecraft:jukebox",
        bundle.messages.get("TOGGLE_PLAYING", "§6Pause/play"),
        &now_lore,
        playback.current_key.is_some() && !playback.paused,
    ) {
        menu = menu.set(48, item);
        slot_actions.insert(48, SlotAction::TogglePause);
    }
    if let Some(item) = make_item(
        "minecraft:red_concrete",
        bundle.messages.get("STOP", "§cStop the music"),
        &["§7Click to stop playback.".to_owned()],
        false,
    ) {
        menu = menu.set(49, item);
        slot_actions.insert(49, SlotAction::Stop);
    }
    if let Some(item) = make_item(
        "minecraft:arrow",
        bundle.messages.get("NEXT_ITEM", "§eNext song"),
        &["§7Click to play next song.".to_owned()],
        false,
    ) {
        menu = menu.set(50, item);
        slot_actions.insert(50, SlotAction::NextTrack);
    }
    if let Some(item) = make_item(
        "minecraft:lime_concrete",
        &format!("§aVolume +10% §7({}%)", prefs.volume),
        &[format!("{vol_prefix}{}%", prefs.volume)],
        false,
    ) {
        menu = menu.set(51, item);
        slot_actions.insert(51, SlotAction::AdjustVolume(10));
    }
    if let Some(item) = make_item("minecraft:barrier", "§cClose", &[], false) {
        menu = menu.set(53, item);
        slot_actions.insert(53, SlotAction::Close);
    }

    let container_id = ctx.player(viewer).open(&menu)?;
    state.sessions.open(
        viewer,
        container_id,
        "jukeboxui_main",
        MENU_TYPE,
        JukeBoxMenuSession {
            page: clamped,
            favorites_only,
            slot_actions,
        },
    );
    Ok(())
}

/// Registers inventory click/close and player quit event handlers.
pub fn register_events(load: &mut Load<crate::JukeBoxUi, Concurrent>) -> Result<()> {
    load.on::<event::InventoryClick>().handle(|plugin, ctx, e| {
        if e.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        let player = e.player();
        if !plugin.state.sessions.matches_menu_type(player, MENU_TYPE) {
            return Ok(());
        }
        LockedSlots::top(54).guard_click(e);

        let slot = e.slot();
        if !(0..54).contains(&slot) {
            return Ok(());
        }
        let slot_u = slot as u32;
        let is_right_click = e.button() == 1;

        let Some((action, page, fav_only)) = plugin
            .state
            .sessions
            .with_session(player, |s| {
                s.data
                    .slot_actions
                    .get(&slot_u)
                    .cloned()
                    .map(|a| (a, s.data.page, s.data.favorites_only))
            })
            .flatten()
        else {
            return Ok(());
        };

        handle_slot_action(&plugin.state, ctx, player, action, page, fav_only, is_right_click);
        Ok(())
    })?;

    load.on::<event::InventoryDrag>().handle(|plugin, _ctx, e| {
        if e.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        if plugin
            .state
            .sessions
            .matches_menu_type(e.player(), e.menu_type())
        {
            LockedSlots::top(54).guard_drag(e);
        }
        Ok(())
    })?;

    load.on::<event::InventoryClose>()
        .skip_own()
        .handle(|plugin, _ctx, e| {
        let player = e.player();
        let _ = plugin.state.sessions.close_if_container(player, e.container());
        Ok(())
    })?;

    load.on::<event::PlayerLeave>().handle(|plugin, _ctx, e| {
        let player = e.player();
        let _ = plugin.state.sessions.close(player);
        let _ = plugin.state.stop_song(player);
        Ok(())
    })?;

    load.on::<event::PlayerJoin>().handle(|plugin, _ctx, e| {
        let bundle = plugin.state.bundle();
        let player = e.player();
        let prefs = plugin.state.get_prefs(player);
        if bundle.config.force_join_music || prefs.join || bundle.config.radio_on_join {
            if bundle.config.reload_on_join
                && let Some(ref key) = prefs.song
                && let Some(song) = plugin.state.songs().iter().find(|s| s.key == *key).cloned()
            {
                let _ = plugin.state.play_song(player, &song);
            } else {
                let _ = plugin.state.play_random(player);
            }
        }
        Ok(())
    })?;

    Ok(())
}

fn handle_slot_action(
    state: &Arc<RuntimeState>,
    _ctx: &Ctx<'_>,
    player: Uuid,
    action: SlotAction,
    page: usize,
    fav_only: bool,
    is_right_click: bool,
) {
    let p = Player::new(player);
    match action {
        SlotAction::Song(key) => {
            if is_right_click {
                let added = state.update_prefs(player, |prefs| prefs.toggle_favorite(&key));
                let msg = if added {
                    format!("§6★ Added to favorites: §f{key}")
                } else {
                    format!("§7Removed from favorites: §f{key}")
                };
                let _ = p.send(to_text(&msg));
            } else {
                let all = state.songs();
                if let Some(song) = all.iter().find(|s| s.key == key) {
                    notify_play_result(&p, &state.bundle(), song, state.play_song(player, song));
                }
            }
            let st = Arc::clone(state);
            abi_support::menu::defer_on_player(player, move |pctx| {
                let _ = open_music_gui(&st, pctx, player, page, fav_only);
                Ok(())
            });
        }
        SlotAction::Page(target_page) => {
            let st = Arc::clone(state);
            abi_support::menu::defer_on_player(player, move |pctx| {
                let _ = open_music_gui(&st, pctx, player, target_page, fav_only);
                Ok(())
            });
        }
        SlotAction::ToggleShuffle => {
            let next = state.update_prefs(player, |prefs| {
                prefs.shuffle = !prefs.shuffle;
                prefs.shuffle
            });
            let _ = p.send(to_text(&format!(
                "§eShuffle mode: {}",
                if next { "§aEnabled" } else { "§cDisabled" }
            )));
            let st = Arc::clone(state);
            abi_support::menu::defer_on_player(player, move |pctx| {
                let _ = open_music_gui(&st, pctx, player, page, fav_only);
                Ok(())
            });
        }
        SlotAction::ToggleRepeat => {
            let next = state.update_prefs(player, |prefs| {
                prefs.repeat = !prefs.repeat;
                prefs.repeat
            });
            let _ = p.send(to_text(&format!(
                "§eRepeat/Loop mode: {}",
                if next { "§aEnabled" } else { "§cDisabled" }
            )));
            let st = Arc::clone(state);
            abi_support::menu::defer_on_player(player, move |pctx| {
                let _ = open_music_gui(&st, pctx, player, page, fav_only);
                Ok(())
            });
        }
        SlotAction::ToggleFavoritesFilter => {
            let st = Arc::clone(state);
            abi_support::menu::defer_on_player(player, move |pctx| {
                let _ = open_music_gui(&st, pctx, player, 0, !fav_only);
                Ok(())
            });
        }
        SlotAction::ToggleJoinMusic => {
            let next = state.update_prefs(player, |prefs| {
                prefs.join = !prefs.join;
                prefs.join
            });
            let _ = p.send(to_text(&format!(
                "§eMusic on join: {}",
                if next { "§aEnabled" } else { "§cDisabled" }
            )));
            let st = Arc::clone(state);
            abi_support::menu::defer_on_player(player, move |pctx| {
                let _ = open_music_gui(&st, pctx, player, page, fav_only);
                Ok(())
            });
        }
        SlotAction::PlayRandom => {
            if let Some((song, res)) = state.play_random(player) {
                notify_play_result(&p, &state.bundle(), &song, res);
            } else {
                let _ = p.send(to_text("§cNo songs available."));
            }
            let st = Arc::clone(state);
            abi_support::menu::defer_on_player(player, move |pctx| {
                let _ = open_music_gui(&st, pctx, player, page, fav_only);
                Ok(())
            });
        }
        SlotAction::TogglePause => {
            let (paused, res) = state.toggle_pause(player);
            match res {
                AudioResult::Ok(()) => {
                    let msg = if paused {
                        "§eMusic paused."
                    } else {
                        "§aMusic resumed."
                    };
                    let _ = p.send(to_text(msg));
                }
                AudioResult::Unavailable => {
                    let _ = p.send(to_text("§cNoteBlockLib audio service is not available."));
                }
                AudioResult::Failed(code) => {
                    let _ = p.send(to_text(&format!("§cPause/resume failed (status {code}).")));
                }
            }
            let st = Arc::clone(state);
            abi_support::menu::defer_on_player(player, move |pctx| {
                let _ = open_music_gui(&st, pctx, player, page, fav_only);
                Ok(())
            });
        }
        SlotAction::Stop => {
            let _ = state.stop_song(player);
            let stopped = state.bundle().messages.get("MUSIC_STOPPED", "§aMusic stopped.").to_owned();
            let _ = p.send(to_text(&stopped));
            let st = Arc::clone(state);
            abi_support::menu::defer_on_player(player, move |pctx| {
                let _ = open_music_gui(&st, pctx, player, page, fav_only);
                Ok(())
            });
        }
        SlotAction::PrevTrack => {
            if let Some((song, res)) = state.play_prev(player, fav_only) {
                notify_play_result(&p, &state.bundle(), &song, res);
            } else {
                let _ = p.send(to_text("§cNo songs available."));
            }
            let st = Arc::clone(state);
            abi_support::menu::defer_on_player(player, move |pctx| {
                let _ = open_music_gui(&st, pctx, player, page, fav_only);
                Ok(())
            });
        }
        SlotAction::NextTrack => {
            if let Some((song, res)) = state.play_next(player, fav_only) {
                notify_play_result(&p, &state.bundle(), &song, res);
            } else {
                let _ = p.send(to_text("§cNo songs available."));
            }
            let st = Arc::clone(state);
            abi_support::menu::defer_on_player(player, move |pctx| {
                let _ = open_music_gui(&st, pctx, player, page, fav_only);
                Ok(())
            });
        }
        SlotAction::AdjustVolume(delta) => {
            let (vol, _) = state.adjust_volume(player, delta);
            let _ = p.send(to_text(&format!("§9Music volume : §b{vol}%")));
            let st = Arc::clone(state);
            abi_support::menu::defer_on_player(player, move |pctx| {
                let _ = open_music_gui(&st, pctx, player, page, fav_only);
                Ok(())
            });
        }
        SlotAction::Close => {
            let _ = state.sessions.close(player);
            abi_support::menu::defer_close_menu(player);
        }
    }
}

fn notify_play_result(p: &Player, bundle: &LoadedBundle, song: &SongEntry, res: AudioResult<()>) {
    if !bundle.config.send_messages {
        return;
    }
    match res {
        AudioResult::Ok(()) => {
            let display = bundle.config.format_song_name(
                &song.index.to_string(),
                &song.title,
                song.author.as_deref(),
            );
            let prefix = bundle.messages.get("MUSIC_PLAYING", "§aMusic while playing:");
            let _ = p.send(to_text(&format!("{prefix} §b{display}")));
        }
        AudioResult::Unavailable => {
            let _ = p.send(to_text(
                "§cNoteBlockLib audio service (noteblocklib.v1) is not loaded.",
            ));
        }
        AudioResult::Failed(code) => {
            let _ = p.send(to_text(&format!(
                "§cFailed to play {} (status {code}).",
                song.title
            )));
        }
    }
}

fn pick_song_material(bundle: &LoadedBundle, index: usize) -> &str {
    if !bundle.config.song_items.is_empty() {
        let raw = &bundle.config.song_items[index % bundle.config.song_items.len()];
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return trimmed;
        }
    }
    DEFAULT_DISCS[index % DEFAULT_DISCS.len()]
}

fn make_item(item_id: &str, display: &str, lore: &[String], glow: bool) -> Option<ItemStack> {
    let normalized = if item_id.contains(':') {
        item_id.to_ascii_lowercase()
    } else {
        format!("minecraft:{}", item_id.to_ascii_lowercase())
    };
    let stack = ItemStack::of(&normalized, 1)
        .or_else(|_| ItemStack::of("minecraft:music_disc_cat", 1))
        .or_else(|_| ItemStack::of("minecraft:paper", 1))
        .ok()?;
    let mut meta = ItemMeta::new();
    if !display.is_empty() {
        meta = meta.name(to_text(display));
    }
    if !lore.is_empty() {
        let lines: Vec<_> = lore.iter().map(|l| to_text(l)).collect();
        meta = meta.lore(lines);
    }
    if glow {
        meta = meta.glint(true);
    }
    for (k, v) in meta.components() {
        let _ = stack.set_component(&k, &v);
    }
    Some(stack)
}

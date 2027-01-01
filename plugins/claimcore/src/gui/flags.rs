//! Flag GUI Studio: 9 top-row tabs (All, Protection, Combat, Mobs&Pets, Farming&Nieko, Movement,
//! Presets, Search, Scope Switcher), tristate cycling, Shift-reset, param editor, and 6 presets.

use std::collections::HashMap;
use std::sync::Arc;

use abi_support::menu::defer_on_player;
use soulshale_plugin::prelude::*;

use crate::flags::{self, FlagCategory, FlagParamKind, FlagScope};
use crate::gui::{GuiManager, Screen, s_open};
use crate::model::ClaimType;
use crate::state::{ChatPrompt, ClaimCoreState};
use crate::tools::build_gui_item;
use crate::PERM_ADMIN;

impl GuiManager {
    #[allow(clippy::too_many_arguments)]
    pub fn open_flags(
        &self,
        st: &ClaimCoreState,
        ctx: &Ctx<'_>,
        player: Uuid,
        scope: FlagScope,
        category: Option<FlagCategory>,
        search: Option<String>,
        page: usize,
    ) -> Result<()> {
        self.open_flags_inner(st, ctx, player, scope, category, search, page, false)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn open_flags_inner(
        &self,
        st: &ClaimCoreState,
        ctx: &Ctx<'_>,
        player: Uuid,
        scope: FlagScope,
        category: Option<FlagCategory>,
        search: Option<String>,
        page: usize,
        show_presets: bool,
    ) -> Result<()> {
        let cfg = st.config.read().clone();
        let g = cfg.integrations.nieko_glyphs_enabled;
        let lang = cfg.general.language.as_str();
        let idx = st.index();

        let mut menu = Menu::chest(
            6,
            Text::legacy(&st.tr("gui.flags_title", &[("scope", &scope.label())])),
        );
        let tab = |m: &mut Menu, slot: u32, mat: &str, name: &str, active: bool| {
            if let Some(it) = build_gui_item(mat, name, &[], active, g) {
                let taken = std::mem::replace(m, Menu::chest(6, Text::plain("")));
                *m = taken.set(slot, it);
            }
        };
        tab(&mut menu, 0, "minecraft:nether_star", "&fAll Flags", !show_presets && category.is_none());
        tab(&mut menu, 1, "minecraft:bricks", "&eProtection", !show_presets && category == Some(FlagCategory::Protection));
        tab(&mut menu, 2, "minecraft:diamond_sword", "&cPvP & Combat", !show_presets && category == Some(FlagCategory::Combat));
        tab(&mut menu, 3, "minecraft:bone", "&6Mobs & Pets", !show_presets && category == Some(FlagCategory::MobsPets));
        tab(&mut menu, 4, "minecraft:wheat", "&aFarming & Nieko", !show_presets && category == Some(FlagCategory::FarmingNieko));
        tab(&mut menu, 5, "minecraft:ender_pearl", "&bMovement & Msg", !show_presets && category == Some(FlagCategory::Movement));
        tab(&mut menu, 6, "minecraft:book", "&d1-Click Presets", show_presets);
        tab(&mut menu, 7, "minecraft:spyglass", "&eSearch Flags", search.is_some());
        tab(&mut menu, 8, "minecraft:comparator", &format!("&6Scope: {}", scope.label()), false);

        let mut slot_flags = HashMap::new();
        let mut slot_presets = HashMap::new();

        if show_presets {
            for (i, preset) in cfg.flags.custom_presets.iter().enumerate() {
                let slot = 19 + (i as u32);
                if slot >= 45 { break; }
                let label = if lang == "en" { &preset.label_en } else { &preset.label_vi };
                let mut lore: Vec<String> = preset.flags.iter().take(6).map(|(k, v)| format!("&7{k}: &f{v}")).collect();
                lore.push("&aClick to apply preset".into());
                if let Some(it) = build_gui_item(&preset.icon, &format!("&6{label}"), &lore, false, g) {
                    menu = menu.set(slot, it);
                    slot_presets.insert(slot, preset.id.clone());
                }
            }
        } else {
            let mut list: Vec<_> = flags::defs::flags_in_category(category);
            if let Some(ref q) = search {
                let ql = q.to_ascii_lowercase();
                list.retain(|d| {
                    d.id.contains(&ql)
                        || d.name_vi.to_ascii_lowercase().contains(&ql)
                        || d.desc_en.to_ascii_lowercase().contains(&ql)
                });
            }
            let per_page = 36usize;
            let total_pages = list.len().div_ceil(per_page).max(1);
            let cur = page.min(total_pages - 1);

            for (i, def) in list.iter().skip(cur * per_page).take(per_page).enumerate() {
                let slot = 9 + (i as u32);
                let local_val = get_local_flag(&idx, &scope, def.id);
                let (eff_val, eff_src) = match &scope {
                    FlagScope::Claim(cid) => {
                        let cl = idx.claims.get(cid).map(Arc::as_ref);
                        let w = cl.map_or("world", |c| c.world.as_str());
                        let res = flags::resolve_flag(&idx, cl, w, def.id);
                        (res.value, res.source.as_str())
                    }
                    _ => (
                        local_val.clone().unwrap_or_else(|| def.default_value.to_owned()),
                        if local_val.is_some() { "local" } else { "default" },
                    ),
                };
                let color_pfx = match local_val.as_deref().and_then(flags::parse_bool_str) {
                    Some(true) => "&a",
                    Some(false) => "&c",
                    None if local_val.is_some() => "&e",
                    None => "&7",
                };
                let admin_tag = if cfg.flags.admin_only_flags.iter().any(|x| x == def.id) {
                    " &c[Admin]"
                } else {
                    ""
                };
                let label = if lang == "en" { def.desc_en } else { def.name_vi };
                let lore = vec![
                    format!("&7ID: &f{}{admin_tag}", def.id),
                    format!("&7Local: &e{}", local_val.as_deref().unwrap_or("INHERIT")),
                    format!("&7Effective: &b{eff_val} &8({eff_src})"),
                    if def.param_kind == FlagParamKind::Bool {
                        "&aClick: cycle | Shift: reset".into()
                    } else {
                        "&eClick: edit in chat | Shift: reset".into()
                    },
                ];
                if let Some(it) = build_gui_item(def.icon, &format!("{color_pfx}{label}"), &lore, local_val.is_some(), g) {
                    menu = menu.set(slot, it);
                    slot_flags.insert(slot, def.id.to_owned());
                }
            }
            if cur > 0
                && let Some(prev) = build_gui_item("minecraft:arrow", "&ePrev", &[], false, g)
            {
                menu = menu.set(48, prev);
            }
            if cur + 1 < total_pages
                && let Some(next) = build_gui_item("minecraft:arrow", "&eNext", &[], false, g)
            {
                menu = menu.set(50, next);
            }
        }
        if let Some(back) = build_gui_item("minecraft:oak_door", "&eBack", &[], false, g) {
            menu = menu.set(49, back);
        }
        self.open_menu(
            ctx,
            player,
            &menu,
            "flags",
            6,
            Screen::Flags {
                scope,
                category,
                search,
                page,
                show_presets,
                slot_flags,
                slot_presets,
            },
        )
    }
}

#[allow(clippy::too_many_arguments)]
pub fn handle_click(
    gui: &GuiManager,
    st: &Arc<ClaimCoreState>,
    player: Uuid,
    scope: FlagScope,
    category: Option<FlagCategory>,
    search: Option<String>,
    page: usize,
    show_presets: bool,
    slot_flags: &HashMap<u32, String>,
    slot_presets: &HashMap<u32, String>,
    su: u32,
    right: bool,
    shift: bool,
) {
    let s = Arc::clone(st);
    match su {
        0 => defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_flags_inner(&s, c, player, scope, None, None, 0, false)); Ok(()) }),
        1 => defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_flags_inner(&s, c, player, scope, Some(FlagCategory::Protection), None, 0, false)); Ok(()) }),
        2 => defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_flags_inner(&s, c, player, scope, Some(FlagCategory::Combat), None, 0, false)); Ok(()) }),
        3 => defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_flags_inner(&s, c, player, scope, Some(FlagCategory::MobsPets), None, 0, false)); Ok(()) }),
        4 => defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_flags_inner(&s, c, player, scope, Some(FlagCategory::FarmingNieko), None, 0, false)); Ok(()) }),
        5 => defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_flags_inner(&s, c, player, scope, Some(FlagCategory::Movement), None, 0, false)); Ok(()) }),
        6 => defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_flags_inner(&s, c, player, scope, None, None, 0, true)); Ok(()) }),
        7 => gui.prompt_chat(st, player, ChatPrompt::FlagSearch { scope }, &st.tr_raw("flags.prompt_search")),
        8 => {
            if !Player::new(player).has_permission(PERM_ADMIN).unwrap_or(false) {
                let _ = Player::new(player).send(Text::mini(&st.tr_raw("common.no_permission")));
                return;
            }
            let next_scope = match scope {
                FlagScope::Claim(_) => FlagScope::ClaimTypeDefault(ClaimType::Basic),
                FlagScope::ClaimTypeDefault(ClaimType::Basic) => FlagScope::ClaimTypeDefault(ClaimType::Wilderness),
                FlagScope::ClaimTypeDefault(_) => FlagScope::Server,
                FlagScope::Server => FlagScope::World("Overworld".to_owned()),
                _ => FlagScope::Server,
            };
            defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_flags_inner(&s, c, player, next_scope, category, search, 0, false)); Ok(()) });
        }
        48 if page > 0 => defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_flags_inner(&s, c, player, scope, category, search, page - 1, false)); Ok(()) }),
        50 => defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_flags_inner(&s, c, player, scope, category, search, page + 1, false)); Ok(()) }),
        49 => defer_on_player(player, move |c| {
            let _ = s_open(&s, |g| match scope {
                FlagScope::Claim(cid) => g.open_claim_info(&s, c, player, cid),
                _ => g.open_hub(&s, c, player),
            });
            Ok(())
        }),
        _ => {
            if show_presets
                && let Some(pid) = slot_presets.get(&su)
                && let FlagScope::Claim(cid) = scope.clone()
                && let Some(preset) = st.config.read().flags.custom_presets.iter().find(|p| &p.id == pid).cloned()
            {
                let pu = ClaimCoreState::uuid_str(player);
                let pn = Player::new(player).name().unwrap_or_default();
                let is_admin = Player::new(player).has_permission(PERM_ADMIN).unwrap_or(false);
                let admin_only = st.config.read().flags.admin_only_flags.clone();
                let _ = st.mutate_claim(cid, Some(&pu), &pn, "preset", pid, |cl| {
                    for (k, v) in &preset.flags {
                        if is_admin || !admin_only.iter().any(|a| a == k) {
                            cl.flags.insert(k.clone(), v.clone());
                        }
                    }
                });
                let _ = Player::new(player).send(Text::mini(&st.tr("flags.preset_applied", &[("preset", &preset.id), ("id", &cid.to_string())])));
                defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_flags_inner(&s, c, player, scope, category, search, page, false)); Ok(()) });
            } else if let Some(fid) = slot_flags.get(&su) {
                let is_admin = Player::new(player).has_permission(PERM_ADMIN).unwrap_or(false);
                if !is_admin && st.config.read().flags.admin_only_flags.iter().any(|a| a == fid) {
                    let _ = Player::new(player).send(Text::mini(&st.tr("flags.admin_only", &[("flag", fid)])));
                    return;
                }
                let def = flags::defs::find_flag(fid);
                if shift {
                    apply_flag_value(st, player, &scope, fid, None);
                } else if right || def.is_some_and(|d| d.param_kind != FlagParamKind::Bool) {
                    gui.prompt_chat(st, player, ChatPrompt::FlagParam { scope, flag_id: fid.clone() }, &st.tr("flags.prompt_param", &[("flag", fid)]));
                    return;
                } else {
                    let idx = st.index();
                    let cur = get_local_flag(&idx, &scope, fid);
                    let next = flags::cycle_tristate(cur.as_deref());
                    apply_flag_value(st, player, &scope, fid, next);
                }
                defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_flags_inner(&s, c, player, scope, category, search, page, false)); Ok(()) });
            }
        }
    }
}

fn get_local_flag(idx: &crate::model::index::ClaimWorldIndex, scope: &FlagScope, flag_id: &str) -> Option<String> {
    match scope {
        FlagScope::Claim(cid) => idx.claims.get(cid).and_then(|c| c.flags.get(flag_id)).cloned(),
        FlagScope::Group(g) => idx.group_flags.get(g).and_then(|m| m.get(flag_id)).cloned(),
        FlagScope::ClaimTypeDefault(t) => idx.type_flags.get(t.as_str()).and_then(|m| m.get(flag_id)).cloned(),
        FlagScope::World(w) => idx.world_flags.get(&w.to_ascii_lowercase()).and_then(|m| m.get(flag_id)).cloned(),
        FlagScope::Server => idx.server_flags.get(flag_id).cloned(),
    }
}

pub fn apply_flag_value(st: &ClaimCoreState, player: Uuid, scope: &FlagScope, flag_id: &str, value: Option<&str>) {
    let pu = ClaimCoreState::uuid_str(player);
    let pn = Player::new(player).name().unwrap_or_default();
    match scope {
        FlagScope::Claim(cid) => {
            let fid = flag_id.to_owned();
            let val_s = value.map(str::to_owned);
            let _ = st.mutate_claim(*cid, Some(&pu), &pn, "flag", &format!("{fid}={}", value.unwrap_or("clear")), |cl| {
                if let Some(v) = val_s {
                    cl.flags.insert(fid, v);
                } else {
                    cl.flags.remove(&fid);
                }
            });
        }
        FlagScope::Group(g) => { let _ = st.storage.set_scoped_flag("group", g, flag_id, value); let _ = st.rebuild_index(); }
        FlagScope::ClaimTypeDefault(t) => { let _ = st.storage.set_scoped_flag("type", t.as_str(), flag_id, value); let _ = st.rebuild_index(); }
        FlagScope::World(w) => { let _ = st.storage.set_scoped_flag("world", w, flag_id, value); let _ = st.rebuild_index(); }
        FlagScope::Server => { let _ = st.storage.set_scoped_flag("server", "global", flag_id, value); let _ = st.rebuild_index(); }
    }
    let _ = Player::new(player).send(Text::mini(&st.tr(
        "flags.updated",
        &[("flag", flag_id), ("value", value.unwrap_or("INHERIT")), ("scope", &scope.label())],
    )));
}

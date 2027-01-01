//! Trust Manager & Default Auto-Trust Profile GUIs (`GPEasyGUI` + `qGPTrust` synthesis).

use std::collections::HashMap;
use std::sync::Arc;

use abi_support::menu::defer_on_player;
use soulshale_plugin::prelude::*;

use crate::gui::{GuiManager, Screen, s_open};
use crate::model::{ClaimId, TrustLevel};
use crate::state::{ChatPrompt, ClaimCoreState};
use crate::tools::build_gui_item;

impl GuiManager {
    pub fn open_trust(
        &self,
        st: &ClaimCoreState,
        ctx: &Ctx<'_>,
        player: Uuid,
        claim_id: ClaimId,
    ) -> Result<()> {
        let g = st.config.read().integrations.nieko_glyphs_enabled;
        let Some(c) = st.index().claims.get(&claim_id).cloned() else {
            return Ok(());
        };
        let mut menu = Menu::chest(6, Text::legacy(&st.tr("gui.trust_title", &[("id", &claim_id.to_string())])));
        Self::fill_border(&mut menu, 6, g);
        let mut slot_subjects = HashMap::new();
        let slots: Vec<u32> = (1..=4u32).flat_map(|r| (1..=7u32).map(move |c| r * 9 + c)).collect();
        let mut idx = 0usize;

        for (subj, lvl) in &c.trusts {
            if idx >= slots.len() { break; }
            let slot = slots[idx];
            if let Some(it) = build_gui_item(
                "minecraft:player_head",
                &format!("&a{subj}"),
                &[format!("&7Level: &b{}", lvl.as_str()), "&cClick to remove".into()],
                false,
                g,
            ) {
                menu = menu.set(slot, it);
                slot_subjects.insert(slot, (subj.clone(), false));
            }
            idx += 1;
        }
        for subj in &c.denied {
            if idx >= slots.len() { break; }
            let slot = slots[idx];
            if let Some(it) = build_gui_item(
                "minecraft:barrier",
                &format!("&cDENIED: {subj}"),
                &["&eClick to lift ban".into()],
                false,
                g,
            ) {
                menu = menu.set(slot, it);
                slot_subjects.insert(slot, (subj.clone(), true));
            }
            idx += 1;
        }

        if let Some(it) = build_gui_item("minecraft:emerald", "&a+ Add Builder Trust", &["&7Type player name in chat".into()], false, g) { menu = menu.set(46, it); }
        if let Some(it) = build_gui_item("minecraft:chest", "&e+ Add Container Trust", &[], false, g) { menu = menu.set(47, it); }
        if let Some(it) = build_gui_item("minecraft:oak_door", "&b+ Add Accessor Trust", &[], false, g) { menu = menu.set(48, it); }
        if let Some(it) = build_gui_item("minecraft:arrow", "&eBack", &[], false, g) { menu = menu.set(49, it); }
        if let Some(it) = build_gui_item("minecraft:diamond", "&d+ Add Manager Trust", &[], false, g) { menu = menu.set(50, it); }
        if let Some(it) = build_gui_item("minecraft:red_concrete", "&c+ Deny Player", &[], false, g) { menu = menu.set(51, it); }

        self.open_menu(ctx, player, &menu, "trust", 6, Screen::Trust { claim_id, slot_subjects })
    }

    pub fn open_auto_trust(&self, st: &ClaimCoreState, ctx: &Ctx<'_>, player: Uuid) -> Result<()> {
        let g = st.config.read().integrations.nieko_glyphs_enabled;
        let acc = st.ensure_account(player, "");
        let mut menu = Menu::chest(6, Text::legacy(&st.tr_raw("gui.auto_trust_title")));
        Self::fill_border(&mut menu, 6, g);
        let mut slot_subjects = HashMap::new();
        let slots: Vec<u32> = (1..=4u32).flat_map(|r| (1..=7u32).map(move |c| r * 9 + c)).collect();
        for (i, (subj, lvl)) in acc.auto_trust_defaults.iter().enumerate() {
            if i >= slots.len() { break; }
            let slot = slots[i];
            if let Some(it) = build_gui_item("minecraft:player_head", &format!("&a{subj}"), &[format!("&7Level: &b{}", lvl.as_str()), "&cClick to remove".into()], false, g) {
                menu = menu.set(slot, it);
                slot_subjects.insert(slot, subj.clone());
            }
        }
        if let Some(it) = build_gui_item(
            if acc.auto_trust_enabled { "minecraft:lime_dye" } else { "minecraft:gray_dye" },
            &format!("&eAuto-Apply: {}", if acc.auto_trust_enabled { "&aON" } else { "&cOFF" }),
            &["&7Automatically apply to new claims".into()],
            acc.auto_trust_enabled,
            g,
        ) {
            menu = menu.set(47, it);
        }
        if let Some(it) = build_gui_item("minecraft:emerald", "&a+ Add Default Trust", &[], false, g) { menu = menu.set(51, it); }
        if let Some(it) = build_gui_item("minecraft:arrow", "&eBack", &[], false, g) { menu = menu.set(49, it); }
        self.open_menu(ctx, player, &menu, "auto_trust", 6, Screen::AutoTrust { slot_subjects })
    }
}

pub fn handle_click(
    gui: &GuiManager,
    st: &Arc<ClaimCoreState>,
    player: Uuid,
    claim_id: ClaimId,
    su: u32,
    slot_subjects: &HashMap<u32, (String, bool)>,
) {
    let s = Arc::clone(st);
    match su {
        46 => gui.prompt_chat(st, player, ChatPrompt::TrustAddName { claim_id, level: TrustLevel::Builder, is_deny: false }, "&aType player name for Builder trust:"),
        47 => gui.prompt_chat(st, player, ChatPrompt::TrustAddName { claim_id, level: TrustLevel::Container, is_deny: false }, "&eType player name for Container trust:"),
        48 => gui.prompt_chat(st, player, ChatPrompt::TrustAddName { claim_id, level: TrustLevel::Accessor, is_deny: false }, "&bType player name for Accessor trust:"),
        50 => gui.prompt_chat(st, player, ChatPrompt::TrustAddName { claim_id, level: TrustLevel::Manager, is_deny: false }, "&dType player name for Manager trust:"),
        51 => gui.prompt_chat(st, player, ChatPrompt::TrustAddName { claim_id, level: TrustLevel::Accessor, is_deny: true }, "&cType player name to deny:"),
        49 => defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_claim_info(&s, c, player, claim_id)); Ok(()) }),
        _ => {
            if let Some((subj, is_deny)) = slot_subjects.get(&su) {
                let pu = ClaimCoreState::uuid_str(player);
                let pn = Player::new(player).name().unwrap_or_default();
                let target = subj.clone();
                let _ = st.mutate_claim(claim_id, Some(&pu), &pn, "untrust", &target, |cl| {
                    if *is_deny {
                        cl.denied.remove(&target);
                    } else {
                        cl.trusts.remove(&target);
                    }
                });
                defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_trust(&s, c, player, claim_id)); Ok(()) });
            }
        }
    }
}

pub fn handle_auto_trust_click(
    gui: &GuiManager,
    st: &Arc<ClaimCoreState>,
    player: Uuid,
    su: u32,
    slot_subjects: &HashMap<u32, String>,
) {
    let s = Arc::clone(st);
    match su {
        47 => {
            let mut acc = st.ensure_account(player, "");
            acc.auto_trust_enabled = !acc.auto_trust_enabled;
            let _ = st.update_account(player, acc);
            defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_auto_trust(&s, c, player)); Ok(()) });
        }
        51 => gui.prompt_chat(st, player, ChatPrompt::AutoTrustAddName { level: TrustLevel::Builder }, "&aType player name for default Auto-Trust:"),
        49 => defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_hub(&s, c, player)); Ok(()) }),
        _ => {
            if let Some(subj) = slot_subjects.get(&su) {
                let mut acc = st.ensure_account(player, "");
                acc.auto_trust_defaults.remove(subj);
                let _ = st.update_account(player, acc);
                defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_auto_trust(&s, c, player)); Ok(()) });
            }
        }
    }
}

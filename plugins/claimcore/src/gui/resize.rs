//! Interactive 4-direction + Y min/max resize GUI (`GPEasyGUI` synthesis).

use std::sync::Arc;

use abi_support::menu::defer_on_player;
use soulshale_plugin::prelude::*;

use crate::geometry::scroll::FaceDir;
use crate::gui::{GuiManager, Screen, s_open};
use crate::model::ClaimId;
use crate::state::ClaimCoreState;
use crate::tools::build_gui_item;
use crate::PERM_ADMIN;

impl GuiManager {
    pub fn open_resize(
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
        let mut menu = Menu::chest(6, Text::legacy(&st.tr("gui.resize_title", &[("id", &claim_id.to_string())])));
        Self::fill_border(&mut menu, 6, g);
        let btn = |m: &mut Menu, slot: u32, mat: &str, name: &str| {
            if let Some(it) = build_gui_item(mat, name, &[], false, g) {
                let taken = std::mem::replace(m, Menu::chest(6, Text::plain("")));
                *m = taken.set(slot, it);
            }
        };
        btn(&mut menu, 4, "minecraft:compass", &format!("&6Size: {} | Y: {}..{}", c.bounds.size_label(), c.bounds.min_y(), c.bounds.max_y()));
        btn(&mut menu, 10, "minecraft:red_wool", "&cNorth -5");
        btn(&mut menu, 11, "minecraft:orange_wool", "&6North -1");
        btn(&mut menu, 12, "minecraft:lime_wool", "&aNorth +1");
        btn(&mut menu, 13, "minecraft:green_wool", "&2North +5");

        btn(&mut menu, 19, "minecraft:red_wool", "&cSouth -5");
        btn(&mut menu, 20, "minecraft:orange_wool", "&6South -1");
        btn(&mut menu, 21, "minecraft:lime_wool", "&aSouth +1");
        btn(&mut menu, 22, "minecraft:green_wool", "&2South +5");

        btn(&mut menu, 28, "minecraft:red_wool", "&cWest -5");
        btn(&mut menu, 29, "minecraft:orange_wool", "&6West -1");
        btn(&mut menu, 30, "minecraft:lime_wool", "&aWest +1");
        btn(&mut menu, 31, "minecraft:green_wool", "&2West +5");

        btn(&mut menu, 37, "minecraft:red_wool", "&cEast -5");
        btn(&mut menu, 38, "minecraft:orange_wool", "&6East -1");
        btn(&mut menu, 39, "minecraft:lime_wool", "&aEast +1");
        btn(&mut menu, 40, "minecraft:green_wool", "&2East +5");

        // Y controls on right column (for 3D claims/subdivisions)
        btn(&mut menu, 15, "minecraft:light_blue_wool", "&bUp +5 Y");
        btn(&mut menu, 16, "minecraft:cyan_wool", "&3Up -5 Y");
        btn(&mut menu, 24, "minecraft:blue_wool", "&9Down +5 Y");
        btn(&mut menu, 25, "minecraft:purple_wool", "&5Down -5 Y");

        btn(&mut menu, 49, "minecraft:arrow", "&eBack");
        self.open_menu(ctx, player, &menu, "resize", 6, Screen::Resize { claim_id })
    }
}

pub fn handle_click(
    _gui: &GuiManager,
    st: &Arc<ClaimCoreState>,
    player: Uuid,
    claim_id: ClaimId,
    su: u32,
) {
    let s = Arc::clone(st);
    if su == 49 {
        defer_on_player(player, move |c| {
            let _ = s_open(&s, |g| g.open_claim_info(&s, c, player, claim_id));
            Ok(())
        });
        return;
    }
    let op = match su {
        10 => Some((FaceDir::North, -5)),
        11 => Some((FaceDir::North, -1)),
        12 => Some((FaceDir::North, 1)),
        13 => Some((FaceDir::North, 5)),
        19 => Some((FaceDir::South, -5)),
        20 => Some((FaceDir::South, -1)),
        21 => Some((FaceDir::South, 1)),
        22 => Some((FaceDir::South, 5)),
        28 => Some((FaceDir::West, -5)),
        29 => Some((FaceDir::West, -1)),
        30 => Some((FaceDir::West, 1)),
        31 => Some((FaceDir::West, 5)),
        37 => Some((FaceDir::East, -5)),
        38 => Some((FaceDir::East, -1)),
        39 => Some((FaceDir::East, 1)),
        40 => Some((FaceDir::East, 5)),
        15 => Some((FaceDir::Up, 5)),
        16 => Some((FaceDir::Up, -5)),
        24 => Some((FaceDir::Down, 5)),
        25 => Some((FaceDir::Down, -5)),
        _ => None,
    };
    if let Some((face, delta)) = op
        && let Some(cl) = st.index().claims.get(&claim_id).cloned()
    {
        let wr = st.config.read().world_rule(&cl.world);
        match cl.bounds.resize_face(face, delta, wr.min_y, wr.max_y) {
            Ok(next) => {
                let pu = ClaimCoreState::uuid_str(player);
                let pn = Player::new(player).name().unwrap_or_default();
                let is_admin = Player::new(player).has_permission(PERM_ADMIN).unwrap_or(false);
                match st.resize_claim(claim_id, next, Some(&pu), &pn, is_admin) {
                    Ok((updated, d)) => {
                        let _ = Player::new(player).send(Text::mini(&st.tr(
                            "claims.resized",
                            &[("id", &updated.id.to_string()), ("size", &updated.bounds.size_label()), ("delta", &d.to_string())],
                        )));
                    }
                    Err(e) => { let _ = Player::new(player).send(Text::legacy(&format!("&c{e}"))); }
                }
            }
            Err(e) => { let _ = Player::new(player).send(Text::legacy(&format!("&c{e}"))); }
        }
        defer_on_player(player, move |c| {
            let _ = s_open(&s, |g| g.open_resize(&s, c, player, claim_id));
            Ok(())
        });
    }
}

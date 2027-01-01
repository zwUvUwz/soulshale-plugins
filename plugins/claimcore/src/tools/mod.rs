//! Golden shovel modes, stick inspector, auto-claim helpers, and GUI item stack builder.

pub mod commands;

use std::sync::Arc;

use soulshale_plugin::prelude::*;

use crate::geometry::ClaimBounds;
use crate::geometry::polygon::{OrthogonalPolygon, Point2D};
use crate::model::{Claim, ClaimType};
use crate::state::{ClaimCoreState, ShovelSelection, ToolMode};
use crate::visuals::particles;
use crate::PERM_ADMIN;

/// Builds a decorated `ItemStack` for Chest GUIs (supporting `nieko.v1` glyph replacement).
pub fn build_gui_item(
    material: &str,
    display_name: &str,
    lore_lines: &[String],
    glow: bool,
    use_nieko_glyphs: bool,
) -> Option<ItemStack> {
    let normalized = if material.contains(':') {
        material.to_ascii_lowercase()
    } else {
        format!("minecraft:{}", material.to_ascii_lowercase())
    };
    let stack = ItemStack::of(&normalized, 1).or_else(|_| ItemStack::of("minecraft:paper", 1)).ok()?;
    let name_r = crate::compat::nieko_bridge::replace_glyphs(display_name, use_nieko_glyphs);
    let mut meta = ItemMeta::new().name(Text::legacy(&name_r));
    if !lore_lines.is_empty() {
        let texts: Vec<Text> = lore_lines
            .iter()
            .map(|l| {
                let r = crate::compat::nieko_bridge::replace_glyphs(l, use_nieko_glyphs);
                Text::legacy(&r)
            })
            .collect();
        meta = meta.lore(texts);
    }
    if glow {
        meta = meta.glint(true);
    }
    let _ = stack.apply(&meta);
    Some(stack)
}

/// Handles stick right/left click inspection + boundary visualization.
pub fn handle_inspect_stick(st: &Arc<ClaimCoreState>, player: Uuid, world: &str, x: i32, y: i32, z: i32) {
    let idx = st.index();
    let Some(claim) = idx.claim_at(world, x, y, z) else {
        let _ = Player::new(player).send(Text::mini(&st.tr_raw("common.not_in_claim")));
        return;
    };
    let owner = if claim.is_admin() {
        st.tr_raw("common.admin_owner")
    } else {
        claim.owner_name.clone()
    };
    let id_s = claim.id.to_string();
    let name_s = claim.display_name();
    let sz_s = claim.bounds.size_label();
    let min_y_s = if claim.bounds.is_3d() {
        claim.bounds.min_y().to_string()
    } else {
        "min".to_owned()
    };
    let max_y_s = if claim.bounds.is_3d() {
        claim.bounds.max_y().to_string()
    } else {
        "max".to_owned()
    };
    let _ = Player::new(player).send(Text::mini(&st.tr(
        "claims.inspect",
        &[
            ("id", &id_s),
            ("name", &name_s),
            ("owner", &owner),
            ("type", claim.claim_type.as_str()),
            ("size", &sz_s),
            ("min_y", &min_y_s),
            ("max_y", &max_y_s),
        ],
    )));
    visualize_claim(st, player, claim, y);
}

/// Displays a claim boundary using the player's preferred visualization mode.
pub fn visualize_claim(st: &ClaimCoreState, player: Uuid, claim: &Claim, base_y: i32) {
    let acc = st.ensure_account(player, "");
    if !acc.visualizer_enabled {
        return;
    }
    let cfg = st.config.read().visuals.clone();
    let style = cfg
        .block_styles
        .get(claim.claim_type.as_str())
        .or_else(|| cfg.block_styles.get("basic"))
        .cloned()
        .unwrap_or_default();
    match acc.visualizer_mode.as_str() {
        "particle" => {
            if let Ok(loc) = Player::new(player).position() {
                particles::spawn_claim_particles(player, &claim.bounds, loc.pos, &cfg);
            }
        }
        _ => {
            st.fake_blocks.show(player, &claim.bounds, base_y, &style, 128);
            if let Ok(loc) = Player::new(player).position() {
                particles::spawn_claim_particles(player, &claim.bounds, loc.pos, &cfg);
            }
        }
    }
}

/// Processes golden-shovel corner clicks according to the player's active [`ToolMode`].
pub fn handle_golden_shovel(st: &Arc<ClaimCoreState>, player: Uuid, world: &str, x: i32, y: i32, z: i32) {
    let key = player.to_u128();
    let mode = st.tool_modes.get(&key).map_or(ToolMode::Basic, |m| *m);
    let is_admin = Player::new(player).has_permission(PERM_ADMIN).unwrap_or(false);
    let cfg = st.config.read().clone();

    if mode == ToolMode::Merge {
        if !cfg.claims.allow_merge_corridor && !is_admin {
            let _ = Player::new(player).send(Text::mini(&st.tr_raw("common.no_permission")));
            return;
        }
        let idx = st.index();
        let Some(hit) = idx.claim_at(world, x, y, z) else {
            let _ = Player::new(player).send(Text::mini(&st.tr_raw("common.not_in_claim")));
            return;
        };
        if let Some(sel) = st.selections.remove(&key).and_then(|(_, s)| s.merge_first_id) {
            if sel == hit.id {
                return;
            }
            if let (Some(ca), Some(cb)) = (idx.claims.get(&sel), idx.claims.get(&hit.id))
                && let Ok(merged) = crate::geometry::corridor::merge_with_corridor(
                    &ca.bounds.to_cell_region(),
                    &cb.bounds.to_cell_region(),
                    3,
                    cfg.claims.max_polygon_vertices,
                )
            {
                let pname = Player::new(player).name().unwrap_or_default();
                let pu = ClaimCoreState::uuid_str(player);
                let _ = st.mutate_claim(sel, Some(&pu), &pname, "merge", &format!("with #{}", hit.id), |c| {
                    c.bounds = ClaimBounds::OrthogonalPolygon2D {
                        polygon: merged.merged_polygon,
                    };
                });
                let _ = st.delete_claim(hit.id, Some(&pu), &pname);
                let a_s = sel.to_string();
                let b_s = hit.id.to_string();
                let _ = Player::new(player).send(Text::mini(&st.tr("claims.merged", &[("a", &a_s), ("b", &b_s)])));
            }
        } else {
            st.selections.insert(
                key,
                ShovelSelection {
                    world: world.to_owned(),
                    corner1: (x, y, z),
                    polygon_pts: Vec::new(),
                    merge_first_id: Some(hit.id),
                },
            );
            let _ = Player::new(player).action_bar(Text::legacy(&format!("&eMerge #1 = #{}, click claim #2", hit.id)));
        }
        return;
    }

    if mode == ToolMode::Shaped {
        if !cfg.claims.allow_shaped_claims && !is_admin {
            let _ = Player::new(player).send(Text::mini(&st.tr_raw("common.no_permission")));
            return;
        }
        let mut entry = st.selections.entry(key).or_insert_with(|| ShovelSelection {
            world: world.to_owned(),
            corner1: (x, y, z),
            polygon_pts: Vec::new(),
            merge_first_id: None,
        });
        let pt = Point2D::new(x, z);
        if entry.polygon_pts.len() >= 4 && entry.polygon_pts[0] == pt {
            let pts = entry.polygon_pts.clone();
            drop(entry);
            st.selections.remove(&key);
            if let Ok(poly) = OrthogonalPolygon::new(pts, cfg.claims.max_polygon_vertices) {
                let pname = Player::new(player).name().unwrap_or_default();
                match st.create_claim(
                    Some((player, &pname)),
                    world,
                    None,
                    ClaimType::Basic,
                    ClaimBounds::OrthogonalPolygon2D { polygon: poly },
                    None,
                    is_admin,
                ) {
                    Ok(c) => {
                        let id_s = c.id.to_string();
                        let sz_s = c.bounds.size_label();
                        let _ = Player::new(player).send(Text::mini(&st.tr(
                            "claims.created",
                            &[("id", &id_s), ("size", &sz_s), ("cost", &c.bounds.area_2d().to_string())],
                        )));
                        visualize_claim(st, player, &c, y);
                    }
                    Err(e) => {
                        let _ = Player::new(player).send(Text::legacy(&format!("&c{e}")));
                    }
                }
            }
            return;
        }
        entry.polygon_pts.push(pt);
        let n = entry.polygon_pts.len();
        let _ = Player::new(player).action_bar(Text::legacy(&format!(
            "&aShaped point #{n} ({x}, {z}) — click first point to finish"
        )));
        return;
    }

    // Two-corner rectangle modes
    if let Some((_, sel)) = st.selections.remove(&key)
        && sel.world.eq_ignore_ascii_case(world)
    {
        let (x1, y1, z1) = sel.corner1;
        let is_3d = matches!(mode, ToolMode::Subdivide3D | ToolMode::Admin3D);
        let is_sub = matches!(mode, ToolMode::Subdivide2D | ToolMode::Subdivide3D);
        let is_admin_claim = matches!(mode, ToolMode::Admin | ToolMode::Admin3D);
        if is_admin_claim && !is_admin {
            let _ = Player::new(player).send(Text::mini(&st.tr_raw("common.no_permission")));
            return;
        }
        let bounds = if is_3d {
            ClaimBounds::rect_3d(x1, y1, z1, x, y, z)
        } else {
            ClaimBounds::rect_2d(x1, z1, x, z)
        };
        let parent_id = if is_sub {
            st.index().claim_at(world, x1, y1, z1).map(|c| c.id)
        } else {
            None
        };
        let ctype = if is_admin_claim {
            ClaimType::Admin
        } else if is_sub {
            ClaimType::Subdivision
        } else {
            ClaimType::Basic
        };
        let pname = Player::new(player).name().unwrap_or_default();
        match st.create_claim(
            Some((player, &pname)),
            world,
            parent_id,
            ctype,
            bounds,
            None,
            is_admin_claim,
        ) {
            Ok(c) => {
                let id_s = c.id.to_string();
                let sz_s = c.bounds.size_label();
                let cost_s = if is_sub || is_admin_claim {
                    "0".to_owned()
                } else {
                    c.bounds.area_2d().to_string()
                };
                let _ = Player::new(player).send(Text::mini(&st.tr(
                    "claims.created",
                    &[("id", &id_s), ("size", &sz_s), ("cost", &cost_s)],
                )));
                visualize_claim(st, player, &c, y);
            }
            Err(e) => {
                let _ = Player::new(player).send(Text::legacy(&format!("&c{e}")));
            }
        }
    } else {
        st.selections.insert(
            key,
            ShovelSelection {
                world: world.to_owned(),
                corner1: (x, y, z),
                polygon_pts: Vec::new(),
                merge_first_id: None,
            },
        );
        let _ = Player::new(player).action_bar(Text::legacy(&format!(
            "&eCorner #1 ({x}, {y}, {z}) — click opposite corner"
        )));
    }
}

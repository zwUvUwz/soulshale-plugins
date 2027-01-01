//! Interactive 54-slot Chest GUI (`minecraft:generic_9x6`) built on `soulshale.inventories`
//! and `abi_support::OpenMenuTracker`.
//!
//! implementation inspired by StealthGuard's `StealthMenuGUI` & `StealthMenuHolder`:
//! - `MainMenu` (admin): player roster, toggle visibility engine, active pairs, rules overview,
//!   clear all (two-step confirmation), offline filter, pagination.
//! - `PersonalMenu` (member `stealthfilter.user`): click any player to toggle self-hide,
//!   self-hide from all (if `stealthfilter.user.all`), show to all.
//! - `PlayerMatrix`: asymmetric per-subject visibility matrix (toggle pair, Hide All, Blind, Mutual).
//! - `ActivePairs`: lists all active `(target -> viewer)` pairs; click to unhide.
//! - `RulesOverview` & `RulesSubGrid`: inspect by Target or Observer perspective.
//! - `ConfirmClear` & `ConfirmUnhide`: two-step confirmation safety screens.

use std::sync::Arc;

use abi_support::menu::OpenMenuTracker;
use soulshale_plugin::abi::events::menu_flag;
use soulshale_plugin::prelude::*;

use crate::StealthFilter;
use crate::commands::{PERM_ADMIN, PERM_USER_ALL};
use crate::matrix::{AbuseCheck, PairRule, StealthMatrix};

const MENU_TYPE: &str = "minecraft:generic_9x6";
const PAGE_SLOTS: usize = 45;

/// Perspective toggle in Rules Overview / SubGrid (`TargetView` vs `ObserverView`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Perspective {
    /// Group by who is being hidden.
    TargetView,
    /// Group by who cannot see others.
    ObserverView,
}

impl Perspective {
    /// Flips between Target and Observer perspectives.
    #[must_use]
    pub const fn toggle(self) -> Self {
        match self {
            Self::TargetView => Self::ObserverView,
            Self::ObserverView => Self::TargetView,
        }
    }
}

/// Active view inside a player's StealthFilter chest menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GuiView {
    /// Admin main menu listing players + global controls.
    MainMenu,
    /// Member personal self-stealth menu (`stealthfilter.user`).
    PersonalMenu,
    /// Per-subject matrix: click observers to hide/show `subject` from them.
    PlayerMatrix {
        /// Subject being configured.
        subject: String,
    },
    /// Flat list of all active `(target -> viewer)` hide pairs.
    ActivePairs,
    /// Grouped rules overview by perspective.
    RulesOverview {
        /// Current perspective.
        perspective: Perspective,
    },
    /// Sub-grid of rules for one subject under a perspective.
    RulesSubGrid {
        /// Current perspective.
        perspective: Perspective,
        /// Subject being inspected.
        subject: String,
    },
    /// Two-step confirmation before clearing ALL visibility rules.
    ConfirmClear,
    /// Two-step confirmation before unhiding a pair (when `confirm-unhide-rules: true`).
    ConfirmUnhide {
        /// Hidden target.
        target: String,
        /// Viewer to reveal to.
        viewer: String,
    },
}

/// Per-player open GUI session state stored in [`abi_support::OpenMenuTracker`].
#[derive(Clone, Debug)]
pub struct GuiSession {
    /// Active menu screen.
    pub view: GuiView,
    /// Zero-based page index.
    pub page: usize,
    /// Whether offline players from persisted rules are shown in `MainMenu`.
    pub show_offline: bool,
    /// Whether clicks in `PlayerMatrix` toggle both directions mutually.
    pub mutual_mode: bool,
    /// Whether the viewer has admin privileges.
    pub is_admin: bool,
    /// Whether the viewer has `stealthfilter.user.all`.
    pub can_hide_all: bool,
    /// Viewer's display name.
    pub viewer_name: String,
    /// Snapshot of list items rendered into slots `0..45` for deterministic click mapping.
    pub slot_entries: Vec<String>,
    /// Snapshot of pair entries rendered into slots `0..45` in `ActivePairs`.
    pub pair_entries: Vec<PairRule>,
}

/// Registers inventory click/drag/close and player leave handlers for the Chest GUI.
pub fn register_events(load: &mut Load<StealthFilter, soulshale_plugin::Concurrent>) -> Result<()> {
    load.on::<event::InventoryClick>().handle(|plugin, ctx, e| {
        if e.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        let player = e.player();
        if !plugin.gui_menus.matches_menu_type(player, e.menu_type()) {
            return Ok(());
        }
        LockedSlots::top(54).guard_click(e);
        if e.slot() < 0 || e.slot() >= 54 {
            return Ok(());
        }
        let slot = e.slot() as usize;
        let is_right = e.button() == 1;

        let Some(mut session) = plugin.gui_menus.get_cloned(player).map(|s| s.data) else {
            return Ok(());
        };

        let close_requested = handle_click(plugin, ctx, player, &mut session, slot, is_right)?;
        if close_requested {
            plugin.gui_menus.close(player);
            abi_support::menu::defer_close_menu(player);
        } else {
            let matrix = Arc::clone(&plugin.matrix);
            let menus = Arc::clone(&plugin.gui_menus);
            abi_support::menu::defer_on_player(player, move |pctx| {
                let _ = open_session(&matrix, &menus, pctx, player, session);
                Ok(())
            });
        }
        Ok(())
    })?;

    load.on::<event::InventoryDrag>().handle(|plugin, _ctx, e| {
        if e.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        if plugin.gui_menus.matches_menu_type(e.player(), e.menu_type()) {
            LockedSlots::top(54).guard_drag(e);
        }
        Ok(())
    })?;

    load.on::<event::InventoryClose>()
        .skip_own()
        .handle(|plugin, _ctx, e| {
            plugin
                .gui_menus
                .close_if_container(e.player(), e.container());
            Ok(())
        })?;

    Ok(())
}

/// Opens the appropriate Chest GUI (`MainMenu` for admins, `PersonalMenu` for members).
pub fn open_for_player(
    matrix: &Arc<StealthMatrix>,
    gui_menus: &Arc<OpenMenuTracker<GuiSession>>,
    ctx: &Ctx<'_>,
    player: Uuid,
) -> Result<()> {
    let p = Player::new(player);
    let is_admin = p.has_permission(PERM_ADMIN).unwrap_or(false)
        || p.has_permission(crate::commands::PERM_CMD_HIDEMENU)
            .unwrap_or(false);
    let can_hide_all = is_admin || p.has_permission(PERM_USER_ALL).unwrap_or(false);
    let viewer_name = matrix
        .name_for_uuid(player)
        .or_else(|| p.name().ok())
        .unwrap_or_else(|| "Player".to_owned());

    let session = GuiSession {
        view: if is_admin {
            GuiView::MainMenu
        } else {
            GuiView::PersonalMenu
        },
        page: 0,
        show_offline: false,
        mutual_mode: false,
        is_admin,
        can_hide_all,
        viewer_name,
        slot_entries: Vec::new(),
        pair_entries: Vec::new(),
    };
    open_session(matrix, gui_menus, ctx, player, session)
}

fn open_session(
    matrix: &StealthMatrix,
    gui_menus: &OpenMenuTracker<GuiSession>,
    ctx: &Ctx<'_>,
    player: Uuid,
    mut session: GuiSession,
) -> Result<()> {
    let (menu_id, menu) = build_menu(matrix, &mut session)?;
    let container_id = ctx.player(player).open(&menu)?;
    gui_menus.open(player, container_id, menu_id, MENU_TYPE, session);
    Ok(())
}

fn handle_click(
    plugin: &StealthFilter,
    _ctx: &Ctx<'_>,
    player: Uuid,
    session: &mut GuiSession,
    slot: usize,
    is_right: bool,
) -> Result<bool> {
    match session.view.clone() {
        GuiView::MainMenu => match slot {
            0..45 => {
                if let Some(target_name) = session.slot_entries.get(slot).cloned() {
                    if is_right {
                        // Right-click quick-toggle global stealth (`all-hidden`).
                        if plugin.matrix.is_hidden_from_all_name(&target_name) {
                            plugin.matrix.show_to_all(&target_name);
                        } else {
                            plugin.matrix.hide_from_all(&target_name);
                        }
                        plugin.persist_and_sync_all();
                    } else {
                        session.view = GuiView::PlayerMatrix {
                            subject: target_name,
                        };
                        session.page = 0;
                    }
                }
            }
            45 => session.page = session.page.saturating_sub(1),
            46 => {
                session.show_offline = !session.show_offline;
                session.page = 0;
            }
            47 => {
                session.view = GuiView::ActivePairs;
                session.page = 0;
            }
            48 => {
                session.view = GuiView::RulesOverview {
                    perspective: Perspective::TargetView,
                };
                session.page = 0;
            }
            49 => {
                let next = !plugin.matrix.is_enabled();
                plugin.matrix.set_enabled(next);
                plugin.matrix.schedule_sync_all(0);
            }
            50 => {
                session.view = GuiView::ConfirmClear;
            }
            51 => {
                plugin.matrix.schedule_sync_all(0);
                let _ = Player::new(player).send(Text::mini(
                    "<aqua><bold>[StealthFilter]</bold></aqua> <green>Re-synced visibility for all online players.",
                ));
            }
            52 => return Ok(true),
            53 => session.page = session.page.saturating_add(1),
            _ => {}
        },

        GuiView::PersonalMenu => match slot {
            0..45 => {
                if let Some(observer_name) = session.slot_entries.get(slot).cloned() {
                    let me = session.viewer_name.clone();
                    let currently_hidden = plugin.matrix.has_pair(&me, &observer_name);
                    let cfg = plugin.config();
                    match plugin.matrix.check_personal_hide_abuse(
                        player,
                        &me,
                        &cfg,
                        !currently_hidden,
                    ) {
                        AbuseCheck::Allowed => {
                            if currently_hidden {
                                plugin.matrix.show_pair(&me, &observer_name);
                            } else {
                                plugin.matrix.hide_pair(&me, &observer_name);
                            }
                            plugin.matrix.stamp_personal_command(player);
                            plugin.persist_and_sync_player(player);
                        }
                        AbuseCheck::Cooldown(s) => {
                            let _ = Player::new(player).send(text!(
                                "<red>Please wait {s}s before toggling stealth again."
                            ));
                        }
                        AbuseCheck::CombatTagged(s) => {
                            let _ = Player::new(player).send(text!(
                                "<red>You are combat-tagged! Cannot hide for {s}s."
                            ));
                        }
                        AbuseCheck::MaxSelfHidesReached(max) => {
                            let _ = Player::new(player).send(text!(
                                "<red>You reached the personal limit of {max} simultaneous hides."
                            ));
                        }
                    }
                }
            }
            45 => session.page = session.page.saturating_sub(1),
            48 if session.can_hide_all => {
                let me = session.viewer_name.clone();
                let cfg = plugin.config();
                let adding = !plugin.matrix.is_hidden_from_all_name(&me);
                match plugin.matrix.check_personal_hide_abuse(player, &me, &cfg, adding) {
                    AbuseCheck::Allowed => {
                        plugin.matrix.stamp_personal_command(player);
                        if adding {
                            plugin.matrix.hide_from_all(&me);
                        } else {
                            plugin.matrix.show_to_all(&me);
                        }
                        plugin.persist_and_sync_player(player);
                    }
                    AbuseCheck::Cooldown(secs) => {
                        let s = secs.to_string();
                        let _ = Player::new(player).send(Text::mini(
                            &plugin.i18n.get("errors.cooldown", &[("secs", &s)]),
                        ));
                    }
                    AbuseCheck::CombatTagged(secs) => {
                        let s = secs.to_string();
                        let _ = Player::new(player).send(Text::mini(
                            &plugin.i18n.get("errors.combat_tagged", &[("secs", &s)]),
                        ));
                    }
                    AbuseCheck::MaxSelfHidesReached(max) => {
                        let m = max.to_string();
                        let _ = Player::new(player).send(Text::mini(
                            &plugin.i18n.get("errors.max_self_hides", &[("max", &m)]),
                        ));
                    }
                }
            }
            50 => {
                plugin.matrix.show_to_all(&session.viewer_name);
                plugin.persist_and_sync_player(player);
            }
            52 => return Ok(true),
            53 => session.page = session.page.saturating_add(1),
            _ => {}
        },

        GuiView::PlayerMatrix { subject } => match slot {
            0..45 => {
                if let Some(observer_name) = session.slot_entries.get(slot).cloned() {
                    let hidden = plugin.matrix.has_pair(&subject, &observer_name);
                    if hidden {
                        let confirm = plugin.config().safety.confirm_unhide_rules;
                        if confirm {
                            session.view = GuiView::ConfirmUnhide {
                                target: subject,
                                viewer: observer_name,
                            };
                            return Ok(false);
                        }
                        plugin.matrix.show_pair(&subject, &observer_name);
                        if session.mutual_mode {
                            plugin.matrix.show_pair(&observer_name, &subject);
                        }
                    } else {
                        plugin.matrix.hide_pair(&subject, &observer_name);
                        if session.mutual_mode {
                            plugin.matrix.hide_pair(&observer_name, &subject);
                        }
                    }
                    plugin.persist_and_sync_all();
                }
            }
            45 => session.page = session.page.saturating_sub(1),
            47 => {
                if plugin.matrix.is_hidden_from_all_name(&subject) {
                    plugin.matrix.show_to_all(&subject);
                } else {
                    plugin.matrix.hide_from_all(&subject);
                }
                plugin.persist_and_sync_all();
            }
            48 => {
                if plugin.matrix.is_blinded_name(&subject) {
                    plugin.matrix.unblind_player(&subject);
                } else {
                    plugin.matrix.blind_player(&subject);
                }
                plugin.persist_and_sync_all();
            }
            49 => {
                session.mutual_mode = !session.mutual_mode;
            }
            50 => {
                plugin.matrix.show_to_all(&subject);
                plugin.matrix.unblind_player(&subject);
                plugin.persist_and_sync_all();
            }
            51 => {
                session.view = GuiView::MainMenu;
                session.page = 0;
            }
            52 => return Ok(true),
            53 => session.page = session.page.saturating_add(1),
            _ => {}
        },

        GuiView::ActivePairs => match slot {
            0..45 => {
                if let Some(pair) = session.pair_entries.get(slot).cloned() {
                    if plugin.config().safety.confirm_unhide_rules {
                        session.view = GuiView::ConfirmUnhide {
                            target: pair.target,
                            viewer: pair.viewer,
                        };
                    } else {
                        plugin.matrix.show_pair(&pair.target, &pair.viewer);
                        plugin.persist_and_sync_all();
                    }
                }
            }
            45 => session.page = session.page.saturating_sub(1),
            49 => {
                session.view = GuiView::MainMenu;
                session.page = 0;
            }
            52 => return Ok(true),
            53 => session.page = session.page.saturating_add(1),
            _ => {}
        },

        GuiView::RulesOverview { perspective } => match slot {
            0..45 => {
                if let Some(subject) = session.slot_entries.get(slot).cloned() {
                    session.view = GuiView::RulesSubGrid {
                        perspective,
                        subject,
                    };
                    session.page = 0;
                }
            }
            45 => session.page = session.page.saturating_sub(1),
            48 => {
                session.view = GuiView::RulesOverview {
                    perspective: perspective.toggle(),
                };
                session.page = 0;
            }
            49 => {
                session.view = GuiView::MainMenu;
                session.page = 0;
            }
            52 => return Ok(true),
            53 => session.page = session.page.saturating_add(1),
            _ => {}
        },

        GuiView::RulesSubGrid {
            perspective,
            subject,
        } => match slot {
            0..45 => {
                if let Some(other) = session.slot_entries.get(slot).cloned() {
                    match perspective {
                        Perspective::TargetView => {
                            plugin.matrix.show_pair(&subject, &other);
                        }
                        Perspective::ObserverView => {
                            plugin.matrix.show_pair(&other, &subject);
                        }
                    }
                    plugin.persist_and_sync_all();
                }
            }
            45 => session.page = session.page.saturating_sub(1),
            49 => {
                session.view = GuiView::RulesOverview { perspective };
                session.page = 0;
            }
            52 => return Ok(true),
            53 => session.page = session.page.saturating_add(1),
            _ => {}
        },

        GuiView::ConfirmClear => match slot {
            20 | 21 => {
                plugin.matrix.clear_all_rules();
                plugin.persist_and_sync_all();
                let _ = Player::new(player).send(Text::mini(
                    "<aqua><bold>[StealthFilter]</bold></aqua> <green>Cleared all visibility rules.",
                ));
                session.view = GuiView::MainMenu;
                session.page = 0;
            }
            23 | 24 => {
                session.view = GuiView::MainMenu;
                session.page = 0;
            }
            _ => {}
        },

        GuiView::ConfirmUnhide { target, viewer } => match slot {
            20 | 21 => {
                plugin.matrix.show_pair(&target, &viewer);
                plugin.persist_and_sync_all();
                session.view = GuiView::MainMenu;
                session.page = 0;
            }
            23 | 24 => {
                session.view = GuiView::MainMenu;
                session.page = 0;
            }
            _ => {}
        },
    }
    Ok(false)
}

fn build_menu(matrix: &StealthMatrix, session: &mut GuiSession) -> Result<(&'static str, Menu)> {
    session.slot_entries.clear();
    session.pair_entries.clear();

    match session.view.clone() {
        GuiView::MainMenu => {
            let mut names: Vec<String> = if session.show_offline {
                matrix.all_known_names()
            } else {
                let mut online: Vec<String> = matrix
                    .online_players()
                    .into_iter()
                    .map(|(_, n)| n)
                    .collect();
                online.sort();
                online
            };
            names.dedup();

            let max_page = names.len().saturating_sub(1) / PAGE_SLOTS;
            if session.page > max_page {
                session.page = max_page;
            }
            let start = session.page * PAGE_SLOTS;
            let page_slice = names.get(start..).unwrap_or(&[]);

            let mut menu = Menu::chest(
                6,
                text!(
                    "<dark_aqua><bold>StealthFilter</bold></dark_aqua> <dark_gray>• <gray>Admin ({}/{})",
                    session.page + 1,
                    max_page + 1
                ),
            );
            for (idx, name) in page_slice.iter().take(PAGE_SLOTS).enumerate() {
                let is_all = matrix.is_hidden_from_all_name(name);
                let is_blind = matrix.is_blinded_name(name);
                let out_pairs = matrix.viewers_hidden_from_target(name).len();
                let mat = if is_all {
                    "minecraft:ender_eye"
                } else if is_blind {
                    "minecraft:black_dye"
                } else if out_pairs > 0 {
                    "minecraft:phantom_membrane"
                } else {
                    "minecraft:player_head"
                };
                let item = make_item(
                    mat,
                    &format!("<aqua>{name}"),
                    &[
                        format!(
                            "<gray>All-Hidden: {}",
                            if is_all { "<green>YES" } else { "<red>NO" }
                        ),
                        format!(
                            "<gray>Blinded: {}",
                            if is_blind { "<gold>YES" } else { "<red>NO" }
                        ),
                        format!("<gray>Hidden Pairs: <yellow>{out_pairs}"),
                        "<dark_gray>Left-Click: Open Matrix | Right-Click: Toggle All-Hide"
                            .to_owned(),
                    ],
                    is_all || out_pairs > 0,
                )?;
                menu = menu.set(idx as u32, item);
                session.slot_entries.push(name.clone());
            }

            let enabled = matrix.is_enabled();
            menu = menu
                .set(45, nav_item("minecraft:arrow", "<yellow>Previous Page")?)
                .set(
                    46,
                    make_item(
                        if session.show_offline {
                            "minecraft:ender_chest"
                        } else {
                            "minecraft:chest"
                        },
                        if session.show_offline {
                            "<green>Showing: Online + Offline"
                        } else {
                            "<yellow>Showing: Online Only"
                        },
                        &["<gray>Click to toggle offline players".to_owned()],
                        session.show_offline,
                    )?,
                )
                .set(
                    47,
                    make_item(
                        "minecraft:book",
                        "<gold>Active Hide Pairs",
                        &[format!(
                            "<gray>Active pairs: <white>{}",
                            matrix.list_pairs().len()
                        )],
                        false,
                    )?,
                )
                .set(
                    48,
                    make_item(
                        "minecraft:spyglass",
                        "<aqua>Rules Overview",
                        &["<gray>Inspect by Target or Observer".to_owned()],
                        false,
                    )?,
                )
                .set(
                    49,
                    make_item(
                        if enabled {
                            "minecraft:lime_dye"
                        } else {
                            "minecraft:gray_dye"
                        },
                        if enabled {
                            "<green><bold>Engine: ENABLED"
                        } else {
                            "<red><bold>Engine: DISABLED"
                        },
                        &["<gray>Click to toggle visibility engine".to_owned()],
                        enabled,
                    )?,
                )
                .set(
                    50,
                    make_item(
                        "minecraft:barrier",
                        "<red><bold>Clear All Rules",
                        &["<gray>Opens two-step confirmation".to_owned()],
                        false,
                    )?,
                )
                .set(
                    51,
                    make_item(
                        "minecraft:nether_star",
                        "<green>Apply All (Re-Sync)",
                        &["<gray>Synchronizes all online players".to_owned()],
                        false,
                    )?,
                )
                .set(52, nav_item("minecraft:oak_door", "<red>Close")?)
                .set(53, nav_item("minecraft:arrow", "<yellow>Next Page")?);

            Ok(("stealth_main", menu))
        }

        GuiView::PersonalMenu => {
            let mut others: Vec<String> = matrix
                .online_players()
                .into_iter()
                .map(|(_, n)| n)
                .filter(|n| !n.eq_ignore_ascii_case(&session.viewer_name))
                .collect();
            others.sort();
            let max_page = others.len().saturating_sub(1) / PAGE_SLOTS;
            if session.page > max_page {
                session.page = max_page;
            }
            let start = session.page * PAGE_SLOTS;
            let page_slice = others.get(start..).unwrap_or(&[]);

            let mut menu = Menu::chest(
                6,
                text!("<dark_aqua><bold>Personal Stealth</bold></dark_aqua> <dark_gray>• <gray>{}", session.viewer_name),
            );
            for (idx, other) in page_slice.iter().take(PAGE_SLOTS).enumerate() {
                let hidden = matrix.has_pair(&session.viewer_name, other);
                let item = make_item(
                    if hidden {
                        "minecraft:lime_concrete"
                    } else {
                        "minecraft:player_head"
                    },
                    &format!(
                        "{}{other}",
                        if hidden { "<green>" } else { "<white>" }
                    ),
                    &[
                        if hidden {
                            "<green>Hidden from this player".to_owned()
                        } else {
                            "<gray>Visible to this player".to_owned()
                        },
                        "<yellow>Click to toggle".to_owned(),
                    ],
                    hidden,
                )?;
                menu = menu.set(idx as u32, item);
                session.slot_entries.push(other.clone());
            }

            menu = menu
                .set(45, nav_item("minecraft:arrow", "<yellow>Previous Page")?)
                .set(
                    50,
                    make_item(
                        "minecraft:glowstone_dust",
                        "<yellow>Show Myself to Everyone",
                        &["<gray>Clears all your self-hide rules".to_owned()],
                        false,
                    )?,
                )
                .set(52, nav_item("minecraft:oak_door", "<red>Close")?)
                .set(53, nav_item("minecraft:arrow", "<yellow>Next Page")?);

            if session.can_hide_all {
                let all_on = matrix.is_hidden_from_all_name(&session.viewer_name);
                menu = menu.set(
                    48,
                    make_item(
                        if all_on {
                            "minecraft:ender_eye"
                        } else {
                            "minecraft:ender_pearl"
                        },
                        if all_on {
                            "<green>Hide From ALL: ON"
                        } else {
                            "<gray>Hide From ALL: OFF"
                        },
                        &["<gray>Click to toggle global self-stealth".to_owned()],
                        all_on,
                    )?,
                );
            }

            Ok(("stealth_personal", menu))
        }

        GuiView::PlayerMatrix { subject } => {
            let mut others: Vec<String> = matrix
                .all_known_names()
                .into_iter()
                .filter(|n| !n.eq_ignore_ascii_case(&subject))
                .collect();
            others.sort();
            let max_page = others.len().saturating_sub(1) / PAGE_SLOTS;
            if session.page > max_page {
                session.page = max_page;
            }
            let start = session.page * PAGE_SLOTS;
            let page_slice = others.get(start..).unwrap_or(&[]);

            let mut menu = Menu::chest(
                6,
                text!("<dark_aqua><bold>Matrix:</bold></dark_aqua> <dark_gray>{subject}"),
            );
            for (idx, viewer) in page_slice.iter().take(PAGE_SLOTS).enumerate() {
                let hidden = matrix.has_pair(&subject, viewer);
                let item = make_item(
                    if hidden {
                        "minecraft:red_stained_glass_pane"
                    } else {
                        "minecraft:lime_stained_glass_pane"
                    },
                    &format!("<white>{viewer}"),
                    &[
                        if hidden {
                            format!("<red>{viewer} CANNOT see {subject}")
                        } else {
                            format!("<green>{viewer} CAN see {subject}")
                        },
                        "<yellow>Click to toggle".to_owned(),
                    ],
                    hidden,
                )?;
                menu = menu.set(idx as u32, item);
                session.slot_entries.push(viewer.clone());
            }

            let is_all = matrix.is_hidden_from_all_name(&subject);
            let is_blind = matrix.is_blinded_name(&subject);
            menu = menu
                .set(45, nav_item("minecraft:arrow", "<yellow>Previous Page")?)
                .set(
                    47,
                    make_item(
                        "minecraft:ender_eye",
                        if is_all {
                            "<green>Hide From ALL: ON"
                        } else {
                            "<gray>Hide From ALL: OFF"
                        },
                        &["<gray>Click to toggle".to_owned()],
                        is_all,
                    )?,
                )
                .set(
                    48,
                    make_item(
                        "minecraft:ink_sac",
                        if is_blind {
                            "<gold>Blinded: ON"
                        } else {
                            "<gray>Blinded: OFF"
                        },
                        &["<gray>Click to toggle blind mode".to_owned()],
                        is_blind,
                    )?,
                )
                .set(
                    49,
                    make_item(
                        "minecraft:repeater",
                        if session.mutual_mode {
                            "<aqua>Mutual Mode: ON"
                        } else {
                            "<gray>Mutual Mode: OFF"
                        },
                        &["<gray>Also hide/show observer from subject".to_owned()],
                        session.mutual_mode,
                    )?,
                )
                .set(
                    50,
                    make_item(
                        "minecraft:milk_bucket",
                        "<yellow>Reset Subject Rules",
                        &["<gray>Reveal to all & unblind".to_owned()],
                        false,
                    )?,
                )
                .set(51, nav_item("minecraft:spectral_arrow", "<gold>Back")?)
                .set(52, nav_item("minecraft:oak_door", "<red>Close")?)
                .set(53, nav_item("minecraft:arrow", "<yellow>Next Page")?);

            Ok(("stealth_matrix", menu))
        }

        GuiView::ActivePairs => {
            let pairs = matrix.list_pairs();
            let max_page = pairs.len().saturating_sub(1) / PAGE_SLOTS;
            if session.page > max_page {
                session.page = max_page;
            }
            let start = session.page * PAGE_SLOTS;
            let page_slice = pairs.get(start..).unwrap_or(&[]);

            let mut menu = Menu::chest(
                6,
                text!("<gold><bold>Active Hide Pairs</bold></gold> <dark_gray>({} total)", pairs.len()),
            );
            for (idx, pair) in page_slice.iter().take(PAGE_SLOTS).enumerate() {
                let item = make_item(
                    "minecraft:paper",
                    &format!("<aqua>{} <gray>hidden from <yellow>{}", pair.target, pair.viewer),
                    &["<red>Click to reveal / remove pair".to_owned()],
                    false,
                )?;
                menu = menu.set(idx as u32, item);
                session.pair_entries.push(pair.clone());
            }

            menu = menu
                .set(45, nav_item("minecraft:arrow", "<yellow>Previous Page")?)
                .set(49, nav_item("minecraft:spectral_arrow", "<gold>Back")?)
                .set(52, nav_item("minecraft:oak_door", "<red>Close")?)
                .set(53, nav_item("minecraft:arrow", "<yellow>Next Page")?);

            Ok(("stealth_pairs", menu))
        }

        GuiView::RulesOverview { perspective } => {
            let pairs = matrix.list_pairs();
            let mut subjects: Vec<String> = match perspective {
                Perspective::TargetView => pairs.iter().map(|p| p.target.clone()).collect(),
                Perspective::ObserverView => pairs.iter().map(|p| p.viewer.clone()).collect(),
            };
            subjects.sort();
            subjects.dedup();

            let max_page = subjects.len().saturating_sub(1) / PAGE_SLOTS;
            if session.page > max_page {
                session.page = max_page;
            }
            let start = session.page * PAGE_SLOTS;
            let page_slice = subjects.get(start..).unwrap_or(&[]);

            let mode_label = match perspective {
                Perspective::TargetView => "By Hidden Target",
                Perspective::ObserverView => "By Observer",
            };
            let mut menu = Menu::chest(
                6,
                text!("<dark_aqua><bold>Rules Overview</bold></dark_aqua> <dark_gray>• <dark_green>{mode_label}"),
            );
            for (idx, subject) in page_slice.iter().take(PAGE_SLOTS).enumerate() {
                let count = match perspective {
                    Perspective::TargetView => {
                        matrix.viewers_hidden_from_target(subject).len()
                    }
                    Perspective::ObserverView => {
                        matrix.targets_hidden_from_viewer(subject).len()
                    }
                };
                let item = make_item(
                    "minecraft:player_head",
                    &format!("<aqua>{subject}"),
                    &[
                        format!("<gray>Rules: <yellow>{count}"),
                        "<gray>Click to inspect".to_owned(),
                    ],
                    false,
                )?;
                menu = menu.set(idx as u32, item);
                session.slot_entries.push(subject.clone());
            }

            menu = menu
                .set(45, nav_item("minecraft:arrow", "<yellow>Previous Page")?)
                .set(
                    48,
                    make_item(
                        "minecraft:compass",
                        &format!("<gold>Perspective: {mode_label}"),
                        &["<gray>Click to switch perspective".to_owned()],
                        false,
                    )?,
                )
                .set(49, nav_item("minecraft:spectral_arrow", "<gold>Back")?)
                .set(52, nav_item("minecraft:oak_door", "<red>Close")?)
                .set(53, nav_item("minecraft:arrow", "<yellow>Next Page")?);

            Ok(("stealth_overview", menu))
        }

        GuiView::RulesSubGrid {
            perspective,
            subject,
        } => {
            let items = match perspective {
                Perspective::TargetView => matrix.viewers_hidden_from_target(&subject),
                Perspective::ObserverView => matrix.targets_hidden_from_viewer(&subject),
            };
            let max_page = items.len().saturating_sub(1) / PAGE_SLOTS;
            if session.page > max_page {
                session.page = max_page;
            }
            let start = session.page * PAGE_SLOTS;
            let page_slice = items.get(start..).unwrap_or(&[]);

            let mut menu = Menu::chest(
                6,
                text!("<dark_aqua><bold>Rules for:</bold></dark_aqua> <dark_gray>{subject}"),
            );
            for (idx, other) in page_slice.iter().take(PAGE_SLOTS).enumerate() {
                let item = make_item(
                    "minecraft:paper",
                    &format!("<yellow>{other}"),
                    &["<red>Click to remove this pair".to_owned()],
                    false,
                )?;
                menu = menu.set(idx as u32, item);
                session.slot_entries.push(other.clone());
            }

            menu = menu
                .set(45, nav_item("minecraft:arrow", "<yellow>Previous Page")?)
                .set(49, nav_item("minecraft:spectral_arrow", "<gold>Back")?)
                .set(52, nav_item("minecraft:oak_door", "<red>Close")?)
                .set(53, nav_item("minecraft:arrow", "<yellow>Next Page")?);

            Ok(("stealth_subgrid", menu))
        }

        GuiView::ConfirmClear => {
            let mut menu = Menu::chest(6, Text::mini("<red><bold>Confirm: Clear ALL Rules?"));
            let confirm = make_item(
                "minecraft:red_wool",
                "<red><bold>CONFIRM CLEAR ALL",
                &["<gray>Deletes every pair, all-hidden & blind rule!".to_owned()],
                true,
            )?;
            let cancel = make_item(
                "minecraft:green_wool",
                "<green><bold>CANCEL",
                &["<gray>Return to main menu".to_owned()],
                false,
            )?;
            menu = menu.set(20, confirm).set(24, cancel);
            Ok(("stealth_confirm_clear", menu))
        }

        GuiView::ConfirmUnhide { target, viewer } => {
            let mut menu = Menu::chest(
                6,
                text!("<yellow><bold>Confirm Unhide:</bold></yellow> <white>{target} -> {viewer}"),
            );
            let confirm = make_item(
                "minecraft:lime_wool",
                "<green><bold>CONFIRM UNHIDE",
                &[format!("<gray>Reveal {target} to {viewer}")],
                true,
            )?;
            let cancel = make_item(
                "minecraft:red_wool",
                "<red><bold>CANCEL",
                &["<gray>Keep hidden".to_owned()],
                false,
            )?;
            menu = menu.set(20, confirm).set(24, cancel);
            Ok(("stealth_confirm_unhide", menu))
        }
    }
}

fn nav_item(material: &str, label: &str) -> Result<ItemStack> {
    make_item(material, label, &[], false)
}

fn make_item(
    material: &str,
    name_mini: &str,
    lore_mini: &[String],
    glint: bool,
) -> Result<ItemStack> {
    let mut meta = ItemMeta::new().name(Text::mini(name_mini)).glint(glint);
    if !lore_mini.is_empty() {
        let lines: Vec<Text> = lore_mini.iter().map(|s| Text::mini(s)).collect();
        meta = meta.lore(lines);
    }
    ItemStack::of(material, 1)?.with(&meta)
}

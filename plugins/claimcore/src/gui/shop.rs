//! Claim Block Shop & Transaction History GUIs (`GPShop` synthesis).

use std::sync::Arc;

use abi_support::menu::defer_on_player;
use chrono::Utc;
use soulshale_plugin::prelude::*;

use crate::config::CurrencyKind;
use crate::economy;
use crate::gui::{GuiManager, Screen, s_open};
use crate::state::{ChatPrompt, ClaimCoreState};
use crate::tools::build_gui_item;

impl GuiManager {
    pub fn open_shop(&self, st: &ClaimCoreState, ctx: &Ctx<'_>, player: Uuid) -> Result<()> {
        let cfg = st.config.read().clone();
        self.open_shop_state(st, ctx, player, cfg.economy.default_currency, 100)
    }

    pub fn open_shop_state(
        &self,
        st: &ClaimCoreState,
        ctx: &Ctx<'_>,
        player: Uuid,
        currency: CurrencyKind,
        quantity: i64,
    ) -> Result<()> {
        let cfg = st.config.read().clone();
        let g = cfg.integrations.nieko_glyphs_enabled;
        let qty = quantity.clamp(cfg.economy.min_purchase_blocks, cfg.economy.max_purchase_blocks);
        let buy_total = economy::buy_cost(qty, cfg.economy.buy_price_per_block).unwrap_or(0.0);
        let sell_total = economy::sell_refund(qty, cfg.economy.buy_price_per_block, cfg.economy.sell_refund_ratio).unwrap_or(0.0);
        let bal = economy::balance(player, currency);
        let cur_label = match currency {
            CurrencyKind::Money => "Money",
            CurrencyKind::Points => "Points",
            CurrencyKind::Xp => "XP",
        };

        let mut menu = Menu::chest(6, Text::legacy(&st.tr_raw("gui.shop_title")));
        Self::fill_border(&mut menu, 6, g);
        let btn = |m: &mut Menu, slot: u32, mat: &str, name: &str, lore: Vec<String>| {
            if let Some(it) = build_gui_item(mat, name, &lore, false, g) {
                let taken = std::mem::replace(m, Menu::chest(6, Text::plain("")));
                *m = taken.set(slot, it);
            }
        };
        btn(&mut menu, 4, "minecraft:gold_ingot", &format!("&6Quantity: &f{qty} blocks"), vec![
            format!("&7Currency: &b{cur_label} &7(Balance: &a{bal:.2}&7)"),
            format!("&7Buy cost: &e{buy_total:.2}"),
            format!("&7Sell refund: &a{sell_total:.2}"),
        ]);
        btn(&mut menu, 19, "minecraft:red_stained_glass_pane", "&c-500", vec![]);
        btn(&mut menu, 20, "minecraft:orange_stained_glass_pane", "&6-100", vec![]);
        btn(&mut menu, 21, "minecraft:yellow_stained_glass_pane", "&e-50", vec![]);
        btn(&mut menu, 23, "minecraft:lime_stained_glass_pane", "&a+50", vec![]);
        btn(&mut menu, 24, "minecraft:green_stained_glass_pane", "&2+100", vec![]);
        btn(&mut menu, 25, "minecraft:emerald", "&b+500", vec![]);

        btn(&mut menu, 30, "minecraft:emerald_block", &format!("&a&lBUY {qty} BLOCKS"), vec![format!("&7Price: &e{buy_total:.2} {cur_label}")]);
        btn(&mut menu, 31, "minecraft:oak_sign", "&eCustom Quantity", vec!["&7Type exact amount in chat".into()]);
        btn(&mut menu, 32, "minecraft:redstone_block", &format!("&c&lSELL {qty} BLOCKS"), vec![format!("&7Refund: &a{sell_total:.2} {cur_label}")]);
        btn(&mut menu, 40, "minecraft:sunflower", &format!("&bSwitch Currency ({cur_label})"), vec!["&7Money / Points".into()]);
        btn(&mut menu, 49, "minecraft:arrow", "&eBack", vec![]);
        btn(&mut menu, 50, "minecraft:book", "&7History", vec![]);

        self.open_menu(ctx, player, &menu, "shop", 6, Screen::Shop { currency, quantity: qty })
    }

    pub fn open_shop_history(&self, st: &ClaimCoreState, ctx: &Ctx<'_>, player: Uuid) -> Result<()> {
        let g = st.config.read().integrations.nieko_glyphs_enabled;
        let pu = ClaimCoreState::uuid_str(player);
        let txs = st.storage.query_shop_tx(Some(&pu), 28).unwrap_or_default();
        let mut menu = Menu::chest(6, Text::legacy(&st.tr_raw("gui.history_title")));
        Self::fill_border(&mut menu, 6, g);
        let slots: Vec<u32> = (1..=4u32).flat_map(|r| (1..=7u32).map(move |c| r * 9 + c)).collect();
        for (i, tx) in txs.iter().enumerate() {
            if let Some(it) = build_gui_item(
                if tx.tx_type == "buy" { "minecraft:emerald" } else { "minecraft:gold_nugget" },
                &format!("&e{} {} blocks", tx.tx_type.to_uppercase(), tx.quantity),
                &[format!("&7Price: &f{:.2} {}", tx.price, tx.currency)],
                false,
                g,
            ) {
                menu = menu.set(slots[i], it);
            }
        }
        if let Some(back) = build_gui_item("minecraft:arrow", "&eBack", &[], false, g) {
            menu = menu.set(49, back);
        }
        self.open_menu(ctx, player, &menu, "shop_history", 6, Screen::ShopHistory)
    }
}

pub fn handle_click(
    gui: &GuiManager,
    st: &Arc<ClaimCoreState>,
    player: Uuid,
    currency: CurrencyKind,
    quantity: i64,
    su: u32,
) {
    let s = Arc::clone(st);
    let mut next_qty = quantity;
    let mut next_cur = currency;
    match su {
        19 => next_qty = (quantity - 500).max(1),
        20 => next_qty = (quantity - 100).max(1),
        21 => next_qty = (quantity - 50).max(1),
        23 => next_qty = quantity.saturating_add(50),
        24 => next_qty = quantity.saturating_add(100),
        25 => next_qty = quantity.saturating_add(500),
        30 => { execute_tx(st, player, currency, quantity, true); return; }
        31 => { gui.prompt_chat(st, player, ChatPrompt::ShopQuantity { buying: true }, &st.tr_raw("shop.prompt_qty")); return; }
        32 => { execute_tx(st, player, currency, quantity, false); return; }
        40 => {
            next_cur = match currency {
                CurrencyKind::Money => CurrencyKind::Points,
                CurrencyKind::Points => CurrencyKind::Money,
                CurrencyKind::Xp => CurrencyKind::Money,
            };
        }
        49 => { defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_hub(&s, c, player)); Ok(()) }); return; }
        50 => { defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_shop_history(&s, c, player)); Ok(()) }); return; }
        _ => return,
    }
    defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_shop_state(&s, c, player, next_cur, next_qty)); Ok(()) });
}

pub fn execute_tx(st: &ClaimCoreState, player: Uuid, currency: CurrencyKind, qty: i64, buying: bool) {
    let cfg = st.config.read().clone();
    let pname = Player::new(player).name().unwrap_or_default();
    let mut acc = st.ensure_account(player, &pname);
    let cur_s = match currency {
        CurrencyKind::Money => "money",
        CurrencyKind::Points => "points",
        CurrencyKind::Xp => "xp",
    };

    if buying {
        let Ok(cost) = economy::buy_cost(qty, cfg.economy.buy_price_per_block) else {
            return;
        };
        if economy::withdraw(player, currency, cost).is_err() {
            let _ = Player::new(player).send(Text::mini(&st.tr("shop.insufficient_funds", &[("currency", cur_s)])));
            return;
        }
        acc.bonus_blocks = acc.bonus_blocks.saturating_add(qty);
        acc.last_seen_ms = Utc::now().timestamp_millis();
        let _ = st.update_account(player, acc);
        let _ = st.storage.record_shop_tx(&ClaimCoreState::uuid_str(player), &pname, "buy", qty, cur_s, cost, cfg.economy.shop_history_max_entries);
        let _ = Player::new(player).send(Text::mini(&st.tr("shop.bought", &[("qty", &qty.to_string()), ("cost", &format!("{cost:.2} {cur_s}"))])));
        let _ = economy::webhook::send_embed_async(
            cfg.webhook.clone(),
            "ClaimCore Shop Purchase".to_owned(),
            format!("{pname} bought {qty} blocks for {cost:.2} {cur_s}"),
        );
    } else {
        let used = st.used_blocks(&acc.uuid);
        let rem = acc.total_blocks().saturating_sub(used);
        if rem < qty {
            let _ = Player::new(player).send(Text::mini(&st.tr("claims.not_enough_blocks", &[("need", &qty.to_string()), ("have", &rem.to_string())])));
            return;
        }
        let Ok(refund) = economy::sell_refund(qty, cfg.economy.buy_price_per_block, cfg.economy.sell_refund_ratio) else {
            return;
        };
        if economy::deposit(player, currency, refund).is_err() {
            let _ = Player::new(player).send(Text::legacy("&cEconomy deposit failed."));
            return;
        }
        if acc.bonus_blocks >= qty {
            acc.bonus_blocks -= qty;
        } else {
            let rest = qty - acc.bonus_blocks;
            acc.bonus_blocks = 0;
            acc.accrued_blocks = (acc.accrued_blocks - rest).max(0);
        }
        let _ = st.update_account(player, acc);
        let _ = st.storage.record_shop_tx(&ClaimCoreState::uuid_str(player), &pname, "sell", qty, cur_s, refund, cfg.economy.shop_history_max_entries);
        let _ = Player::new(player).send(Text::mini(&st.tr("shop.sold", &[("qty", &qty.to_string()), ("refund", &format!("{refund:.2} {cur_s}"))])));
    }
}

//! Full DeluxeMenus requirement engine.
//!
//! Supports `minimum_requirements`, `stop_at_success`, `deny_commands` (block-level and per-entry),
//! `success_commands`, `optional`, and every requirement type:
//! - `has permission` / `!has permission`
//! - `has permissions` / `!has permissions`
//! - `has money` / `!has money`
//! - `has exp` / `!has exp` (level or total points)
//! - `has item` / `!has item` (material, amount, optional name/lore contains)
//! - `has meta` / `!has meta` (key, type, value)
//! - `string equals` / `string equals ignorecase` / `string contains` (and `!` negated)
//! - `regex matches` (and `!` negated)
//! - Numeric comparators: `>`, `>=`, `<`, `<=`, `==`, `!=`
//! - `is near` (location `"world,x,y,z"` + `distance`)
//! - `javascript` (and `!javascript`) via [`crate::js_eval::eval_bool`]

use regex::Regex;

use crate::config::MetaValue;
use crate::js_eval;
use crate::schema::{RequirementBlock, RequirementEntry};

/// Minimal item snapshot used for `has item` checks.
#[derive(Clone, Debug, Default)]
pub struct InventoryItemInfo {
    /// Namespaced or bare material id (case-insensitive comparison).
    pub material: String,
    /// Stack count.
    pub amount: u32,
    /// Optional plain custom display name.
    pub name: Option<String>,
    /// Optional plain lore lines.
    pub lore: Vec<String>,
}

/// Abstract context queried during requirement evaluation (implemented by live runtime and tests).
pub trait RequirementContext {
    /// Resolves placeholders in `text`.
    fn resolve(&self, text: &str) -> String;
    /// Checks if the viewer holds `permission`.
    fn has_permission(&self, permission: &str) -> bool;
    /// Returns the viewer's current economy balance.
    fn balance(&self) -> f64;
    /// Returns the viewer's experience (`level == true` for level, else total XP points).
    fn exp(&self, level: bool) -> f64;
    /// Returns a snapshot of the viewer's inventory items.
    fn inventory_items(&self) -> Vec<InventoryItemInfo>;
    /// Looks up a player meta entry by key.
    fn meta(&self, key: &str) -> Option<MetaValue>;
    /// Returns the viewer's `(world_name, x, y, z)`.
    fn location(&self) -> Option<(String, f64, f64, f64)>;
}

/// Result of evaluating a [`RequirementBlock`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RequirementOutcome {
    /// Whether the block passed overall.
    pub passed: bool,
    /// Actions to run (either deny or success commands from failing entries / block).
    pub actions: Vec<String>,
}

/// Evaluates an entire [`RequirementBlock`].
pub fn evaluate_block(block: &RequirementBlock, ctx: &dyn RequirementContext) -> RequirementOutcome {
    if block.requirements.is_empty() {
        return RequirementOutcome {
            passed: true,
            actions: block.success_commands.clone(),
        };
    }

    let required_non_optional = block.requirements.iter().filter(|r| !r.optional).count();
    let target_passes = block
        .minimum_requirements
        .unwrap_or(required_non_optional)
        .min(block.requirements.len());

    let mut passed_count = 0usize;
    let mut hard_failed = false;
    let mut deny_actions = Vec::new();
    let mut success_actions = Vec::new();

    for entry in &block.requirements {
        let ok = evaluate_entry(entry, ctx);
        if ok {
            passed_count += 1;
            success_actions.extend(entry.success_commands.iter().cloned());
            if block.stop_at_success && passed_count >= target_passes && !hard_failed {
                break;
            }
        } else {
            deny_actions.extend(entry.deny_commands.iter().cloned());
            if block.minimum_requirements.is_none() && !entry.optional {
                hard_failed = true;
            }
        }
    }

    let passed = if block.minimum_requirements.is_some() {
        passed_count >= target_passes
    } else {
        !hard_failed
    };

    if passed {
        let mut actions = success_actions;
        actions.extend(block.success_commands.iter().cloned());
        RequirementOutcome {
            passed: true,
            actions,
        }
    } else {
        let mut actions = deny_actions;
        actions.extend(block.deny_commands.iter().cloned());
        RequirementOutcome {
            passed: false,
            actions,
        }
    }
}

/// Evaluates a single [`RequirementEntry`].
pub fn evaluate_entry(entry: &RequirementEntry, ctx: &dyn RequirementContext) -> bool {
    let raw = match entry.req_type.as_str() {
        "has permission" => entry
            .permission
            .as_deref()
            .map(|p| ctx.has_permission(&ctx.resolve(p)))
            .unwrap_or(false),
        "has permissions" => {
            if !entry.permissions.is_empty() {
                entry
                    .permissions
                    .iter()
                    .all(|p| ctx.has_permission(&ctx.resolve(p)))
            } else {
                entry
                    .permission
                    .as_deref()
                    .map(|p| ctx.has_permission(&ctx.resolve(p)))
                    .unwrap_or(false)
            }
        }
        "has money" => {
            let needed = entry
                .amount
                .as_deref()
                .map(|s| parse_number(&ctx.resolve(s)))
                .unwrap_or(Some(0.0))
                .unwrap_or(f64::INFINITY);
            ctx.balance() >= needed
        }
        "has exp" => {
            let needed = entry
                .amount
                .as_deref()
                .map(|s| parse_number(&ctx.resolve(s)))
                .unwrap_or(Some(0.0))
                .unwrap_or(f64::INFINITY);
            ctx.exp(entry.level) >= needed
        }
        "has item" => eval_has_item(entry, ctx),
        "has meta" => eval_has_meta(entry, ctx),
        "string equals" => {
            let inp = ctx.resolve(entry.input.as_deref().unwrap_or(""));
            let out = ctx.resolve(entry.output.as_deref().unwrap_or(""));
            inp == out
        }
        "string equals ignorecase" => {
            let inp = ctx.resolve(entry.input.as_deref().unwrap_or(""));
            let out = ctx.resolve(entry.output.as_deref().unwrap_or(""));
            inp.eq_ignore_ascii_case(&out)
        }
        "string contains" => {
            let inp = ctx.resolve(entry.input.as_deref().unwrap_or(""));
            let out = ctx.resolve(entry.output.as_deref().unwrap_or(""));
            inp.contains(&out)
        }
        "regex matches" => {
            let inp = ctx.resolve(entry.input.as_deref().unwrap_or(""));
            let pat = ctx.resolve(entry.regex.as_deref().unwrap_or(""));
            Regex::new(&pat).map(|re| re.is_match(&inp)).unwrap_or(false)
        }
        ">" | ">=" | "<" | "<=" | "==" | "!=" => {
            let inp = parse_number(&ctx.resolve(entry.input.as_deref().unwrap_or("")));
            let out = parse_number(&ctx.resolve(entry.output.as_deref().unwrap_or("")));
            match (inp, out) {
                (Some(a), Some(b)) => match entry.req_type.as_str() {
                    ">" => a > b,
                    ">=" => a >= b,
                    "<" => a < b,
                    "<=" => a <= b,
                    "==" => (a - b).abs() < 1e-9,
                    "!=" => (a - b).abs() >= 1e-9,
                    _ => false,
                },
                _ => false,
            }
        }
        "is near" => eval_is_near(entry, ctx),
        "javascript" => {
            let raw_expr = entry.expression.as_deref().unwrap_or("");
            let resolved = ctx.resolve(raw_expr);
            js_eval::eval_bool(&resolved).unwrap_or(false)
        }
        _ => false,
    };

    if entry.inverted { !raw } else { raw }
}

fn eval_has_item(entry: &RequirementEntry, ctx: &dyn RequirementContext) -> bool {
    let target_mat = ctx
        .resolve(entry.material.as_deref().unwrap_or(""))
        .trim()
        .to_ascii_lowercase();
    if target_mat.is_empty() {
        return false;
    }
    let normalized_target = target_mat
        .strip_prefix("minecraft:")
        .unwrap_or(&target_mat);
    let needed_amount = entry
        .amount
        .as_deref()
        .and_then(|s| parse_number(&ctx.resolve(s)))
        .map(|v| v.max(0.0) as u32)
        .unwrap_or(1);
    let name_filter = entry
        .name_contains
        .as_deref()
        .map(|s| ctx.resolve(s).to_ascii_lowercase());
    let lore_filters: Option<Vec<String>> = entry.lore_contains.as_ref().map(|lines| {
        lines
            .iter()
            .map(|l| ctx.resolve(l).to_ascii_lowercase())
            .collect()
    });

    let mut total = 0u32;
    for item in ctx.inventory_items() {
        let imat = item.material.to_ascii_lowercase();
        let norm_item = imat.strip_prefix("minecraft:").unwrap_or(&imat);
        if norm_item != normalized_target {
            continue;
        }
        if let Some(ref nf) = name_filter {
            let matches_name = item
                .name
                .as_deref()
                .map(|n| n.to_ascii_lowercase().contains(nf))
                .unwrap_or(false);
            if !matches_name {
                continue;
            }
        }
        if let Some(ref lfs) = lore_filters {
            let joined = item.lore.join("\n").to_ascii_lowercase();
            if !lfs.iter().all(|lf| joined.contains(lf)) {
                continue;
            }
        }
        total = total.saturating_add(item.amount);
        if total >= needed_amount {
            return true;
        }
    }
    total >= needed_amount
}

fn eval_has_meta(entry: &RequirementEntry, ctx: &dyn RequirementContext) -> bool {
    let Some(raw_key) = entry.key.as_deref() else {
        return false;
    };
    let key = ctx.resolve(raw_key);
    let Some(stored) = ctx.meta(&key) else {
        return false;
    };
    let Some(raw_expected) = entry.value.as_deref() else {
        return true;
    };
    let expected = ctx.resolve(raw_expected);
    match entry
        .meta_type
        .as_deref()
        .unwrap_or("STRING")
        .to_ascii_uppercase()
        .as_str()
    {
        "INTEGER" | "INT" | "LONG" | "DOUBLE" | "FLOAT" | "NUMBER" => {
            match (stored.as_f64(), parse_number(&expected)) {
                (Some(a), Some(b)) => (a - b).abs() < 1e-9,
                _ => false,
            }
        }
        "BOOLEAN" | "BOOL" => stored
            .display_string()
            .eq_ignore_ascii_case(expected.trim()),
        _ => stored.display_string() == expected,
    }
}

fn eval_is_near(entry: &RequirementEntry, ctx: &dyn RequirementContext) -> bool {
    let Some((player_world, px, py, pz)) = ctx.location() else {
        return false;
    };
    let Some(raw_loc) = entry.location.as_deref() else {
        return false;
    };
    let resolved = ctx.resolve(raw_loc);
    let parts: Vec<&str> = resolved.split(',').map(str::trim).collect();
    if parts.len() != 4 {
        return false;
    }
    if !parts[0].eq_ignore_ascii_case(&player_world) {
        return false;
    }
    let (Ok(x), Ok(y), Ok(z)) = (
        parts[1].parse::<f64>(),
        parts[2].parse::<f64>(),
        parts[3].parse::<f64>(),
    ) else {
        return false;
    };
    let max_dist = entry.distance.unwrap_or(10.0);
    let dx = px - x;
    let dy = py - y;
    let dz = pz - z;
    (dx * dx + dy * dy + dz * dz).sqrt() <= max_dist
}

/// Parses a numeric string tolerating commas and whitespace.
#[must_use]
pub fn parse_number(s: &str) -> Option<f64> {
    let cleaned = s.trim().replace(',', "");
    if cleaned.is_empty() {
        return None;
    }
    cleaned.parse::<f64>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    struct MockCtx {
        perms: HashSet<String>,
        money: f64,
        xp_points: f64,
        xp_level: f64,
        items: Vec<InventoryItemInfo>,
        meta: HashMap<String, MetaValue>,
        placeholders: HashMap<String, String>,
        loc: Option<(String, f64, f64, f64)>,
    }

    impl RequirementContext for MockCtx {
        fn resolve(&self, text: &str) -> String {
            let mut out = text.to_owned();
            for (k, v) in &self.placeholders {
                out = out.replace(k, v);
            }
            out
        }
        fn has_permission(&self, permission: &str) -> bool {
            self.perms.contains(permission)
        }
        fn balance(&self) -> f64 {
            self.money
        }
        fn exp(&self, level: bool) -> f64 {
            if level { self.xp_level } else { self.xp_points }
        }
        fn inventory_items(&self) -> Vec<InventoryItemInfo> {
            self.items.clone()
        }
        fn meta(&self, key: &str) -> Option<MetaValue> {
            self.meta.get(key).cloned()
        }
        fn location(&self) -> Option<(String, f64, f64, f64)> {
            self.loc.clone()
        }
    }

    fn base_ctx() -> MockCtx {
        let mut perms = HashSet::new();
        perms.insert("vip.use".into());
        let mut placeholders = HashMap::new();
        placeholders.insert("%statistic_hours_played%".into(), "12".into());
        placeholders.insert("%playerpoints_points%".into(), "200".into());
        placeholders.insert("%rank%".into(), "Hero".into());
        let mut meta = HashMap::new();
        meta.insert("tier".into(), MetaValue::Integer(3));
        MockCtx {
            perms,
            money: 500.0,
            xp_points: 1200.0,
            xp_level: 30.0,
            items: vec![InventoryItemInfo {
                material: "minecraft:gold_block".into(),
                amount: 16,
                name: Some("Shiny Gold".into()),
                lore: vec!["rare".into()],
            }],
            meta,
            placeholders,
            loc: Some(("world".into(), 10.0, 64.0, 10.0)),
        }
    }

    #[test]
    fn all_requirement_types_and_inversion_work() {
        let ctx = base_ctx();
        let make = |t: &str, inv: bool| RequirementEntry {
            name: "r".into(),
            req_type: t.into(),
            inverted: inv,
            ..RequirementEntry::default()
        };

        assert!(evaluate_entry(
            &RequirementEntry {
                permission: Some("vip.use".into()),
                ..make("has permission", false)
            },
            &ctx
        ));
        assert!(evaluate_entry(
            &RequirementEntry {
                permission: Some("admin.use".into()),
                ..make("has permission", true)
            },
            &ctx
        ));
        assert!(evaluate_entry(
            &RequirementEntry {
                amount: Some("500".into()),
                ..make("has money", false)
            },
            &ctx
        ));
        assert!(!evaluate_entry(
            &RequirementEntry {
                amount: Some("600".into()),
                ..make("has money", false)
            },
            &ctx
        ));
        assert!(evaluate_entry(
            &RequirementEntry {
                amount: Some("30".into()),
                level: true,
                ..make("has exp", false)
            },
            &ctx
        ));
        assert!(evaluate_entry(
            &RequirementEntry {
                material: Some("GOLD_BLOCK".into()),
                amount: Some("10".into()),
                ..make("has item", false)
            },
            &ctx
        ));
        assert!(evaluate_entry(
            &RequirementEntry {
                key: Some("tier".into()),
                meta_type: Some("INTEGER".into()),
                value: Some("3".into()),
                ..make("has meta", false)
            },
            &ctx
        ));
        assert!(evaluate_entry(
            &RequirementEntry {
                input: Some("%rank%".into()),
                output: Some("hero".into()),
                ..make("string equals ignorecase", false)
            },
            &ctx
        ));
        assert!(evaluate_entry(
            &RequirementEntry {
                input: Some("%rank%".into()),
                output: Some("er".into()),
                ..make("string contains", false)
            },
            &ctx
        ));
        assert!(evaluate_entry(
            &RequirementEntry {
                input: Some("%rank%".into()),
                regex: Some("^H[a-z]+$".into()),
                ..make("regex matches", false)
            },
            &ctx
        ));
        assert!(evaluate_entry(
            &RequirementEntry {
                input: Some("%statistic_hours_played%".into()),
                output: Some("10".into()),
                ..make(">=", false)
            },
            &ctx
        ));
        assert!(evaluate_entry(
            &RequirementEntry {
                location: Some("world,12,64,10".into()),
                distance: Some(5.0),
                ..make("is near", false)
            },
            &ctx
        ));
        assert!(evaluate_entry(
            &RequirementEntry {
                expression: Some("%playerpoints_points% >= 150".into()),
                ..make("javascript", false)
            },
            &ctx
        ));
    }

    #[test]
    fn minimum_requirements_and_deny_commands_work() {
        let ctx = base_ctx();
        let block = RequirementBlock {
            minimum_requirements: Some(1),
            stop_at_success: true,
            deny_commands: vec!["[message] denied".into()],
            success_commands: vec!["[message] ok".into()],
            requirements: vec![
                RequirementEntry {
                    name: "fail".into(),
                    req_type: "has money".into(),
                    amount: Some("9999".into()),
                    deny_commands: vec!["[message] no money".into()],
                    ..RequirementEntry::default()
                },
                RequirementEntry {
                    name: "pass".into(),
                    req_type: "has permission".into(),
                    permission: Some("vip.use".into()),
                    ..RequirementEntry::default()
                },
            ],
        };
        let out = evaluate_block(&block, &ctx);
        assert!(out.passed);
        assert_eq!(out.actions, vec!["[message] ok".to_owned()]);
    }
}

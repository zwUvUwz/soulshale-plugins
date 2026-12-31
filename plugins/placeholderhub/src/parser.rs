//! Core PlaceholderAPI-compatible parser engine.
//!
//! Supports:
//! - `%<id>_<params>%` and `%<id>%`
//! - Nested bracket placeholders `{<id>_<params>}` inside parameters (inner-to-outer)
//! - Bracket-only resolution mode (`{<id>_<params>}`)
//! - Relational placeholders `%rel_<id>_<params>%` (two-player resolution)
//! - Cycle detection and max recursion depth guard (default 8)

use std::collections::HashSet;

use uuid::Uuid;

use crate::config::HubConfig;
use crate::registry::{ExpansionRegistry, ResolveEnv};

/// Resolution mode flags.
pub const FLAG_BRACKETS: u32 = 1 << 0;
/// Disables recursive evaluation of resolved values.
pub const FLAG_NO_RECURSION: u32 = 1 << 1;

/// Hard cap on total placeholder evaluations per top-level resolve call (prevents exponential DoS).
const MAX_EVAL_BUDGET: usize = 512;
/// Hard cap on total emitted output bytes per top-level resolve call.
const MAX_OUTPUT_BYTES: usize = 64 * 1024;

/// Tracks active keys, depth, and total budget to prevent infinite loops or exponential amplification.
struct Guard<'a> {
    depth: usize,
    max_depth: usize,
    remaining_evals: usize,
    active: HashSet<String>,
    no_recursion: bool,
    cfg: &'a HubConfig,
}

impl<'a> Guard<'a> {
    fn new(cfg: &'a HubConfig, no_recursion: bool) -> Self {
        Self {
            depth: 0,
            max_depth: cfg.max_depth.clamp(1, 32),
            remaining_evals: MAX_EVAL_BUDGET,
            active: HashSet::new(),
            no_recursion,
            cfg,
        }
    }

    fn consume_eval(&mut self) -> bool {
        if self.remaining_evals == 0 {
            return false;
        }
        self.remaining_evals -= 1;
        true
    }
}

/// Resolves standard `%id_params%` placeholders (including nested `{id_params}` inside params).
pub fn resolve_percent(
    registry: &ExpansionRegistry,
    env: &dyn ResolveEnv,
    cfg: &HubConfig,
    player: Option<Uuid>,
    text: &str,
) -> String {
    let mut guard = Guard::new(cfg, false);
    resolve_percent_inner(registry, env, player, None, text, &mut guard)
}

/// Resolves bracket-only `{id_params}` placeholders (inner-to-outer).
pub fn resolve_brackets(
    registry: &ExpansionRegistry,
    env: &dyn ResolveEnv,
    cfg: &HubConfig,
    player: Option<Uuid>,
    text: &str,
) -> String {
    let mut guard = Guard::new(cfg, false);
    resolve_brackets_inner(registry, env, player, None, text, &mut guard)
}

/// Resolves placeholders according to `flags` (`FLAG_BRACKETS`, `FLAG_NO_RECURSION`).
pub fn resolve_with_flags(
    registry: &ExpansionRegistry,
    env: &dyn ResolveEnv,
    cfg: &HubConfig,
    player: Option<Uuid>,
    text: &str,
    flags: u32,
) -> String {
    let no_recursion = (flags & FLAG_NO_RECURSION) != 0;
    let mut guard = Guard::new(cfg, no_recursion);
    if (flags & FLAG_BRACKETS) != 0 {
        resolve_brackets_inner(registry, env, player, None, text, &mut guard)
    } else {
        resolve_percent_inner(registry, env, player, None, text, &mut guard)
    }
}

/// Resolves relational `%rel_<id>_<params>%` placeholders using two players (and also resolves
/// regular `%<id>_<params>%` for `player_one`).
pub fn resolve_relational(
    registry: &ExpansionRegistry,
    env: &dyn ResolveEnv,
    cfg: &HubConfig,
    player_one: Option<Uuid>,
    player_two: Option<Uuid>,
    text: &str,
) -> String {
    let mut guard = Guard::new(cfg, false);
    resolve_percent_inner(registry, env, player_one, player_two, text, &mut guard)
}

/// Resolves a single placeholder identifier and parameter string directly.
pub fn resolve_single(
    registry: &ExpansionRegistry,
    env: &dyn ResolveEnv,
    cfg: &HubConfig,
    player: Option<Uuid>,
    id: &str,
    params: &str,
) -> Option<String> {
    let mut guard = Guard::new(cfg, false);
    let resolved_params = if params.contains('{') {
        resolve_brackets_inner(registry, env, player, None, params, &mut guard)
    } else {
        params.to_owned()
    };
    let lower_id = id.to_ascii_lowercase();
    let val = registry
        .resolve_one(&lower_id, env, cfg, player, &resolved_params)
        .or_else(|| env.external_placeholder(&lower_id, &resolved_params, player))?;
    if !guard.no_recursion && val.contains('%') && guard.depth < guard.max_depth {
        let key = format!("{lower_id}:{resolved_params}");
        guard.active.insert(key.clone());
        guard.depth += 1;
        let out = resolve_percent_inner(registry, env, player, None, &val, &mut guard);
        guard.depth -= 1;
        guard.active.remove(&key);
        Some(out)
    } else {
        Some(val)
    }
}

fn split_id_params(token: &str) -> (&str, &str) {
    match token.split_once('_') {
        Some((id, params)) => (id, params),
        None => (token, ""),
    }
}

fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
}

fn resolve_percent_inner(
    registry: &ExpansionRegistry,
    env: &dyn ResolveEnv,
    player: Option<Uuid>,
    target: Option<Uuid>,
    text: &str,
    guard: &mut Guard<'_>,
) -> String {
    if !text.contains('%') || guard.depth >= guard.max_depth {
        return text.to_owned();
    }

    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    while i < len {
        if bytes[i] != b'%' {
            let ch = text[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }

        // Find matching closing '%', skipping over `{...}` nested regions so `%math_{a}%` works.
        let start = i + 1;
        let mut j = start;
        let mut brace_depth = 0usize;
        let mut found_end = None;
        while j < len {
            match bytes[j] {
                b'{' => brace_depth += 1,
                b'}' if brace_depth > 0 => brace_depth -= 1,
                b'%' if brace_depth == 0 => {
                    found_end = Some(j);
                    break;
                }
                b'\n' | b'\r' => break,
                _ => {}
            }
            j += 1;
        }

        let Some(end) = found_end else {
            out.push('%');
            i += 1;
            continue;
        };

        let raw_token = &text[start..end];
        if raw_token.is_empty() {
            // `%%`: keep first `%` and re-evaluate starting from the second `%` so `%%player_name%` resolves.
            out.push('%');
            i = end;
            continue;
        }

        // Resolve nested `{...}` inside token before splitting/evaluating.
        let resolved_token = if raw_token.contains('{') && !guard.no_recursion {
            if guard.depth + 1 >= guard.max_depth {
                raw_token.to_owned()
            } else {
                guard.depth += 1;
                let inner = resolve_brackets_inner(registry, env, player, target, raw_token, guard);
                guard.depth -= 1;
                inner
            }
        } else {
            raw_token.to_owned()
        };

        let resolved = eval_token(registry, env, player, target, &resolved_token, guard);
        match resolved {
            Some(value) => {
                if out.len().saturating_add(value.len()) <= MAX_OUTPUT_BYTES {
                    out.push_str(&value);
                } else {
                    let avail = MAX_OUTPUT_BYTES.saturating_sub(out.len());
                    let mut cut = avail;
                    while cut > 0 && !value.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    out.push_str(&value[..cut]);
                    return out;
                }
                i = end + 1;
            }
            None => {
                // Unknown placeholder stays intact; advance carefully so `%foo %player_name%`
                // still resolves `%player_name%`.
                if raw_token.contains(' ') && !raw_token.contains('{') {
                    out.push('%');
                    i += 1;
                } else {
                    out.push('%');
                    out.push_str(raw_token);
                    out.push('%');
                    i = end + 1;
                }
            }
        }
    }

    out
}

fn resolve_brackets_inner(
    registry: &ExpansionRegistry,
    env: &dyn ResolveEnv,
    player: Option<Uuid>,
    target: Option<Uuid>,
    text: &str,
    guard: &mut Guard<'_>,
) -> String {
    if !text.contains('{') || guard.depth >= guard.max_depth {
        return text.to_owned();
    }

    let mut current = text.to_owned();
    let mut passes = 0usize;
    let max_passes = guard.max_depth.saturating_mul(2).max(4);

    while passes < max_passes && guard.depth < guard.max_depth {
        // Find the innermost `{...}` pair (last `{` before its first `}`).
        let mut changed = false;
        let mut out = String::with_capacity(current.len());
        let bytes = current.as_bytes();
        let len = bytes.len();
        let mut i = 0;

        while i < len {
            if bytes[i] == b'{' {
                let mut j = i + 1;
                let mut nested = false;
                let mut close = None;
                while j < len {
                    match bytes[j] {
                        b'{' => {
                            nested = true;
                            break;
                        }
                        b'}' => {
                            close = Some(j);
                            break;
                        }
                        b'\n' | b'\r' => break,
                        _ => {}
                    }
                    j += 1;
                }

                if nested {
                    out.push('{');
                    i += 1;
                    continue;
                }

                if let Some(end) = close {
                    let token = &current[i + 1..end];
                    if let Some(val) = eval_token(registry, env, player, target, token, guard) {
                        if out.len().saturating_add(val.len()) > MAX_OUTPUT_BYTES {
                            let avail = MAX_OUTPUT_BYTES.saturating_sub(out.len());
                            let mut cut = avail;
                            while cut > 0 && !val.is_char_boundary(cut) {
                                cut -= 1;
                            }
                            out.push_str(&val[..cut]);
                            return out;
                        }
                        out.push_str(&val);
                        i = end + 1;
                        changed = true;
                        continue;
                    }
                    out.push('{');
                    out.push_str(token);
                    out.push('}');
                    i = end + 1;
                    continue;
                }
            }
            let ch = current[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8();
        }

        if !changed {
            return out;
        }
        current = out;
        passes += 1;
    }

    current
}

fn eval_token(
    registry: &ExpansionRegistry,
    env: &dyn ResolveEnv,
    player: Option<Uuid>,
    target: Option<Uuid>,
    token: &str,
    guard: &mut Guard<'_>,
) -> Option<String> {
    if guard.depth >= guard.max_depth || token.is_empty() || !guard.consume_eval() {
        return None;
    }

    // Check relational prefix `rel_<id>_<params>`.
    if let Some(rest) = token.strip_prefix("rel_").or_else(|| token.strip_prefix("REL_")) {
        let (rel_id, rel_params) = split_id_params(rest);
        if is_valid_id(rel_id) {
            let lower_id = rel_id.to_ascii_lowercase();
            let cycle_key = format!("rel:{lower_id}:{rel_params}");
            if guard.active.contains(&cycle_key) {
                return None;
            }
            let value =
                registry.resolve_relational_one(&lower_id, env, guard.cfg, player, target, rel_params)?;
            if !guard.no_recursion && (value.contains('%') || value.contains('{')) {
                guard.active.insert(cycle_key.clone());
                guard.depth += 1;
                let expanded = resolve_percent_inner(registry, env, player, target, &value, guard);
                guard.depth -= 1;
                guard.active.remove(&cycle_key);
                return Some(expanded);
            }
            return Some(value);
        }
    }

    let (raw_id, params) = split_id_params(token);
    if !is_valid_id(raw_id) {
        return None;
    }
    let lower_id = raw_id.to_ascii_lowercase();
    let cycle_key = format!("{lower_id}:{params}");
    if guard.active.contains(&cycle_key) {
        return None;
    }

    let value = registry
        .resolve_one(&lower_id, env, guard.cfg, player, params)
        .or_else(|| env.external_placeholder(&lower_id, params, player))?;
    if !guard.no_recursion && value.contains('%') {
        guard.active.insert(cycle_key.clone());
        guard.depth += 1;
        let expanded = resolve_percent_inner(registry, env, player, target, &value, guard);
        guard.depth -= 1;
        guard.active.remove(&cycle_key);
        Some(expanded)
    } else {
        Some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::{Expansion, MockEnv};

    struct TestExp;
    impl Expansion for TestExp {
        fn id(&self) -> &'static str {
            "test"
        }
        fn resolve(
            &self,
            _env: &dyn ResolveEnv,
            _cfg: &HubConfig,
            _player: Option<Uuid>,
            params: &str,
        ) -> Option<String> {
            match params {
                "a" => Some("alpha".to_owned()),
                "b" => Some("42".to_owned()),
                "key" => Some("a".to_owned()),
                "self" => Some("%test_self%".to_owned()),
                "ping" => Some("%test_pong%".to_owned()),
                "pong" => Some("%test_ping%".to_owned()),
                "deep" => Some("%test_deep_x%".to_owned()),
                p if p.starts_with("deep_") => Some(format!("%test_{p}_x%")),
                p if p.starts_with("echo_") => Some(format!("[{}]", &p[5..])),
                _ => None,
            }
        }
        fn resolve_relational(
            &self,
            _env: &dyn ResolveEnv,
            _cfg: &HubConfig,
            one: Option<Uuid>,
            two: Option<Uuid>,
            params: &str,
        ) -> Option<String> {
            if params == "same" {
                Some(if one == two { "yes" } else { "no" }.to_owned())
            } else {
                None
            }
        }
    }

    fn setup() -> (ExpansionRegistry, MockEnv, HubConfig) {
        let reg = ExpansionRegistry::new();
        reg.register(Box::new(TestExp), true);
        (reg, MockEnv::default(), HubConfig::default())
    }

    #[test]
    fn resolves_basic_and_unknown_placeholders() {
        let (reg, env, cfg) = setup();
        assert_eq!(
            resolve_percent(&reg, &env, &cfg, None, "Hi %test_a% / %unknown_x% / %TEST_b%!"),
            "Hi alpha / %unknown_x% / 42!"
        );
    }

    #[test]
    fn resolves_nested_brackets_inner_to_outer() {
        let (reg, env, cfg) = setup();
        assert_eq!(
            resolve_percent(&reg, &env, &cfg, None, "%test_echo_{test_a}%"),
            "[alpha]"
        );
        assert_eq!(
            resolve_brackets(&reg, &env, &cfg, None, "{test_echo_{test_b}}"),
            "[42]"
        );
        assert_eq!(
            resolve_percent(&reg, &env, &cfg, None, "%test_{test_key}%"),
            "alpha"
        );
    }

    #[test]
    fn protects_against_direct_and_indirect_cycles_and_depth() {
        let (reg, env, cfg) = setup();
        assert_eq!(resolve_percent(&reg, &env, &cfg, None, "%test_self%"), "%test_self%");
        let ping_pong = resolve_percent(&reg, &env, &cfg, None, "%test_ping%");
        assert!(ping_pong.starts_with('%') && ping_pong.ends_with('%'));
        let deep = resolve_percent(&reg, &env, &cfg, None, "%test_deep%");
        assert!(deep.len() < 128);
    }

    #[test]
    fn resolves_relational_two_player_placeholders() {
        let (reg, env, cfg) = setup();
        let u1 = Uuid::from_u128(1);
        let u2 = Uuid::from_u128(2);
        assert_eq!(
            resolve_relational(&reg, &env, &cfg, Some(u1), Some(u1), "%rel_test_same%"),
            "yes"
        );
        assert_eq!(
            resolve_relational(&reg, &env, &cfg, Some(u1), Some(u2), "%rel_test_same%"),
            "no"
        );
    }

    #[test]
    fn handles_adjacent_percent_signs_and_unclosed_percent() {
        let (reg, env, cfg) = setup();
        assert_eq!(resolve_percent(&reg, &env, &cfg, None, "%%test_a%"), "%alpha");
        assert_eq!(resolve_percent(&reg, &env, &cfg, None, "100% %test_b%"), "100% 42");
        assert_eq!(resolve_percent(&reg, &env, &cfg, None, "%unclosed"), "%unclosed");
    }
}

//! TAB 6.3.0 `display-condition` and `disable-condition` evaluator.
//!
//! Supports:
//! - Compound `AND` (`;`) and `OR` (`|`)
//! - Permission checks: `permission:<node>` and `!permission:<node>`
//! - Comparisons after placeholder expansion: `!=`, `>=`, `<=`, `>`, `<`, `=`, `|-` (starts with),
//!   `-|` (ends with), `<-` (contains), `!<-` (does not contain)
//! - Negation prefix `!` on any sub-condition

/// Context callbacks required to evaluate a TAB condition expression.
pub trait ConditionContext {
    /// Resolves all placeholders (`%world%`, `%player%`, `%ping%`, etc.) inside `text`.
    fn resolve(&self, text: &str) -> String;
    /// Checks whether the subject player has the given permission node.
    fn has_permission(&self, node: &str) -> bool;
}

/// Evaluates a TAB condition expression (e.g. `'%player-version-id%>=765;%bedrock%=false'`
/// or `'%world%=ignoredworld|%world%=build'`).
///
/// An empty/whitespace expression evaluates to `true`.
pub fn evaluate_condition<C: ConditionContext>(expr: &str, ctx: &C) -> bool {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return true;
    }

    // TAB treats `|` as OR and `;` as AND (OR has lower precedence than AND, matching TAB).
    // Avoid splitting on `|-` (starts-with) and `-|` (ends-with) operators.
    let or_parts = split_or_clauses(trimmed);
    if or_parts.len() > 1 {
        return or_parts
            .into_iter()
            .any(|part| evaluate_and_group(part, ctx));
    }

    evaluate_and_group(trimmed, ctx)
}

fn split_or_clauses(expr: &str) -> Vec<&str> {
    let bytes = expr.as_bytes();
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'|' {
            let prev_is_dash = i > 0 && bytes[i - 1] == b'-';
            let next_is_dash = i + 1 < bytes.len() && bytes[i + 1] == b'-';
            if !prev_is_dash && !next_is_dash {
                parts.push(&expr[start..i]);
                start = i + 1;
            }
        }
        i += 1;
    }
    parts.push(&expr[start..]);
    parts
}

/// Evaluates a `display-condition` (`None` => `true`, meaning always displayed).
pub fn evaluate_display_condition<C: ConditionContext>(
    condition: Option<&str>,
    ctx: &C,
) -> bool {
    match condition {
        Some(expr) if !expr.trim().is_empty() => evaluate_condition(expr, ctx),
        _ => true,
    }
}

/// Evaluates a `disable-condition` (`None` => `false`, meaning not disabled).
pub fn evaluate_disable_condition<C: ConditionContext>(
    condition: Option<&str>,
    ctx: &C,
) -> bool {
    match condition {
        Some(expr) if !expr.trim().is_empty() => evaluate_condition(expr, ctx),
        _ => false,
    }
}

/// Evaluates a list of sub-conditions combined with AND (`is_or = false`) or OR (`is_or = true`).
pub fn evaluate_condition_list<C: ConditionContext>(
    conditions: &[String],
    is_or: bool,
    ctx: &C,
) -> bool {
    if conditions.is_empty() {
        return true;
    }
    if is_or {
        conditions.iter().any(|c| evaluate_condition(c, ctx))
    } else {
        conditions.iter().all(|c| evaluate_condition(c, ctx))
    }
}

fn evaluate_and_group<C: ConditionContext>(group: &str, ctx: &C) -> bool {
    group
        .split(';')
        .all(|atom| evaluate_atom(atom.trim(), ctx))
}

fn evaluate_atom<C: ConditionContext>(atom: &str, ctx: &C) -> bool {
    if atom.is_empty() {
        return true;
    }

    // Negated permission check: `!permission:node`
    if let Some(node) = atom.strip_prefix("!permission:") {
        return !ctx.has_permission(node.trim());
    }
    // Positive permission check: `permission:node`
    if let Some(node) = atom.strip_prefix("permission:") {
        return ctx.has_permission(node.trim());
    }

    // Check operators in longest-first order so `!=`, `>=`, `<=`, `!<-` match before `=`, `>`, `<`, `<-`.
    if let Some((lhs, rhs)) = atom.split_once("!<-") {
        let l = ctx.resolve(lhs.trim());
        let r = ctx.resolve(rhs.trim());
        return !l.contains(&r);
    }
    if let Some((lhs, rhs)) = atom.split_once("<-") {
        let l = ctx.resolve(lhs.trim());
        let r = ctx.resolve(rhs.trim());
        return l.contains(&r);
    }
    if let Some((lhs, rhs)) = atom.split_once("|-") {
        let l = ctx.resolve(lhs.trim());
        let r = ctx.resolve(rhs.trim());
        return l.starts_with(&r);
    }
    if let Some((lhs, rhs)) = atom.split_once("-|") {
        let l = ctx.resolve(lhs.trim());
        let r = ctx.resolve(rhs.trim());
        return l.ends_with(&r);
    }
    if let Some((lhs, rhs)) = atom.split_once("!=") {
        let l = ctx.resolve(lhs.trim());
        let r = ctx.resolve(rhs.trim());
        return !l.eq_ignore_ascii_case(&r);
    }
    if let Some((lhs, rhs)) = atom.split_once(">=") {
        return compare_numbers(&ctx.resolve(lhs.trim()), &ctx.resolve(rhs.trim()))
            .is_some_and(|ord| ord >= 0);
    }
    if let Some((lhs, rhs)) = atom.split_once("<=") {
        return compare_numbers(&ctx.resolve(lhs.trim()), &ctx.resolve(rhs.trim()))
            .is_some_and(|ord| ord <= 0);
    }
    if let Some((lhs, rhs)) = atom.split_once('>') {
        return compare_numbers(&ctx.resolve(lhs.trim()), &ctx.resolve(rhs.trim()))
            .is_some_and(|ord| ord > 0);
    }
    if let Some((lhs, rhs)) = atom.split_once('<') {
        return compare_numbers(&ctx.resolve(lhs.trim()), &ctx.resolve(rhs.trim()))
            .is_some_and(|ord| ord < 0);
    }
    if let Some((lhs, rhs)) = atom.split_once('=') {
        let l = ctx.resolve(lhs.trim());
        let r = ctx.resolve(rhs.trim());
        return l.eq_ignore_ascii_case(&r);
    }

    // Standalone boolean / negated boolean expression.
    if let Some(inner) = atom.strip_prefix('!') {
        let val = ctx.resolve(inner.trim());
        return !is_truthy(&val);
    }
    let val = ctx.resolve(atom);
    is_truthy(&val)
}

fn compare_numbers(lhs: &str, rhs: &str) -> Option<i8> {
    let a = parse_numeric(lhs)?;
    let b = parse_numeric(rhs)?;
    if (a - b).abs() < f64::EPSILON {
        Some(0)
    } else if a > b {
        Some(1)
    } else {
        Some(-1)
    }
}

fn parse_numeric(raw: &str) -> Option<f64> {
    let cleaned = raw.trim().replace(',', "");
    cleaned.parse::<f64>().ok()
}

fn is_truthy(val: &str) -> bool {
    matches!(
        val.trim().to_ascii_lowercase().as_str(),
        "true" | "yes" | "1" | "on"
    )
}

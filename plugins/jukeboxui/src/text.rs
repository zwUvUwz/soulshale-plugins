//! Legacy `&` / `§` color code parsing and placeholder formatting helpers.

use soulshale_plugin::Text;

/// Converts a legacy `&`/`§` formatted string into a Soulshale [`Text`] component.
#[must_use]
pub fn to_text(input: &str) -> Text {
    Text::legacy(&input.replace('§', "&"))
}

/// Strips legacy `&` and `§` formatting codes from a string.
#[must_use]
pub fn strip_colors(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if (ch == '&' || ch == '§')
            && let Some(&code) = chars.peek()
            && is_legacy_code(code)
        {
            chars.next();
            continue;
        }
        out.push(ch);
    }
    out
}

/// Replaces `{KEY}` placeholders in `template`.
#[must_use]
pub fn replace_vars(template: &str, vars: &[(&str, &str)]) -> String {
    let mut out = template.to_owned();
    for &(k, v) in vars {
        out = out.replace(k, v);
    }
    out
}

fn is_legacy_code(code: char) -> bool {
    matches!(
        code.to_ascii_lowercase(),
        '0'..='9' | 'a'..='f' | 'k'..='o' | 'r'
    )
}

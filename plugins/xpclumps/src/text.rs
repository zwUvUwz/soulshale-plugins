//! Legacy `&` color-code translator into Soulshale [`Text`].

use soulshale_plugin::Text;

/// Converts `&`-prefixed legacy color codes into a [`Text`] value.
#[must_use]
pub fn to_text(input: &str) -> Text {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '&'
            && let Some(&next) = chars.peek()
            && matches!(
                next.to_ascii_lowercase(),
                '0'..='9' | 'a'..='f' | 'k'..='o' | 'r'
            )
        {
            out.push('§');
            out.push(next);
            chars.next();
            continue;
        }
        out.push(c);
    }
    Text::legacy(&out)
}

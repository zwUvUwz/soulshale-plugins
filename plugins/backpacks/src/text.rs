//! Legacy/hex/MiniMessage color formatting helpers for `backpacks`.

use soulshale_plugin::Text;

/// Converts MiniMessage-like tags (`<red>`, `<#E3680E>`, `<gradient:#A:#B>...</gradient>`,
/// `<bold>`, `<dark_gray>`, `<reset>`) and legacy `§` codes into `&` legacy codes suitable
/// for [`Text::legacy`].
#[must_use]
pub fn normalize_for_legacy(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if ch == '§' {
            out.push('&');
            i += 1;
            continue;
        }
        if ch == '<'
            && let Some(end) = chars[i + 1..].iter().position(|&c| c == '>').map(|p| i + 1 + p)
        {
            let tag: String = chars[i + 1..end].iter().collect();
            let lower = tag.trim().to_ascii_lowercase();
            if let Some(code) = minimessage_tag_to_legacy(&lower) {
                out.push_str(&code);
                i = end + 1;
                continue;
            }
            if lower.starts_with('/') || lower.starts_with("gradient:") || lower.starts_with("shadow:")
                || lower.starts_with("click:") || lower.starts_with("hover:")
            {
                if let Some(hex_part) = lower.strip_prefix("gradient:")
                    && let Some(first) = hex_part.split(':').next()
                    && is_hex_color(first)
                {
                    out.push('&');
                    out.push_str(first);
                }
                i = end + 1;
                continue;
            }
        }
        if ch == '#' && i + 7 <= chars.len() {
            let candidate: String = chars[i..i + 7].iter().collect();
            if is_hex_color(&candidate) {
                let prev = out.chars().last();
                if prev != Some('&') {
                    out.push('&');
                }
                out.push_str(&candidate);
                i += 7;
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }

    out
}

/// Converts a BackpackPlus message string into a Soulshale [`Text`] component.
#[must_use]
pub fn to_text(input: &str) -> Text {
    Text::legacy(&normalize_for_legacy(input))
}

/// Resolves simple BackpackPlus conditional expressions:
/// - `%[(key == val)true_text ~: false_text]%`
/// - `%[(key > num)text]%`
#[must_use]
pub fn resolve_conditionals(template: &str, page: usize, max_pages: usize, has_owner: bool) -> String {
    let mut current = template.to_owned();
    let mut guard = 0;
    while guard < 16 {
        guard += 1;
        let Some(start) = current.find("%[(") else {
            break;
        };
        let rest = &current[start + 3..];
        let Some(cond_end) = rest.find(')') else {
            break;
        };
        let cond = rest[..cond_end].trim();
        let after_cond = &rest[cond_end + 1..];
        let Some(close_rel) = after_cond.find("]%") else {
            break;
        };
        let body = &after_cond[..close_rel];
        let matched = eval_condition(cond, page, max_pages, has_owner);
        let replacement = if let Some((t_part, f_part)) = body.split_once(" ~: ") {
            if matched { t_part } else { f_part }
        } else if matched {
            body
        } else {
            ""
        };
        let total_end = start + 3 + cond_end + 1 + close_rel + 2;
        let replacement = replacement.to_owned();
        current.replace_range(start..total_end, &replacement);
    }
    current
}

fn eval_condition(cond: &str, page: usize, max_pages: usize, has_owner: bool) -> bool {
    if let Some((lhs, rhs)) = cond.split_once('>') {
        let l = lhs.trim();
        let r: usize = rhs.trim().parse().unwrap_or(0);
        return match l {
            "max_pages" => max_pages > r,
            "page" => page > r,
            _ => false,
        };
    }
    if let Some((lhs, rhs)) = cond.split_once("==") {
        let l = lhs.trim();
        let r = rhs.trim();
        return match l {
            "has_owner" => has_owner == r.eq_ignore_ascii_case("true"),
            _ => false,
        };
    }
    false
}

fn is_hex_color(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() == 7 && bytes[0] == b'#' && bytes[1..].iter().all(u8::is_ascii_hexdigit)
}

fn minimessage_tag_to_legacy(tag: &str) -> Option<String> {
    if is_hex_color(tag) {
        return Some(format!("&{tag}"));
    }
    let code = match tag {
        "black" => "&0",
        "dark_blue" => "&1",
        "dark_green" => "&2",
        "dark_aqua" => "&3",
        "dark_red" => "&4",
        "dark_purple" => "&5",
        "gold" => "&6",
        "gray" => "&7",
        "dark_gray" => "&8",
        "blue" => "&9",
        "green" => "&a",
        "aqua" => "&b",
        "red" => "&c",
        "light_purple" => "&d",
        "yellow" => "&e",
        "white" => "&f",
        "obfuscated" => "&k",
        "bold" | "b" => "&l",
        "strikethrough" | "st" => "&m",
        "underlined" | "u" => "&n",
        "italic" | "i" => "&o",
        "reset" => "&r",
        _ => return None,
    };
    Some(code.to_owned())
}

/// Computes the SHA-1 hex digest of a file on disk if it exists.
pub fn file_sha1_hex(path: &std::path::Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    Some(sha1_hex(&bytes))
}

/// Pure-Rust FIPS 180-4 SHA-1 implementation (used solely for resource-pack SHA-1 metadata).
#[must_use]
pub fn sha1_hex(data: &[u8]) -> String {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 80];
    for chunk in msg.as_chunks::<64>().0 {
        for (i, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }

        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    format!("{h0:08x}{h1:08x}{h2:08x}{h3:08x}{h4:08x}")
}

/// Normalizes a Minecraft item/material ID to `minecraft:<lowercase>`.
#[must_use]
pub fn normalize_item_id(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return "minecraft:brown_dye".to_owned();
    }
    if trimmed.contains(':') {
        trimmed
    } else {
        format!("minecraft:{trimmed}")
    }
}

/// Returns `true` if the item ID represents a shulker box or bundle.
#[must_use]
pub fn is_shulker_or_bundle(item_id: &str) -> bool {
    let id = normalize_item_id(item_id);
    id.ends_with("shulker_box") || id.ends_with("bundle")
}

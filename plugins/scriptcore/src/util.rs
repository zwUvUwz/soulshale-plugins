//! Color-code translation, stripping, and path sandboxing helpers for `scriptcore`.

use std::path::{Component, Path, PathBuf};

/// Translates legacy `&` formatting codes into Minecraft `§` codes.
/// Preserves unknown `&x` sequences verbatim.
pub fn translate_color(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '&'
            && let Some(&next) = chars.peek()
            && is_legacy_code(next)
        {
            out.push('\u{00a7}');
            out.push(next.to_ascii_lowercase());
            chars.next();
            continue;
        }
        out.push(ch);
    }
    out
}

/// Strips both `§x` and `&x` legacy color/format codes from `input`.
pub fn strip_color(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if (ch == '\u{00a7}' || ch == '&')
            && let Some(&next) = chars.peek()
            && is_legacy_code(next)
        {
            chars.next();
            continue;
        }
        out.push(ch);
    }
    out
}

fn is_legacy_code(ch: char) -> bool {
    matches!(
        ch.to_ascii_lowercase(),
        '0'..='9' | 'a'..='f' | 'k'..='o' | 'r' | 'x'
    )
}

/// Resolves a script-relative file path strictly inside `base_dir`.
///
/// Rejects absolute paths, Windows prefixes, `..` parent traversal, and empty paths.
pub fn resolve_sandboxed_path(base_dir: &Path, rel_path: &str) -> Result<PathBuf, String> {
    if rel_path.is_empty() {
        return Err("path must not be empty".to_owned());
    }
    if rel_path.contains('\0') {
        return Err("path must not contain NUL bytes".to_owned());
    }
    let normalized = rel_path.replace('\\', "/");
    if normalized.starts_with('/') {
        return Err("absolute paths are not allowed".to_owned());
    }

    let mut clean = PathBuf::new();
    for comp in Path::new(&normalized).components() {
        match comp {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                return Err("parent directory traversal ('..') is not allowed".to_owned());
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err("absolute or prefixed paths are not allowed".to_owned());
            }
        }
    }

    if clean.as_os_str().is_empty() {
        return Err("path must resolve to a file inside data_dir".to_owned());
    }

    let candidate = base_dir.join(&clean);

    // Verify canonical containment against base_dir, walking up to the nearest existing
    // ancestor so new files created under a symlinked parent directory cannot escape.
    if let Ok(base_canon) = base_dir.canonicalize() {
        let mut probe = candidate.as_path();
        loop {
            if let Ok(canon) = probe.canonicalize() {
                if !canon.starts_with(&base_canon) {
                    return Err("resolved path escapes data_dir sandbox".to_owned());
                }
                break;
            }
            match probe.parent() {
                Some(p) if p != probe => probe = p,
                _ => break,
            }
        }
    }

    Ok(candidate)
}

/// Reads a UTF-8 text file sandboxed inside `base_dir`.
pub fn read_sandboxed_file(base_dir: &Path, rel_path: &str) -> Result<String, String> {
    let path = resolve_sandboxed_path(base_dir, rel_path)?;
    std::fs::read_to_string(&path)
        .map_err(|e| format!("failed to read '{rel_path}': {e}"))
}

/// Writes a UTF-8 text file sandboxed inside `base_dir`, creating parent dirs if needed.
pub fn write_sandboxed_file(
    base_dir: &Path,
    rel_path: &str,
    content: &str,
) -> Result<(), String> {
    let path = resolve_sandboxed_path(base_dir, rel_path)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create directory for '{rel_path}': {e}"))?;
    }
    std::fs::write(&path, content)
        .map_err(|e| format!("failed to write '{rel_path}': {e}"))
}

/// Normalizes a script name by stripping any leading `-` and trailing `.rhai`.
pub fn normalize_script_name(raw: &str) -> String {
    let trimmed = raw.trim();
    let without_dash = trimmed.strip_prefix('-').unwrap_or(trimmed);
    without_dash
        .strip_suffix(".rhai")
        .or_else(|| without_dash.strip_suffix(".RHAI"))
        .unwrap_or(without_dash)
        .to_owned()
}

//! Direct HOCON-compatible parser for MiniMOTD `.conf` files.
//!
//! Supports the subset of HOCON used by Sponge Configurate / MiniMOTD 2.2.4:
//! - `#` and `//` line comments
//! - Objects `{ ... }`, root implicit objects, and `key { ... }` syntax without `=`
//! - Arrays `[ ... ]` with optional and trailing commas
//! - Quoted keys/values (`"..."`) with standard JSON escapes and triple-quoted `"""..."""` strings
//! - Unquoted keys (including dotted paths) and unquoted values (`random`, `25%`, `default`, etc.)
//! - Booleans (`true` / `false`), `null`, integers, and floats
//! - Declaration-order preservation for object entries (required for wildcard virtual-host rules)

use std::fmt;

/// A parsed HOCON value.
#[derive(Clone, Debug, PartialEq)]
pub enum HoconValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
    Array(Vec<HoconValue>),
    Object(HoconObject),
}

/// Ordered key-value map preserving declaration order (needed by `virtual-host-configs`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HoconObject {
    entries: Vec<(String, HoconValue)>,
}

impl HoconObject {
    /// Creates an empty object.
    #[must_use]
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// Returns all entries in declaration order.
    #[must_use]
    pub fn entries(&self) -> &[(String, HoconValue)] {
        &self.entries
    }

    /// Looks up a key by exact name.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&HoconValue> {
        self.entries
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }

    /// Inserts or merges a key-value pair. Merging two objects preserves order and merges fields.
    pub fn insert_or_merge(&mut self, key: String, value: HoconValue) {
        if let Some((_, existing)) = self.entries.iter_mut().find(|(k, _)| *k == key) {
            match (existing, value) {
                (HoconValue::Object(dst), HoconValue::Object(src)) => {
                    for (k, v) in src.entries {
                        dst.insert_or_merge(k, v);
                    }
                }
                (slot, replacement) => {
                    *slot = replacement;
                }
            }
            return;
        }
        self.entries.push((key, value));
    }

    /// Inserts a dotted path (for unquoted keys like `a.b = c`).
    pub fn insert_path(&mut self, path: &[String], value: HoconValue) {
        let Some((first, rest)) = path.split_first() else {
            return;
        };
        if rest.is_empty() {
            self.insert_or_merge(first.clone(), value);
            return;
        }
        let mut child = HoconObject::new();
        child.insert_path(rest, value);
        self.insert_or_merge(first.clone(), HoconValue::Object(child));
    }

    /// Returns a boolean value for `key`.
    #[must_use]
    pub fn get_bool(&self, key: &str) -> Option<bool> {
        self.get(key).and_then(HoconValue::as_bool)
    }

    /// Returns an `i32` value for `key`.
    #[must_use]
    pub fn get_i32(&self, key: &str) -> Option<i32> {
        self.get(key).and_then(HoconValue::as_i32)
    }

    /// Returns a string value for `key` (converting numbers/bools when appropriate).
    #[must_use]
    pub fn get_string(&self, key: &str) -> Option<String> {
        self.get(key).and_then(HoconValue::to_string_lossy)
    }

    /// Returns a nested object for `key`.
    #[must_use]
    pub fn get_object(&self, key: &str) -> Option<&HoconObject> {
        self.get(key).and_then(HoconValue::as_object)
    }

    /// Returns a nested array for `key`.
    #[must_use]
    pub fn get_array(&self, key: &str) -> Option<&[HoconValue]> {
        self.get(key).and_then(HoconValue::as_array)
    }
}

impl HoconValue {
    /// Returns this value as a boolean.
    #[must_use]
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            Self::String(s) => match s.trim().to_ascii_lowercase().as_str() {
                "true" | "yes" | "on" => Some(true),
                "false" | "no" | "off" => Some(false),
                _ => None,
            },
            _ => None,
        }
    }

    /// Returns this value as an `i64`.
    #[must_use]
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(n) => Some(*n),
            Self::Float(f) if f.is_finite() => Some(*f as i64),
            Self::String(s) => s.trim().parse::<i64>().ok(),
            _ => None,
        }
    }

    /// Returns this value as an `i32`, saturating out-of-range integers.
    #[must_use]
    pub fn as_i32(&self) -> Option<i32> {
        self.as_i64()
            .map(|n| n.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32)
    }

    /// Returns this value as a string slice if it is a string.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    /// Converts string/number/bool scalars into a `String`.
    #[must_use]
    pub fn to_string_lossy(&self) -> Option<String> {
        match self {
            Self::String(s) => Some(s.clone()),
            Self::Int(n) => Some(n.to_string()),
            Self::Float(f) => Some(f.to_string()),
            Self::Bool(b) => Some(b.to_string()),
            Self::Null | Self::Array(_) | Self::Object(_) => None,
        }
    }

    /// Returns this value as a slice if it is an array.
    #[must_use]
    pub fn as_array(&self) -> Option<&[HoconValue]> {
        match self {
            Self::Array(arr) => Some(arr.as_slice()),
            _ => None,
        }
    }

    /// Returns this value as an object reference if it is an object.
    #[must_use]
    pub fn as_object(&self) -> Option<&HoconObject> {
        match self {
            Self::Object(obj) => Some(obj),
            _ => None,
        }
    }
}

/// Error returned when parsing malformed HOCON.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HoconError {
    pub line: usize,
    pub col: usize,
    pub message: String,
}

impl fmt::Display for HoconError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "HOCON parse error at line {}, col {}: {}",
            self.line, self.col, self.message
        )
    }
}

impl std::error::Error for HoconError {}

/// Parses a root HOCON document into a [`HoconObject`].
pub fn parse_document(input: &str) -> Result<HoconObject, HoconError> {
    let trimmed = input.strip_prefix('\u{FEFF}').unwrap_or(input);
    let mut parser = Parser::new(trimmed);
    parser.skip_ws_and_comments();
    if parser.peek() == Some('{') {
        parser.advance_char();
        let obj = parser.parse_object_body(true)?;
        parser.skip_ws_and_comments();
        if !parser.is_eof() {
            return Err(parser.err("unexpected trailing content after root object"));
        }
        Ok(obj)
    } else {
        parser.parse_object_body(false)
    }
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
    line: usize,
    col: usize,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            pos: 0,
            line: 1,
            col: 1,
        }
    }

    fn err(&self, message: impl Into<String>) -> HoconError {
        HoconError {
            line: self.line,
            col: self.col,
            message: message.into(),
        }
    }

    fn rest(&self) -> &'a str {
        self.src.get(self.pos..).unwrap_or("")
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.src.len()
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn starts_with(&self, pat: &str) -> bool {
        self.rest().starts_with(pat)
    }

    fn advance_char(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        if ch == '\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(ch)
    }

    fn skip_horizontal_ws(&mut self) {
        while let Some(ch) = self.peek() {
            if ch == ' ' || ch == '\t' || ch == '\r' {
                self.advance_char();
            } else {
                break;
            }
        }
    }

    fn skip_comment_if_any(&mut self) -> bool {
        if self.peek() == Some('#') || self.starts_with("//") {
            while let Some(ch) = self.advance_char() {
                if ch == '\n' {
                    break;
                }
            }
            true
        } else {
            false
        }
    }

    fn skip_ws_and_comments(&mut self) {
        loop {
            let start = self.pos;
            while let Some(ch) = self.peek() {
                if ch.is_whitespace() {
                    self.advance_char();
                } else {
                    break;
                }
            }
            if !self.skip_comment_if_any() && self.pos == start {
                break;
            }
        }
    }

    fn parse_object_body(&mut self, expect_closing_brace: bool) -> Result<HoconObject, HoconError> {
        let mut obj = HoconObject::new();
        loop {
            self.skip_ws_and_comments();
            if self.is_eof() {
                if expect_closing_brace {
                    return Err(self.err("unterminated object: expected '}'"));
                }
                break;
            }
            match self.peek() {
                Some('}') => {
                    if !expect_closing_brace {
                        return Err(self.err("unexpected '}' at root level"));
                    }
                    self.advance_char();
                    break;
                }
                Some(',') => {
                    self.advance_char();
                    continue;
                }
                _ => {}
            }

            let (path, quoted_single) = self.parse_key()?;
            self.skip_horizontal_ws();

            let value = match self.peek() {
                Some('=') | Some(':') => {
                    self.advance_char();
                    self.skip_ws_and_comments();
                    self.parse_value()?
                }
                Some('{') => {
                    self.advance_char();
                    HoconValue::Object(self.parse_object_body(true)?)
                }
                Some('\n') => {
                    // Check if `{` follows on the next line (rare but valid HOCON).
                    self.skip_ws_and_comments();
                    if self.peek() == Some('{') {
                        self.advance_char();
                        HoconValue::Object(self.parse_object_body(true)?)
                    } else {
                        return Err(self.err("expected '=', ':', or '{' after key"));
                    }
                }
                _ => {
                    return Err(self.err("expected '=', ':', or '{' after key"));
                }
            };

            if quoted_single {
                if let Some(key) = path.into_iter().next() {
                    obj.insert_or_merge(key, value);
                }
            } else {
                obj.insert_path(&path, value);
            }

            // Optional separator: comma, newline, comment, or closing brace.
            self.skip_horizontal_ws();
            if self.peek() == Some(',') {
                self.advance_char();
            }
        }
        Ok(obj)
    }

    /// Parses a key or dotted unquoted path. Returns `(segments, was_quoted_literal)`.
    fn parse_key(&mut self) -> Result<(Vec<String>, bool), HoconError> {
        if self.peek() == Some('"') {
            let s = self.parse_quoted_string()?;
            return Ok((vec![s], true));
        }

        let start = self.pos;
        while let Some(ch) = self.peek() {
            if ch == '='
                || ch == ':'
                || ch == '{'
                || ch == '}'
                || ch == '['
                || ch == ']'
                || ch == ','
                || ch == '#'
                || ch == '\n'
                || ch == '\r'
                || (ch == '/' && self.starts_with("//"))
            {
                break;
            }
            self.advance_char();
        }
        let raw = self.src.get(start..self.pos).unwrap_or("").trim();
        if raw.is_empty() {
            return Err(self.err("expected key name"));
        }
        let segments: Vec<String> = raw
            .split('.')
            .map(|seg| seg.trim().to_owned())
            .filter(|seg| !seg.is_empty())
            .collect();
        if segments.is_empty() {
            return Err(self.err("empty key path"));
        }
        Ok((segments, false))
    }

    fn parse_value(&mut self) -> Result<HoconValue, HoconError> {
        self.skip_ws_and_comments();
        match self.peek() {
            None => Err(self.err("unexpected end of input while parsing value")),
            Some('{') => {
                self.advance_char();
                Ok(HoconValue::Object(self.parse_object_body(true)?))
            }
            Some('[') => {
                self.advance_char();
                self.parse_array()
            }
            Some('"') => Ok(HoconValue::String(self.parse_quoted_string()?)),
            Some(_) => self.parse_unquoted_scalar(),
        }
    }

    fn parse_array(&mut self) -> Result<HoconValue, HoconError> {
        let mut items = Vec::new();
        loop {
            self.skip_ws_and_comments();
            match self.peek() {
                None => return Err(self.err("unterminated array: expected ']'")),
                Some(']') => {
                    self.advance_char();
                    break;
                }
                Some(',') => {
                    self.advance_char();
                    continue;
                }
                _ => {}
            }
            let val = self.parse_value()?;
            items.push(val);
            self.skip_horizontal_ws();
            if self.peek() == Some(',') {
                self.advance_char();
            }
        }
        Ok(HoconValue::Array(items))
    }

    fn parse_quoted_string(&mut self) -> Result<String, HoconError> {
        if self.starts_with("\"\"\"") {
            self.advance_char();
            self.advance_char();
            self.advance_char();
            let mut out = String::new();
            loop {
                if self.starts_with("\"\"\"") {
                    self.advance_char();
                    self.advance_char();
                    self.advance_char();
                    // Extra quotes immediately following `"""` belong to the string content in HOCON.
                    while self.peek() == Some('"') {
                        out.push('"');
                        self.advance_char();
                    }
                    return Ok(out);
                }
                match self.advance_char() {
                    Some(ch) => out.push(ch),
                    None => return Err(self.err("unterminated triple-quoted string")),
                }
            }
        }

        // Standard double-quoted string.
        let _ = self.advance_char();
        let mut out = String::new();
        loop {
            match self.advance_char() {
                None => return Err(self.err("unterminated string literal")),
                Some('"') => return Ok(out),
                Some('\\') => match self.advance_char() {
                    None => return Err(self.err("unterminated escape sequence")),
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('/') => out.push('/'),
                    Some('b') => out.push('\u{0008}'),
                    Some('f') => out.push('\u{000C}'),
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('u') => {
                        let code = self.parse_hex4()?;
                        if let Some(ch) = char::from_u32(u32::from(code)) {
                            out.push(ch);
                        } else {
                            out.push('\u{FFFD}');
                        }
                    }
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                },
                Some(ch) => out.push(ch),
            }
        }
    }

    fn parse_hex4(&mut self) -> Result<u16, HoconError> {
        let mut val: u16 = 0;
        for _ in 0..4 {
            let Some(ch) = self.advance_char() else {
                return Err(self.err("incomplete \\uXXXX escape"));
            };
            let Some(d) = ch.to_digit(16) else {
                return Err(self.err(format!("invalid hex digit '{ch}' in \\uXXXX escape")));
            };
            val = (val << 4) | (d as u16);
        }
        Ok(val)
    }

    fn parse_unquoted_scalar(&mut self) -> Result<HoconValue, HoconError> {
        let start = self.pos;
        while let Some(ch) = self.peek() {
            if ch == '\n'
                || ch == '\r'
                || ch == ','
                || ch == '}'
                || ch == ']'
                || ch == '#'
                || (ch == '/' && self.starts_with("//"))
            {
                break;
            }
            self.advance_char();
        }
        let raw = self.src.get(start..self.pos).unwrap_or("").trim();
        if raw.is_empty() {
            return Err(self.err("expected value"));
        }
        Ok(classify_scalar(raw))
    }
}

fn classify_scalar(raw: &str) -> HoconValue {
    match raw {
        "null" => HoconValue::Null,
        "true" => HoconValue::Bool(true),
        "false" => HoconValue::Bool(false),
        _ => {
            if let Ok(i) = raw.parse::<i64>() {
                return HoconValue::Int(i);
            }
            if (raw.contains('.') || raw.contains('e') || raw.contains('E'))
                && let Ok(f) = raw.parse::<f64>()
                && f.is_finite()
            {
                return HoconValue::Float(f);
            }
            HoconValue::String(raw.to_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_objects_arrays_comments_and_quoted_keys() {
        let doc = r#"
# Top comment
// Slash comment
motds=[
    {
        line1="<rainbow>Hello \"World\""
        line2="Line\nTwo"
        icon=random
    },
    {
        line1="<red>Second"
        line2=""
        icon=myIcon
    }
]
motd-enabled=true
nested {
    "a.example.com:25565"=default
    "*.example.com:25565"=survival
    count=42
    ratio=1.5
    empty=null
}
"#;
        let obj = parse_document(doc).expect("valid hocon");
        assert_eq!(obj.get_bool("motd-enabled"), Some(true));
        let motds = obj.get_array("motds").expect("motds array");
        assert_eq!(motds.len(), 2);
        let first = motds[0].as_object().expect("first object");
        assert_eq!(
            first.get_string("line1").as_deref(),
            Some("<rainbow>Hello \"World\"")
        );
        assert_eq!(first.get_string("line2").as_deref(), Some("Line\nTwo"));
        assert_eq!(first.get_string("icon").as_deref(), Some("random"));

        let nested = obj.get_object("nested").expect("nested");
        assert_eq!(nested.get_i32("count"), Some(42));
        assert_eq!(
            nested.entries()[0],
            (
                "a.example.com:25565".to_owned(),
                HoconValue::String("default".to_owned())
            )
        );
        assert_eq!(
            nested.entries()[1],
            (
                "*.example.com:25565".to_owned(),
                HoconValue::String("survival".to_owned())
            )
        );
    }

    #[test]
    fn parses_dotted_paths_and_rejects_unterminated() {
        let obj = parse_document("a.b.c = 7\na.b.d = true\n").expect("dotted");
        let b = obj
            .get_object("a")
            .and_then(|a| a.get_object("b"))
            .expect("a.b");
        assert_eq!(b.get_i32("c"), Some(7));
        assert_eq!(b.get_bool("d"), Some(true));

        assert!(parse_document("motds = [ { line1=\"oops\" ").is_err());
        assert!(parse_document("key = \"unterminated").is_err());
    }
}

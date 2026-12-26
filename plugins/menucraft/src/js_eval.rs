//! Fast zero-overhead built-in JavaScript expression evaluator for DeluxeMenus requirements.
//!
//! Covers all 46+ real `javascript` requirement expressions found in DeluxeMenus `gui_menus/`
//! as well as general comparisons, boolean logic, arithmetic, ternaries, standard numeric/string
//! builtins (`parseInt`, `parseFloat`, `Number`, `String`, `Boolean`, `Math.*`), and common
//! string methods (`.equals`, `.equalsIgnoreCase`, `.includes`, `.contains`, `.startsWith`,
//! `.endsWith`, `.toLowerCase`, `.toUpperCase`, `.trim`, `.length`, `.substring`, `.replace`,
//! `.indexOf`).

use std::fmt;

const MAX_DEPTH: usize = 64;

/// Runtime value produced by [`eval_expr`].
#[derive(Clone, Debug, PartialEq)]
pub enum JsValue {
    /// IEEE-754 floating point number.
    Number(f64),
    /// UTF-8 string.
    Str(String),
    /// Boolean truth value.
    Bool(bool),
    /// JavaScript `null` / `undefined`.
    Null,
}

impl JsValue {
    /// JavaScript truthiness coercion.
    #[must_use]
    pub fn is_truthy(&self) -> bool {
        match self {
            Self::Bool(b) => *b,
            Self::Number(n) => *n != 0.0 && !n.is_nan(),
            Self::Str(s) => !s.is_empty(),
            Self::Null => false,
        }
    }

    /// JavaScript numeric coercion (`Number(x)`).
    #[must_use]
    pub fn to_number(&self) -> f64 {
        match self {
            Self::Number(n) => *n,
            Self::Bool(true) => 1.0,
            Self::Bool(false) | Self::Null => 0.0,
            Self::Str(s) => {
                let t = s.trim();
                if t.is_empty() {
                    return 0.0;
                }
                let cleaned = t.replace(',', "");
                cleaned.parse::<f64>().unwrap_or(f64::NAN)
            }
        }
    }

    /// JavaScript string coercion (`String(x)`).
    #[must_use]
    pub fn to_js_string(&self) -> String {
        match self {
            Self::Str(s) => s.clone(),
            Self::Bool(b) => b.to_string(),
            Self::Null => "null".to_owned(),
            Self::Number(n) => {
                if n.is_nan() {
                    "NaN".to_owned()
                } else if n.is_infinite() {
                    if *n > 0.0 {
                        "Infinity".to_owned()
                    } else {
                        "-Infinity".to_owned()
                    }
                } else if n.fract() == 0.0 && n.abs() < 1e15 {
                    format!("{}", *n as i64)
                } else {
                    n.to_string()
                }
            }
        }
    }
}

impl fmt::Display for JsValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_js_string())
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Number(f64),
    Str(String),
    Ident(String),
    Bool(bool),
    Null,
    LParen,
    RParen,
    Comma,
    Dot,
    Question,
    Colon,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Bang,
    EqEq,
    EqEqEq,
    NotEq,
    NotEqEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    AndAnd,
    OrOr,
    Eof,
}

fn tokenize(input: &str) -> Result<Vec<Token>, String> {
    let bytes = input.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        let ch = input[i..].chars().next().ok_or_else(|| "invalid utf-8".to_owned())?;
        if ch.is_whitespace() {
            i += ch.len_utf8();
            continue;
        }
        // Quoted string literal ('...' or "...")
        if ch == '\'' || ch == '"' {
            let quote = ch;
            i += 1;
            let mut s = String::new();
            let mut closed = false;
            while i < bytes.len() {
                let c = input[i..].chars().next().ok_or_else(|| "invalid utf-8".to_owned())?;
                i += c.len_utf8();
                if c == '\\' && i < bytes.len() {
                    let esc = input[i..].chars().next().ok_or_else(|| "invalid utf-8".to_owned())?;
                    i += esc.len_utf8();
                    match esc {
                        'n' => s.push('\n'),
                        'r' => s.push('\r'),
                        't' => s.push('\t'),
                        '\\' => s.push('\\'),
                        '\'' => s.push('\''),
                        '"' => s.push('"'),
                        other => s.push(other),
                    }
                } else if c == quote {
                    closed = true;
                    break;
                } else {
                    s.push(c);
                }
            }
            if !closed {
                return Err("unterminated string literal".to_owned());
            }
            out.push(Token::Str(s));
            continue;
        }

        // Number literal (integer, decimal, scientific notation)
        if ch.is_ascii_digit()
            || (ch == '.' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit())
        {
            let start = i;
            let mut seen_dot = ch == '.';
            i += ch.len_utf8();
            while i < bytes.len() {
                let b = bytes[i];
                if b.is_ascii_digit() {
                    i += 1;
                } else if b == b'.' && !seen_dot {
                    seen_dot = true;
                    i += 1;
                } else if (b == b'e' || b == b'E') && i + 1 < bytes.len() {
                    i += 1;
                    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
                        i += 1;
                    }
                } else {
                    break;
                }
            }
            let num_str = &input[start..i];
            let n = num_str
                .parse::<f64>()
                .map_err(|_| format!("invalid number literal '{num_str}'"))?;
            out.push(Token::Number(n));
            continue;
        }

        // Multi-char operators
        let rest = &input[i..];
        if rest.starts_with("===") {
            out.push(Token::EqEqEq);
            i += 3;
            continue;
        }
        if rest.starts_with("!==") {
            out.push(Token::NotEqEq);
            i += 3;
            continue;
        }
        if rest.starts_with("==") {
            out.push(Token::EqEq);
            i += 2;
            continue;
        }
        if rest.starts_with("!=") {
            out.push(Token::NotEq);
            i += 2;
            continue;
        }
        if rest.starts_with("<=") {
            out.push(Token::LtEq);
            i += 2;
            continue;
        }
        if rest.starts_with(">=") {
            out.push(Token::GtEq);
            i += 2;
            continue;
        }
        if rest.starts_with("&&") {
            out.push(Token::AndAnd);
            i += 2;
            continue;
        }
        if rest.starts_with("||") {
            out.push(Token::OrOr);
            i += 2;
            continue;
        }

        // Single-char punctuation/operators
        let single = match ch {
            '(' => Some(Token::LParen),
            ')' => Some(Token::RParen),
            ',' => Some(Token::Comma),
            '.' => Some(Token::Dot),
            '?' => Some(Token::Question),
            ':' => Some(Token::Colon),
            '+' => Some(Token::Plus),
            '-' => Some(Token::Minus),
            '*' => Some(Token::Star),
            '/' => Some(Token::Slash),
            '%' => Some(Token::Percent),
            '!' => Some(Token::Bang),
            '<' => Some(Token::Lt),
            '>' => Some(Token::Gt),
            _ => None,
        };
        if let Some(tok) = single {
            out.push(tok);
            i += ch.len_utf8();
            continue;
        }

        // Identifiers / keywords
        if ch.is_alphabetic() || ch == '_' || ch == '$' {
            let start = i;
            i += ch.len_utf8();
            while i < bytes.len() {
                let c = input[i..].chars().next().ok_or_else(|| "invalid utf-8".to_owned())?;
                if c.is_alphanumeric() || c == '_' || c == '$' {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            let word = &input[start..i];
            match word {
                "true" => out.push(Token::Bool(true)),
                "false" => out.push(Token::Bool(false)),
                "null" | "undefined" => out.push(Token::Null),
                "NaN" => out.push(Token::Number(f64::NAN)),
                "Infinity" => out.push(Token::Number(f64::INFINITY)),
                _ => out.push(Token::Ident(word.to_owned())),
            }
            continue;
        }

        return Err(format!("unexpected character '{ch}' at byte {i} in expression '{input}'"));
    }

    out.push(Token::Eof);
    Ok(out)
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    depth: usize,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            pos: 0,
            depth: 0,
        }
    }

    fn peek(&self) -> &Token {
        self.tokens.get(self.pos).unwrap_or(&Token::Eof)
    }

    fn advance(&mut self) -> Token {
        if self.pos < self.tokens.len() {
            let tok = self.tokens[self.pos].clone();
            self.pos += 1;
            tok
        } else {
            Token::Eof
        }
    }

    fn expect(&mut self, expected: &Token) -> Result<(), String> {
        let got = self.peek().clone();
        if &got == expected {
            self.advance();
            Ok(())
        } else {
            Err(format!("expected {expected:?}, got {got:?}"))
        }
    }

    fn enter(&mut self) -> Result<(), String> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err("expression nesting depth exceeded".to_owned());
        }
        Ok(())
    }

    fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn parse_ternary(&mut self) -> Result<JsValue, String> {
        self.enter()?;
        let cond = self.parse_or()?;
        let res = if matches!(self.peek(), Token::Question) {
            self.advance();
            let then_val = self.parse_ternary()?;
            self.expect(&Token::Colon)?;
            let else_val = self.parse_ternary()?;
            if cond.is_truthy() { then_val } else { else_val }
        } else {
            cond
        };
        self.leave();
        Ok(res)
    }

    fn parse_or(&mut self) -> Result<JsValue, String> {
        let mut left = self.parse_and()?;
        while matches!(self.peek(), Token::OrOr) {
            self.advance();
            let right = self.parse_and()?;
            left = if left.is_truthy() { left } else { right };
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<JsValue, String> {
        let mut left = self.parse_equality()?;
        while matches!(self.peek(), Token::AndAnd) {
            self.advance();
            let right = self.parse_equality()?;
            left = if left.is_truthy() { right } else { left };
        }
        Ok(left)
    }

    fn parse_equality(&mut self) -> Result<JsValue, String> {
        let mut left = self.parse_comparison()?;
        loop {
            match self.peek() {
                Token::EqEq => {
                    self.advance();
                    let right = self.parse_comparison()?;
                    left = JsValue::Bool(loose_eq(&left, &right));
                }
                Token::EqEqEq => {
                    self.advance();
                    let right = self.parse_comparison()?;
                    left = JsValue::Bool(strict_eq(&left, &right));
                }
                Token::NotEq => {
                    self.advance();
                    let right = self.parse_comparison()?;
                    left = JsValue::Bool(!loose_eq(&left, &right));
                }
                Token::NotEqEq => {
                    self.advance();
                    let right = self.parse_comparison()?;
                    left = JsValue::Bool(!strict_eq(&left, &right));
                }
                _ => break,
            }
        }
        Ok(left)
    }

    fn parse_comparison(&mut self) -> Result<JsValue, String> {
        let mut left = self.parse_additive()?;
        loop {
            match self.peek() {
                Token::Lt => {
                    self.advance();
                    let right = self.parse_additive()?;
                    left = JsValue::Bool(compare_lt(&left, &right));
                }
                Token::LtEq => {
                    self.advance();
                    let right = self.parse_additive()?;
                    left = JsValue::Bool(compare_le(&left, &right));
                }
                Token::Gt => {
                    self.advance();
                    let right = self.parse_additive()?;
                    left = JsValue::Bool(compare_lt(&right, &left));
                }
                Token::GtEq => {
                    self.advance();
                    let right = self.parse_additive()?;
                    left = JsValue::Bool(compare_le(&right, &left));
                }
                _ => break,
            }
        }
        Ok(left)
    }

    fn parse_additive(&mut self) -> Result<JsValue, String> {
        let mut left = self.parse_multiplicative()?;
        loop {
            match self.peek() {
                Token::Plus => {
                    self.advance();
                    let right = self.parse_multiplicative()?;
                    left = match (&left, &right) {
                        (JsValue::Str(_), _) | (_, JsValue::Str(_)) => {
                            JsValue::Str(format!("{}{}", left.to_js_string(), right.to_js_string()))
                        }
                        _ => JsValue::Number(left.to_number() + right.to_number()),
                    };
                }
                Token::Minus => {
                    self.advance();
                    let right = self.parse_multiplicative()?;
                    left = JsValue::Number(left.to_number() - right.to_number());
                }
                _ => break,
            }
        }
        Ok(left)
    }

    fn parse_multiplicative(&mut self) -> Result<JsValue, String> {
        let mut left = self.parse_unary()?;
        loop {
            match self.peek() {
                Token::Star => {
                    self.advance();
                    let right = self.parse_unary()?;
                    left = JsValue::Number(left.to_number() * right.to_number());
                }
                Token::Slash => {
                    self.advance();
                    let right = self.parse_unary()?;
                    left = JsValue::Number(left.to_number() / right.to_number());
                }
                Token::Percent => {
                    self.advance();
                    let right = self.parse_unary()?;
                    left = JsValue::Number(left.to_number() % right.to_number());
                }
                _ => break,
            }
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<JsValue, String> {
        self.enter()?;
        let val = match self.peek() {
            Token::Bang => {
                self.advance();
                let v = self.parse_unary()?;
                JsValue::Bool(!v.is_truthy())
            }
            Token::Minus => {
                self.advance();
                let v = self.parse_unary()?;
                JsValue::Number(-v.to_number())
            }
            Token::Plus => {
                self.advance();
                let v = self.parse_unary()?;
                JsValue::Number(v.to_number())
            }
            _ => self.parse_postfix()?,
        };
        self.leave();
        Ok(val)
    }

    fn parse_args(&mut self) -> Result<Vec<JsValue>, String> {
        self.expect(&Token::LParen)?;
        let mut args = Vec::new();
        if !matches!(self.peek(), Token::RParen) {
            loop {
                args.push(self.parse_ternary()?);
                if matches!(self.peek(), Token::Comma) {
                    self.advance();
                } else {
                    break;
                }
            }
        }
        self.expect(&Token::RParen)?;
        Ok(args)
    }

    fn parse_postfix(&mut self) -> Result<JsValue, String> {
        let mut val = self.parse_primary()?;
        while matches!(self.peek(), Token::Dot) {
            self.advance();
            let member = match self.advance() {
                Token::Ident(name) => name,
                other => return Err(format!("expected member name after '.', got {other:?}")),
            };
            if matches!(self.peek(), Token::LParen) {
                let args = self.parse_args()?;
                val = eval_method(&val, &member, &args)?;
            } else {
                val = eval_property(&val, &member)?;
            }
        }
        Ok(val)
    }

    fn parse_primary(&mut self) -> Result<JsValue, String> {
        match self.advance() {
            Token::Number(n) => Ok(JsValue::Number(n)),
            Token::Str(s) => Ok(JsValue::Str(s)),
            Token::Bool(b) => Ok(JsValue::Bool(b)),
            Token::Null => Ok(JsValue::Null),
            Token::LParen => {
                let inner = self.parse_ternary()?;
                self.expect(&Token::RParen)?;
                Ok(inner)
            }
            Token::Ident(name) => {
                if name == "Math" && matches!(self.peek(), Token::Dot) {
                    self.advance();
                    let func = match self.advance() {
                        Token::Ident(m) => m,
                        other => return Err(format!("expected Math member, got {other:?}")),
                    };
                    if matches!(self.peek(), Token::LParen) {
                        let args = self.parse_args()?;
                        eval_math_fn(&func, &args)
                    } else {
                        eval_math_const(&func)
                    }
                } else if matches!(self.peek(), Token::LParen) {
                    let args = self.parse_args()?;
                    eval_global_fn(&name, &args)
                } else {
                    // Bare identifier treated as string fallback (common in DeluxeMenus placeholders)
                    Ok(JsValue::Str(name))
                }
            }
            other => Err(format!("unexpected token {other:?}")),
        }
    }
}

fn loose_eq(a: &JsValue, b: &JsValue) -> bool {
    match (a, b) {
        (JsValue::Null, JsValue::Null) => true,
        (JsValue::Null, _) | (_, JsValue::Null) => false,
        (JsValue::Bool(x), JsValue::Bool(y)) => x == y,
        (JsValue::Number(x), JsValue::Number(y)) => x == y,
        (JsValue::Str(x), JsValue::Str(y)) => x == y,
        _ => {
            let xn = a.to_number();
            let yn = b.to_number();
            if xn.is_nan() || yn.is_nan() {
                a.to_js_string() == b.to_js_string()
            } else {
                xn == yn
            }
        }
    }
}

fn strict_eq(a: &JsValue, b: &JsValue) -> bool {
    match (a, b) {
        (JsValue::Null, JsValue::Null) => true,
        (JsValue::Bool(x), JsValue::Bool(y)) => x == y,
        (JsValue::Number(x), JsValue::Number(y)) => x == y,
        (JsValue::Str(x), JsValue::Str(y)) => x == y,
        _ => false,
    }
}

fn compare_lt(a: &JsValue, b: &JsValue) -> bool {
    match (a, b) {
        (JsValue::Str(x), JsValue::Str(y)) => x < y,
        _ => a.to_number() < b.to_number(),
    }
}

fn compare_le(a: &JsValue, b: &JsValue) -> bool {
    match (a, b) {
        (JsValue::Str(x), JsValue::Str(y)) => x <= y,
        _ => a.to_number() <= b.to_number(),
    }
}

fn eval_global_fn(name: &str, args: &[JsValue]) -> Result<JsValue, String> {
    let first = args.first().cloned().unwrap_or(JsValue::Null);
    match name {
        "parseInt" => {
            let s = first.to_js_string();
            let t = s.trim();
            let radix = args
                .get(1)
                .map(|r| r.to_number() as u32)
                .filter(|r| (2..=36).contains(r))
                .unwrap_or(10);
            if radix == 10 {
                // Parse leading signed integer prefix, matching JS parseInt
                let mut end = 0;
                for (idx, ch) in t.char_indices() {
                    if (idx == 0 && (ch == '-' || ch == '+')) || ch.is_ascii_digit() {
                        end = idx + ch.len_utf8();
                    } else {
                        break;
                    }
                }
                let val = t[..end].parse::<i64>().map(|v| v as f64).unwrap_or(f64::NAN);
                Ok(JsValue::Number(val))
            } else {
                let val = i64::from_str_radix(t, radix)
                    .map(|v| v as f64)
                    .unwrap_or(f64::NAN);
                Ok(JsValue::Number(val))
            }
        }
        "parseFloat" => {
            let s = first.to_js_string();
            let t = s.trim();
            let mut end = 0;
            let mut seen_dot = false;
            for (idx, ch) in t.char_indices() {
                if (idx == 0 && (ch == '-' || ch == '+')) || ch.is_ascii_digit() {
                    end = idx + ch.len_utf8();
                } else if ch == '.' && !seen_dot {
                    seen_dot = true;
                    end = idx + 1;
                } else {
                    break;
                }
            }
            let val = t[..end].parse::<f64>().unwrap_or(f64::NAN);
            Ok(JsValue::Number(val))
        }
        "Number" => Ok(JsValue::Number(first.to_number())),
        "String" => Ok(JsValue::Str(first.to_js_string())),
        "Boolean" => Ok(JsValue::Bool(first.is_truthy())),
        "isNaN" => Ok(JsValue::Bool(first.to_number().is_nan())),
        "isFinite" => Ok(JsValue::Bool(first.to_number().is_finite())),
        _ => Err(format!("unsupported function '{name}'")),
    }
}

fn eval_math_const(name: &str) -> Result<JsValue, String> {
    match name {
        "PI" => Ok(JsValue::Number(std::f64::consts::PI)),
        "E" => Ok(JsValue::Number(std::f64::consts::E)),
        "SQRT2" => Ok(JsValue::Number(std::f64::consts::SQRT_2)),
        _ => Err(format!("unsupported Math constant 'Math.{name}'")),
    }
}

fn eval_math_fn(name: &str, args: &[JsValue]) -> Result<JsValue, String> {
    let a = args.first().map(JsValue::to_number).unwrap_or(f64::NAN);
    let b = args.get(1).map(JsValue::to_number).unwrap_or(f64::NAN);
    match name {
        "floor" => Ok(JsValue::Number(a.floor())),
        "ceil" => Ok(JsValue::Number(a.ceil())),
        "round" => Ok(JsValue::Number((a + 0.5).floor())),
        "abs" => Ok(JsValue::Number(a.abs())),
        "trunc" => Ok(JsValue::Number(a.trunc())),
        "sqrt" => Ok(JsValue::Number(a.sqrt())),
        "pow" => Ok(JsValue::Number(a.powf(b))),
        "min" => {
            let mut m = f64::INFINITY;
            for arg in args {
                let v = arg.to_number();
                if v.is_nan() {
                    return Ok(JsValue::Number(f64::NAN));
                }
                if v < m {
                    m = v;
                }
            }
            Ok(JsValue::Number(m))
        }
        "max" => {
            let mut m = f64::NEG_INFINITY;
            for arg in args {
                let v = arg.to_number();
                if v.is_nan() {
                    return Ok(JsValue::Number(f64::NAN));
                }
                if v > m {
                    m = v;
                }
            }
            Ok(JsValue::Number(m))
        }
        _ => Err(format!("unsupported Math function 'Math.{name}'")),
    }
}

fn eval_property(target: &JsValue, prop: &str) -> Result<JsValue, String> {
    match prop {
        "length" => Ok(JsValue::Number(target.to_js_string().chars().count() as f64)),
        _ => Err(format!("unsupported property '.{prop}'")),
    }
}

fn eval_method(target: &JsValue, method: &str, args: &[JsValue]) -> Result<JsValue, String> {
    let s = target.to_js_string();
    let arg0 = args.first().map(JsValue::to_js_string).unwrap_or_default();
    match method {
        "equals" => Ok(JsValue::Bool(s == arg0)),
        "equalsIgnoreCase" => Ok(JsValue::Bool(s.eq_ignore_ascii_case(&arg0))),
        "includes" | "contains" => Ok(JsValue::Bool(s.contains(&arg0))),
        "startsWith" => Ok(JsValue::Bool(s.starts_with(&arg0))),
        "endsWith" => Ok(JsValue::Bool(s.ends_with(&arg0))),
        "toLowerCase" => Ok(JsValue::Str(s.to_lowercase())),
        "toUpperCase" => Ok(JsValue::Str(s.to_uppercase())),
        "trim" => Ok(JsValue::Str(s.trim().to_owned())),
        "indexOf" => {
            let idx = s
                .find(&arg0)
                .map(|b| s[..b].chars().count() as f64)
                .unwrap_or(-1.0);
            Ok(JsValue::Number(idx))
        }
        "replace" => {
            let repl = args.get(1).map(JsValue::to_js_string).unwrap_or_default();
            Ok(JsValue::Str(s.replacen(&arg0, &repl, 1)))
        }
        "substring" => {
            let chars: Vec<char> = s.chars().collect();
            let start = args
                .first()
                .map(|v| (v.to_number().max(0.0) as usize).min(chars.len()))
                .unwrap_or(0);
            let end = args
                .get(1)
                .map(|v| (v.to_number().max(0.0) as usize).min(chars.len()))
                .unwrap_or(chars.len());
            let (lo, hi) = if start <= end {
                (start, end)
            } else {
                (end, start)
            };
            Ok(JsValue::Str(chars[lo..hi].iter().collect()))
        }
        _ => Err(format!("unsupported method '.{method}()'")),
    }
}

/// Parses and evaluates a JS expression into a [`JsValue`].
pub fn eval_expr(expr: &str) -> Result<JsValue, String> {
    let trimmed = expr.trim().trim_end_matches(';').trim();
    if trimmed.is_empty() {
        return Err("empty expression".to_owned());
    }
    let tokens = tokenize(trimmed)?;
    let mut parser = Parser::new(tokens);
    let val = parser.parse_ternary()?;
    if !matches!(parser.peek(), Token::Eof) {
        return Err(format!("unexpected trailing token {:?}", parser.peek()));
    }
    Ok(val)
}

/// Evaluates a JS expression and coerces the result to a boolean.
pub fn eval_bool(expr: &str) -> Result<bool, String> {
    eval_expr(expr).map(|v| v.is_truthy())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comparisons_logic_arithmetic_and_ternary() {
        assert!(eval_bool("10 >= 10").expect("eval"));
        assert!(!eval_bool("9 >= 10").expect("eval"));
        assert!(eval_bool("5 < 10 && 3 != 4").expect("eval"));
        assert!(eval_bool("5 > 10 || 'abc' === 'abc'").expect("eval"));
        assert!(!eval_bool("!true").expect("eval"));
        assert_eq!(eval_expr("(2 + 3) * 4 - 6 / 2").expect("eval"), JsValue::Number(17.0));
        assert_eq!(eval_expr("10 % 3").expect("eval"), JsValue::Number(1.0));
        assert_eq!(eval_expr("3 > 2 ? 'yes' : 'no'").expect("eval"), JsValue::Str("yes".into()));
        assert_eq!(eval_expr("1 > 2 ? 10 : 20").expect("eval"), JsValue::Number(20.0));
        assert!(eval_bool("'5' == 5").expect("eval"));
        assert!(!eval_bool("'5' === 5").expect("eval"));
        assert!(eval_bool("'5' !== 5").expect("eval"));
    }

    #[test]
    fn builtins_and_string_methods() {
        assert_eq!(eval_expr("parseInt('42px')").expect("eval"), JsValue::Number(42.0));
        assert_eq!(eval_expr("parseFloat('3.25rem')").expect("eval"), JsValue::Number(3.25));
        assert_eq!(eval_expr("Number('1,200')").expect("eval"), JsValue::Number(1200.0));
        assert_eq!(eval_expr("String(123)").expect("eval"), JsValue::Str("123".into()));
        assert_eq!(eval_expr("Math.floor(3.9)").expect("eval"), JsValue::Number(3.0));
        assert_eq!(eval_expr("Math.ceil(3.1)").expect("eval"), JsValue::Number(4.0));
        assert_eq!(eval_expr("Math.round(3.5)").expect("eval"), JsValue::Number(4.0));
        assert_eq!(eval_expr("Math.max(1, 9, 4)").expect("eval"), JsValue::Number(9.0));
        assert_eq!(eval_expr("Math.min(1, 9, 4)").expect("eval"), JsValue::Number(1.0));
        assert_eq!(eval_expr("Math.abs(-7)").expect("eval"), JsValue::Number(7.0));
        assert_eq!(eval_expr("Math.pow(2, 5)").expect("eval"), JsValue::Number(32.0));
        assert!(eval_bool("'Hello'.equals('Hello')").expect("eval"));
        assert!(eval_bool("'Hello'.equalsIgnoreCase('hello')").expect("eval"));
        assert!(eval_bool("'TokaMC'.includes('MC')").expect("eval"));
        assert!(eval_bool("'TokaMC'.startsWith('Toka')").expect("eval"));
        assert!(eval_bool("'TokaMC'.endsWith('MC')").expect("eval"));
        assert_eq!(
            eval_expr("'  Hi  '.trim().toLowerCase()").expect("eval"),
            JsValue::Str("hi".into())
        );
        assert_eq!(eval_expr("'abcdef'.length").expect("eval"), JsValue::Number(6.0));
        assert_eq!(
            eval_expr("'abcdef'.substring(1, 4)").expect("eval"),
            JsValue::Str("bcd".into())
        );
    }

    #[test]
    fn errors_are_handled_without_panicking() {
        assert!(eval_bool("").is_err());
        assert!(eval_bool("'unterminated").is_err());
        assert!(eval_bool("1 + (2").is_err());
        assert!(eval_bool("unknownFn()").is_err());
    }
}

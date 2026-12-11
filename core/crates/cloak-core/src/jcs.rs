//! RFC 8785 JSON Canonicalization Scheme (JCS) + strict duplicate-key-rejecting parser (`ART-02`).

use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use thiserror::Error;

pub const MAX_JS_SAFE_INTEGER: i64 = (1i64 << 53) - 1;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum JcsError {
    #[error("JSON serialization failed: {0}")]
    Serialize(String),
    #[error("invalid JSON syntax: {0}")]
    Syntax(String),
    #[error("duplicate JSON object key '{0}' rejected")]
    DuplicateKey(String),
    #[error("non-finite or unsupported float in canonical JSON")]
    UnsupportedNumber,
    #[error("invalid canonical decimal byte count '{0}'")]
    InvalidDecimal(String),
}

/// Validates and parses a canonical unsigned 64-bit decimal string (`"0"` or `[1-9][0-9]*`).
pub fn parse_uint64_decimal(raw: &str) -> Result<u64, JcsError> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(JcsError::InvalidDecimal(raw.into()));
    }
    if raw.len() > 1 && raw.starts_with('0') {
        return Err(JcsError::InvalidDecimal(raw.into()));
    }
    raw.parse::<u64>().map_err(|_| JcsError::InvalidDecimal(raw.into()))
}

/// Strictly parses UTF-8 JSON while rejecting duplicate object keys at any nesting depth (`ART-02`).
pub fn parse_strict_json_no_dups(input: &[u8]) -> Result<Value, JcsError> {
    let text = std::str::from_utf8(input).map_err(|e| JcsError::Syntax(e.to_string()))?;
    let mut parser = StrictParser { bytes: text.as_bytes(), pos: 0 };
    let val = parser.parse_value(0)?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() {
        return Err(JcsError::Syntax("trailing bytes after JSON value".into()));
    }
    Ok(val)
}

/// Serializes any `Serialize` value into RFC 8785 JCS canonical UTF-8 JSON bytes.
pub fn canonical_jcs_bytes<T: Serialize>(value: &T) -> Result<Vec<u8>, JcsError> {
    let v = serde_json::to_value(value).map_err(|e| JcsError::Serialize(e.to_string()))?;
    let mut out = String::new();
    write_jcs_value(&v, &mut out)?;
    Ok(out.into_bytes())
}

pub fn canonical_jcs_string<T: Serialize>(value: &T) -> Result<String, JcsError> {
    String::from_utf8(canonical_jcs_bytes(value)?).map_err(|e| JcsError::Serialize(e.to_string()))
}

/// Computes `"sha256:" + lowercase_hex(SHA256(JCS(value)))`.
pub fn sha256_prefixed_jcs<T: Serialize>(value: &T) -> Result<String, JcsError> {
    let bytes = canonical_jcs_bytes(value)?;
    Ok(format!("sha256:{}", hex::encode(Sha256::digest(&bytes))))
}

fn cmp_utf16_keys(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

fn write_jcs_string(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn write_jcs_value(v: &Value, out: &mut String) -> Result<(), JcsError> {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => {
            if let Some(u) = n.as_u64() {
                if u > MAX_JS_SAFE_INTEGER as u64 {
                    return Err(JcsError::UnsupportedNumber);
                }
                out.push_str(&u.to_string());
            } else if let Some(i) = n.as_i64() {
                if !(-MAX_JS_SAFE_INTEGER..=MAX_JS_SAFE_INTEGER).contains(&i) {
                    return Err(JcsError::UnsupportedNumber);
                }
                out.push_str(&i.to_string());
            } else if let Some(f) = n.as_f64() {
                if !f.is_finite() {
                    return Err(JcsError::UnsupportedNumber);
                }
                if f == 0.0 {
                    out.push('0');
                } else {
                    out.push_str(&serde_json::to_string(&f).map_err(|_| JcsError::UnsupportedNumber)?);
                }
            } else {
                return Err(JcsError::UnsupportedNumber);
            }
        }
        Value::String(s) => write_jcs_string(s, out),
        Value::Array(arr) => {
            out.push('[');
            for (i, item) in arr.iter().enumerate() {
                if i > 0 { out.push(','); }
                write_jcs_value(item, out)?;
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by(|(ka, _), (kb, _)| cmp_utf16_keys(ka, kb));
            out.push('{');
            for (i, (k, val)) in entries.into_iter().enumerate() {
                if i > 0 { out.push(','); }
                write_jcs_string(k, out);
                out.push(':');
                write_jcs_value(val, out)?;
            }
            out.push('}');
        }
    }
    Ok(())
}

struct StrictParser<'a> { bytes: &'a [u8], pos: usize }
impl<'a> StrictParser<'a> {
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\r' | b'\n') {
            self.pos += 1;
        }
    }
    fn peek(&self) -> Option<u8> { self.bytes.get(self.pos).copied() }
    fn parse_value(&mut self, depth: usize) -> Result<Value, JcsError> {
        if depth > 64 { return Err(JcsError::Syntax("JSON nesting depth exceeded".into())); }
        self.skip_ws();
        match self.peek().ok_or_else(|| JcsError::Syntax("unexpected EOF".into()))? {
            b'{' => self.parse_object(depth + 1),
            b'[' => self.parse_array(depth + 1),
            b'"' => Ok(Value::String(self.parse_string()?)),
            b't' => self.consume_lit(b"true", Value::Bool(true)),
            b'f' => self.consume_lit(b"false", Value::Bool(false)),
            b'n' => self.consume_lit(b"null", Value::Null),
            b'-' | b'0'..=b'9' => self.parse_number(),
            other => Err(JcsError::Syntax(format!("unexpected byte 0x{other:02x}"))),
        }
    }
    fn consume_lit(&mut self, lit: &[u8], val: Value) -> Result<Value, JcsError> {
        if self.bytes[self.pos..].starts_with(lit) { self.pos += lit.len(); Ok(val) }
        else { Err(JcsError::Syntax("invalid literal".into())) }
    }
    fn parse_string(&mut self) -> Result<String, JcsError> {
        let start = self.pos;
        if self.peek() != Some(b'"') { return Err(JcsError::Syntax("expected '\"'".into())); }
        self.pos += 1;
        while self.pos < self.bytes.len() {
            match self.bytes[self.pos] {
                b'\\' => { self.pos += 2; }
                b'"' => {
                    self.pos += 1;
                    let slice = &self.bytes[start..self.pos];
                    return serde_json::from_slice::<String>(slice).map_err(|e| JcsError::Syntax(e.to_string()));
                }
                b if b < 0x20 => return Err(JcsError::Syntax("unescaped control char".into())),
                _ => self.pos += 1,
            }
        }
        Err(JcsError::Syntax("unterminated string".into()))
    }
    fn parse_number(&mut self) -> Result<Value, JcsError> {
        let start = self.pos;
        while self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E') {
            self.pos += 1;
        }
        serde_json::from_slice::<Value>(&self.bytes[start..self.pos]).map_err(|e| JcsError::Syntax(e.to_string()))
    }
    fn parse_array(&mut self, depth: usize) -> Result<Value, JcsError> {
        self.pos += 1;
        let mut arr = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') { self.pos += 1; return Ok(Value::Array(arr)); }
        loop {
            arr.push(self.parse_value(depth)?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => { self.pos += 1; return Ok(Value::Array(arr)); }
                _ => return Err(JcsError::Syntax("expected ',' or ']'".into())),
            }
        }
    }
    fn parse_object(&mut self, depth: usize) -> Result<Value, JcsError> {
        self.pos += 1;
        let mut map = serde_json::Map::new();
        self.skip_ws();
        if self.peek() == Some(b'}') { self.pos += 1; return Ok(Value::Object(map)); }
        loop {
            self.skip_ws();
            let k = self.parse_string()?;
            if map.contains_key(&k) { return Err(JcsError::DuplicateKey(k)); }
            self.skip_ws();
            if self.peek() != Some(b':') { return Err(JcsError::Syntax("expected ':'".into())); }
            self.pos += 1;
            let v = self.parse_value(depth)?;
            map.insert(k, v);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => { self.pos += 1; return Ok(Value::Object(map)); }
                _ => return Err(JcsError::Syntax("expected ',' or '}'".into())),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn jcs_orders_keys_by_utf16_rejects_dups_and_enforces_safe_integers() {
        let v = parse_strict_json_no_dups(br#"{"b":1,"a":2,"c":[true,null,"x\ny"]}"#).unwrap();
        assert_eq!(canonical_jcs_string(&v).unwrap(), r#"{"a":2,"b":1,"c":[true,null,"x\ny"]}"#);
        // RFC 8785 §3.2.3 UTF-16 code-unit sorting: U+1D11E (surrogate 0xD834) sorts BEFORE U+FB33 (0xFB33).
        let u = parse_strict_json_no_dups("{\"\u{fb33}\":1,\"\u{1d11e}\":2}".as_bytes()).unwrap();
        assert_eq!(canonical_jcs_string(&u).unwrap(), "{\"\u{1d11e}\":2,\"\u{fb33}\":1}");
        // Duplicate keys rejected at root and nested levels.
        assert!(matches!(parse_strict_json_no_dups(br#"{"a":1,"a":2}"#), Err(JcsError::DuplicateKey(_))));
        assert!(matches!(parse_strict_json_no_dups(br#"{"o":{"k":1,"k":2}}"#), Err(JcsError::DuplicateKey(_))));
        // Unsafe 64-bit JSON number rejected; canonical decimal strings validated.
        assert!(matches!(canonical_jcs_bytes(&serde_json::json!({"big": 9007199254740993u64})), Err(JcsError::UnsupportedNumber)));
        assert_eq!(parse_uint64_decimal("0").unwrap(), 0);
        assert_eq!(parse_uint64_decimal("18446744073709551615").unwrap(), u64::MAX);
        assert!(parse_uint64_decimal("01").is_err() && parse_uint64_decimal("").is_err());
    }
}

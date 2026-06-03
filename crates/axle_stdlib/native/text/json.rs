//! `std/json` — validation + string-building helpers.
//!
//! `jsonValidate` is a real recursive-descent parser (no
//! `serde_json` dep) that fully checks structure without
//! materialising a value tree. The other helpers are pure
//! string formatters for emitting JSON by concatenation.

use axle_runtime::marshal::AxleString;
use axle_stdlib_macros::axle_native;

// ─── Validator ──────────────────────────────────────────────

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(s: &'a str) -> Self {
        Self {
            bytes: s.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() {
            match self.bytes[self.pos] {
                b' ' | b'\t' | b'\n' | b'\r' => self.pos += 1,
                _ => return,
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn eat(&mut self, b: u8) -> bool {
        if self.peek() == Some(b) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn eat_keyword(&mut self, kw: &[u8]) -> bool {
        if self.bytes[self.pos..].starts_with(kw) {
            self.pos += kw.len();
            true
        } else {
            false
        }
    }

    fn parse_value(&mut self) -> bool {
        self.skip_ws();
        let Some(c) = self.peek() else {
            return false;
        };
        match c {
            b'{' => self.parse_object(),
            b'[' => self.parse_array(),
            b'"' => self.parse_string(),
            b't' => self.eat_keyword(b"true"),
            b'f' => self.eat_keyword(b"false"),
            b'n' => self.eat_keyword(b"null"),
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => false,
        }
    }

    fn parse_object(&mut self) -> bool {
        if !self.eat(b'{') {
            return false;
        }
        self.skip_ws();
        if self.eat(b'}') {
            return true;
        }
        loop {
            self.skip_ws();
            if !self.parse_string() {
                return false;
            }
            self.skip_ws();
            if !self.eat(b':') {
                return false;
            }
            if !self.parse_value() {
                return false;
            }
            self.skip_ws();
            if self.eat(b',') {
                continue;
            }
            return self.eat(b'}');
        }
    }

    fn parse_array(&mut self) -> bool {
        if !self.eat(b'[') {
            return false;
        }
        self.skip_ws();
        if self.eat(b']') {
            return true;
        }
        loop {
            if !self.parse_value() {
                return false;
            }
            self.skip_ws();
            if self.eat(b',') {
                continue;
            }
            return self.eat(b']');
        }
    }

    fn parse_string(&mut self) -> bool {
        if !self.eat(b'"') {
            return false;
        }
        while self.pos < self.bytes.len() {
            let c = self.bytes[self.pos];
            self.pos += 1;
            match c {
                b'"' => return true,
                b'\\' => {
                    let Some(esc) = self.peek() else {
                        return false;
                    };
                    self.pos += 1;
                    match esc {
                        b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => {}
                        b'u' => {
                            // Need exactly 4 hex digits.
                            for _ in 0..4 {
                                let Some(h) = self.peek() else {
                                    return false;
                                };
                                if !h.is_ascii_hexdigit() {
                                    return false;
                                }
                                self.pos += 1;
                            }
                        }
                        _ => return false,
                    }
                }
                // Control chars (< 0x20) are invalid unescaped.
                c if c < 0x20 => return false,
                _ => {}
            }
        }
        false
    }

    fn parse_number(&mut self) -> bool {
        let start = self.pos;
        // Optional leading minus; we don't branch on it — JSON syntax
        // is the same with or without.
        self.eat(b'-');
        // Integer part.
        match self.peek() {
            Some(b'0') => {
                self.pos += 1;
            }
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return false,
        }
        // Fractional.
        if self.eat(b'.') {
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return false;
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        // Exponent.
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return false;
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        self.pos > start
    }
}

#[axle_native]
fn __axle_stdlib_json_jsonValidate(text: AxleString) -> bool {
    let mut p = Parser::new(text.as_str());
    if !p.parse_value() {
        return false;
    }
    p.skip_ws();
    p.pos == p.bytes.len()
}

// ─── Float stringification ──────────────────────────────────

#[axle_native]
fn __axle_stdlib_json_jsonF64ToString(v: f64) -> AxleString {
    if v.is_nan() || v.is_infinite() {
        return AxleString::from_rust("null".to_string());
    }
    AxleString::from_rust(v.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(x: &str) -> AxleString {
        AxleString::from_rust(x.to_string())
    }

    #[test]
    fn validate_accepts_canonical_json() {
        assert!(__axle_stdlib_json_jsonValidate(s("null")));
        assert!(__axle_stdlib_json_jsonValidate(s("true")));
        assert!(__axle_stdlib_json_jsonValidate(s("42")));
        assert!(__axle_stdlib_json_jsonValidate(s("-3.14e2")));
        assert!(__axle_stdlib_json_jsonValidate(s(r#""hello""#)));
        assert!(__axle_stdlib_json_jsonValidate(s("[1, 2, 3]")));
        assert!(__axle_stdlib_json_jsonValidate(s(r#"{"k": "v"}"#)));
        assert!(__axle_stdlib_json_jsonValidate(s(
            r#"{"a": 1, "b": [true, null, {"c": "d"}]}"#
        )));
    }

    #[test]
    fn validate_rejects_garbage() {
        assert!(!__axle_stdlib_json_jsonValidate(s("")));
        assert!(!__axle_stdlib_json_jsonValidate(s("[1, 2,]"))); // trailing comma
        assert!(!__axle_stdlib_json_jsonValidate(s(r#"{"k": }"#)));
        assert!(!__axle_stdlib_json_jsonValidate(s("01"))); // leading zero
        assert!(!__axle_stdlib_json_jsonValidate(s(r#""bad\xescape""#)));
    }

    #[test]
    fn f64_inf_and_nan_become_null() {
        assert_eq!(
            __axle_stdlib_json_jsonF64ToString(f64::NAN).as_str(),
            "null"
        );
        assert_eq!(
            __axle_stdlib_json_jsonF64ToString(f64::INFINITY).as_str(),
            "null"
        );
        assert_eq!(__axle_stdlib_json_jsonF64ToString(1.5).as_str(), "1.5");
    }
}

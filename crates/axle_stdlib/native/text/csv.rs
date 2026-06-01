//! `std/csv` — RFC 4180 single-row parser, index-based.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use axle_common::lang::exception_name as exception_class_name;
use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;

fn raise(_err: *mut AxleException, msg: String) -> AxleString {
    // _err is unused — codegen omits the out-param; propagation
    // flows through AxleException::raise → axle_native_throw.
    AxleException::raise(exception_class_name::INDEX_OUT_OF_BOUNDS, &msg);
    AxleString::empty()
}

/// Single-row parser. Returns the parsed fields verbatim — no
/// trimming, no quote unescaping deferred. Doubled `""` inside a
/// quoted field is collapsed to a single `"`.
fn parse_row(line: &str) -> Vec<String> {
    let mut fields: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if in_quotes {
            if c == b'"' {
                // Doubled quote = literal `"`.
                if i + 1 < bytes.len() && bytes[i + 1] == b'"' {
                    cur.push('"');
                    i += 2;
                    continue;
                }
                in_quotes = false;
                i += 1;
                continue;
            }
            cur.push(c as char);
            i += 1;
        } else {
            match c {
                b',' => {
                    fields.push(std::mem::take(&mut cur));
                    i += 1;
                }
                b'"' if cur.is_empty() => {
                    in_quotes = true;
                    i += 1;
                }
                _ => {
                    cur.push(c as char);
                    i += 1;
                }
            }
        }
    }
    fields.push(cur);
    fields
}

#[axle_native]
fn __axle_stdlib_csv_csvFieldCount(line: AxleString) -> i32 {
    parse_row(line.as_str()).len() as i32
}

#[axle_native]
fn __axle_stdlib_csv_csvField(line: AxleString, index: i32, err: *mut AxleException) -> AxleString {
    let fields = parse_row(line.as_str());
    if index < 0 || (index as usize) >= fields.len() {
        return raise(
            err,
            format!("csvField({}): out of bounds (len {})", index, fields.len()),
        );
    }
    AxleString::from_rust(fields[index as usize].clone())
}

#[axle_native]
fn __axle_stdlib_csv_csvEncode(field: AxleString) -> AxleString {
    let s = field.as_str();
    let needs_quoting = s.contains(',') || s.contains('"') || s.contains('\n');
    if !needs_quoting {
        return AxleString::from_rust(s.to_string());
    }
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        if c == '"' {
            out.push_str("\"\"");
        } else {
            out.push(c);
        }
    }
    out.push('"');
    AxleString::from_rust(out)
}

#[axle_native]
fn __axle_stdlib_csv_csvJoin2(a: AxleString, b: AxleString) -> AxleString {
    AxleString::from_rust(format!("{},{}", a.as_str(), b.as_str()))
}

#[axle_native]
fn __axle_stdlib_csv_csvJoin3(a: AxleString, b: AxleString, c: AxleString) -> AxleString {
    AxleString::from_rust(format!("{},{},{}", a.as_str(), b.as_str(), c.as_str()))
}

#[axle_native]
fn __axle_stdlib_csv_csvJoin4(
    a: AxleString,
    b: AxleString,
    c: AxleString,
    d: AxleString,
) -> AxleString {
    AxleString::from_rust(format!(
        "{},{},{},{}",
        a.as_str(),
        b.as_str(),
        c.as_str(),
        d.as_str()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(x: &str) -> AxleString {
        AxleString::from_rust(x.to_string())
    }

    #[test]
    fn parses_simple_row() {
        assert_eq!(__axle_stdlib_csv_csvFieldCount(s("a,b,c")), 3);
        let mut e = AxleException;
        assert_eq!(
            __axle_stdlib_csv_csvField(s("a,b,c"), 0, &mut e).as_str(),
            "a"
        );
        assert_eq!(
            __axle_stdlib_csv_csvField(s("a,b,c"), 2, &mut e).as_str(),
            "c"
        );
    }

    #[test]
    fn parses_quoted_field_with_comma() {
        let line = s(r#""hello, world",x"#);
        assert_eq!(__axle_stdlib_csv_csvFieldCount(s(line.as_str())), 2);
        let mut e = AxleException;
        assert_eq!(
            __axle_stdlib_csv_csvField(s(line.as_str()), 0, &mut e).as_str(),
            "hello, world"
        );
    }

    #[test]
    fn doubled_quote_collapses() {
        let line = s(r#""he said ""hi""",end"#);
        let mut e = AxleException;
        assert_eq!(
            __axle_stdlib_csv_csvField(s(line.as_str()), 0, &mut e).as_str(),
            r#"he said "hi""#
        );
    }

    #[test]
    fn out_of_bounds_throws() {
        let mut e = AxleException;
        let _ = __axle_stdlib_csv_csvField(s("a,b"), 5, &mut e);
        assert_eq!(
            AxleException::last_raised().expect("expected throw").0,
            exception_class_name::INDEX_OUT_OF_BOUNDS
        );
    }

    #[test]
    fn encode_round_trip() {
        let plain = __axle_stdlib_csv_csvEncode(s("simple"));
        assert_eq!(plain.as_str(), "simple");
        let with_comma = __axle_stdlib_csv_csvEncode(s("a,b"));
        assert_eq!(with_comma.as_str(), "\"a,b\"");
        let with_quote = __axle_stdlib_csv_csvEncode(s("he said \"hi\""));
        assert_eq!(with_quote.as_str(), "\"he said \"\"hi\"\"\"");
    }

    #[test]
    fn join3_separates_with_comma() {
        let r = __axle_stdlib_csv_csvJoin3(s("a"), s("b"), s("c"));
        assert_eq!(r.as_str(), "a,b,c");
    }
}

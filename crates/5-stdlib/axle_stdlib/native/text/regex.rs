//! `std/regex` — conventional Pattern / Matcher around the Rust
//! `regex` crate.
//!
//! Pattern compilation failure raises `IllegalArgumentException`
//! (the standard contract for `PatternSyntaxException`, which we don't
//! ship as a distinct class). Invalid regex syntax flows through the
//! standard exception bridge, carrying the engine's reason; the empty
//! pattern is valid and matches the empty string.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use regex::Regex;

use axle_common::lang::exception_name as exception_class_name;

use axle_runtime::marshal::{AxleException, AxleString};
use axle_runtime::sync::Mutex;
use axle_stdlib_macros::axle_native;

use crate::native::handles;

/// Registry handle for a compiled regex pattern. Wraps a `regex::Regex`
/// directly; immutable after construction so it can be shared across matchers.
pub struct PatternHandle(pub Regex);

/// Mutable matcher iterator. Holds the pattern's handle value, not a reference:
/// nothing keeps the pattern alive while the matcher lives, so a released
/// pattern leaves an id that the next `find` dereferences. Plus a snapshot of
/// the input and the running cursor.
pub struct MatcherHandle(pub Mutex<MatcherState>);

/// Inner state of a `Matcher` — the pattern handle id, the input string,
/// the running cursor and the bounds of the last successful match.
pub struct MatcherState {
    pattern_handle: i64,
    input: String,
    cursor: usize,
    last_match: Option<(usize, usize)>,
    captures: Vec<(usize, usize)>,
}

/// The message of a pattern that does not compile: the source text and the
/// reason the engine gives, so the caller learns where the syntax is wrong.
fn compile_failure_message(source: &str, reason: &regex::Error) -> String {
    format!("Pattern.compile({source:?}): invalid regex syntax: {reason}")
}

#[axle_native]
fn __axle_stdlib_regex_Pattern_new(regex: AxleString) -> i64 {
    match Regex::new(regex.as_str()) {
        Ok(re) => handles::register(PatternHandle(re)),
        Err(reason) => {
            AxleException::raise(
                exception_class_name::ILLEGAL_ARGUMENT,
                &compile_failure_message(regex.as_str(), &reason),
            );
            0
        }
    }
}

#[axle_native]
fn __axle_stdlib_regex_Pattern_pattern(handle: i64) -> AxleString {
    let out = handles::with::<PatternHandle, String>(handle, |p| p.0.as_str().to_string())
        .unwrap_or_default();
    AxleString::from_rust(out)
}

#[axle_native]
fn __axle_stdlib_regex_Pattern_matches(handle: i64, input: AxleString) -> bool {
    handles::with_or_default::<PatternHandle, bool>(handle, false, |p| {
        // `Pattern.matches` requires the regex to match the
        // entire input. The Rust crate's default is unanchored, so
        // we wrap with `^...$` at the boundary.
        let anchored = format!("^(?:{})$", p.0.as_str());
        match Regex::new(&anchored) {
            Ok(re) => re.is_match(input.as_str()),
            Err(_) => false,
        }
    })
}

#[axle_native]
fn __axle_stdlib_regex_Pattern_find(handle: i64, input: AxleString) -> bool {
    handles::with_or_default::<PatternHandle, bool>(handle, false, |p| p.0.is_match(input.as_str()))
}

#[axle_native]
fn __axle_stdlib_regex_Pattern_replaceAll(
    handle: i64,
    input: AxleString,
    replacement: AxleString,
) -> AxleString {
    let out = handles::with::<PatternHandle, String>(handle, |p| {
        p.0.replace_all(input.as_str(), replacement.as_str())
            .into_owned()
    })
    .unwrap_or_else(|| input.as_str().to_string());
    AxleString::from_rust(out)
}

#[axle_native]
fn __axle_stdlib_regex_Pattern_replaceFirst(
    handle: i64,
    input: AxleString,
    replacement: AxleString,
) -> AxleString {
    let out = handles::with::<PatternHandle, String>(handle, |p| {
        p.0.replacen(input.as_str(), 1, replacement.as_str())
            .into_owned()
    })
    .unwrap_or_else(|| input.as_str().to_string());
    AxleString::from_rust(out)
}

#[axle_native]
fn __axle_stdlib_regex_Pattern_split(handle: i64, input: AxleString) -> AxleString {
    // The parts come back joined by `\n`: the `string[]` return is not
    // marshalled, so callers split the result on the same delimiter.
    let out = handles::with::<PatternHandle, String>(handle, |p| {
        p.0.split(input.as_str()).collect::<Vec<_>>().join("\n")
    })
    .unwrap_or_else(|| input.as_str().to_string());
    AxleString::from_rust(out)
}

#[axle_native]
fn __axle_stdlib_regex_Pattern_close(_handle: i64, _err: *mut AxleException) {
    // The compiled regex owns no OS resource, so the release contract has
    // nothing to give back here; the boxed pattern is freed by `__release`
    // at the owner's scope exit.
}

#[axle_native]
fn __axle_stdlib_regex_Pattern___release(handle: i64) {
    handles::release::<PatternHandle>(handle);
}

#[axle_native]
fn __axle_stdlib_regex_Pattern_matcher(handle: i64, input: AxleString) -> i64 {
    handles::register(MatcherHandle(Mutex::new(MatcherState {
        pattern_handle: handle,
        input: input.as_str().to_string(),
        cursor: 0,
        last_match: None,
        captures: Vec::new(),
    })))
}

// --- Matcher -----------------------------------------------------------------

#[axle_native]
fn __axle_stdlib_regex_Matcher_new() -> i64 {
    // Unused factory — Matchers are always built via Pattern.matcher().
    // Returning 0 keeps the synthesised zero-arg ctor type-safe.
    0
}

fn matcher_with<R>(handle: i64, f: impl FnOnce(&mut MatcherState, &Regex) -> R) -> Option<R> {
    handles::with::<MatcherHandle, Option<R>>(handle, |m| {
        let mut state = m.0.lock();
        let pat_handle = state.pattern_handle;
        handles::with::<PatternHandle, R>(pat_handle, |p| f(&mut state, &p.0))
    })
    .flatten()
}

#[axle_native]
fn __axle_stdlib_regex_Matcher_find(handle: i64) -> bool {
    matcher_with::<bool>(handle, |state, re| {
        if state.cursor > state.input.len() {
            return false;
        }
        // The search starts at the cursor inside the whole input, so `^` and
        // `\b` still see the text before it.
        match re.captures_at(&state.input, state.cursor) {
            Some(caps) => {
                // Group 0 is the whole match — `Captures` from a
                // successful `captures_at()` always has it. Fall back
                // to "no match" instead of panicking across the FFI
                // boundary if the `regex` crate ever changes that.
                let Some(m) = caps.get(0) else {
                    return false;
                };
                let (start, end) = (m.start(), m.end());
                state.last_match = Some((start, end));
                state.captures = caps
                    .iter()
                    .map(|opt| match opt {
                        Some(g) => (g.start(), g.end()),
                        None => (usize::MAX, usize::MAX),
                    })
                    .collect();
                // An empty match steps over one whole character so the
                // cursor never lands inside a multi-byte sequence.
                state.cursor = if end == start {
                    end + state.input[end..].chars().next().map_or(1, char::len_utf8)
                } else {
                    end
                };
                true
            }
            None => {
                state.last_match = None;
                state.captures.clear();
                false
            }
        }
    })
    .unwrap_or(false)
}

#[axle_native]
fn __axle_stdlib_regex_Matcher_matches(handle: i64) -> bool {
    // `matches()` is a whole-input anchored match — equivalent to
    // `^(?:pattern)$`. Mirror `find()` and populate `last_match` /
    // `captures` so `group()` / `groupAt()` / `start()` / `end()`
    // read the right state afterwards.
    matcher_with::<bool>(handle, |state, re| {
        let anchored = format!("^(?:{})$", re.as_str());
        let anchored_re = match Regex::new(&anchored) {
            Ok(r) => r,
            Err(_) => return false,
        };
        match anchored_re.captures(&state.input) {
            Some(caps) => {
                let Some(m) = caps.get(0) else {
                    return false;
                };
                state.last_match = Some((m.start(), m.end()));
                state.captures = caps
                    .iter()
                    .map(|opt| match opt {
                        Some(g) => (g.start(), g.end()),
                        None => (usize::MAX, usize::MAX),
                    })
                    .collect();
                true
            }
            None => {
                state.last_match = None;
                state.captures.clear();
                false
            }
        }
    })
    .unwrap_or(false)
}

#[axle_native]
fn __axle_stdlib_regex_Matcher_group(handle: i64) -> AxleString {
    let out = handles::with::<MatcherHandle, String>(handle, |m| {
        let state = m.0.lock();
        match state.last_match {
            Some((s, e)) => state.input[s..e].to_string(),
            None => String::new(),
        }
    })
    .unwrap_or_default();
    AxleString::from_rust(out)
}

#[axle_native]
fn __axle_stdlib_regex_Matcher_groupAt(handle: i64, index: i32) -> AxleString {
    let out = handles::with::<MatcherHandle, String>(handle, |m| {
        let state = m.0.lock();
        if index < 0 {
            return String::new();
        }
        match state.captures.get(index as usize) {
            Some(&(s, e)) if s != usize::MAX => state.input[s..e].to_string(),
            _ => String::new(),
        }
    })
    .unwrap_or_default();
    AxleString::from_rust(out)
}

#[axle_native]
fn __axle_stdlib_regex_Matcher_groupCount(handle: i64) -> i32 {
    handles::with_or_default::<MatcherHandle, i32>(handle, 0, |m| {
        // `groupCount` returns the number of capture groups
        // **excluding** group 0 — same convention.
        let state = m.0.lock();
        state
            .captures
            .len()
            .saturating_sub(1)
            .min(i32::MAX as usize) as i32
    })
}

#[axle_native]
fn __axle_stdlib_regex_Matcher_start(handle: i64) -> i32 {
    handles::with_or_default::<MatcherHandle, i32>(handle, -1, |m| {
        let state = m.0.lock();
        state
            .last_match
            .map(|(s, _)| s.min(i32::MAX as usize) as i32)
            .unwrap_or(-1)
    })
}

#[axle_native]
fn __axle_stdlib_regex_Matcher_end(handle: i64) -> i32 {
    handles::with_or_default::<MatcherHandle, i32>(handle, -1, |m| {
        let state = m.0.lock();
        state
            .last_match
            .map(|(_, e)| e.min(i32::MAX as usize) as i32)
            .unwrap_or(-1)
    })
}

#[axle_native]
fn __axle_stdlib_regex_Matcher_reset(handle: i64) {
    let _ = handles::with::<MatcherHandle, ()>(handle, |m| {
        let mut state = m.0.lock();
        state.cursor = 0;
        state.last_match = None;
        state.captures.clear();
    });
}

#[axle_native]
fn __axle_stdlib_regex_Matcher_replaceAll(handle: i64, replacement: AxleString) -> AxleString {
    let out = matcher_with::<String>(handle, |state, re| {
        re.replace_all(&state.input, replacement.as_str())
            .into_owned()
    })
    .unwrap_or_default();
    AxleString::from_rust(out)
}

#[axle_native]
fn __axle_stdlib_regex_Matcher___release(handle: i64) {
    handles::release::<MatcherHandle>(handle);
}

#[cfg(test)]
mod tests {
    use super::*;

    // The pattern is invalid on purpose: the test needs the engine's own refusal.
    #[allow(clippy::invalid_regex)]
    #[test]
    fn test_compile_failure_message_carries_the_engine_reason() {
        let reason = Regex::new("(").expect_err("an unclosed group is invalid");
        let message = compile_failure_message("(", &reason);
        assert!(message.starts_with("Pattern.compile(\"(\"): invalid regex syntax: "));
        assert!(message.len() > "Pattern.compile(\"(\"): invalid regex syntax: ".len());
    }

    #[test]
    fn test_the_empty_pattern_compiles_and_matches_the_empty_string() {
        let re = Regex::new("").expect("the empty pattern is valid");
        assert!(re.is_match(""));
    }
}

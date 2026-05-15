//! `std/cli` — minimal argv-parsing helpers.

use axle_runtime::marshal::AxleString;
use axle_stdlib_macros::axle_native;
use std::sync::OnceLock;

fn argv() -> &'static [String] {
    static CACHE: OnceLock<Vec<String>> = OnceLock::new();
    CACHE.get_or_init(|| std::env::args().collect())
}

fn flag_variants(name: &str) -> [String; 2] {
    [format!("--{}", name), format!("-{}", name)]
}

#[axle_native]
fn __axle_stdlib_cli_argParseFlag(name: AxleString) -> bool {
    let needles = flag_variants(name.as_str());
    argv().iter().any(|a| needles.iter().any(|n| n == a))
}

#[axle_native]
fn __axle_stdlib_cli_argParseOption(name: AxleString) -> AxleString {
    let prefixes_eq = [
        format!("--{}=", name.as_str()),
        format!("-{}=", name.as_str()),
    ];
    let exact = flag_variants(name.as_str());
    let args = argv();
    for (i, a) in args.iter().enumerate() {
        // `--name=value` form.
        for p in &prefixes_eq {
            if let Some(rest) = a.strip_prefix(p.as_str()) {
                return AxleString::from_rust(rest.to_string());
            }
        }
        // `--name value` form.
        if exact.iter().any(|n| n == a) {
            if let Some(v) = args.get(i + 1) {
                return AxleString::from_rust(v.clone());
            }
        }
    }
    AxleString::empty()
}

#[axle_native]
fn __axle_stdlib_cli_argHasOption(name: AxleString) -> bool {
    let prefixes_eq = [
        format!("--{}=", name.as_str()),
        format!("-{}=", name.as_str()),
    ];
    let exact = flag_variants(name.as_str());
    let args = argv();
    for (i, a) in args.iter().enumerate() {
        if prefixes_eq.iter().any(|p| a.starts_with(p.as_str())) {
            return true;
        }
        if exact.iter().any(|n| n == a) {
            // Exact-form needs a following value to count as an option.
            return args.get(i + 1).is_some();
        }
    }
    false
}

#[axle_native]
fn __axle_stdlib_cli_argFirstPositional() -> i32 {
    // Skip argv[0] (program name), return first arg that doesn't
    // start with `-`. Two-pass O(n) — no allocation.
    for (i, a) in argv().iter().enumerate().skip(1) {
        if !a.starts_with('-') {
            return i as i32;
        }
    }
    -1
}

#[cfg(test)]
mod tests {
    use super::*;

    // The argv cache is process-wide (set from cargo test's argv),
    // so we only test logic that's pure given a hypothetical argv.

    #[test]
    fn flag_variants_includes_both_forms() {
        let v = super::flag_variants("verbose");
        assert!(v.contains(&"--verbose".to_string()));
        assert!(v.contains(&"-verbose".to_string()));
    }

    #[test]
    fn argv_cache_is_stable() {
        let a = argv().to_vec();
        let b = argv().to_vec();
        assert_eq!(a, b);
    }

    #[test]
    fn parse_flag_returns_bool() {
        // Whatever the test argv is, the call must not panic and
        // must return a bool (well-formed FFI).
        let _ = __axle_stdlib_cli_argParseFlag(AxleString::from_rust(
            "definitely-not-a-real-flag-xyz".to_string(),
        ));
    }
}

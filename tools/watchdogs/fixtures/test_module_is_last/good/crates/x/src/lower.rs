//! A file whose test module is its last item, with an embedded source fixture.
//!
//! The raw string holds Axle source whose own column-0 `}` and `fn` must not be
//! read as Rust items — the reason the region scan tracks string literals.

pub fn above_the_tests() -> u32 {
    1
}

pub struct AlsoAbove {
    pub field: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = r#"
fn helper(x : i64) : i64 { return x + 1; }
fn main() : i32 { return 0; }
"#;

    const PLAIN: &str = "
fn also_axle() : i32 {
    return 0;
}
";

    #[test]
    fn test_above_the_tests_returns_one() {
        assert_eq!(above_the_tests(), 1);
        assert!(!SRC.is_empty() && !PLAIN.is_empty());
    }
}

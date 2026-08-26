//! The forms that must keep passing: a typed error, an `.expect` whose
//! message IS the invariant, a debug-only assertion, and the macros inside a
//! test module where a panic is the assertion.

/// The impossible case as data, not as a crash (CONV-023).
pub fn classify(kind: u32) -> Result<&'static str, String> {
    match kind {
        0 => Ok("leaf"),
        1 => Ok("branch"),
        other => Err(format!("unclassified node kind {other}")),
    }
}

/// `.expect` allowed because the message names what makes `None` unreachable.
pub fn asserted(v: Option<u32>) -> u32 {
    v.expect("the seed is filed before any node reads it")
}

/// A debug-only invariant harness is explicitly permitted (CONV-023).
pub fn checked(lo: u32, hi: u32) -> u32 {
    debug_assert!(lo <= hi, "an interval is built low-first");
    hi - lo
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_classify_unknown_kind_is_an_error() {
        assert!(classify(9).is_err());
        let v: Option<u32> = None;
        assert!(std::panic::catch_unwind(|| v.expect("")).is_err());
    }

    #[test]
    #[should_panic(expected = "not built yet")]
    fn test_todo_marks_an_unbuilt_branch() {
        todo!("not built yet")
    }
}

//! Fixture: an LLVM label table with one entry nothing emits.

pub const LL_EMITTED_BLOCK: &str = "emitted.block";
/// Nothing names this outside the table — the lowering that did was deleted,
/// and `dead_code` never looks at a `pub` item in a `pub` module.
pub const LL_ABANDONED_BLOCK: &str = "abandoned.block";

#[cfg(test)]
mod tests {
    use super::*;

    /// A self-test is not a call site: the entry it exercises is still read by
    /// nothing that emits.
    #[test]
    fn test_abandoned_block_has_its_text() {
        assert_eq!(LL_ABANDONED_BLOCK, "abandoned.block");
    }
}

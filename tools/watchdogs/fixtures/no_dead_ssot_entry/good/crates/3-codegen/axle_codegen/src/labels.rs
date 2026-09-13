//! Fixture: every label the table declares is named by a lowering.

pub const LL_EMITTED_BLOCK: &str = "emitted.block";

pub fn ll_indexed_block(i: usize) -> String {
    format!("emitted.block.{}", i)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_indexed_block_formats_its_index() {
        assert_eq!(ll_indexed_block(2), "emitted.block.2");
    }
}

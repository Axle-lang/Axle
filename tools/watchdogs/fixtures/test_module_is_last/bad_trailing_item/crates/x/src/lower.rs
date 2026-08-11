//! A file whose test module is followed by production code.

pub fn above_the_tests() -> u32 {
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_above_the_tests_returns_one() {
        assert_eq!(above_the_tests(), 1);
    }
}

/// Below the test module, and therefore invisible to check_file_lengths.sh —
/// which is the whole reason this gate exists.
pub struct HiddenFromEveryGate {
    pub field: u32,
}

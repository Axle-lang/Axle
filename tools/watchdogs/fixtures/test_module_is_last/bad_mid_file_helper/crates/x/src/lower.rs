//! A file with a test-only helper module in the middle.

pub fn above() -> u32 {
    1
}

#[cfg(test)]
pub(crate) mod test_override {
    use std::cell::Cell;

    thread_local! {
        static FORCED: Cell<Option<bool>> = const { Cell::new(None) };
    }
}

pub fn below_the_helper() -> u32 {
    2
}

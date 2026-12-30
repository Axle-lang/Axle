//! Whether a store runs whenever control passes it.

/// Where a store sits, which decides whether it runs whenever its target's
/// block runs past it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) enum StoreSite {
    /// A statement, or a block's tail: it runs each time control reaches it.
    Statement,
    /// Inside a larger expression, possibly under one arm of it.
    Nested,
}

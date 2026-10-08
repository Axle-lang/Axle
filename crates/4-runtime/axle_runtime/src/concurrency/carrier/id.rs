//! Which carrier: the identity every module that names one shares.
//!
//! A leaf on purpose. The registry, the deference rule, the peer loop, the
//! injector and the handle-owner tag all speak of a carrier, and an id defined in
//! any one of them would make the others import it — and the registry imports the
//! deference rule, so it could not be the one that holds it.

/// Which carrier, in the terms the registry and a handle's owner tag name one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct CarrierId(u32);

impl CarrierId {
    /// The carrier at `raw`.
    pub(crate) const fn new(raw: u32) -> Self {
        Self(raw)
    }

    /// Where this carrier sits in the registry's table.
    pub(crate) const fn index(self) -> usize {
        self.0 as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The id is what addresses a carrier's row, so its index must be the slot
    /// the registry filed it in.
    #[test]
    fn test_carrier_id_indexes_the_row_it_was_filed_in() {
        assert_eq!(CarrierId::new(0).index(), 0);
        assert_eq!(CarrierId::new(3).index(), 3);
    }

    #[test]
    fn test_carrier_ids_of_different_rows_differ() {
        assert_ne!(CarrierId::new(1), CarrierId::new(2));
    }
}

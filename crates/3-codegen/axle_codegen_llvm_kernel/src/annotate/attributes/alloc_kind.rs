//! The `allockind(...)` function attribute: which role an allocator-model
//! function plays, as the flag set LLVM reads.
//!
//! LLVM reads `allockind` as an integer-valued enum attribute whose bits name
//! the role (`alloc`, `realloc`, `free`) and the contract of the block it hands
//! back (`uninitialized`, `zeroed`, `aligned`). A free-form string attribute of
//! the same name is inert — nothing consults it — so the role reaches the
//! optimiser only through this integer mask.
//!
//! The name is `AllocFnKind`, LLVM's own word for the role axis, and not
//! `AllocKind`: the back end already has an `AllocKind` naming the tier a
//! binding is allocated in (heap / stack / arena / shared), and two senses of
//! one name in the same area is a reader trap.

/// The LLVM `AllocFnKind` bits this back end mints, with the word LLVM prints
/// for each, in print order. The mask an [`AllocFnKind`] carries is a set of
/// these; its [`spelling`](AllocFnKind::spelling) is the words joined. LLVM's
/// enum holds three more (`realloc`, `free`, `aligned`), absent because no
/// allocator this back end stamps takes one.
const ALLOC_FLAG_WORDS: [(u64, &str); 3] = [(1, "alloc"), (8, "uninitialized"), (16, "zeroed")];

/// An `allockind` mask: bits from [`ALLOC_FLAG_WORDS`] naming the role and the
/// block's contract. Built only from the named constants below, so a set the
/// LLVM verifier would reject has no value to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AllocFnKind {
    mask: u64,
}

impl AllocFnKind {
    /// `alloc,uninitialized`: a `malloc`-shaped allocator.
    pub const FRESH_UNINITIALIZED: Self = Self { mask: 1 | 8 };

    /// `alloc,zeroed`: a `calloc`-shaped allocator.
    pub const FRESH_ZEROED: Self = Self { mask: 1 | 16 };

    /// The comma-joined words LLVM prints between the quotes of
    /// `allockind("...")` — the inverse of the bit table, so a test binds a
    /// constant's bits to the words they name.
    pub fn spelling(self) -> String {
        ALLOC_FLAG_WORDS
            .iter()
            .filter(|(bit, _)| self.mask & bit != 0)
            .map(|(_, word)| *word)
            .collect::<Vec<_>>()
            .join(",")
    }

    /// The integer operand of the enum attribute.
    pub(crate) fn bits(self) -> u64 {
        self.mask
    }
}

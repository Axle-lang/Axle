//! Whether a function's body is the shared release of a trait's objects.
//!
//! Carried by [`crate::HirFunction`]; written by `hir_passes::dispatch::shared_trait_destroy`
//! on the function it synthesises, read by codegen's `DropTraitObject`
//! lowering to decide whether the statement is the dispatch itself or a
//! release site that calls it.

use serde::{Deserialize, Serialize};

/// The role of a function in the release of `dyn Trait` values.
///
/// A release of a trait object runs the destructor of whichever class the
/// object turns out to be, a `switch` over every implementer. Emitted at each
/// release site it repeats the same arms, so sema gives each trait one function
/// whose single statement is that release and rewrites every other site into a
/// call. The statement is the same `DropTraitObject` in both places; the
/// function it sits in says which one it is.
///
/// The default is [`TraitReleaseBody::Ordinary`]: a function wrongly held to be
/// a dispatcher would lower its release sites as the whole `switch` again, and
/// one wrongly held ordinary calls a function that may not exist; neither is
/// reachable from an unstamped function, which holds no `DropTraitObject` for a
/// trait that has a shared function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TraitReleaseBody {
    /// An ordinary function: a release of a trait object in it is a call to the
    /// trait's shared function, or the inline `switch` when the trait has none.
    #[default]
    Ordinary,
    /// The shared release function of a trait: its `DropTraitObject` is the
    /// `switch` over the implementers, with the null guard the other sites no
    /// longer carry.
    Dispatcher,
}

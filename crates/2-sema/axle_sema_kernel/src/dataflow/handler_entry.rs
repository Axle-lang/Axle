//! Where a handler starts: the one policy each flow lattice states for the
//! edge from a protected block into its `catch`.
//!
//! A handler is entered from somewhere inside the block it protects, and a
//! forward walk has to pick one state to start it from. Which state is right
//! depends on the question the lattice asks, so the answer is a property of the
//! lattice, stated once as [`HandlerLattice::HANDLER_ENTRY`], and every check
//! walking that lattice reads it through [`ProtectedBlock::handler_entry`]
//! instead of deciding at its own `try`.
//!
//! | Policy | Question it suits | Leans toward |
//! |---|---|---|
//! | [`HandlerEntry::JoinOfRaisingSites`] | *may* a binding be spent here? | refusing, as far as the raise-site predicate does |
//! | [`HandlerEntry::StartOfTheBlock`] | *must* a key be assigned here? | refusing |
//! | [`HandlerEntry::AfterEveryRelease`] | is a resource released on every path? | accepting |
//!
//! Entry: the walk of a protected block, with what it observed. Exit: the state
//! its handlers start from, or [`Unobserved`] when the policy reads an
//! observation the walk did not make. Nothing here names an Axle type (R-09).

/// Where a handler is entered from, as a lattice's question decides it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandlerEntry {
    /// From every point of the protected block that can raise: the entry is
    /// the merge of the states there, the state before the block when no point
    /// can raise. A consume written before the raise reaches the handler, so a
    /// *may* question reads it as spent.
    JoinOfRaisingSites,
    /// From the start of the protected block: a raise can precede any effect
    /// the block has, so none of them counts. The safe side of a *must*
    /// question, which needs no raise-site predicate to stay sound.
    StartOfTheBlock,
    /// From after every release the block writes: the state before the block
    /// with each of them applied, as though the raise came last. A release
    /// written after a call that may throw is not a leak on the handler's
    /// path; covering that case is the front end's business.
    AfterEveryRelease,
}

/// A flow lattice a handler can be entered on.
pub trait HandlerLattice: Sized {
    /// The lattice's one policy for a handler's entry.
    const HANDLER_ENTRY: HandlerEntry;

    /// The state where the paths carrying `states` merge, `None` when no path
    /// does.
    fn merge(states: Vec<Self>) -> Option<Self>;
}

/// What the walk of one protected block observed, for its handlers' entry.
#[derive(Debug, Clone, PartialEq)]
pub struct ProtectedBlock<S> {
    /// The state the block was entered with.
    pub before: S,
    /// The state at each point of the block that can raise into a handler,
    /// `None` when the walk does not record them.
    pub raising_sites: Option<Vec<S>>,
    /// `before` with every release the block writes applied, `None` when the
    /// lattice releases nothing.
    pub after_every_release: Option<S>,
}

/// A refusal: the lattice's policy reads an observation the walk of the
/// protected block did not make.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unobserved {
    /// The policy that could not be answered.
    pub policy: HandlerEntry,
}

impl<S: HandlerLattice> ProtectedBlock<S> {
    /// The state the block's handlers start from, under `S`'s policy.
    #[must_use = "a handler walked from another state answers a different question"]
    pub fn handler_entry(self) -> Result<S, Unobserved> {
        let policy = S::HANDLER_ENTRY;
        match policy {
            HandlerEntry::JoinOfRaisingSites => {
                let sites = self.raising_sites.ok_or(Unobserved { policy })?;
                Ok(S::merge(sites).unwrap_or(self.before))
            }
            HandlerEntry::StartOfTheBlock => Ok(self.before),
            HandlerEntry::AfterEveryRelease => {
                self.after_every_release.ok_or(Unobserved { policy })
            }
        }
    }
}

/// The three policy doors, for a walk that holds exactly the observation its
/// lattice's policy reads. A lattice whose policy is another one fails to
/// compile, so no walk can reach a refusal at run time.
impl<S: HandlerLattice> ProtectedBlock<S> {
    /// The handlers' entry of a lattice that starts them at the block's start.
    #[must_use = "a handler walked from another state answers a different question"]
    pub fn start_of_the_block(before: S) -> S {
        const {
            assert!(matches!(S::HANDLER_ENTRY, HandlerEntry::StartOfTheBlock));
        }
        before
    }

    /// The handlers' entry of a lattice that reads the state with every
    /// release of the block applied.
    #[must_use = "a handler walked from another state answers a different question"]
    pub fn after_every_release(released: S) -> S {
        const {
            assert!(matches!(S::HANDLER_ENTRY, HandlerEntry::AfterEveryRelease));
        }
        released
    }

    /// The handlers' entry of a lattice that merges the states at the points
    /// of the block that can raise; `before` when no point can.
    #[must_use = "a handler walked from another state answers a different question"]
    pub fn join_of_raising_sites(before: S, raising_sites: Vec<S>) -> S {
        const {
            assert!(matches!(S::HANDLER_ENTRY, HandlerEntry::JoinOfRaisingSites));
        }
        S::merge(raising_sites).unwrap_or(before)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The facts held on a path, merged by intersection, under each policy.
    #[derive(Debug, Clone, PartialEq)]
    struct AtRaises {
        held: Vec<u32>,
    }

    #[derive(Debug, Clone, PartialEq)]
    struct AtStart {
        held: Vec<u32>,
    }

    #[derive(Debug, Clone, PartialEq)]
    struct AfterReleases {
        held: Vec<u32>,
    }

    fn intersect(states: impl IntoIterator<Item = Vec<u32>>) -> Option<Vec<u32>> {
        let mut states = states.into_iter();
        let first = states.next()?;
        Some(states.fold(first, |kept, next| {
            kept.into_iter()
                .filter(|fact| next.contains(fact))
                .collect()
        }))
    }

    impl HandlerLattice for AtRaises {
        const HANDLER_ENTRY: HandlerEntry = HandlerEntry::JoinOfRaisingSites;
        fn merge(states: Vec<Self>) -> Option<Self> {
            intersect(states.into_iter().map(|s| s.held)).map(|held| AtRaises { held })
        }
    }

    impl HandlerLattice for AtStart {
        const HANDLER_ENTRY: HandlerEntry = HandlerEntry::StartOfTheBlock;
        fn merge(states: Vec<Self>) -> Option<Self> {
            intersect(states.into_iter().map(|s| s.held)).map(|held| AtStart { held })
        }
    }

    impl HandlerLattice for AfterReleases {
        const HANDLER_ENTRY: HandlerEntry = HandlerEntry::AfterEveryRelease;
        fn merge(states: Vec<Self>) -> Option<Self> {
            intersect(states.into_iter().map(|s| s.held)).map(|held| AfterReleases { held })
        }
    }

    const BEFORE: u32 = 1;
    const RAISED: u32 = 2;

    #[test]
    fn test_handler_entry_join_of_raising_sites_merges_the_sites() {
        let block = ProtectedBlock {
            before: AtRaises { held: vec![BEFORE] },
            raising_sites: Some(vec![
                AtRaises {
                    held: vec![BEFORE, RAISED],
                },
                AtRaises { held: vec![RAISED] },
            ]),
            after_every_release: None,
        };
        assert_eq!(block.handler_entry(), Ok(AtRaises { held: vec![RAISED] }));
    }

    #[test]
    fn test_handler_entry_join_of_no_raising_site_is_the_state_before() {
        let block = ProtectedBlock {
            before: AtRaises { held: vec![BEFORE] },
            raising_sites: Some(Vec::new()),
            after_every_release: None,
        };
        assert_eq!(block.handler_entry(), Ok(AtRaises { held: vec![BEFORE] }));
    }

    #[test]
    fn test_handler_entry_join_of_unrecorded_raising_sites_is_refused() {
        let block = ProtectedBlock {
            before: AtRaises { held: vec![BEFORE] },
            raising_sites: None,
            after_every_release: Some(AtRaises { held: vec![RAISED] }),
        };
        assert_eq!(
            block.handler_entry(),
            Err(Unobserved {
                policy: HandlerEntry::JoinOfRaisingSites
            })
        );
    }

    #[test]
    fn test_handler_entry_start_of_the_block_ignores_what_the_block_did() {
        let block = ProtectedBlock {
            before: AtStart { held: vec![BEFORE] },
            raising_sites: Some(vec![AtStart { held: vec![RAISED] }]),
            after_every_release: Some(AtStart { held: vec![RAISED] }),
        };
        assert_eq!(block.handler_entry(), Ok(AtStart { held: vec![BEFORE] }));
    }

    #[test]
    fn test_handler_entry_after_every_release_reads_the_released_state() {
        let block = ProtectedBlock {
            before: AfterReleases { held: vec![BEFORE] },
            raising_sites: Some(vec![AfterReleases { held: vec![BEFORE] }]),
            after_every_release: Some(AfterReleases { held: vec![RAISED] }),
        };
        assert_eq!(
            block.handler_entry(),
            Ok(AfterReleases { held: vec![RAISED] })
        );
    }

    #[test]
    fn test_handler_entry_doors_agree_with_the_general_door() {
        let sites = vec![
            AtRaises {
                held: vec![BEFORE, RAISED],
            },
            AtRaises { held: vec![RAISED] },
        ];
        let general = ProtectedBlock {
            before: AtRaises { held: vec![BEFORE] },
            raising_sites: Some(sites.clone()),
            after_every_release: None,
        }
        .handler_entry();
        let door = ProtectedBlock::join_of_raising_sites(AtRaises { held: vec![BEFORE] }, sites);
        assert_eq!(general, Ok(door));
        assert_eq!(
            ProtectedBlock::start_of_the_block(AtStart { held: vec![BEFORE] }),
            AtStart { held: vec![BEFORE] }
        );
        assert_eq!(
            ProtectedBlock::after_every_release(AfterReleases { held: vec![RAISED] }),
            AfterReleases { held: vec![RAISED] }
        );
    }

    #[test]
    fn test_handler_entry_after_every_release_without_releases_is_refused() {
        let block = ProtectedBlock {
            before: AfterReleases { held: vec![BEFORE] },
            raising_sites: None,
            after_every_release: None,
        };
        assert_eq!(
            block.handler_entry(),
            Err(Unobserved {
                policy: HandlerEntry::AfterEveryRelease
            })
        );
    }
}

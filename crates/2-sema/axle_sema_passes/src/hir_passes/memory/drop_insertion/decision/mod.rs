//! The release verdict of every owned allocation site, stated as kernel facts
//! and decided once.
//!
//! # Pipeline role
//!
//! The producers keep their proofs: the escape stamp says whether a value
//! leaves its frame, `bindings::moved_out` where it goes, `bindings::drop_flags`
//! and `bindings::departing` on which paths. None of them decides who releases.
//! Each states what it proved as [`SiteFacts`] — [`heap_site`] for an allocation
//! on the heap, [`facts`] for the tiers whose releaser the tier fixes — the kernel's
//! `decide` answers, and [`SiteDecisions`](table::SiteDecisions) files the
//! answer under the site, so a second answer for one site is refused. At the end
//! of the walk the table is closed against [`sites`], every owned allocation of
//! the body, and [`store_sites`], every store onto an owning target: a site with
//! no verdict, and a verdict that is a refusal, are internal errors with the span
//! of the allocation or the store. Every reclaim files its conclusion for the
//! store it examines, so a store left without one is a shape no reclaim handles,
//! and fails loudly rather than leaking in silence.
//!
//! # Entry / exit invariants
//!
//! Entry: a site is decided once, where its binding is declared, before the
//! scope registers anything for it. Exit: the walk reads the filed decision to
//! learn which exits release the binding
//! ([`SiteDecisions::exits_owed`](table::SiteDecisions::exits_owed)), and does
//! not ask the escape verdict again.
//!
//! The raising half of a decision is not read from this table: the owner of the
//! block a raising constructor abandons is one fact per constructor
//! (`HirFunction::unwind_owner`), and each site's facts state a constructor that
//! cannot raise.

pub(super) mod facts;
pub(super) mod heap_site;
pub(super) mod journal;
pub(super) mod sites;
pub(super) mod store_sites;
pub(super) mod table;

use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, TypeId};
use axle_hir_core::positions::FieldIndex;

use axle_sema_ownership::decide::{Decision, ReleaseOwner};

/// The facts one site is decided from, keyed by the names this pass uses: the
/// binding that owns the value and the allocation whose launches are joined.
pub(super) type SiteFacts = axle_sema_ownership::decide::SiteFacts<LocalId, HirNodeId, FieldIndex>;

/// Who owes the release of one site.
pub(super) type SiteOwner = ReleaseOwner<LocalId, HirNodeId>;

/// The verdict for one site.
pub(super) type SiteDecision = Decision<LocalId, HirNodeId, FieldIndex>;

/// One field of a class, owed a release in a constructor or at teardown.
pub(super) type FieldSite = axle_sema_ownership::decide::FieldSite<TypeId, FunctionId, FieldIndex>;

/// The field verdicts of one constructor, or of the program's teardowns.
pub(super) type FieldDecisions =
    axle_sema_ownership::decide::FieldDecisions<TypeId, FunctionId, FieldIndex>;

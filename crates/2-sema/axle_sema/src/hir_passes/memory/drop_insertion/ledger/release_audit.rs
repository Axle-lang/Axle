//! What the release ledger left open when a body's walk ended.
//!
//! # Why this exists
//!
//! The ledger bounds a backing at **at most one** release by construction —
//! `claim` refuses a second filing — so a double free needs no check anywhere.
//! The other direction is not like that: storage this body acquired and **no**
//! producer released is a property of the *walk*, and a walk that ends without
//! asking has exactly the shape of a walk that found nothing to release. That
//! is the state a leak lives in, and the kernel answers it with
//! [`axle_sema_kernel::ownership::Closed`].
//!
//! # Why it reports instead of refusing
//!
//! A release nobody filed costs the program a leak, which is memory-safe;
//! refusing to compile it would reject programs that are correct today. So the
//! answer is a trace a harness reads, not a diagnostic an author has to answer
//! — and the switch is off unless `AXLE_OWNERSHIP_AUDIT` is set, so a normal
//! build pays a relaxed atomic load per body.
//!
//! # Entry / exit invariants
//!
//! Entry: one body's walk has ended and its ledger is closed. Exit: one stderr
//! line per body that left something open, and nothing at all when the audit is
//! off or the body is clean.

use std::env;
use std::sync::atomic::{AtomicU8, Ordering};

use axle_hir::HirFunction;
use axle_sema_kernel::ownership::Closed;

use super::release::Backed;

/// The switch. `AXLE_OWNERSHIP_AUDIT` (any value) turns the report on.
const AUDIT_ENV: &str = "AXLE_OWNERSHIP_AUDIT";

/// `0` off, `1` on, `2` not-yet-probed — cached so the env lookup happens once.
static STATE: AtomicU8 = AtomicU8::new(2);

fn enabled() -> bool {
    match STATE.load(Ordering::Relaxed) {
        0 => false,
        1 => true,
        _ => {
            let on = env::var_os(AUDIT_ENV).is_some();
            STATE.store(on as u8, Ordering::Relaxed);
            on
        }
    }
}

/// Report what one body's walk left open, naming the body and the storage.
///
/// The three readings are printed. `acquired` is storage this body obtained and
/// nobody released — the leak by omission. `unproven` is storage no producer
/// vouched for, where every claim was refused for want of an origin; it is the
/// safe direction, and it is printed anyway because a producer that never
/// states an origin is the fact that keeps storage out of the `acquired` set
/// altogether. `element_conflicts` is the third: two names gave one slot set
/// contradictory duties, which is a producer bug the kernel settled on
/// `Withheld` so the slots leak rather than being freed twice.
pub(in super::super) fn report(f: &HirFunction, closed: Closed<Backed>) {
    if closed.is_empty() || !enabled() {
        return;
    }
    eprintln!(
        "[own] `{}` closes with {} acquired, {} unproven, {} slot conflicts; \
         acquired={:?} unproven={:?} conflicts={:?}",
        f.name,
        closed.acquired().len(),
        closed.unproven().len(),
        closed.element_conflicts().len(),
        closed.acquired(),
        closed.unproven(),
        closed.element_conflicts(),
    );
}

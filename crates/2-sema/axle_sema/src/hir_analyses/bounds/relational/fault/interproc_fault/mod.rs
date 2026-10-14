//! Interprocedural **entry facts** — what a function may assume about its
//! parameters because every caller guarantees it.
//!
//! Per sealed function this computes one `Dbc` over its canonical
//! interface keys (κ0, each parameter, its length, its size): the kernel
//! `intersect` of what each call site proves about the actuals. An edge in it
//! is any difference relation — `size ≤ recv.size()`, `i < recv.length`,
//! `off ≤ n` — and the consumer *queries* the store rather than reading a
//! pre-computed answer about one distinguished pair.
//!
//! That generality is the whole point of the shape. A fact welded to the codegen
//! metadata for reading a length could express exactly one relation between
//! exactly two container-shaped parameters, because the carrier of the fact also
//! had to carry the emission shape. The two are separate — the relation in
//! `entry`, the metadata in `receiver`.
//!
//! **Soundness (paramount — the discharge retargets to an unchecked access).**
//! Three gates, all fail-closed:
//!
//! - **Sealed callee.** `SealedCallees` must permit the function: the program
//!   is a first-order executable, the function is not reachable as a value, an
//!   override, a trait slot or an exported symbol, and no lambda calls it. Any of
//!   those reaches the callee through a path the call-site scan cannot record, so
//!   the precondition would be discharged on the recorded callers alone.
//! - **Every** site must establish a relation for it to survive: a site the
//!   harvest never reached contributes the empty store, and meeting with ⊤ drops
//!   it.
//! - **Invalidating parameters are forgotten.** A parameter the body reassigns
//!   or takes the address of no longer holds its entry value, and a container
//!   the body can *shrink* invalidates any bound stated against its size — the
//!   consumer re-checks against the fixed entry value, never a live size. Both
//!   are expressed as `forget_keys` over the interface keys, so they constrain
//!   *every* fact the store carries rather than one relation.
//!
//! One file per responsibility: `entry` drives the meet and the gates,
//! `call_site` reads what one site proves, `receiver` is the length-read metadata.

mod call_site;
mod entry;
mod receiver;

pub(crate) use entry::entry_facts;
pub(crate) use receiver::{receiver_meta, RecvMeta};

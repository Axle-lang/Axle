//! Whether a call moves its argument into a container slot the callee owns.

/// Whether a call **moves** its matching argument into a container slot
/// the callee owns move-in (a collection mutator storing an owned
/// `string` / owned class element), consuming the source binding.
///
/// Orthogonal to [`OwnershipKind::Owned`] on purpose: promoting a collection
/// parameter to `own` would perturb `moved_out::collect_moved_out` and
/// `ffi_string_ownership`, which key off `Owned` for their own dispositions.
///
/// This bare signal is stamped by the per-instantiation reclaim rewrite and
/// read by two consumers: the E0501 consume site
/// (`hir_checks::ownership::flow::transfers`), which transitions the
/// argument to `Consumed` so a later read fires `use_after_consume`; and the
/// escape / stack-promotion pass
/// (`axle_sema_facts::ownership::retention::OwnershipFacts::moves_into_container`),
/// which keeps a `HeapAlloc` moved into the slot heap-resident so each stored
/// element is a distinct allocation. A two-variant enum, not a `bool`
/// (CONV-015).
///
/// Stamped for move-in dispositions — an owned `string` (freed per-slot at
/// teardown) and an owned-class element (consumed so the moved-in instance is
/// not stack-promoted) — **never** a co-owned `Shared<U>` element, whose
/// store inc's the source (the caller keeps its reference), so consuming it
/// would break co-ownership.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ContainerMove {
    /// The argument is not moved into an owned container slot.
    #[default]
    None,
    /// The argument is moved into a move-in owned container slot — the
    /// source binding is consumed at the call site.
    Consumes,
}

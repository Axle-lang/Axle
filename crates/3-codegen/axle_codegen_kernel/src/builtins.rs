//! Generic builtin dispatcher — Layer 0 (L0 KERNEL).
//!
//! The mechanism a back-end reuses to route a numeric builtin id to a
//! concrete lowering, without re-rolling the id → entry table and the
//! parallel arity/dispatch string-compare chains by hand. It is fully
//! generic over the carrier `C` (the back-end's codegen state), the
//! argument type `A`, the produced value `V`, and the error `E`: it
//! names no HIR / Axle type, so it stays L0 (R-09) and is testable in
//! isolation with dummy types.
//!
//! A back-end builds one [`BuiltinDispatcher`], [`register`]s each
//! builtin with its [`Arity`] contract and lowering fn pointer, then
//! [`dispatch`]es a call: the dispatcher validates the argument count
//! against the registered arity, routes to the lowering on success, and
//! surfaces a caller-shaped error (`on_arity_err` / `on_unknown`) on a
//! mismatch or an unregistered id.
//!
//! [`register`]: BuiltinDispatcher::register
//! [`dispatch`]: BuiltinDispatcher::dispatch

use crate::dense_map::DenseMap;

/// Argument-count contract for a registered builtin.
///
/// A back-end's own arity enum (e.g. an L1 spec table) maps onto this at
/// the registration point — the kernel keeps its own copy so it depends
/// on no domain crate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arity {
    /// Exactly `n` arguments.
    Exact(u8),
    /// At least `n` arguments (a required prefix followed by extras).
    AtLeast(u8),
    /// Any number of arguments, including zero.
    Variadic,
}

impl Arity {
    /// Does an argument count of `n` satisfy this contract?
    #[must_use]
    pub fn accepts(self, n: usize) -> bool {
        match self {
            Arity::Exact(k) => n == k as usize,
            Arity::AtLeast(k) => n >= k as usize,
            Arity::Variadic => true,
        }
    }
}

/// A builtin lowering: consumes the carrier `C` and the call args `&[A]`,
/// yielding a value `V` or an error `E`. A plain fn pointer (so `Copy`).
pub type LowerFn<C, A, V, E> = fn(&mut C, &[A]) -> Result<V, E>;

/// One registered builtin: its arity contract and its lowering fn.
///
/// Manually `Copy`/`Clone` (unconditionally, no bound on the generics):
/// both fields — an [`Arity`] and a plain fn pointer — are always `Copy`
/// regardless of `C` / `A` / `V` / `E`, which lets the entry ride the
/// `T: Copy` [`DenseMap`] store.
struct Entry<C, A, V, E> {
    arity: Arity,
    lower: LowerFn<C, A, V, E>,
}

impl<C, A, V, E> Clone for Entry<C, A, V, E> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<C, A, V, E> Copy for Entry<C, A, V, E> {}

/// Dense-id → (arity, lowering) table with generic dispatch.
///
/// Keyed by the builtin's numeric id via a [`DenseMap`] (direct
/// indexing, ids minted in registration order). Generic over the
/// carrier `C`, argument `A`, value `V`, and error `E` so it references
/// no domain type (R-09).
pub struct BuiltinDispatcher<C, A, V, E> {
    entries: DenseMap<Entry<C, A, V, E>>,
}

impl<C, A, V, E> Default for BuiltinDispatcher<C, A, V, E> {
    fn default() -> Self {
        Self {
            entries: DenseMap::default(),
        }
    }
}

impl<C, A, V, E> BuiltinDispatcher<C, A, V, E> {
    /// A dispatcher with no builtins registered.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Build a dispatcher from a declarative `(id, arity, lowering)`
    /// sequence in one shot — the table-driven alternative to `new()`
    /// followed by a hand-rolled `register` loop. A back-end keeps its
    /// wired builtins as one data table and hands it here. Last write per
    /// id wins, matching [`register`]'s replace semantics.
    ///
    /// [`register`]: BuiltinDispatcher::register
    #[must_use]
    pub fn from_entries(
        entries: impl IntoIterator<Item = (u32, Arity, LowerFn<C, A, V, E>)>,
    ) -> Self {
        let mut dispatcher = Self::new();
        for (id, arity, lower) in entries {
            dispatcher.register(id, arity, lower);
        }
        dispatcher
    }

    /// Register `id`'s arity contract and lowering fn. A re-registration
    /// of the same id replaces the previous entry.
    pub fn register(&mut self, id: u32, arity: Arity, lower: LowerFn<C, A, V, E>) {
        self.entries.insert(id, Entry { arity, lower });
    }

    /// Dispatch a call to builtin `id` with `args`.
    ///
    /// Validates the argument count against the registered [`Arity`]
    /// first: a mismatch is turned into an error by `on_arity_err`; an
    /// unregistered id by `on_unknown`; otherwise the registered
    /// lowering runs with `ctx` and `args`.
    ///
    /// # Errors
    /// Returns the `E` produced by the lowering, or the one built by
    /// `on_arity_err` / `on_unknown` when the call cannot be routed.
    pub fn dispatch(
        &self,
        id: u32,
        ctx: &mut C,
        args: &[A],
        on_arity_err: impl FnOnce(u32, Arity, usize) -> E,
        on_unknown: impl FnOnce(u32) -> E,
    ) -> Result<V, E> {
        match self.entries.get(&id) {
            Some(entry) if entry.arity.accepts(args.len()) => (entry.lower)(ctx, args),
            Some(entry) => Err(on_arity_err(id, entry.arity, args.len())),
            None => Err(on_unknown(id)),
        }
    }

    /// Look up `id`'s registered [`Arity`] and lowering fn **without**
    /// running it, returning a *copy* of the entry.
    ///
    /// Both fields are `Copy` (an [`Arity`] and a plain fn pointer), so
    /// the returned pair borrows nothing from `self`. A back-end that
    /// stores the dispatcher *inside* its own carrier `C` can therefore
    /// release the `&self` borrow this call takes before re-borrowing
    /// `C` mutably to run the lowering — sidestepping the borrow
    /// conflict [`dispatch`] would hit in that setup (it holds `&self`
    /// across the `&mut C` it passes on). Unlike [`dispatch`], the
    /// caller shapes its own unknown-id / arity errors.
    ///
    /// [`dispatch`]: BuiltinDispatcher::dispatch
    #[must_use]
    pub fn lookup(&self, id: u32) -> Option<(Arity, LowerFn<C, A, V, E>)> {
        self.entries
            .get(&id)
            .map(|entry| (entry.arity, entry.lower))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A counter carrier so tests can observe that a lowering actually
    /// ran with the right `ctx` / `args`.
    #[derive(Default)]
    struct Ctx {
        calls: u32,
    }

    fn double(ctx: &mut Ctx, args: &[i32]) -> Result<i32, String> {
        ctx.calls += 1;
        Ok(args[0] * 2)
    }

    fn sum(ctx: &mut Ctx, args: &[i32]) -> Result<i32, String> {
        ctx.calls += 1;
        Ok(args.iter().sum())
    }

    fn dispatch(
        reg: &BuiltinDispatcher<Ctx, i32, i32, String>,
        ctx: &mut Ctx,
        id: u32,
        args: &[i32],
    ) -> Result<i32, String> {
        reg.dispatch(
            id,
            ctx,
            args,
            |id, arity, got| format!("arity: id={id} {arity:?} got {got}"),
            |id| format!("unknown: id={id}"),
        )
    }

    type Row = (u32, Arity, LowerFn<Ctx, i32, i32, String>);

    /// A table naming one id twice ends with the later row, as `register` does: the
    /// rows are applied in order, so the second replaces the first.
    #[test]
    fn test_from_entries_keeps_the_last_row_written_for_an_id() {
        let rows: [Row; 2] = [(0, Arity::Exact(1), double), (0, Arity::Variadic, sum)];
        let reg: BuiltinDispatcher<Ctx, i32, i32, String> = BuiltinDispatcher::from_entries(rows);
        let mut ctx = Ctx::default();

        assert_eq!(
            dispatch(&reg, &mut ctx, 0, &[1, 2, 3]),
            Ok(6),
            "the later row's lowering (sum) must answer, not the earlier (double)"
        );
    }

    /// `lookup` answers for a registered id and for no other: a hole in the table is
    /// not an entry.
    #[test]
    fn test_lookup_answers_none_for_an_unregistered_id_and_the_arity_for_a_registered_one() {
        let mut reg = BuiltinDispatcher::new();
        reg.register(0, Arity::Exact(1), double);

        assert_eq!(reg.lookup(0).map(|(arity, _)| arity), Some(Arity::Exact(1)));
        assert!(reg.lookup(1).is_none(), "id 1 was never registered");
    }

    /// The lowering `lookup` hands back is the one registered for that id, and it runs
    /// the registered body.
    #[test]
    fn test_lookup_hands_back_a_lowering_that_runs_the_registered_body() {
        let mut reg = BuiltinDispatcher::new();
        reg.register(0, Arity::Exact(1), double);
        let (_, lower) = reg.lookup(0).expect("id 0 is registered");
        let mut ctx = Ctx::default();

        assert_eq!(lower(&mut ctx, &[21]), Ok(42));
        assert_eq!(
            ctx.calls, 1,
            "the handed-back lowering must be the registered one"
        );
    }

    /// An arity refusal names the id and the contract it broke, and the count it got,
    /// so the caller's diagnostic can say what was expected.
    #[test]
    fn test_dispatch_arity_error_names_the_id_and_the_contract_it_broke() {
        let mut reg = BuiltinDispatcher::new();
        reg.register(0, Arity::Exact(1), double);
        let mut ctx = Ctx::default();

        let err = dispatch(&reg, &mut ctx, 0, &[1, 2]).expect_err("two arguments against Exact(1)");

        assert!(err.contains("id=0"), "the id is named: {err}");
        assert!(
            err.contains("Exact(1)"),
            "the broken contract is named: {err}"
        );
        assert!(err.contains("got 2"), "the count received is named: {err}");
    }

    /// `Exact(0)` admits no argument and `AtLeast(0)` admits none too: the bound is
    /// inclusive at zero on both sides.
    #[test]
    fn test_arity_exact_zero_and_atleast_zero_admit_no_arguments() {
        assert!(Arity::Exact(0).accepts(0));
        assert!(!Arity::Exact(0).accepts(1));
        assert!(Arity::AtLeast(0).accepts(0));
    }

    /// A registration past an empty slot leaves that slot unregistered: the id below
    /// the one registered is unknown, not routed to a neighbour.
    #[test]
    fn test_dispatch_leaves_an_unregistered_id_below_a_registered_one_unknown() {
        let mut reg = BuiltinDispatcher::new();
        reg.register(2, Arity::Variadic, sum);
        let mut ctx = Ctx::default();

        let err = dispatch(&reg, &mut ctx, 1, &[1]).expect_err("id 1 is a hole");
        assert_eq!(err, "unknown: id=1");
        assert_eq!(dispatch(&reg, &mut ctx, 2, &[]), Ok(0));
    }

    #[test]
    fn test_arity_accepts_exact_atleast_variadic() {
        assert!(Arity::Exact(2).accepts(2));
        assert!(!Arity::Exact(2).accepts(1));
        assert!(!Arity::Exact(2).accepts(3));
        assert!(Arity::AtLeast(1).accepts(1));
        assert!(Arity::AtLeast(1).accepts(5));
        assert!(!Arity::AtLeast(1).accepts(0));
        assert!(Arity::Variadic.accepts(0));
        assert!(Arity::Variadic.accepts(9));
    }

    #[test]
    fn test_dispatch_registered_exact_routes_to_lowering() {
        let mut reg = BuiltinDispatcher::new();
        reg.register(0, Arity::Exact(1), double);
        let mut ctx = Ctx::default();
        assert_eq!(dispatch(&reg, &mut ctx, 0, &[21]), Ok(42));
        assert_eq!(ctx.calls, 1, "the lowering must have run once");
    }

    #[test]
    fn test_dispatch_variadic_accepts_any_count() {
        let mut reg = BuiltinDispatcher::new();
        reg.register(3, Arity::Variadic, sum);
        let mut ctx = Ctx::default();
        assert_eq!(dispatch(&reg, &mut ctx, 3, &[]), Ok(0));
        assert_eq!(dispatch(&reg, &mut ctx, 3, &[1, 2, 3]), Ok(6));
    }

    #[test]
    fn test_dispatch_atleast_below_minimum_hits_arity_err() {
        let mut reg = BuiltinDispatcher::new();
        reg.register(1, Arity::AtLeast(2), sum);
        let mut ctx = Ctx::default();
        let err = dispatch(&reg, &mut ctx, 1, &[1]).unwrap_err();
        assert!(err.starts_with("arity:"), "got {err}");
        assert_eq!(ctx.calls, 0, "the lowering must not run on an arity error");
    }

    #[test]
    fn test_dispatch_wrong_arity_hits_arity_err() {
        let mut reg = BuiltinDispatcher::new();
        reg.register(0, Arity::Exact(1), double);
        let mut ctx = Ctx::default();
        let err = dispatch(&reg, &mut ctx, 0, &[1, 2]).unwrap_err();
        assert!(err.contains("got 2"), "got {err}");
        assert_eq!(ctx.calls, 0);
    }

    #[test]
    fn test_dispatch_unregistered_id_hits_unknown() {
        let reg: BuiltinDispatcher<Ctx, i32, i32, String> = BuiltinDispatcher::new();
        let mut ctx = Ctx::default();
        let err = dispatch(&reg, &mut ctx, 7, &[1]).unwrap_err();
        assert_eq!(err, "unknown: id=7");
    }

    #[test]
    fn test_register_replaces_previous_entry() {
        let mut reg = BuiltinDispatcher::new();
        reg.register(0, Arity::Exact(1), double);
        reg.register(0, Arity::Variadic, sum);
        let mut ctx = Ctx::default();
        // The new entry's Variadic arity + `sum` lowering must win.
        assert_eq!(dispatch(&reg, &mut ctx, 0, &[1, 2, 3]), Ok(6));
    }
}

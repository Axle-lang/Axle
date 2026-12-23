//! How far up an exception raised here is released — which `try` receives it.
//!
//! `drop_insertion` bounds what a raising site releases at the innermost
//! enclosing `try` body's first scope, because the exception is handled in this
//! frame and the `catch` still reads everything declared before the `try`. That
//! bound is right only where a clause accepts the class being raised; where none
//! does, the exception leaves through the dispatch chain and the bindings below
//! the floor are released nowhere.
//!
//! Entry: one enclosing `try`, what the site can raise, and the type table.
//! Exit: whether that `try` receives it. The kernel's exit frames hold each
//! `try` with the depth it was entered at and turn the answer into the first
//! scope the site releases from (`ExitFrames::raising`).
//!
//! The relation is read upwards, from the raised class: a clause
//! `catch e : Base` receives every exception whose `base` chain reaches `Base`,
//! and the downward `catch_closure` index is stamped *after* the checks half this
//! pass belongs to, so reading it here would see an empty map and release a
//! binding the handler then reads. Walking the raised class's `base` chain — the
//! same [`axle_hir::program::base_chain_walk`] the closure is built from — asks
//! the same question on evidence that is final.
//!
//! A `throw` names the exact class it raises, and the dispatch compares that
//! class. A callee's `throws` names an upper bound: the object it raises may be
//! of any class below the one declared, so a clause on a *derived* class may
//! receive it too. Which of the two happens is known only when the program
//! runs, and the site carries one list: it takes the floor of the `try` that
//! may handle it, and the bindings below are the withheld list's, owed only
//! when the exception does leave.
//!
//! It errs towards the **innermost** floor, which is towards leaking, since a
//! floor too low frees a binding the surviving handler reads. So every ignorance
//! reads as "this `try` catches it": a site whose raisable classes nothing names
//! ([`Raised::Unknown`] — an unresolved callee, a constructor, an `await`), a
//! callee with no `throws` declaration, a clause peeling to no class, a base chain
//! cut by a cycle or the depth budget, and a `try` carrying a `finally` (it runs
//! on the way out and may read below the floor).

use std::rc::Rc;

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;

use axle_hir::program::base_chain_walk;
use axle_hir::program::HirTypeDef;
use axle_hir::stmt::{HirBlock, HirCatchClause};

/// What a raising site can raise, as far as this pass can tell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in super::super) enum Raised {
    /// Nothing names the classes. Every enclosing `try` is assumed to receive
    /// it — see the module doc.
    Unknown,
    /// Exactly these classes: the one a `throw` statement was stamped with,
    /// which is also the class its dispatch compares.
    These(Vec<TypeId>),
    /// These classes or any class below one of them: the set a callee
    /// declares. Never empty; an empty declaration is [`Raised::Unknown`],
    /// because "declares nothing" and "raises nothing" are not the same claim.
    Declared(Vec<TypeId>),
}

impl Raised {
    /// The classes a callee's declared `throws` names, or [`Raised::Unknown`]
    /// when it names none that peel to a class.
    pub(in super::super) fn from_declared(throws: &[HirType]) -> Raised {
        let classes: Vec<TypeId> = throws.iter().filter_map(HirType::peel_class_id).collect();
        if classes.len() == throws.len() && !classes.is_empty() {
            Raised::Declared(classes)
        } else {
            // A type that peels to no class is a declaration this pass cannot
            // read, and reading *part* of a `throws` list would answer about a
            // site that raises more than the part.
            Raised::Unknown
        }
    }

    /// The single class a `throw` statement was stamped with.
    pub(in super::super) fn from_thrown_class(class: Option<TypeId>) -> Raised {
        match class {
            Some(c) => Raised::These(vec![c]),
            None => Raised::Unknown,
        }
    }
}

/// One enclosing `try` body: what it receives, and what leaving it runs.
#[derive(Debug, Clone)]
pub(in super::super) struct TryFrame {
    /// The classes this `try` receives.
    caught: Caught,
    /// The `finally` of this `try`, as the source wrote it: every exit that
    /// crosses the `try` runs a copy of its own.
    pub(in super::super) finally: Option<Rc<HirBlock>>,
}

/// The classes one `try` receives.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Caught {
    /// Every class: a `finally` that runs on the way out, or a clause this
    /// pass could not read.
    Anything,
    /// The classes the clauses name. A raised class is received when one of
    /// them sits on its `base` chain.
    These(Vec<TypeId>),
}

impl TryFrame {
    /// The frame a `try` opens.
    pub(in super::super) fn open(
        catches: &[HirCatchClause],
        finally: Option<&HirBlock>,
    ) -> TryFrame {
        TryFrame {
            caught: Caught::by(catches, finally),
            finally: finally.cloned().map(Rc::new),
        }
    }

    /// `true` when this `try` receives anything `raised` can be.
    ///
    /// A declared class is received from both sides: by a clause above it,
    /// which handles every object the site raises, and by a clause below it,
    /// which handles the ones whose class is that derived one. Answering
    /// `false` for the second releases the whole frame on the edge into a
    /// handler that then runs, and the scope exit releases it again.
    pub(in super::super) fn receives(
        &self,
        raised: &Raised,
        types: &[(TypeId, HirTypeDef)],
    ) -> bool {
        match (&self.caught, raised) {
            (Caught::Anything, _) | (_, Raised::Unknown) => true,
            (Caught::These(clauses), Raised::These(classes)) => {
                any_inherits_from_any(types, classes, clauses)
            }
            (Caught::These(clauses), Raised::Declared(classes)) => {
                let a_clause_is_above = any_inherits_from_any(types, classes, clauses);
                let a_clause_is_below = any_inherits_from_any(types, clauses, classes);
                a_clause_is_above || a_clause_is_below
            }
        }
    }
}

impl Caught {
    /// What a `try` with these clauses and this `finally` receives.
    fn by(catches: &[HirCatchClause], finally: Option<&HirBlock>) -> Self {
        let named: Option<Vec<TypeId>> = catches
            .iter()
            .flat_map(|clause| &clause.exception_types)
            .map(HirType::peel_class_id)
            .collect();
        match (finally, named) {
            (None, Some(classes)) => Self::These(classes),
            (Some(_), _) | (None, None) => Self::Anything,
        }
    }
}

/// `true` when one of `classes` is one of `ancestors` or inherits from one.
fn any_inherits_from_any(
    types: &[(TypeId, HirTypeDef)],
    classes: &[TypeId],
    ancestors: &[TypeId],
) -> bool {
    classes
        .iter()
        .any(|class| inherits_from_any(types, *class, ancestors))
}

/// `true` when `class` is one of `ancestors` or inherits from one of them.
///
/// A chain the walk could not finish answers `true`: the levels it never
/// reached may hold one of them, and the unproven direction here is the
/// leaking one.
fn inherits_from_any(types: &[(TypeId, HirTypeDef)], class: TypeId, ancestors: &[TypeId]) -> bool {
    let chain = base_chain_walk(types, class);
    chain.seen().iter().any(|level| ancestors.contains(level)) || chain.complete().is_none()
}

#[cfg(test)]
mod tests {
    use std::slice;

    use axle_sema_ownership::exits::ExitFrames;

    use super::*;
    use crate::hir_passes::memory::drop_insertion::test_support::empty_finally;

    fn class(id: u32) -> TypeId {
        TypeId::new(id)
    }

    /// A `try` receiving exactly the classes `ids` name, with no `finally`.
    fn frame(depth: usize, ids: &[u32]) -> (usize, TryFrame) {
        let caught = Caught::These(ids.iter().copied().map(class).collect());
        let frame = TryFrame {
            caught,
            finally: None,
        };
        (depth, frame)
    }

    fn frame_with_finally(depth: usize) -> (usize, TryFrame) {
        (depth, TryFrame::open(&[], Some(&empty_finally())))
    }

    /// The first scope a site raising `raised` releases from under `tries`,
    /// each paired with the depth it was entered at (innermost last) — read off
    /// the exit frames the walker asks, one scope per depth.
    fn floor_for(
        tries: &[(usize, TryFrame)],
        raised: &Raised,
        types: &[(TypeId, HirTypeDef)],
    ) -> usize {
        let depth = tries.last().map_or(0, |(entered_at, _)| *entered_at) + 1;
        let mut exits: ExitFrames<usize, TryFrame> = ExitFrames::new();
        for scope in 0..depth {
            for (_, frame) in tries.iter().filter(|(entered_at, _)| *entered_at == scope) {
                exits.enter_handler(frame.clone());
            }
            exits.open().expect("a serial is available");
            exits.register(scope).expect("a frame is open");
        }
        let raise = exits.raising(|frame| frame.receives(raised, types));
        raise.released.last().copied().unwrap_or(depth)
    }

    fn raising(ids: &[u32]) -> Raised {
        Raised::These(ids.iter().copied().map(class).collect())
    }

    fn declaring(ids: &[u32]) -> Raised {
        Raised::Declared(ids.iter().copied().map(class).collect())
    }

    /// A type table where every id is a root exception class — no inheritance,
    /// so a clause receives exactly what it names.
    fn flat(count: u32) -> Vec<(TypeId, HirTypeDef)> {
        (0..count).map(|id| (class(id), exception(None))).collect()
    }

    /// A type table whose id `n` has id `n - 1` as its base: one chain, so
    /// every class inherits from every lower id.
    fn ladder(count: u32) -> Vec<(TypeId, HirTypeDef)> {
        (0..count)
            .map(|id| (class(id), exception(id.checked_sub(1).map(class))))
            .collect()
    }

    /// An exception class whose only field this module reads is its `base`.
    fn exception(base: Option<TypeId>) -> HirTypeDef {
        let mut def = HirTypeDef::reserved(
            axle_hir::program::DeclaredKind::Exception,
            "E",
            axle_diagnostics::Span::dummy(),
        );
        if let HirTypeDef::Exception { base: slot, .. } = &mut def {
            *slot = base;
        }
        def
    }

    /// No enclosing `try`: the site releases the whole frame.
    #[test]
    fn test_floor_for_no_enclosing_try_releases_the_whole_frame() {
        assert_eq!(floor_for(&[], &raising(&[1]), &flat(4)), 0);
        assert_eq!(floor_for(&[], &Raised::Unknown, &flat(4)), 0);
    }

    /// The shape the bound exists for: the clause accepts the class, so the
    /// handler still reads everything below the floor.
    #[test]
    fn test_floor_for_a_try_that_accepts_the_class_keeps_its_floor() {
        assert_eq!(floor_for(&[frame(2, &[7])], &raising(&[7]), &flat(12)), 2);
    }

    /// The shape it got wrong: no clause accepts it, so the exception leaves
    /// the frame and nothing below the floor is read again.
    #[test]
    fn test_floor_for_a_try_that_accepts_nothing_raised_releases_everything() {
        assert_eq!(floor_for(&[frame(2, &[7])], &raising(&[9]), &flat(12)), 0);
    }

    /// A site that can raise several classes keeps the floor as soon as **one**
    /// of them is accepted: on that path the handler runs and reads below it.
    #[test]
    fn test_floor_for_one_accepted_class_among_several_keeps_the_floor() {
        let frames = [frame(2, &[7])];
        assert_eq!(floor_for(&frames, &raising(&[9, 7, 11]), &flat(12)), 2);
    }

    /// Nested `try`s: the innermost that accepts it wins, and the ones under
    /// it are skipped.
    #[test]
    fn test_floor_for_nested_tries_takes_the_innermost_that_accepts() {
        let frames = [frame(1, &[7]), frame(3, &[9]), frame(5, &[11])];
        let types = flat(14);
        // Only the outermost accepts `7`.
        assert_eq!(floor_for(&frames, &raising(&[7]), &types), 1);
        // The middle one does.
        assert_eq!(floor_for(&frames, &raising(&[9]), &types), 3);
        // The innermost does.
        assert_eq!(floor_for(&frames, &raising(&[11]), &types), 5);
        // None does.
        assert_eq!(floor_for(&frames, &raising(&[13]), &types), 0);
    }

    /// An unreadable site keeps the innermost floor — the leaking direction,
    /// never the releasing one.
    #[test]
    fn test_floor_for_an_unknown_raise_keeps_the_innermost_floor() {
        let frames = [frame(1, &[7]), frame(4, &[9])];
        assert_eq!(floor_for(&frames, &Raised::Unknown, &flat(12)), 4);
    }

    /// A `finally` runs on the way out and may read the bindings below the
    /// floor, so its `try` receives every class whatever its clauses say.
    #[test]
    fn test_floor_for_a_finally_receives_a_class_no_clause_accepts() {
        let frames = [frame_with_finally(3)];
        assert_eq!(floor_for(&frames, &raising(&[99]), &flat(120)), 3);
    }

    /// …and it shadows an outer `try` that would have accepted the class,
    /// because the `finally` runs first.
    #[test]
    fn test_floor_for_a_finally_shadows_an_outer_accepting_try() {
        let frames = [frame(1, &[7]), frame_with_finally(4)];
        assert_eq!(floor_for(&frames, &raising(&[7]), &flat(12)), 4);
    }

    /// The shape a `catch _` produces: a clause naming the root of the
    /// hierarchy receives a class several levels below it.
    ///
    /// This is the whole reason the relation is read upwards. A descendant
    /// index consulted before it is stamped is empty, and an empty answer
    /// reads exactly like "this clause accepts only the class it names" —
    /// which releases, under the handler, what the handler goes on to read.
    #[test]
    fn test_floor_for_a_clause_on_the_base_receives_a_class_below_it() {
        let types = ladder(5);
        let frames = [frame(2, &[0])];
        assert_eq!(
            floor_for(&frames, &raising(&[4]), &types),
            2,
            "a descendant"
        );
        assert_eq!(floor_for(&frames, &raising(&[0]), &types), 2, "the base");
    }

    /// For a `throw` the relation runs one way only: the dispatch compares the
    /// class the statement names, so a clause on a *derived* class does not
    /// receive its base.
    #[test]
    fn test_floor_for_a_clause_below_the_thrown_class_receives_nothing() {
        let frames = [frame(2, &[4])];
        assert_eq!(floor_for(&frames, &raising(&[0]), &ladder(5)), 0);
    }

    /// A callee declaring a base may raise the derived class the clause names,
    /// and then the handler runs and reads below the floor. Floor `0` here
    /// releases those bindings on the edge into it and again at the scope exit.
    #[test]
    fn test_floor_for_a_clause_below_the_declared_class_keeps_the_floor() {
        let frames = [frame(2, &[4])];
        assert_eq!(floor_for(&frames, &declaring(&[0]), &ladder(5)), 2);
    }

    /// The control: a clause on a class unrelated to the declared one can
    /// receive nothing the callee raises, so the site still releases the frame.
    #[test]
    fn test_floor_for_a_clause_unrelated_to_the_declared_class_releases_everything() {
        assert_eq!(floor_for(&[frame(2, &[7])], &declaring(&[9]), &flat(12)), 0);
    }

    /// A declared class is still received by a clause above it.
    #[test]
    fn test_floor_for_a_clause_above_the_declared_class_keeps_the_floor() {
        let frames = [frame(2, &[0])];
        assert_eq!(floor_for(&frames, &declaring(&[4]), &ladder(5)), 2);
    }

    /// A class whose id is not in the table has an unwalkable chain of one
    /// node, which is complete: it receives only a clause naming it.
    #[test]
    fn test_floor_for_a_class_absent_from_the_table_matches_only_itself() {
        assert_eq!(floor_for(&[frame(2, &[9])], &raising(&[9]), &flat(4)), 2);
        assert_eq!(floor_for(&[frame(2, &[1])], &raising(&[9]), &flat(4)), 0);
    }

    /// A cyclic hierarchy is diagnosed elsewhere and the `base` link is not
    /// cut, so the walk ends on the cycle rather than at a root. What it never
    /// reached may hold the clause class, so the floor stays.
    #[test]
    fn test_floor_for_a_cyclic_base_chain_keeps_the_floor() {
        let types = vec![
            (class(0), exception(Some(class(1)))),
            (class(1), exception(Some(class(0)))),
        ];
        assert_eq!(floor_for(&[frame(3, &[7])], &raising(&[0]), &types), 3);
    }

    /// A clause with no `exception_types` at all receives nothing — it names
    /// no class, and a `try` whose clauses name none catches none.
    #[test]
    fn test_open_with_no_clauses_receives_nothing() {
        let f = (6, TryFrame::open(&[], None));
        assert_eq!(floor_for(&[f], &raising(&[7]), &flat(12)), 0);
    }

    /// A clause this pass cannot read makes the whole `try` receive
    /// everything, rather than receive the part it could read.
    #[test]
    fn test_open_with_an_unreadable_clause_receives_everything() {
        let catches = [clause(&[class(7)]), clause_of(&[HirType::I32])];
        let f = (2, TryFrame::open(&catches, None));
        assert_eq!(floor_for(&[f], &raising(&[9]), &flat(12)), 2);
    }

    /// Every clause of a `try` contributes, not just the first.
    #[test]
    fn test_open_accumulates_every_clause() {
        let catches = [clause(&[class(7)]), clause(&[class(9)])];
        let f = (2, TryFrame::open(&catches, None));
        let types = flat(12);
        assert_eq!(floor_for(slice::from_ref(&f), &raising(&[7]), &types), 2);
        assert_eq!(floor_for(slice::from_ref(&f), &raising(&[9]), &types), 2);
        assert_eq!(floor_for(&[f], &raising(&[11]), &types), 0);
    }

    /// A `finally` is read before the clauses, so a `try` carrying one
    /// receives every class even when its clauses are readable and narrow.
    #[test]
    fn test_open_with_a_finally_ignores_what_the_clauses_name() {
        let f = (
            2,
            TryFrame::open(&[clause(&[class(7)])], Some(&empty_finally())),
        );
        assert_eq!(floor_for(&[f], &raising(&[9]), &flat(12)), 2);
    }

    /// A callee's declared `throws` is evidence only when every entry reads as
    /// a class and there is at least one: "declares nothing" is not "raises
    /// nothing", and a partly-read list would answer about a smaller site.
    #[test]
    fn test_raised_from_declared_reads_a_whole_list_or_nothing() {
        assert_eq!(
            Raised::from_declared(&[HirType::User(class(7))]),
            declaring(&[7])
        );
        assert_eq!(Raised::from_declared(&[]), Raised::Unknown);
        assert_eq!(
            Raised::from_declared(&[HirType::User(class(7)), HirType::I32]),
            Raised::Unknown
        );
    }

    /// A `throw` statement carries the one class it was stamped with; an
    /// unstamped one names none.
    #[test]
    fn test_raised_from_thrown_class_answers_the_stamp() {
        assert_eq!(Raised::from_thrown_class(Some(class(7))), raising(&[7]));
        assert_eq!(Raised::from_thrown_class(None), Raised::Unknown);
    }

    /// A catch clause accepting `types`, with the fields this module reads.
    fn clause_of(types: &[HirType]) -> HirCatchClause {
        HirCatchClause {
            exception_types: types.to_vec(),
            variable: axle_hir_core::ids::LocalId::new(0),
            variable_name: "e".to_string(),
            body: axle_hir::stmt::HirBlock::new(Vec::new(), axle_diagnostics::Span::dummy()),
            span: axle_diagnostics::Span::dummy(),
            frame_field: None,
            binding_owned: false,
        }
    }

    fn clause(ids: &[TypeId]) -> HirCatchClause {
        clause_of(&ids.iter().map(|id| HirType::User(*id)).collect::<Vec<_>>())
    }

    /// The `finally` a frame carries is the block it was opened with: an exit
    /// that crosses the `try` runs a copy of it.
    #[test]
    fn test_open_keeps_the_finally_the_exits_run() {
        assert!(TryFrame::open(&[], Some(&empty_finally()))
            .finally
            .is_some());
        assert!(TryFrame::open(&[], None).finally.is_none());
    }

    /// A clause on a class in the middle of a base chain receives a class below
    /// it: the walk up the chain must not stop at the first level.
    #[test]
    fn test_floor_for_a_clause_on_a_middle_ancestor_receives_a_deeper_class() {
        let frames = [frame(2, &[2])];
        assert_eq!(floor_for(&frames, &raising(&[4]), &ladder(5)), 2);
    }

    /// An unreadable raise under a `try` that accepts only other classes keeps the
    /// floor, because the unknown site may be one the clause receives.
    #[test]
    fn test_floor_for_an_unknown_raise_under_a_narrow_try_keeps_its_floor() {
        assert_eq!(floor_for(&[frame(2, &[7])], &Raised::Unknown, &flat(12)), 2);
    }

    /// A declared base is received by a clause on a middle level of its chain: a
    /// callee may raise any class below the base, and the clause sits above some
    /// of them.
    #[test]
    fn test_floor_for_a_declared_class_under_a_clause_on_a_middle_level_keeps_the_floor() {
        let frames = [frame(2, &[2])];
        assert_eq!(floor_for(&frames, &declaring(&[4]), &ladder(5)), 2);
    }
}

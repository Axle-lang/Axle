//! The locals a drop flag can serve, read off the untouched body.
//!
//! A flag records at run time that a local was handed to a callee, so the
//! scope-exit release of the local can run on the paths that did not hand it on.
//! That only holds for a local whose every departure and every store the walk
//! can see, so the answer is a conjunction of facts about the whole body:
//!
//! * the name leaves **only** as a call argument in code the walk reads in
//!   place (`MovedLocals::flaggable`), so the walk marks each departure: ahead of
//!   the statement for a call on its spine, at the argument itself for any other
//!   (`bindings::flag_in_place`);
//! * the binding is a `let` in a block, whose initialiser delivers storage this
//!   body solely owns — a fresh allocation, or a call whose callee provably
//!   hands its result over (`CalleeReturns::hands_over`): the storage the
//!   flagged release will free;
//! * some departure sits in a different block than the declaration, so the move
//!   is conditional. A move on every path of the declaring block needs no flag:
//!   `bindings::hand_release` answers it;
//! * every store into the name is a statement of its own or a block's tail,
//!   where the walk can order the release of the displaced value around it, and
//!   no store copies the value of another name into it or out of it;
//! * a statement that moves and stores the name (`b = grow(b);`) stores owned storage;
//! * a `drop` of the name is a departure like a move, served only for a lone
//!   owner no store touches (`bindings::hand_release` re-arms a store after it).
//!
//! A `let alias = owner;` names the storage a second time without a second
//! release, so the two are one [`OwnerSet`]: the flag stands for the set, the
//! move of any member sets it, and the set is a candidate only when every
//! departure of every member is a call the walk sees and no member is stored
//! into, so no store displaces a value another member still names.
//!
//! A statement `target = source;` between two names of one block joins the
//! same way from the store on ([`OwnerSet::joined`]): the target owns a value
//! of its own until the store, which releases it, and names the source's value
//! afterwards. It is sound only when each name owns its storage, the target is
//! stored into once and never moved before the store, and the source is never
//! stored into: then no other name can reach the value the store displaces, and
//! the one flag of the source's set answers for the value the two names share.
//! Both sets must be served, or neither is.
//!
//! Entry: the body as the author wrote it, with the call-move reading and the
//! rebindable set the move collector produced. Exit: the owner sets that
//! satisfy the conjunction; the walk decides at the declaration whether it can
//! keep the promise.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirForLoopStmt, HirLValue, HirStmt, HirStmtKind,
    HirVariableDecl, LocalId,
};

use super::call_moves::CallMoves;
use super::fresh_storage::FreshStorage;
use super::owner_set::OwnerSet;
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

/// What the move collector knows of the body's departures.
#[derive(Clone, Copy)]
pub(in super::super) struct Departures<'a> {
    /// Every local some departure takes out of its scope.
    pub(in super::super) all: &'a HashSet<LocalId>,
    /// The locals that leave only as a call argument, in code the walk reads in
    /// place ([`MovedLocals::flaggable`](super::moved_out::MovedLocals::flaggable)).
    pub(in super::super) flaggable: &'a HashSet<LocalId>,
}

/// The owner sets of `body` a drop flag can serve.
pub(in super::super) fn flag_candidates(
    body: &HirBlock,
    calls: CallMoves<'_>,
    results: CalleeReturns<'_>,
    departures: Departures<'_>,
) -> Vec<OwnerSet> {
    let mut scan = Scan {
        calls,
        results,
        depth: 0,
        declared_at: HashMap::new(),
        acquired: Vec::new(),
        copies: HashMap::new(),
        loop_inits: HashSet::new(),
        moved_at: HashMap::new(),
        dropped_at: HashMap::new(),
        spine_moves: HashMap::new(),
        call_moves_anywhere: HashMap::new(),
        entangled: HashSet::new(),
        copy_stores: Vec::new(),
        statement_copies: Vec::new(),
        stores: HashMap::new(),
        statement_stores: HashMap::new(),
    };
    scan.visit_block(body);
    scan.verdict(departures)
}

/// A store `target = source;` of one name into another.
#[derive(Clone, Copy, PartialEq, Eq)]
struct CopyStore {
    target: LocalId,
    source: LocalId,
}

/// A [`CopyStore`] written as a statement, with its place in the body.
struct StatementCopy {
    store: CopyStore,
    /// The block depth the statement sits at.
    depth: usize,
    /// How many calls had moved the target before the statement.
    target_moves_before: usize,
}

/// What one walk over the body gathers, per local.
struct Scan<'a> {
    calls: CallMoves<'a>,
    /// What a callee leaves the caller: whether a call's result is storage the
    /// binding solely owns.
    results: CalleeReturns<'a>,
    /// How many blocks deep the visit is; the body is the first.
    depth: usize,
    /// The block depth each `let` was written at.
    declared_at: HashMap<LocalId, usize>,
    /// The locals whose initialiser delivers storage the body solely owns: a
    /// bare heap allocation, or a call that hands its result over.
    acquired: Vec<LocalId>,
    /// Each `let` whose initialiser is another local, with that local.
    copies: HashMap<LocalId, LocalId>,
    /// The locals a `for` header declares: a join never covers one, since the
    /// header's binding lives across the iterations the store sits in.
    loop_inits: HashSet<LocalId>,
    /// The block depths a call on a statement's spine moves each local from.
    moved_at: HashMap<LocalId, HashSet<usize>>,
    /// The block depths a `drop` of each local is written at.
    dropped_at: HashMap<LocalId, HashSet<usize>>,
    /// How many spine calls move each local.
    spine_moves: HashMap<LocalId, usize>,
    /// How many calls anywhere move each local: more than on the spine is a
    /// move under a condition, a short-circuit or an initialiser.
    call_moves_anywhere: HashMap<LocalId, usize>,
    /// The locals moved by the statement that also stores into them.
    entangled: HashSet<LocalId>,
    /// Every store of a name into a local, wherever it sits.
    copy_stores: Vec<CopyStore>,
    /// The copy stores that are a statement of their own, with what the join
    /// needs to know of where they sit.
    statement_copies: Vec<StatementCopy>,
    /// Every store into a local, wherever it sits.
    stores: HashMap<LocalId, usize>,
    /// The stores that are a statement, or a block's tail, by themselves.
    statement_stores: HashMap<LocalId, usize>,
}

impl Scan<'_> {
    /// The owner sets that pass every clause, each join kept only while both
    /// of its sets pass.
    fn verdict(&self, departures: Departures<'_>) -> Vec<OwnerSet> {
        let mut joins = self.approved_joins();
        loop {
            let sets: Vec<OwnerSet> = self
                .owner_sets(&joins)
                .into_iter()
                .filter(|set| self.serves(set, departures, &joins))
                .collect();
            let served: HashSet<LocalId> = sets.iter().map(|set| set.owner).collect();
            let before = joins.len();
            joins.retain(|join| served.contains(&join.target) && served.contains(&join.source));
            if joins.len() == before {
                return sets;
            }
        }
    }

    /// The statement copies that may join two sets, before the sets are known
    /// to be served.
    fn approved_joins(&self) -> Vec<CopyStore> {
        self.statement_copies
            .iter()
            .filter(|copy| self.copy_joins_two_owners(copy))
            .map(|copy| copy.store)
            .collect()
    }

    fn copy_joins_two_owners(&self, copy: &StatementCopy) -> bool {
        let CopyStore { target, source } = copy.store;
        let owns_its_storage = |local: LocalId| {
            self.acquired.contains(&local)
                && !self.copies.contains_key(&local)
                && !self.loop_inits.contains(&local)
                && self.declared_at.get(&local) == Some(&copy.depth)
        };
        let target_is_stored_once = self
            .copy_stores
            .iter()
            .filter(|other| other.target == target)
            .count()
            == 1;
        target != source
            && owns_its_storage(target)
            && owns_its_storage(source)
            && copy.target_moves_before == 0
            && self.stores.get(&target) == Some(&1)
            && !self.stores.contains_key(&source)
            && target_is_stored_once
    }

    /// The names a copy store entangles: both ends of every copy no join covers.
    fn entangled_by_copies(&self, joins: &[CopyStore]) -> HashSet<LocalId> {
        self.copy_stores
            .iter()
            .filter(|copy| !joins.contains(copy))
            .flat_map(|copy| [copy.target, copy.source])
            .collect()
    }

    /// Each acquired binding with the names that copy it and the owners joined
    /// to it by a store.
    fn owner_sets(&self, joins: &[CopyStore]) -> Vec<OwnerSet> {
        self.acquired
            .iter()
            .map(|owner| OwnerSet {
                owner: *owner,
                aliases: self.aliases_of(*owner),
                joined: joins
                    .iter()
                    .filter(|join| join.source == *owner)
                    .map(|join| join.target)
                    .collect(),
                adopted_by: joins
                    .iter()
                    .find(|join| join.target == *owner)
                    .map(|join| join.source),
            })
            .collect()
    }

    /// The copies whose chain of `let`s ends at `owner`, in declaration order.
    fn aliases_of(&self, owner: LocalId) -> Vec<LocalId> {
        let mut aliases: Vec<LocalId> = self
            .copies
            .keys()
            .copied()
            .filter(|copy| self.copy_chain_ends_at(*copy) == Some(owner))
            .collect();
        aliases.sort_by_key(|alias| alias.0);
        aliases
    }

    /// The binding a chain of copies starts from. Each link was declared after
    /// its source, so the chain is as long as the copies at most.
    fn copy_chain_ends_at(&self, copy: LocalId) -> Option<LocalId> {
        let mut at = copy;
        for _ in 0..=self.copies.len() {
            match self.copies.get(&at) {
                Some(source) => at = *source,
                None => return Some(at),
            }
        }
        None
    }

    fn serves(&self, set: &OwnerSet, departures: Departures<'_>, joins: &[CopyStore]) -> bool {
        let Some(owner_depth) = self.declared_at.get(&set.owner) else {
            return false;
        };
        let entangled_by_copies = self.entangled_by_copies(joins);
        // The flag is declared beside the owner, so a member declared outside the
        // owner's block cannot read it: `let words = { let t = …; t };` copies a
        // temp whose block ends before `words` is used.
        let sees_the_flag = |member: &LocalId| {
            self.declared_at
                .get(member)
                .is_some_and(|depth| depth >= owner_depth)
        };
        let every_member_is_sound = set.members().all(|member| {
            sees_the_flag(&member)
                && !self.entangled.contains(&member)
                && !entangled_by_copies.contains(&member)
                && self.stores.get(&member) == self.statement_stores.get(&member)
                && (!departures.all.contains(&member) || departures.flaggable.contains(&member))
                && (!set.has_aliases()
                    || set.joined.contains(&member)
                    || !self.stores.contains_key(&member))
        });
        let leaves_at_another_depth = |depths: Option<&HashSet<usize>>| {
            depths.is_some_and(|depths| depths.iter().any(|depth| depth != owner_depth))
        };
        let moved_somewhere_else = set.members().any(|member| {
            let off_spine = self.call_moves_anywhere.get(&member) != self.spine_moves.get(&member);
            off_spine
                || leaves_at_another_depth(self.moved_at.get(&member))
                || leaves_at_another_depth(self.dropped_at.get(&member))
        });
        let judged_by_the_set_it_joins = set.adopted_by.is_some();
        every_member_is_sound
            && self.drops_leave_the_set_alone(set)
            && (moved_somewhere_else || judged_by_the_set_it_joins)
    }

    /// `true` when `set` is not dropped by hand, or is a lone owner never stored
    /// into: a drop through one name of a larger set releases a value another
    /// member names, and a store after a drop belongs to the re-armed release.
    fn drops_leave_the_set_alone(&self, set: &OwnerSet) -> bool {
        let dropped = set
            .members()
            .any(|member| self.dropped_at.contains_key(&member));
        let alone = set.members().count() == 1 && set.joined.is_empty() && set.adopted_by.is_none();
        !dropped || (alone && !self.stores.contains_key(&set.owner))
    }

    fn note_declaration(&mut self, decl: &HirVariableDecl) {
        self.declared_at.insert(decl.local, self.depth);
        let Some(init) = &decl.init else {
            return;
        };
        if self.delivers_owned_storage(init) {
            self.acquired.push(decl.local);
        }
        if let Some(source) = init.peel_to_local() {
            self.copies.insert(decl.local, source);
        }
    }

    /// `true` when `init` hands the binding storage nothing else names.
    ///
    /// The walk asks the same question again at the declaration
    /// (`Walker::flag_intent`) with the tables it holds, so this answer only
    /// has to keep out the bindings that can never pass it.
    fn delivers_owned_storage(&self, init: &HirExpr) -> bool {
        FreshStorage::of(init, self.results).is_released_by_the_binding()
    }

    fn note_loop_header(&mut self, header: &HirForLoopStmt) {
        let Some(init) = header.init.as_deref() else {
            return;
        };
        if let HirStmtKind::VariableDecl(decl) = &init.kind {
            self.loop_inits.insert(decl.local);
        }
    }

    /// A statement, or a block's tail: the shapes the walk reads in place.
    fn note_statement(&mut self, expr: &HirExpr) {
        let moved = self.note_spine_moves(expr);
        let HirExprKind::Assign(assign) = &expr.kind else {
            return;
        };
        let HirLValue::Local(target) = &assign.target else {
            return;
        };
        *self.statement_stores.entry(*target).or_default() += 1;
        if moved.contains(target) && !self.delivers_owned_storage(&assign.value) {
            self.entangled.insert(*target);
        }
    }

    /// Record `expr` when it is a statement `target = source;`.
    ///
    /// Asked of statements only: a block's tail is noted before the statements
    /// ahead of it are walked, so the moves of the target seen so far would not
    /// be the moves that precede the store.
    fn note_statement_copy(&mut self, expr: &HirExpr) {
        let HirExprKind::Assign(assign) = &expr.kind else {
            return;
        };
        let HirLValue::Local(target) = &assign.target else {
            return;
        };
        let Some(source) = assign.value.peel_to_local() else {
            return;
        };
        let target_moves_before = self
            .call_moves_anywhere
            .get(target)
            .copied()
            .unwrap_or_default();
        self.statement_copies.push(StatementCopy {
            store: CopyStore {
                target: *target,
                source,
            },
            depth: self.depth,
            target_moves_before,
        });
    }

    /// Count the moves on the spine of `expr`, which runs whenever the
    /// statement holding it runs: an expression statement, a block's tail, a
    /// `let` initialiser or a `return` value. A move there is unconditional at
    /// its depth; counting it off the spine would flag a value that always
    /// leaves, and file a caller release the callee already owns.
    fn note_spine_moves(&mut self, expr: &HirExpr) -> Vec<LocalId> {
        let moved = self.calls.spine_moves(expr);
        for local in &moved {
            self.moved_at.entry(*local).or_default().insert(self.depth);
            *self.spine_moves.entry(*local).or_default() += 1;
        }
        moved
    }
}

impl HirVisit for Scan<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            self.note_declaration(decl);
        }
        if let HirStmtKind::ForLoop(header) = &stmt.kind {
            self.note_loop_header(header);
        }
        if let HirStmtKind::Free(operand) = &stmt.kind {
            if let Some(local) = operand.peel_to_local() {
                self.dropped_at.entry(local).or_default().insert(self.depth);
            }
        }
        if let HirStmtKind::Expression(expr) = &stmt.kind {
            self.note_statement(expr);
            self.note_statement_copy(expr);
        }
        if let HirStmtKind::VariableDecl(HirVariableDecl {
            init: Some(init), ..
        }) = &stmt.kind
        {
            self.note_spine_moves(init);
        }
        if let HirStmtKind::Return(Some(value)) = &stmt.kind {
            self.note_spine_moves(value);
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_block(&mut self, block: &HirBlock) {
        self.depth += 1;
        if let Some(result) = &block.result {
            self.note_statement(result);
        }
        walk_hir_block(self, block);
        self.depth -= 1;
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        for local in self.calls.moved_arguments(expr) {
            *self.call_moves_anywhere.entry(local).or_default() += 1;
        }
        if let HirExprKind::Assign(assign) = &expr.kind {
            if let HirLValue::Local(target) = &assign.target {
                *self.stores.entry(*target).or_default() += 1;
                if let Some(source) = assign.value.peel_to_local() {
                    self.copy_stores.push(CopyStore {
                        target: *target,
                        source,
                    });
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_facts::ownership::retention::OwnershipFacts;

    use super::*;
    use crate::hir_analyses::memory::launch_result::{CalleeVerdicts, ResultProofs};
    use crate::hir_passes::memory::drop_insertion::bindings::moved_out::{
        collect_moved_out, TeardownFacts,
    };
    use crate::hir_passes::memory::drop_insertion::program::callee_returns::TraitDispatch;
    use crate::hir_passes::memory::drop_insertion::program::returns_fresh;
    use crate::tests;
    use axle_hir::TypeIndices;
    use axle_hir_facts::ownership::strings::OwnedStringProducers;

    /// The callee every case hands its argument to.
    const SINK: &str = "fn sink(own xs : i64[]) : void {}
";

    /// The names of the locals of `caller` the scan accepts.
    fn candidate_names(source: &str) -> Vec<String> {
        let program = tests::analyze_code_uninlined(source);
        let facts = OwnershipFacts::build(&program);
        let f = program
            .functions
            .iter()
            .find(|f| f.name == "caller")
            .expect("the fixture declares `caller`");
        let destructors: HashSet<_> = TypeIndices::compute(&program)
            .destructors
            .keys()
            .copied()
            .collect();
        let rebound_locals = axle_hir::collect_binding_writes(&f.body).locals;
        let strings = OwnedStringProducers::build(&program);
        let callees = CalleeVerdicts::new(&program, HashSet::new());
        let calls = CallMoves {
            facts: &facts,
            results: ResultProofs {
                ownership: &facts,
                strings: &strings,
                callees: &callees,
            },
            handle_classes: &program.stdlib_handle_teardowns,
        };
        let moved = collect_moved_out(
            &f.body,
            calls,
            TeardownFacts {
                destructors: &destructors,
                rebound_locals: &rebound_locals,
            },
        );
        let dispatch = TraitDispatch::of(&program);
        let returns_owned_fresh = returns_fresh::compute(&program, &facts, &dispatch);
        let results = CalleeReturns {
            facts: &facts,
            proven: &returns_owned_fresh,
            dispatch: &dispatch,
        };
        let departures = Departures {
            all: &moved.all,
            flaggable: &moved.flaggable,
        };
        let found = flag_candidates(&f.body, calls, results, departures);
        let members: HashSet<LocalId> = found.iter().flat_map(OwnerSet::members).collect();
        f.locals
            .iter()
            .filter(|local| members.contains(&local.id))
            .map(|local| local.name.clone())
            .collect()
    }

    /// A move in a branch of the declaring block is conditional: the case a flag
    /// exists for.
    #[test]
    fn test_flag_candidates_accepts_a_move_in_one_branch() {
        let source = format!(
            "{SINK}fn caller(n : i64) : i64 {{
    let mut a : i64[] = new i64[4];
    a[0] = 1;
    if (n > 0) {{ sink(a); }}
    return 0;
}}
"
        );
        assert_eq!(candidate_names(&source), vec!["a".to_string()]);
    }

    /// A move on every path of the declaring block needs no flag.
    #[test]
    fn test_flag_candidates_refuses_a_move_in_the_declaring_block() {
        let source = format!(
            "{SINK}fn caller() : i64 {{
    let mut a : i64[] = new i64[4];
    a[0] = 1;
    sink(a);
    return 0;
}}
"
        );
        assert!(candidate_names(&source).is_empty());
    }

    /// A `let` initialiser runs whenever its statement does: a move there, in
    /// the declaring block, needs no flag.
    #[test]
    fn test_flag_candidates_refuses_a_move_in_a_let_initialiser_of_the_declaring_block() {
        let source = format!(
            "{SINK}fn keep(own xs : i64[]) : i64 {{ return xs[0]; }}
fn caller() : i64 {{
    let mut a : i64[] = new i64[4];
    a[0] = 1;
    let r : i64 = keep(a);
    return r;
}}
"
        );
        assert!(candidate_names(&source).is_empty());
    }

    /// A `return` value runs whenever its statement does: a move there, in the
    /// declaring block, needs no flag.
    #[test]
    fn test_flag_candidates_refuses_a_move_in_a_return_of_the_declaring_block() {
        let source = format!(
            "{SINK}fn keep(own xs : i64[]) : i64 {{ return xs[0]; }}
fn caller() : i64 {{
    let mut a : i64[] = new i64[4];
    a[0] = 1;
    return keep(a);
}}
"
        );
        assert!(candidate_names(&source).is_empty());
    }

    /// Both operands of `+` run whenever the `+` does: a move under one, in
    /// the declaring block, needs no flag.
    #[test]
    fn test_flag_candidates_refuses_a_move_under_an_arithmetic_operand() {
        let source = format!(
            "{SINK}fn keep(own xs : i64[]) : i64 {{ return xs[0]; }}
fn caller() : i64 {{
    let mut a : i64[] = new i64[4];
    a[0] = 1;
    return keep(a) + 1;
}}
"
        );
        assert!(candidate_names(&source).is_empty());
    }

    /// Behind `&&` the call runs on some paths only: a flag marks it.
    #[test]
    fn test_flag_candidates_accepts_a_move_behind_a_short_circuit() {
        let source = format!(
            "{SINK}fn keep(own xs : i64[]) : bool {{ return xs[0] > 0; }}
fn caller(n : i64) : i64 {{
    let mut a : i64[] = new i64[4];
    a[0] = 1;
    if (n > 0 && keep(a)) {{ return 1; }}
    return 0;
}}
"
        );
        assert_eq!(candidate_names(&source), vec!["a".to_string()]);
    }

    /// A call whose callee returns a fresh array is storage the body solely
    /// owns, so a conditional move of its result is a case for a flag.
    #[test]
    fn test_flag_candidates_accepts_a_fresh_call_result_moved_in_one_branch() {
        let source = format!(
            "{SINK}fn make() : i64[] {{
    let mut xs : i64[] = new i64[4];
    xs[0] = 1;
    return xs;
}}
fn caller(n : i64) : i64 {{
    let a : i64[] = make();
    if (n > 0) {{ sink(a); }}
    return 0;
}}
"
        );
        assert_eq!(candidate_names(&source), vec!["a".to_string()]);
    }

    /// A callee that hands back its argument delivers storage the caller's own
    /// binding already names: no flag stands for a release the caller does not
    /// owe.
    #[test]
    fn test_flag_candidates_refuses_a_call_result_that_aliases_an_argument() {
        let source = format!(
            "{SINK}fn same(xs : i64[]) : i64[] {{ return xs; }}
fn caller(n : i64) : i64 {{
    let mut base : i64[] = new i64[4];
    base[0] = 1;
    let a : i64[] = same(base);
    if (n > 0) {{ sink(a); }}
    return 0;
}}
"
        );
        assert!(!candidate_names(&source).contains(&"a".to_string()));
    }

    /// A name copying the owner joins its set: a move through either is the
    /// conditional move of the one value.
    #[test]
    fn test_flag_candidates_accepts_an_alias_moved_in_one_branch() {
        let source = format!(
            "{SINK}fn caller(n : i64) : i64 {{
    let mut a : i64[] = new i64[4];
    a[0] = 1;
    let b : i64[] = a;
    if (n > 0) {{ sink(b); }}
    return 0;
}}
"
        );
        assert_eq!(
            candidate_names(&source),
            vec!["a".to_string(), "b".to_string()]
        );
    }

    /// A string-array literal is a block whose buffer temp the binding copies
    /// through the block's tail. The temp's block ends before the binding is
    /// used, so a set owned by the temp cannot carry the binding's flag, and a
    /// move at the binding's own depth is not conditional.
    #[test]
    fn test_flag_candidates_a_literal_moved_at_its_binding_depth_is_not_flagged() {
        let source = "fn take(own words : string[]) : i64 { return words.length; }
fn caller() : i64 {
    let words : string[] = [\"ab\", \"cd\"];
    let n : i64 = take(words);
    return n;
}
";
        assert!(candidate_names(source).is_empty());
    }

    /// A store into a member of a set displaces a value another member still
    /// names: no flag stands for that.
    #[test]
    fn test_flag_candidates_refuses_a_set_whose_member_is_stored_into() {
        let source = format!(
            "{SINK}fn caller(n : i64) : i64 {{
    let mut a : i64[] = new i64[4];
    a[0] = 1;
    let b : i64[] = a;
    if (n > 0) {{ sink(b); }}
    a = new i64[2];
    return 0;
}}
"
        );
        assert!(candidate_names(&source).is_empty());
    }

    /// A header's binding lives across the iterations: its conditional move in
    /// the body is a case for a flag declared ahead of the loop.
    #[test]
    fn test_flag_candidates_accepts_a_for_header_binding_moved_in_one_branch() {
        let source = format!(
            "{SINK}fn caller(n : i64) : i64 {{
    let mut t : i64 = 0;
    for (let a : i64[] = new i64[4]; t < 1; t = t + 1) {{
        if (n > 0) {{ sink(a); return 1; }}
    }}
    return 0;
}}
"
        );
        assert_eq!(candidate_names(&source), vec!["a".to_string()]);
    }
}

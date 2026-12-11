//! One release function per trait, for `Trait` values.
//!
//! A `DropTraitObject` lowers to a `switch` over the trait's implementer
//! closure. Emitted at every release site it duplicates the same arms: a widget
//! tree releases rows of `Widget[]` on every layout, and each synthesized
//! destructor repeated a switch over the same hundred implementers.
//!
//! This pass moves the switch into one function per trait and rewrites the
//! sites to calls of it, so the arms exist once.
//!
//! Entry: the program after `drop_insertion`, its `DropTraitObject` statements
//! placed. The blocking phase runs before the analyses, so this pass selects the
//! traits from those statements and names them from the type table, rather than
//! reading `trait_impl_closure`, which the analyses publish later and codegen
//! reads at emission time. Exit: a `__axle_trait_destroy$<Trait>(object)`
//! function for each trait a release site names, stamped
//! `TraitReleaseBody::Dispatcher`, its body the single
//! `DropTraitObject` codegen lowers into the switch; every other
//! `DropTraitObject` is an ordinary call to it. A **generic trait** keeps the
//! inline switch: its release is written over its arguments, so one bare-typed
//! function cannot stand for every instantiation.
//!
//! # Why the function and not the site
//!
//! The body is deliberately a `DropTraitObject` statement: sema has already
//! decided the release, and creating a second node for "the same release, but
//! inlined" would be a second spelling of one decision. Codegen tells the two
//! apart by the function the statement sits in — the dispatcher's own body,
//! stamped `TraitReleaseBody::Dispatcher` — so the switch is emitted there and
//! a call everywhere else.
//!
//! The function is null-safe on purpose (`nullable: true`): a release site whose
//! operand is a `Nullable<Trait>` no longer has to carry its own guard, and
//! the one function serves both spellings.
//!
//! # The stdlib build
//!
//! This transform does not run when the stdlib is compiled (`is_stdlib_module`):
//! its functions are exported as declarations, and a dispatcher appended there
//! would name a body the user program does not receive. A carried generic body
//! that releases a trait (a `Trait[]` element walk) is instantiated in the
//! user program, where the table exists.

use std::collections::{HashMap, HashSet};

use axle_common::OwnershipKind;
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, ParamId, TypeId};
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{HirFunctionKind, InlineRequest, TraitReleaseBody};

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirParameter, HirProgram, HirTypeDef, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{
    walk_block_rewrite, walk_hir_stmt, walk_stmt_rewrite, HirStmtRewrite, HirVisit,
};

/// The parameter name the synthesized function binds.
const OBJECT_PARAM: &str = "object";

/// Synthesize one destroy function per released trait and rewrite every
/// release site to call it.
pub(crate) fn run(program: &mut HirProgram) {
    if !program.trait_destroy_fns.is_empty() {
        return;
    }
    // Only a trait an actual release site names earns a function. A declared
    // trait nothing releases would add a trait-typed parameter that the late
    // value-use check reads as a user value of a possibly implementor-less
    // trait (E0605), and a body the reachability probe would then drop.
    let mut released = ReleasedTraits::default();
    for f in &program.functions {
        released.visit_block(&f.body);
    }
    for lambda in &program.lambdas {
        released.visit_block(&lambda.body);
    }
    let traits: Vec<(TypeId, String, Span)> = program
        .types
        .iter()
        .filter_map(|(id, def)| match def {
            // A generic trait's release is written over its arguments, so one
            // bare-typed function cannot stand for every instantiation: those
            // sites keep the inline switch.
            HirTypeDef::Trait {
                name,
                span,
                type_params,
                ..
            } if type_params.is_empty() && released.traits.contains(id) => {
                Some((*id, name.clone(), *span))
            }
            _ => None,
        })
        .collect();
    if traits.is_empty() {
        return;
    }

    let mut ids = program.take_node_id_allocator();
    let mut destroy = HashMap::with_capacity(traits.len());
    for (trait_id, name, span) in &traits {
        let function = destroy_function(&mut ids, *trait_id, name, *span);
        destroy.insert(*trait_id, program.push_function(function));
    }
    let synthesized: HashSet<_> = destroy.values().copied().collect();
    for f in &mut program.functions {
        if synthesized.contains(&f.id) {
            continue;
        }
        let mut rewrite = ToShared {
            ids: &mut ids,
            destroy: &destroy,
        };
        rewrite.rewrite_block(&mut f.body);
    }
    for lambda in &mut program.lambdas {
        let mut rewrite = ToShared {
            ids: &mut ids,
            destroy: &destroy,
        };
        rewrite.rewrite_block(&mut lambda.body);
    }
    program.restore_node_id_allocator(ids);
    program.trait_destroy_fns = destroy;
}

/// The trait ids at least one `DropTraitObject` statement names.
#[derive(Default)]
struct ReleasedTraits {
    traits: HashSet<TypeId>,
}

impl HirVisit for ReleasedTraits {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::DropTraitObject { trait_id, .. } = &stmt.kind {
            self.traits.insert(*trait_id);
        }
        walk_hir_stmt(self, stmt);
    }
}

/// `fn __axle_trait_destroy$<Trait>(object: <trait>) { drop_trait[trait](object) }`
fn destroy_function(
    ids: &mut NodeIdAllocator,
    trait_id: TypeId,
    trait_name: &str,
    span: Span,
) -> HirFunction {
    let object_ty = HirType::User(trait_id);
    let object = HirExpr::new(
        ids.fresh(),
        span,
        object_ty.clone(),
        HirExprKind::Param(ParamId::new(0)),
    );
    let mut function = HirFunction {
        name: naming::trait_destroy(trait_name),
        kind: HirFunctionKind::Free,
        params: vec![HirParameter::new(
            ParamId::new(0),
            OBJECT_PARAM.to_string(),
            object_ty,
            OwnershipKind::Borrowed,
            span,
        )],
        return_type: HirType::Unit,
        // One body per trait, never folded back into its callers: that is the
        // point of the shared function.
        inline_request: InlineRequest::Never,
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::DropTraitObject {
                    trait_id,
                    ptr: object,
                    nullable: true,
                },
                span,
            )],
            span,
        ),
        span,
        ..Default::default()
    };
    function.set_trait_release_body(TraitReleaseBody::Dispatcher);
    function
}

/// Replaces each release statement with a call to its trait's dispatcher.
struct ToShared<'a> {
    ids: &'a mut NodeIdAllocator,
    destroy: &'a HashMap<TypeId, FunctionId>,
}

impl NodeBuilder for ToShared<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl HirStmtRewrite for ToShared<'_> {
    fn rewrite_block(&mut self, block: &mut HirBlock) {
        walk_block_rewrite(self, block);
    }

    fn rewrite_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        if let HirStmtKind::DropTraitObject {
            trait_id,
            ptr,
            nullable,
        } = stmt.kind
        {
            match self.destroy.get(&trait_id) {
                Some(&destroy) => {
                    let call = self.build_expr(
                        stmt.span,
                        HirType::Unit,
                        HirExprKind::Call(HirCallExpr {
                            target: HirCallTarget::Function(destroy),
                            args: vec![ptr],
                            callee_span: stmt.span,
                            effect: Default::default(),
                        }),
                    );
                    out.push(HirStmt::new(HirStmtKind::Expression(call), stmt.span));
                }
                // No dispatcher: a trait whose closure never materialised. Keep
                // the inline release rather than dropping it.
                None => out.push(HirStmt::new(
                    HirStmtKind::DropTraitObject {
                        trait_id,
                        ptr,
                        nullable,
                    },
                    stmt.span,
                )),
            }
            return;
        }
        walk_stmt_rewrite(self, stmt, out);
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::verdict::{HirFunctionKind, TraitReleaseBody};

    use axle_hir::expr::{HirCallTarget, HirExprKind};
    use axle_hir::stmt::HirStmtKind;

    use crate::tests::analyze_code_uninlined;

    /// End to end: the release site carries a call to the trait's one shared
    /// function, and no site keeps the inline switch. Paired with the
    /// `ALLOC_BALANCED` sample that runs the result.
    #[test]
    fn test_a_trait_release_becomes_one_shared_function_call() {
        let source = r#"
trait Cell { fn size(self) : i32; }

class Big : Cell {
    pad : i64[];

    constructor() {
        self.pad = new i64[4];
    }

    pub fn size(self) : i32 {
        return 1;
    }
}

fn make() : Cell {
    return new Big();
}

fn main() : i32 {
    let c : Cell = make();
    return c.size();
}
"#;
        let program = analyze_code_uninlined(source);
        let cell = program
            .types
            .iter()
            .find(|(_, def)| def.name() == "Cell")
            .map(|(id, _)| *id)
            .expect("the fixture declares Cell");
        let destroy = *program
            .trait_destroy_fns
            .get(&cell)
            .expect("one release function per trait");
        let main = program
            .functions
            .iter()
            .find(|f| f.name == "main")
            .expect("the fixture declares main");
        let calls = main
            .body
            .stmts
            .iter()
            .filter(|s| {
                matches!(&s.kind, HirStmtKind::Expression(e)
                    if matches!(&e.kind, HirExprKind::Call(c)
                        if matches!(&c.target, HirCallTarget::Function(fid) if *fid == destroy)))
            })
            .count();
        assert_eq!(calls, 1, "the release is one call to the shared function");
        assert!(
            !main
                .body
                .stmts
                .iter()
                .any(|s| matches!(s.kind, HirStmtKind::DropTraitObject { .. })),
            "no site keeps an inline switch"
        );
        let published = program
            .functions
            .get(destroy.0 as usize)
            .expect("the table names a function");
        assert_eq!(published.name, axle_hir_core::naming::trait_destroy("Cell"));
        assert_eq!(published.kind, HirFunctionKind::Free);
    }

    /// A generic trait's release is instantiation specific: no shared function
    /// is synthesized, and the site keeps the inline `DropTraitObject`. A bare
    /// `User(trait)` parameter here would also read as a value use of a trait
    /// the late check cannot prove implemented (E0605).
    #[test]
    fn test_a_generic_trait_release_keeps_the_inline_switch() {
        let source = r#"
trait Source<T> {
    fn pull(self) : T;
}

class Counter : Source<i32> {
    n : i32;

    constructor(n : i32) {
        self.n = n;
    }

    fn pull(self) : i32 {
        return self.n;
    }
}

fn make() : Source<i32> {
    return new Counter(3);
}

fn main() : i32 {
    let s : Source<i32> = make();
    return s.pull();
}
"#;
        let program = analyze_code_uninlined(source);
        assert!(
            program.trait_destroy_fns.is_empty(),
            "a generic trait has no shared release function"
        );
        let main = program
            .functions
            .iter()
            .find(|f| f.name == "main")
            .expect("the fixture declares main");
        assert!(
            main.body
                .stmts
                .iter()
                .any(|s| matches!(s.kind, HirStmtKind::DropTraitObject { .. })),
            "the generic release keeps the inline switch"
        );
    }

    /// A declared trait that no release names gets no destroy function: a
    /// function over its type would be a trait-typed parameter nothing needs,
    /// and the late value-use check reads that as a use of the trait.
    #[test]
    fn test_a_trait_nothing_releases_gets_no_destroy_function() {
        let source = r#"
trait Cell { fn size(self) : i32; }

class Big : Cell {
    constructor() {}
    pub fn size(self) : i32 { return 1; }
}

fn main() : i32 {
    return 3;
}
"#;
        let program = analyze_code_uninlined(source);
        assert!(
            program.trait_destroy_fns.is_empty(),
            "an unreleased trait publishes no destroy function"
        );
    }

    /// The pass runs once: a second run over a program whose release sites
    /// already call the shared function publishes no further function.
    #[test]
    fn test_run_second_time_publishes_no_further_destroy_function() {
        let source = r#"
trait Cell { fn size(self) : i32; }

class Big : Cell {
    pad : i64[];

    constructor() {
        self.pad = new i64[4];
    }

    pub fn size(self) : i32 {
        return 1;
    }
}

fn make() : Cell {
    return new Big();
}

fn main() : i32 {
    let c : Cell = make();
    return c.size();
}
"#;
        let mut program = analyze_code_uninlined(source);
        let before = program.functions.len();
        super::run(&mut program);
        assert_eq!(
            program.functions.len(),
            before,
            "the second run adds no dispatcher"
        );
    }

    /// Each released trait gets its own release function, so a site releasing
    /// one trait never runs the other trait's implementer switch.
    #[test]
    fn test_two_released_traits_each_get_their_own_destroy_function() {
        let source = r#"
trait Cell { fn size(self) : i32; }
trait Shape { fn sides(self) : i32; }

class Big : Cell {
    pad : i64[];

    constructor() {
        self.pad = new i64[4];
    }

    pub fn size(self) : i32 {
        return 1;
    }
}

class Tile : Shape {
    pad : i64[];

    constructor() {
        self.pad = new i64[4];
    }

    pub fn sides(self) : i32 {
        return 4;
    }
}

fn makeCell() : Cell {
    return new Big();
}

fn makeShape() : Shape {
    return new Tile();
}

fn main() : i32 {
    let c : Cell = makeCell();
    let s : Shape = makeShape();
    return c.size() + s.sides();
}
"#;
        let program = analyze_code_uninlined(source);
        let trait_named = |wanted: &str| {
            program
                .types
                .iter()
                .find(|(_, def)| def.name() == wanted)
                .map(|(id, _)| *id)
                .expect("the fixture declares the trait")
        };
        assert_eq!(program.trait_destroy_fns.len(), 2, "one function per trait");
        assert!(program.trait_destroy_fns.contains_key(&trait_named("Cell")));
        assert!(program
            .trait_destroy_fns
            .contains_key(&trait_named("Shape")));
    }

    /// The dispatcher stamp and the program's table of shared functions name
    /// the same set: a release site is lowered as the switch exactly where the
    /// table says the shared function is.
    #[test]
    fn test_only_the_shared_functions_are_stamped_dispatchers() {
        let source = r#"
trait Shape { fn sides(self) : i32; }
class Tile : Shape {
    pad : i64[];
    constructor() { self.pad = new i64[4]; }
    pub fn sides(self) : i32 { return 4; }
}
fn makeShape() : Shape { return new Tile(); }
fn main() : i32 {
    let s : Shape = makeShape();
    return s.sides();
}
"#;
        let program = analyze_code_uninlined(source);
        assert!(
            !program.trait_destroy_fns.is_empty(),
            "the fixture releases a trait object, so the set is not vacuous"
        );
        for function in program.functions.iter() {
            let shared = program
                .trait_destroy_fns
                .values()
                .any(|id| *id == function.id);
            assert_eq!(
                function.trait_release_body == TraitReleaseBody::Dispatcher,
                shared,
                "{}",
                function.name
            );
        }
    }
}

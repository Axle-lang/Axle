//! [`LocalId`] → originating-alloc map shared by the stack and arena
//! escape passes.
//!
//! A `let` binding's init expression can reach an alloc through a
//! chain of `Cast`, `Local` (re-bind), `Field` / `SafeField`, `Index`,
//! or `Deref` projections, and through every arm of a conditional value
//! (`?:`, `match`, `??`), so a binding can have several origins. Walking that chain back to its alloc node
//! at every query site would duplicate the recursion across both
//! passes ; the [`OriginMap`] does it once and answers in O(depth).
//!
//! The two passes ask different questions :
//!
//! - **Stack promotion** runs before any allocation kind has been
//!   rewritten, so only `HeapAlloc` shapes count as origins. Inits
//!   that already produce a `StackAlloc` (impossible at this stage)
//!   or `ArenaAlloc` would not appear and the variant filter is
//!   harmless.
//! - **Arena promotion** runs after the stack pass, so any of the
//!   four alloc kinds is a valid origin.
//!
//! Both peelings share the same projection set ; the only difference
//! is the alloc-variant filter, captured by [`OriginVariants`].
//!
//! The map is keyed by [`LocalId`], so a caller holding a `Local` read queries
//! it without unwrapping the id.

use std::collections::HashMap;

use axle_hir_core::ids::{HirNodeId, LocalId};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_facts::ownership::retention::OwnershipFacts;

/// Which `HirExprKind::*Alloc` variants count as origin nodes for
/// the consuming pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::hir_passes) enum OriginVariants {
    /// Stack promotion pass — only `HeapAlloc` is a recognisable
    /// origin; at this stage no other allocation variant has been
    /// introduced into the HIR.
    HeapOnly,
    /// Arena promotion pass — every allocation variant counts as an
    /// origin (some `HeapAlloc`s have already been rewritten by the
    /// stack pass).
    AllFour,
}

/// Per-block [`LocalId`] → alloc-[`HirNodeId`]s map.
///
/// Build once with [`OriginMap::build`] ; query as many times as
/// needed through [`OriginMap::origins_of_local`].
pub(in crate::hir_passes) struct OriginMap<'f> {
    /// Every origin a local's initialiser can hold, at *every* use of the
    /// local, even one later reassigned after a move (`consume(p); p = new
    /// U();`): the first use must still escape the original alloc, so a
    /// reassignment does not remove an origin — dropping it would put the
    /// allocation on the stack and let the callee dangle. A proof that needs
    /// "provably still holds that allocation" (the fresh-return verdict) keeps
    /// its own reassignment guard.
    ///
    /// A branching initialiser (`c ? new A() : new B()`) contributes one origin
    /// per arm: the local holds whichever arm ran, so escaping it escapes
    /// them all. Never empty for a recorded local.
    origins: HashMap<LocalId, Vec<HirNodeId>>,
    variants: OriginVariants,
    /// Which arguments a call's result may name
    /// ([`OwnershipFacts::arguments_named_by_result`]): a binding of such a
    /// result holds those arguments' allocations under its own name.
    pub(in crate::hir_passes::memory::escape) facts: &'f OwnershipFacts,
}

impl<'f> OriginMap<'f> {
    /// Walk `block` and record the origins of every `VariableDecl`
    /// whose init resolves to at least one recognised alloc node.
    pub(in crate::hir_passes) fn build(
        block: &HirBlock,
        variants: OriginVariants,
        facts: &'f OwnershipFacts,
    ) -> Self {
        let mut m = OriginMap {
            origins: HashMap::new(),
            variants,
            facts,
        };
        m.visit_block(block);
        m
    }

    /// Direct accessor for callers that already hold a `Local(id)`.
    /// Returns every alloc `HirNodeId` the binding can point at, or an empty
    /// slice when the binding was initialised from a value expression that
    /// does not lead back to an alloc.
    pub(in crate::hir_passes) fn origins_of_local(&self, local: LocalId) -> &[HirNodeId] {
        self.origins.get(&local).map_or(&[], Vec::as_slice)
    }

    /// The arguments whose allocations the value of `expr` may hold when it is
    /// a call's result: the one door every escape walk reads, so a result
    /// followed back to its arguments by one walk is followed by all of them.
    ///
    /// An `await` of a call is that call's result, read at the awaited type
    /// ([`HirExpr::produced_by_call`]): the `Future` handle names no storage,
    /// and the view the awaiter holds would read as a value of its own.
    pub(in crate::hir_passes) fn arguments_named_by<'e>(
        &self,
        expr: &'e HirExpr,
    ) -> Vec<&'e HirExpr> {
        let Some(result) = expr.produced_by_call() else {
            return Vec::new();
        };
        self.facts
            .arguments_named_by_result(result.call, result.read_at)
    }

    /// `true` when `local_id` was recorded as pointing at a known
    /// alloc origin.
    pub(in crate::hir_passes) fn contains_local(&self, local: LocalId) -> bool {
        self.origins.contains_key(&local)
    }

    /// Iterator over every `(local_id, origin)` pair the map carries — a local
    /// with several origins appears once per origin.
    /// The arena frame-escape fixpoint uses this to propagate
    /// container escape through local-receiver writes.
    pub(in crate::hir_passes) fn iter_locals(
        &self,
    ) -> impl Iterator<Item = (LocalId, HirNodeId)> + '_ {
        self.origins
            .iter()
            .flat_map(|(id, origins)| origins.iter().map(|origin| (*id, *origin)))
    }

    /// Every alloc `HirNodeId` that can have materialised the value of `expr`,
    /// peeling `Cast` / `Local` / `Field` / `SafeField` / `Index` / `Deref` /
    /// `AddrOf` chains and descending every arm of a `?:` / `match` / `??`.
    /// Empty when the chain bottoms out on a value expression with no
    /// recognisable alloc origin.
    ///
    /// A strong handle read through a pure projection pays its own count
    /// (`HirExpr::is_counted_projection`), so it has no origin of its own and
    /// its container is not one.
    fn resolve_all(&self, expr: &HirExpr) -> Vec<HirNodeId> {
        let mut found = Vec::new();
        if !expr.is_counted_projection() {
            self.collect_reached(expr, &mut found);
        }
        found
    }

    /// The walk under [`Self::resolve_all`]: a receiver is peeled to its
    /// container without being asked about its own count.
    fn collect_reached(&self, expr: &HirExpr, found: &mut Vec<HirNodeId>) {
        match &expr.kind {
            HirExprKind::HeapAlloc(_) => push_unique(found, expr.id),
            // A `let f = <closure>` binds a closure whose heap env escape is
            // tracked exactly like a `HeapAlloc` origin, so a later
            // `return f` reaches the closure node through the binding.
            HirExprKind::Closure(_) => push_unique(found, expr.id),
            HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::SharedAlloc(_)
                if matches!(self.variants, OriginVariants::AllFour) =>
            {
                push_unique(found, expr.id);
            }
            HirExprKind::Cast(c) => self.collect_reached(&c.expr, found),
            // A result that may be an argument holds that argument's
            // allocation: `let b = a.me()` returns `a` under a second name,
            // and `let n = await view(h)` a view of `h`.
            HirExprKind::Call(_) | HirExprKind::Await(_) | HirExprKind::AwaitTimeout(_) => {
                for arg in self.arguments_named_by(expr) {
                    self.collect_reached(arg, found);
                }
            }
            HirExprKind::Local(id) => {
                for origin in self.origins_of_local(*id) {
                    push_unique(found, *origin);
                }
            }
            HirExprKind::Field(f) | HirExprKind::SafeField(f) => {
                self.collect_reached(&f.receiver, found)
            }
            HirExprKind::Index(i) => self.collect_reached(&i.receiver, found),
            HirExprKind::Deref(inner) | HirExprKind::AddrOf(inner) => {
                self.collect_reached(inner, found)
            }
            // A value-position block yields its tail `result`; peel to it so a
            // `let x = { …; new T() }` binding maps to the tail alloc's origin.
            // Otherwise the arena frame-escape refinement loses track of a
            // block-produced alloc that later escapes through `x`.
            HirExprKind::Block(b) => {
                if let Some(tail) = b.result.as_deref() {
                    self.collect_reached(tail, found);
                }
            }
            // A struct value holds what its fields hold: a binding of a literal
            // escapes, with it, every allocation a field carries.
            HirExprKind::StructInit(literal) => {
                for field in &literal.fields {
                    if !field.value.is_counted_projection() {
                        self.collect_reached(&field.value, found);
                    }
                }
            }
            // The binding holds whichever arm ran: escaping it escapes every
            // arm, so each contributes. Naming one arm would leave the others
            // stack-promoted while the binding is returned or stored.
            HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_) => {
                if let Some(cf) = expr.as_control_flow() {
                    cf.for_each_branch(|arm| {
                        if !arm.is_counted_projection() {
                            self.collect_reached(arm, found);
                        }
                    });
                }
            }
            _ => {}
        }
    }
}

fn push_unique(found: &mut Vec<HirNodeId>, origin: HirNodeId) {
    if !found.contains(&origin) {
        found.push(origin);
    }
}

impl HirVisit for OriginMap<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(v) = &stmt.kind {
            // `let t = b.n` copies a number out of `b`: recording the origin would
            // escape the object the moment `t` is returned.
            let holding_storage = v
                .init
                .as_ref()
                .filter(|init| !self.facts.names_no_storage(&init.ty));
            if let Some(init) = holding_storage {
                let origins = self.resolve_all(init);
                if !origins.is_empty() {
                    self.origins.insert(v.local, origins);
                }
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::TypeId;
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::HirAllocStrategy;

    use axle_hir::expr::{
        HirAllocation, HirAssignExpr, HirConditional, HirFieldExpr, HirIndexExpr, HirLValue,
    };
    use axle_hir::program::HirProgram;
    use axle_hir::stmt::HirVariableDecl;

    use super::*;

    const CONTAINER: LocalId = LocalId::new(0);
    const ALIAS: LocalId = LocalId::new(1);

    fn owned_ty() -> HirType {
        HirType::HeapOwned(Box::new(HirType::User(TypeId::new(0))))
    }

    fn allocation(id: u32, stack: bool) -> HirExpr {
        let payload = HirAllocation {
            escape: Default::default(),
            ctor: Default::default(),
            ctor_fid: None,
            ty: TypeId::new(0),
            args: vec![],
            strategy: HirAllocStrategy::default(),
            unwind: Default::default(),
        };
        let kind = if stack {
            HirExprKind::StackAlloc(payload)
        } else {
            HirExprKind::HeapAlloc(payload)
        };
        HirExpr::new(HirNodeId::new(id), Span::dummy(), owned_ty(), kind)
    }

    fn heap(id: u32) -> HirExpr {
        allocation(id, false)
    }

    fn read_local(id: u32, local: LocalId) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            owned_ty(),
            HirExprKind::Local(local),
        )
    }

    fn decl(local: LocalId, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local,
                name: format!("v{local}"),
                ty: owned_ty(),
                mutability: Mutability::Mutable,
                init: Some(init),
            }),
            Span::dummy(),
        )
    }

    /// A map over `stmts`, reading calls through the facts of an empty
    /// program: no fixture here binds a call result.
    fn origins_of(stmts: Vec<HirStmt>, variants: OriginVariants) -> OriginMap<'static> {
        let facts = Box::leak(Box::new(OwnershipFacts::build(&HirProgram::new())));
        OriginMap::build(&HirBlock::new(stmts, Span::dummy()), variants, facts)
    }

    /// Bind `projection` to `ALIAS` after `CONTAINER` is bound to allocation node 10,
    /// and return the origin the alias resolves to.
    fn projection_origin(projection: HirExpr) -> Option<HirNodeId> {
        let map = origins_of(
            vec![decl(CONTAINER, heap(10)), decl(ALIAS, projection)],
            OriginVariants::HeapOnly,
        );
        map.origins_of_local(ALIAS).first().copied()
    }

    fn field_of(receiver: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(20),
            Span::dummy(),
            owned_ty(),
            HirExprKind::Field(HirFieldExpr {
                receiver: Box::new(receiver),
                index: FieldIndex::new(0),
                origin: TypeId::new(0),
                load_attrs: Default::default(),
                bytes: Default::default(),
                receiver_storage: Default::default(),
            }),
        )
    }

    /// A `let` binding of a field read names the container the field belongs to:
    /// the field's allocation is owned by it.
    #[test]
    fn test_origin_field_projection_resolves_to_its_container() {
        let origin = projection_origin(field_of(read_local(21, CONTAINER)));
        assert_eq!(origin, Some(HirNodeId::new(10)));
    }

    /// The null-safe projection is peeled exactly like the plain one.
    #[test]
    fn test_origin_safe_field_projection_resolves_to_its_container() {
        let safe = HirExpr::new(
            HirNodeId::new(22),
            Span::dummy(),
            owned_ty(),
            HirExprKind::SafeField(HirFieldExpr {
                receiver: Box::new(read_local(23, CONTAINER)),
                index: FieldIndex::new(0),
                origin: TypeId::new(0),
                load_attrs: Default::default(),
                bytes: Default::default(),
                receiver_storage: Default::default(),
            }),
        );
        assert_eq!(projection_origin(safe), Some(HirNodeId::new(10)));
    }

    /// An element read peels to the array it indexes.
    #[test]
    fn test_origin_index_projection_resolves_to_its_container() {
        let element = HirExpr::new(
            HirNodeId::new(24),
            Span::dummy(),
            owned_ty(),
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(read_local(25, CONTAINER)),
                idx: Box::new(HirExpr::new(
                    HirNodeId::new(26),
                    Span::dummy(),
                    HirType::I64,
                    HirExprKind::IntLiteral(0),
                )),
                idx_signedness: Default::default(),
                check: Default::default(),
                len_source: Default::default(),
                bytes: Default::default(),
            }),
        );
        assert_eq!(projection_origin(element), Some(HirNodeId::new(10)));
    }

    /// A value-position block yields its tail, so `let x = { …; new T() }` binds
    /// the tail allocation's origin.
    #[test]
    fn test_origin_block_tail_resolves_to_the_tail_allocation() {
        let mut block = HirBlock::new(vec![], Span::dummy());
        block.result = Some(Box::new(heap(30)));
        let value = HirExpr::new(
            HirNodeId::new(31),
            Span::dummy(),
            owned_ty(),
            HirExprKind::Block(Box::new(block)),
        );
        let map = origins_of(vec![decl(ALIAS, value)], OriginVariants::HeapOnly);
        assert_eq!(
            map.origins_of_local(ALIAS).first().copied(),
            Some(HirNodeId::new(30))
        );
    }

    /// A binding initialised from a conditional holds whichever arm ran, so it
    /// carries the origin of every arm — and, through a re-bind, of the binding
    /// it was copied from.
    #[test]
    fn test_origin_conditional_init_carries_every_arm() {
        let conditional = HirExpr::new(
            HirNodeId::new(80),
            Span::dummy(),
            owned_ty(),
            HirExprKind::Ternary(HirConditional {
                cond: Box::new(HirExpr::new(
                    HirNodeId::new(81),
                    Span::dummy(),
                    HirType::Bool,
                    HirExprKind::BoolLiteral(true),
                )),
                then_expr: Box::new(heap(82)),
                else_expr: Box::new(heap(83)),
            }),
        );
        let map = origins_of(
            vec![
                decl(CONTAINER, conditional),
                decl(ALIAS, read_local(84, CONTAINER)),
            ],
            OriginVariants::HeapOnly,
        );
        let expected = [HirNodeId::new(82), HirNodeId::new(83)];
        assert_eq!(map.origins_of_local(CONTAINER), expected);
        assert_eq!(map.origins_of_local(ALIAS), expected);
    }

    /// Taking an address is the same storage as its operand, so `&c` carries the
    /// origin of `c`.
    #[test]
    fn test_origin_address_of_resolves_to_the_operand_origin() {
        let address = HirExpr::new(
            HirNodeId::new(40),
            Span::dummy(),
            owned_ty(),
            HirExprKind::AddrOf(Box::new(read_local(41, CONTAINER))),
        );
        assert_eq!(projection_origin(address), Some(HirNodeId::new(10)));
    }

    /// The stack pass sees only heap allocations as origins; the arena pass runs
    /// after promotion and must recognise the stack form too.
    #[test]
    fn test_origin_stack_alloc_is_an_origin_only_for_the_arena_pass() {
        let stmts = || vec![decl(CONTAINER, allocation(50, true))];
        let heap_only = origins_of(stmts(), OriginVariants::HeapOnly);
        let all_four = origins_of(stmts(), OriginVariants::AllFour);
        assert!(heap_only.origins_of_local(CONTAINER).is_empty());
        assert_eq!(all_four.origins_of_local(CONTAINER), &[HirNodeId::new(50)]);
    }

    /// The origin is recorded at the declaration and never removed: a later
    /// reassignment of the binding does not hide the allocation its first use
    /// still reaches.
    #[test]
    fn test_origin_survives_a_later_reassignment_of_the_binding() {
        let reassign = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(60),
                Span::dummy(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(CONTAINER),
                    value: Box::new(heap(61)),
                }),
            )),
            Span::dummy(),
        );
        let map = origins_of(
            vec![decl(CONTAINER, heap(62)), reassign],
            OriginVariants::HeapOnly,
        );
        assert_eq!(map.origins_of_local(CONTAINER), &[HirNodeId::new(62)]);
    }

    /// A binding initialised from a value no allocation produced has no origin,
    /// so no escape can be attributed to it.
    #[test]
    fn test_origin_scalar_init_has_no_origin() {
        let scalar = HirExpr::new(
            HirNodeId::new(70),
            Span::dummy(),
            HirType::I64,
            HirExprKind::IntLiteral(5),
        );
        let map = origins_of(vec![decl(CONTAINER, scalar)], OriginVariants::HeapOnly);
        assert!(map.origins_of_local(CONTAINER).is_empty());
        assert!(!map.contains_local(CONTAINER));
    }
}

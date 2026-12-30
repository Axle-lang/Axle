//! One dispatcher per receiver trait and slot, shared by every non-applied
//! call site.
//!
//! A `TraitMethod` call lowers to a `switch` over the trait's declarer
//! closure, a direct call in each arm. Emitted at every site, the arms
//! duplicate the same bodies: a widget tree measures and arranges hundreds of
//! rows, and the inliner then copies the small bodies into every arm.
//!
//! This pass moves the switch into one function per [`TraitCallSlot`] and
//! rewrites the sites to calls of it. The receiver's trait is part of the key:
//! an `InputStream` calling `close`, which `Closeable` declares, reaches
//! `InputStream` declarers only (`HirProgram::trait_call_arms`), so its
//! dispatcher takes an `InputStream` and is not a `Closeable` one.
//!
//! Entry: a lowered program whose trait contracts and concrete method bodies are
//! final (the blocking phase runs before the analyses that publish
//! `trait_dispatch_rows`, so this pass reads types, not rows). Exit: one
//! `__trait_call$<ReceiverTrait>$<method>(self, …)` per dispatched slot, its body
//! the single `TraitMethod` call codegen lowers into the switch; every
//! non-applied site is an ordinary call to it.
//!
//! # What it leaves alone
//!
//! - A **trait application** (`Source<i32>`): its dispatcher would have to be
//!   keyed by the arguments, and the receiver's signature is instantiation
//!   specific. Those sites keep the inline switch.
//! - A **generic trait** used bare: the same signature problem one level down.
//! - The **stdlib build**: its generic bodies are exported and re-instantiated
//!   in a user program where this table does not exist.
//!
//! # Why a function and not a call-site cache
//!
//! The dispatcher is a real [`HirFunction`], so the partition assigns it to one
//! codegen unit and every other unit declares its signature — no external
//! synthetic symbol, no linkage trick.
//!
//! Its body is a `TraitMethod` call on purpose: sema has already decided the
//! dispatch, and a second node spelling "the same dispatch, but emitted once"
//! would be a second representation of one decision. `@inline(never)` keeps the
//! switch out of the sites, which is the point of the pass.

use std::collections::{HashMap, HashSet};

use axle_common::OwnershipKind;
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, ParamId, TypeId};
use axle_hir_core::naming;
use axle_hir_core::positions::TraitMethodIndex;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{HirFunctionKind, InlineRequest, ParamPassing};

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{
    HirFunction, HirParameter, HirProgram, HirTraitMethod, HirTypeDef, NodeIdAllocator,
    TraitCallSlot,
};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_expr_mut, HirVisit, HirVisitMut};

use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_facts::ownership::strings::OwnedStringProducers;

use super::param_passing::AddressLender;

/// The dispatcher's first parameter name. Not `self`: the function is free and
/// declares no receiver, and a `self`-spelled parameter would claim one the
/// declaration omits.
const RECEIVER_PARAM: &str = "receiver";

/// Synthesize a dispatcher per dispatched `(trait, method)` and rewrite the
/// sites to call it.
pub(crate) fn run(program: &mut HirProgram) {
    if !program.trait_call_dispatchers.is_empty() {
        return;
    }

    let dispatchable: HashMap<TypeId, String> = program
        .types
        .iter()
        .filter_map(|(id, def)| match def {
            // A generic trait's contract is written over its parameter, so a
            // bare receiver cannot name one arm's signature.
            HirTypeDef::Trait {
                name, type_params, ..
            } if type_params.is_empty() => Some((*id, name.clone())),
            _ => None,
        })
        .collect();
    if dispatchable.is_empty() {
        return;
    }

    let mut sites = Sites {
        dispatchable: &dispatchable,
        keys: HashSet::new(),
    };

    for f in &program.functions {
        sites.visit_block(&f.body);
    }

    if sites.keys.is_empty() {
        return;
    }

    // Ascending ids, so the synthesized functions (and their `FunctionId`s) are
    // reproducible from one build to the next.
    let mut keys: Vec<TraitCallSlot> = sites.keys.iter().copied().collect();
    keys.sort_by_key(|slot| (slot.receiver_trait, slot.slot_trait, slot.method_index));

    let minting = slots_minting_a_string(program, &keys);
    let mut ids = program.take_node_id_allocator();
    let mut dispatchers = HashMap::with_capacity(keys.len());
    for &slot in &keys {
        let mut function = {
            let Some(receiver_name) = dispatchable.get(&slot.receiver_trait) else {
                continue;
            };

            let HirTypeDef::Trait { methods, span, .. } = program.type_def(slot.slot_trait) else {
                continue;
            };

            let Some(method) = methods.get(slot.method_index.index()) else {
                continue;
            };
            dispatcher_function(&mut ids, slot, receiver_name, method, *span)
        };
        function.set_returns_owned_string(minting.contains(&slot));
        dispatchers.insert(slot, program.push_function(function));
    }

    let synthesized: HashSet<_> = dispatchers.values().copied().collect();
    for f in &mut program.functions {
        if synthesized.contains(&f.id) {
            continue;
        }
        ToDispatcher {
            dispatchers: &dispatchers,
            dispatchable: &dispatchable,
        }
        .visit_block(&mut f.body);
    }

    program.restore_node_id_allocator(ids);
    program.trait_call_dispatchers = dispatchers;
}

/// The slots of `keys` whose every body hands a `string` of its own to its caller, who
/// releases it. A dispatcher hands on what the body it ran returned.
fn slots_minting_a_string(program: &HirProgram, keys: &[TraitCallSlot]) -> HashSet<TraitCallSlot> {
    let answers_a_string = |slot: &&TraitCallSlot| {
        let method = program.trait_method_at(slot.slot_trait, slot.method_index);
        method.is_some_and(|method| matches!(method.return_type, HirType::String))
    };
    let slots: Vec<TraitCallSlot> = keys.iter().filter(answers_a_string).copied().collect();
    if slots.is_empty() {
        return HashSet::new();
    }

    let strings = OwnedStringProducers::build(program);
    let ownership = OwnershipFacts::build(program);
    let mints = |slot: &TraitCallSlot| strings.call_returns_owned(&slot.contract(), &ownership);
    slots.into_iter().filter(mints).collect()
}

/// The slots the call sites of one program ask for.
struct Sites<'a> {
    dispatchable: &'a HashMap<TypeId, String>,
    keys: HashSet<TraitCallSlot>,
}

impl HirVisit for Sites<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            if let HirCallTarget::TraitMethod {
                trait_id,
                method_index,
            } = &call.target
            {
                if let Some(slot) =
                    dispatchable_slot(self.dispatchable, call, *trait_id, *method_index)
                {
                    self.keys.insert(slot);
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// Rewrites every dispatchable call site to its pair's shared function.
struct ToDispatcher<'a> {
    dispatchers: &'a HashMap<TraitCallSlot, FunctionId>,
    dispatchable: &'a HashMap<TypeId, String>,
}

impl HirVisitMut for ToDispatcher<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Call(call) = &mut expr.kind {
            if let HirCallTarget::TraitMethod {
                trait_id,
                method_index,
            } = &call.target
            {
                let slot = dispatchable_slot(self.dispatchable, call, *trait_id, *method_index);

                if let Some(&dispatcher) = slot.and_then(|slot| self.dispatchers.get(&slot)) {
                    call.target = HirCallTarget::Function(dispatcher);
                }
            }
        }
        walk_hir_expr_mut(self, expr);
    }
}

/// The slot this site dispatches through a shared dispatcher, or `None` when
/// it keeps its inline switch: the receiver must be a bare, non-generic trait
/// (an application's signature is instantiation specific), and so must the
/// trait declaring the slot.
fn dispatchable_slot(
    dispatchable: &HashMap<TypeId, String>,
    call: &HirCallExpr,
    trait_id: TypeId,
    method_index: TraitMethodIndex,
) -> Option<TraitCallSlot> {
    let receiver = call.args.first()?;
    let receiver_trait = receiver.ty.peel_class_id()?;
    let bare = receiver.ty.trait_args_of(receiver_trait).is_none()
        && receiver.ty.trait_args_of(trait_id).is_none();
    (bare && dispatchable.contains_key(&receiver_trait) && dispatchable.contains_key(&trait_id))
        .then_some(TraitCallSlot {
            receiver_trait,
            slot_trait: trait_id,
            method_index,
        })
}

/// `fn __trait_call$<Trait>$<method>(self, …) { <self>.<method>(…) }`
fn dispatcher_function(
    ids: &mut NodeIdAllocator,
    slot: TraitCallSlot,
    receiver_name: &str,
    method: &HirTraitMethod,
    span: Span,
) -> HirFunction {
    let receiver_ty = HirType::User(slot.receiver_trait);
    let mut params = vec![HirParameter {
        id: ParamId::new(0),
        name: RECEIVER_PARAM.to_string(),
        ty: receiver_ty.clone(),
        ownership: OwnershipKind::Borrowed,
        span,
        ..Default::default()
    }];
    let mut args = vec![HirExpr::new(
        ids.fresh(),
        span,
        receiver_ty,
        HirExprKind::Param(ParamId::new(0)),
    )];

    for (slot, param) in method.params.iter().enumerate() {
        let id = ParamId::new(slot as u32 + 1);
        let mut forwarded = HirParameter {
            id,
            name: param.name.clone(),
            ty: param.ty.clone(),
            ownership: param.ownership,
            span,
            ..Default::default()
        };

        // The dispatcher takes each argument the way the contract passes it,
        // and hands the contract call the same address it was lent.
        forwarded.set_passing(param.passing);
        params.push(forwarded);
        let value = HirExpr::new(ids.fresh(), span, param.ty.clone(), HirExprKind::Param(id));
        args.push(match param.passing {
            ParamPassing::ByAddress => AddressLender { ids: &mut *ids }.lend(value),
            // A contract never carries a read-only address: that verdict rests on a
            // body, and a contract has none.
            ParamPassing::ByValue | ParamPassing::ByReadOnlyAddress => value,
        });
    }

    let result_ty = method.return_type.clone();

    // The dispatcher declares what the contract declares: the one `TraitMethod`
    // in its body raises exactly that set (every declarer's set is a subset,
    // which trait conformance enforces), so the call sites keep the error-set
    // obligations they had before the rewrite.
    let throws = method.throws.clone();
    let call = HirExpr::new(
        ids.fresh(),
        span,
        result_ty.clone(),
        HirExprKind::Call(HirCallExpr {
            target: slot.contract(),
            args,
            callee_span: span,
            effect: Default::default(),
        }),
    );
    let body = if matches!(result_ty, HirType::Unit) {
        HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(call), span)],
            span,
        )
    } else {
        HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(Some(call)), span)],
            span,
        )
    };
    HirFunction {
        name: naming::trait_call(receiver_name, &method.name),
        kind: HirFunctionKind::Free,
        params,
        return_type: result_ty,
        throws,

        // One switch per pair, never folded back into a site.
        inline_request: InlineRequest::Never,
        body,
        span,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::{FunctionId, TypeId};
    use axle_hir_core::positions::TraitMethodIndex;
    use axle_hir_core::verdict::HirFunctionKind;

    use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
    use axle_hir::program::TraitCallSlot;
    use axle_hir::visitor::{walk_hir_expr, HirVisit};

    use crate::tests::analyze_code_uninlined;

    /// The slot of a call to a method `trait_id` declares, on a receiver typed
    /// by that same trait.
    fn own_slot(trait_id: TypeId, method_index: u32) -> TraitCallSlot {
        TraitCallSlot {
            receiver_trait: trait_id,
            slot_trait: trait_id,
            method_index: TraitMethodIndex::new(method_index),
        }
    }

    /// What one body's call sites name.
    #[derive(Default)]
    struct Calls {
        dispatcher: Option<FunctionId>,
        shared: usize,
        trait_methods: usize,
    }

    impl HirVisit for Calls {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Call(call) = &expr.kind {
                match &call.target {
                    HirCallTarget::Function(fid) if Some(*fid) == self.dispatcher => {
                        self.shared += 1;
                    }
                    HirCallTarget::TraitMethod { .. } => self.trait_methods += 1,
                    _ => {}
                }
            }
            walk_hir_expr(self, expr);
        }
    }

    /// Both sites of one method reach the single shared dispatcher, and the
    /// dispatcher keeps the one `TraitMethod` node codegen expands once.
    #[test]
    fn test_a_trait_call_is_rewritten_to_one_shared_dispatcher() {
        let source = r#"
trait Cell { fn size(self) : i32; }

class Big : Cell {
    Big() {}
    pub fn size(self) : i32 { return 1; }
}

fn main() : i32 {
    let c : Cell = new Big();
    return c.size() + c.size();
}
"#;
        let program = analyze_code_uninlined(source);
        let cell = program
            .types
            .iter()
            .find(|(_, def)| def.name() == "Cell")
            .map(|(id, _)| *id)
            .expect("the fixture declares Cell");
        let dispatcher = *program
            .trait_call_dispatchers
            .get(&own_slot(cell, 0))
            .expect("one dispatcher per dispatched method");
        let main = program
            .functions
            .iter()
            .find(|f| f.name == "main")
            .expect("the fixture declares main");
        let mut calls = Calls {
            dispatcher: Some(dispatcher),
            ..Calls::default()
        };
        calls.visit_block(&main.body);
        assert_eq!(
            calls.shared, 2,
            "both sites reach the one shared dispatcher"
        );
        assert_eq!(calls.trait_methods, 0, "no site keeps an inline dispatch");

        let published = program
            .functions
            .get(dispatcher.index())
            .expect("the table names a function");
        assert_eq!(published.kind, HirFunctionKind::Free);
        let mut body = Calls::default();
        body.visit_block(&published.body);
        assert_eq!(body.trait_methods, 1, "the dispatcher keeps one dispatch");
    }

    /// The dispatcher declares the contract's `!` set. Without it the one
    /// `TraitMethod` in its body is an uncaught throw and every caller of a
    /// throwing trait method fails to compile (E0005).
    #[test]
    fn test_a_throwing_trait_method_keeps_its_error_set_on_the_dispatcher() {
        let source = r#"
trait Cell { fn size(self) : i32 ! IOException; }

class Big : Cell {
    Big() {}
    pub fn size(self) : i32 ! IOException { return 1; }
}

fn main() : i32 ! IOException {
    let c : Cell = new Big();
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
        let dispatcher = *program
            .trait_call_dispatchers
            .get(&own_slot(cell, 0))
            .expect("one dispatcher per dispatched method");
        let published = program
            .functions
            .get(dispatcher.index())
            .expect("the table names a function");
        assert_eq!(
            published.throws.len(),
            1,
            "the contract's error set travels with the dispatcher"
        );
        assert_eq!(
            program.exception_name(&published.throws[0]).as_deref(),
            Some("IOException")
        );
    }

    /// A generic trait's contract is written over its argument, so one bare
    /// dispatcher cannot stand for every instantiation. The site keeps the
    /// inline switch and no dispatcher is published for it.
    #[test]
    fn test_a_generic_trait_call_keeps_its_inline_dispatch() {
        let source = r#"
trait Source<T> {
    fn pull(self) : T;
}

class Counter : Source<i32> {
    n : i32;

    Counter(n : i32) {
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
            program.trait_call_dispatchers.is_empty(),
            "a generic trait publishes no shared dispatcher"
        );
        let main = program
            .functions
            .iter()
            .find(|f| f.name == "main")
            .expect("the fixture declares main");
        let mut calls = Calls::default();
        calls.visit_block(&main.body);
        assert_eq!(calls.trait_methods, 1, "the site keeps its inline dispatch");
        assert_eq!(calls.shared, 0, "no site reaches a shared dispatcher");
    }

    /// Each dispatched method of one trait gets its own dispatcher, keyed by the
    /// method's index: two methods called through one trait are two entries.
    #[test]
    fn test_two_methods_of_one_trait_each_get_their_own_dispatcher() {
        let source = r#"
trait Cell { fn size(self) : i32; fn tag(self) : i32; }

class Big : Cell {
    Big() {}
    pub fn size(self) : i32 { return 1; }
    pub fn tag(self) : i32 { return 2; }
}

fn main() : i32 {
    let c : Cell = new Big();
    return c.size() + c.tag();
}
"#;
        let program = analyze_code_uninlined(source);
        let cell = program
            .types
            .iter()
            .find(|(_, def)| def.name() == "Cell")
            .map(|(id, _)| *id)
            .expect("the fixture declares Cell");
        assert_eq!(
            program.trait_call_dispatchers.len(),
            2,
            "one dispatcher per called method"
        );
        let size = program.trait_call_dispatchers.get(&own_slot(cell, 0));
        let tag = program.trait_call_dispatchers.get(&own_slot(cell, 1));
        assert!(size.is_some() && tag.is_some(), "both methods are keyed");
        assert_ne!(size, tag, "the two methods do not share one function");
    }
}

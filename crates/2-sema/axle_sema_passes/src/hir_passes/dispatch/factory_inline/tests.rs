use axle_common::{Mutability, OwnershipKind};
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId, TypeId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirAllocation, HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirParameter, HirProgram, HirTypeDef};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use super::run;
use super::shape::{Factory, LazyFacts};

/// The class every factory fixture allocates.
const NODE_CLASS: &str = "class Node { pub(file) v : i32; constructor(v : i32) { self.v = v; } }";

/// A body with a `let` is not a pure leaf, so a call to it is never a pure
/// argument of a factory call.
const OPAQUE_COMPUTE: &str = "fn compute(x : i32) : i32 { let y : i32 = x + 1; return y; }";

/// The initialiser of the first `let` in `function`'s body.
fn first_let_init<'p>(program: &'p HirProgram, function: &str) -> &'p HirExpr {
    crate::tests::user_fn(program, function)
        .body
        .stmts
        .iter()
        .find_map(|s| match &s.kind {
            HirStmtKind::VariableDecl(d) => d.init.as_ref(),
            _ => None,
        })
        .expect("the function binds a value with let")
}

/// The name of every function a call in `function`'s body reaches.
fn call_names_in(program: &HirProgram, function: &str) -> Vec<String> {
    struct Calls<'p> {
        program: &'p HirProgram,
        names: Vec<String>,
    }
    impl HirVisit for Calls<'_> {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::Call(call) = &e.kind {
                if let Some(fid) = self.program.resolve_call_fid(&call.target) {
                    self.names.push(self.program.function(fid).name.clone());
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let mut calls = Calls {
        program,
        names: Vec::new(),
    };
    calls.visit_block(&crate::tests::user_fn(program, function).body);
    calls.names
}

/// The positive twin of the declines below: a factory returning `new Node(i)`
/// bound by `let` is replaced by the allocation itself.
#[test]
fn test_pipeline_factory_call_is_spliced_into_its_let_binding() {
    let source = format!(
        "{NODE_CLASS}
fn make(i : i32) : Node {{ return new Node(i); }}
fn main() : i32 {{ let n : Node = make(3); return n.v; }}"
    );
    let program = crate::tests::analyze_code(&source).expect("the fixture compiles");
    let init = first_let_init(&program, "main");
    assert!(
        matches!(
            init.kind,
            HirExprKind::HeapAlloc(_) | HirExprKind::StackAlloc(_) | HirExprKind::ArenaAlloc(_)
        ),
        "the binding allocates where the call stood"
    );
}

/// `@inline(never)` is the author's veto on opening the body at a call
/// site, so a factory carrying it keeps its call.
#[test]
fn test_pipeline_factory_declared_inline_never_is_not_spliced() {
    let source = format!(
        "{NODE_CLASS}
@inline(never)
fn make(i : i32) : Node {{ return new Node(i); }}
fn main() : i32 {{ let n : Node = make(3); return n.v; }}"
    );
    let program = crate::tests::analyze_code(&source).expect("the fixture compiles");
    assert!(
        matches!(first_let_init(&program, "main").kind, HirExprKind::Call(_)),
        "a factory refused inlining keeps its call"
    );
}

/// The caller's argument becomes the allocation's own argument, so the
/// spliced object is the one the call would have built.
#[test]
fn test_pipeline_factory_argument_reaches_the_spliced_allocation() {
    let source = format!(
        "{NODE_CLASS}
fn make(i : i32) : Node {{ return new Node(i); }}
fn main() : i32 {{ let n : Node = make(7); return n.v; }}"
    );
    let program = crate::tests::analyze_code(&source).expect("the fixture compiles");
    let arg = match &first_let_init(&program, "main").kind {
        HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) => a.args.first(),
        _ => None,
    }
    .expect("the binding is an allocation with one argument");
    assert_eq!(
        arg.as_int_literal(),
        Some(7),
        "the caller's argument is substituted for the factory's parameter"
    );
}

/// A call among the caller's arguments would run once per parameter read
/// after the splice, so the call stays a call.
#[test]
fn test_pipeline_factory_call_with_a_call_argument_is_not_spliced() {
    let source = format!(
        "{NODE_CLASS}
{OPAQUE_COMPUTE}
fn make(i : i32) : Node {{ return new Node(i); }}
fn main() : i32 {{ let n : Node = make(compute(3)); return n.v; }}"
    );
    let program = crate::tests::analyze_code(&source).expect("the fixture compiles");
    assert!(
        matches!(first_let_init(&program, "main").kind, HirExprKind::Call(_)),
        "the binding keeps the factory call"
    );
    assert!(
        call_names_in(&program, "main").iter().any(|c| c == "make"),
        "the factory is still called"
    );
}

/// The allocation the factory returns reads a call, which the splice would
/// duplicate into the caller: the factory is not a factory.
#[test]
fn test_pipeline_factory_whose_allocation_reads_a_call_is_not_spliced() {
    let source = format!(
        "{NODE_CLASS}
{OPAQUE_COMPUTE}
fn make(i : i32) : Node {{ return new Node(compute(i)); }}
fn main() : i32 {{ let n : Node = make(3); return n.v; }}"
    );
    let program = crate::tests::analyze_code(&source).expect("the fixture compiles");
    assert!(
        matches!(first_let_init(&program, "main").kind, HirExprKind::Call(_)),
        "an allocation over a call argument is not spliced"
    );
}

/// A factory call that is not the initialiser of a `let` is never spliced:
/// the splice only rewrites a binding, so the call remains.
#[test]
fn test_pipeline_factory_call_outside_a_let_stays_a_call() {
    let source = format!(
        "{NODE_CLASS}
fn make(i : i32) : Node {{ return new Node(i); }}
fn main() : i32 {{ return make(4).v; }}"
    );
    let program = crate::tests::analyze_code(&source).expect("the fixture compiles");
    assert!(
        call_names_in(&program, "main").iter().any(|c| c == "make"),
        "a factory call outside a let binding is not spliced"
    );
}

/// The verdict of the shape test on a hand-built function, over an empty program.
fn is_factory(f: &HirFunction) -> Option<()> {
    let program = HirProgram::new();
    Factory::of(&program, &LazyFacts::over(&program), f).map(|_| ())
}

/// `fn make(p : Node) : Node { return new Node(); }`, with the parameter's
/// convention the one thing that varies.
fn factory_taking_a_node(ownership: OwnershipKind) -> HirFunction {
    let node = TypeId::new(0);
    let alloc = HirExpr::new(
        HirNodeId::new(1),
        Span::dummy(),
        HirType::heap_owned_class(node),
        HirExprKind::HeapAlloc(HirAllocation {
            escape: Default::default(),
            ctor: Default::default(),
            ctor_fid: None,
            ty: node,
            args: Vec::new(),
            strategy: Default::default(),
            unwind: Default::default(),
        }),
    );
    HirFunction {
        name: "make".into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "p".into(),
            ty: HirType::heap_owned_class(node),
            ownership,
            span: Span::dummy(),
            ..Default::default()
        }],
        return_type: HirType::heap_owned_class(node),
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(alloc)),
                Span::dummy(),
            )],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    }
}

/// An `own` parameter moves its argument into the callee; splicing would
/// put that move in the caller's scope, so the factory is refused.
#[test]
fn test_factory_with_an_own_parameter_is_refused() {
    let factory = factory_taking_a_node(OwnershipKind::Owned);
    assert!(
        is_factory(&factory).is_none(),
        "an own parameter moves in the caller's scope"
    );
}

/// The borrowed twin of the refusal above: the same factory is accepted,
/// so the refusal turns on the convention and nothing else.
#[test]
fn test_factory_with_a_borrowed_parameter_is_accepted() {
    let factory = factory_taking_a_node(OwnershipKind::Borrowed);
    assert!(
        is_factory(&factory).is_some(),
        "a borrowed parameter moves nothing"
    );
}

/// A factory's allocation is owned by the caller only when its type says
/// so; a factory whose return is typed otherwise is not spliced.
#[test]
fn test_factory_returning_a_non_owned_allocation_is_refused() {
    let mut factory = factory_taking_a_node(OwnershipKind::Borrowed);
    if let HirStmtKind::Return(Some(alloc)) = &mut factory.body.stmts[0].kind {
        alloc.ty = HirType::I32;
    }
    assert!(
        is_factory(&factory).is_none(),
        "an allocation the caller does not own is not a factory"
    );
}

/// A call supplying fewer arguments than the factory takes would leave the
/// factory's parameter unsubstituted in the caller, so the binding keeps
/// its call.
#[test]
fn test_run_factory_call_with_too_few_arguments_is_not_spliced() {
    let node = TypeId::new(0);
    let mut program = HirProgram::new();
    let mut factory = factory_taking_a_node(OwnershipKind::Borrowed);
    factory.id = FunctionId::new(0);
    program.functions.push(factory);
    let call = HirExpr::new(
        HirNodeId::new(5),
        Span::dummy(),
        HirType::heap_owned_class(node),
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: Vec::new(),
            callee_span: Span::dummy(),
            effect: Default::default(),
        }),
    );
    let bind = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(0),
            name: "n".into(),
            ty: HirType::heap_owned_class(node),
            init: Some(call),
            mutability: Mutability::Mutable,
        }),
        Span::dummy(),
    );
    program.functions.push(HirFunction {
        id: FunctionId::new(1),
        name: "main".into(),
        body: HirBlock::new(vec![bind], Span::dummy()),
        ..Default::default()
    });
    run(&mut program);
    let HirStmtKind::VariableDecl(decl) = &program.functions[1].body.stmts[0].kind else {
        panic!("main keeps its binding");
    };
    let init = decl
        .init
        .as_ref()
        .expect("the binding keeps its initialiser");
    assert!(
        matches!(init.kind, HirExprKind::Call(_)),
        "an under-supplied factory call is not spliced"
    );
}

/// Each `let` bound to a factory call is spliced, not only the first one a
/// body holds.
#[test]
fn test_pipeline_two_factory_bindings_in_one_body_are_both_spliced() {
    let source = format!(
        "{NODE_CLASS}
fn make(i : i32) : Node {{ return new Node(i); }}
fn main() : i32 {{ let a : Node = make(1); let b : Node = make(2); return a.v + b.v; }}"
    );
    let program = crate::tests::analyze_code(&source).expect("the fixture compiles");
    let inits: Vec<&HirExpr> = crate::tests::user_fn(&program, "main")
        .body
        .stmts
        .iter()
        .filter_map(|s| match &s.kind {
            HirStmtKind::VariableDecl(d) => d.init.as_ref(),
            _ => None,
        })
        .collect();
    assert_eq!(inits.len(), 2, "both bindings are kept");
    assert!(
        inits.iter().all(|e| matches!(
            e.kind,
            HirExprKind::HeapAlloc(_) | HirExprKind::StackAlloc(_) | HirExprKind::ArenaAlloc(_)
        )),
        "every binding is spliced into its allocation"
    );
}

/// A class with an instance method and a static method, each returning a fresh
/// `Node`. The method reads its receiver, which is what the substitution of
/// `self` has to carry.
const MAKER_CLASS: &str = "class Maker {
    base : i32;
    constructor(base : i32) { self.base = base; }
    pub fn make(self, x : i32) : Node { return new Node(x + self.base); }
    pub static fn fresh(x : i32) : Node { return new Node(x); }
}";

/// A class whose method writes through its receiver.
const BUF_CLASS: &str = "class Buf {
    pub(file) n : i32;
    constructor(n : i32) { self.n = n; }
    pub fn add(mut self, k : i32) : void { self.n = self.n + k; }
}";

/// A class with a `long` field, so a literal or an `i32` argument reaches it
/// through an integer widening.
const WIDE_CLASS: &str = "class Wide {
    pub(file) a : i32;
    pub(file) b : i64;
    constructor(a : i32, b : i64) { self.a = a; self.b = b; }
}";

/// An error a callee can declare.
const BAD_EXCEPTION: &str = "exception Bad { constructor(m : string) { super(m); } }";

/// The initialiser of the `let` named `name` in `function`'s body.
fn init_named<'p>(program: &'p HirProgram, function: &str, name: &str) -> &'p HirExpr {
    crate::tests::user_fn(program, function)
        .body
        .stmts
        .iter()
        .find_map(|s| match &s.kind {
            HirStmtKind::VariableDecl(d) if d.name == name => d.init.as_ref(),
            _ => None,
        })
        .expect("the function binds the name with let")
}

fn is_allocation(e: &HirExpr) -> bool {
    matches!(
        e.kind,
        HirExprKind::HeapAlloc(_) | HirExprKind::StackAlloc(_) | HirExprKind::ArenaAlloc(_)
    )
}

/// How many calls in `function`'s body reach a function whose name ends `suffix`.
fn calls_ending(program: &HirProgram, function: &str, suffix: &str) -> usize {
    call_names_in(program, function)
        .iter()
        .filter(|name| name.ends_with(suffix))
        .count()
}

/// Whether `function`'s body still reads `self`: a spliced method body that kept
/// one would read a receiver the caller does not have.
fn reads_self(program: &HirProgram, function: &str) -> bool {
    struct SelfReads {
        found: bool,
    }
    impl HirVisit for SelfReads {
        fn visit_expr(&mut self, e: &HirExpr) {
            if matches!(e.kind, HirExprKind::SelfExpr) {
                self.found = true;
            }
            walk_hir_expr(self, e);
        }
    }
    let mut reads = SelfReads { found: false };
    reads.visit_block(&crate::tests::user_fn(program, function).body);
    reads.found
}

fn analysed(source: &str) -> HirProgram {
    crate::tests::analyze_code(source).expect("the fixture compiles")
}

#[test]
fn test_pipeline_method_factory_is_spliced_with_its_receiver() {
    let program = analysed(&format!(
        "{NODE_CLASS}
{MAKER_CLASS}
fn main() : i32 {{ let m : Maker = new Maker(2); let n : Node = m.make(3); return n.v; }}"
    ));
    assert!(is_allocation(init_named(&program, "main", "n")));
    assert_eq!(calls_ending(&program, "main", ".make"), 0);
    assert!(
        !reads_self(&program, "main"),
        "`self` is the receiver argument at the site"
    );
}

#[test]
fn test_pipeline_static_method_factory_is_spliced() {
    let program = analysed(&format!(
        "{NODE_CLASS}
{MAKER_CLASS}
fn main() : i32 {{ let n : Node = Maker::fresh(3); return n.v; }}"
    ));
    assert!(is_allocation(init_named(&program, "main", "n")));
    assert_eq!(calls_ending(&program, "main", ".fresh"), 0);
}

/// A holder whose field is the factory: the shape of `self.g.oreRandom.at(..)`.
const MAKER_HOLDER: &str = "class Holder {
    pub maker : Maker;
    constructor(base : i32) { self.maker = new Maker(base); }
    pub fn node(self, x : i32) : Node {
        let n : Node = self.maker.make(x);
        return n;
    }
}";

/// The bindings `arg$N` a splice wrote into `function`'s body, with their
/// initialisers.
fn bound_arguments<'p>(program: &'p HirProgram, function: &str) -> Vec<&'p HirExpr> {
    crate::tests::user_fn(program, function)
        .body
        .stmts
        .iter()
        .filter_map(HirStmt::as_variable_decl)
        .filter(|decl| decl.name.starts_with("arg$"))
        .filter_map(|decl| decl.init.as_ref())
        .collect()
}

/// A receiver read through a field is not copied into the two places the body
/// reads `self` (the chain would be read twice): it is bound once, ahead of
/// the allocation, and the body reads the binding.
#[test]
fn test_pipeline_method_called_on_a_field_binds_the_receiver_once() {
    let program = analysed(&format!("{NODE_CLASS}\n{MAKER_CLASS}\n{MAKER_HOLDER}\nfn main() : i32 {{ let h : Holder = new Holder(2); let n : Node = h.node(3); return n.v; }}"));
    assert!(is_allocation(init_named(&program, "Holder.node", "n")));
    assert_eq!(calls_ending(&program, "Holder.node", ".make"), 0);
    let bound = bound_arguments(&program, "Holder.node");
    assert_eq!(bound.len(), 1, "one receiver, bound once");
    assert!(
        matches!(bound[0].kind, HirExprKind::Field(_)),
        "the binding reads the field the call read: {:?}",
        bound[0].kind
    );
}

/// A plain argument is still copied: no binding is written for it.
#[test]
fn test_pipeline_method_called_on_a_local_binds_nothing() {
    let program = analysed(&format!(
        "{NODE_CLASS}
{MAKER_CLASS}
fn main() : i32 {{ let m : Maker = new Maker(2); let n : Node = m.make(3); return n.v; }}"
    ));
    assert!(bound_arguments(&program, "main").is_empty());
}

/// An argument that is a call would run once per read of its parameter, and a
/// receiver is an argument like any other.
#[test]
fn test_pipeline_method_call_with_an_impure_argument_is_not_spliced() {
    let program = analysed(&format!(
        "{NODE_CLASS}
{OPAQUE_COMPUTE}
{MAKER_CLASS}
fn main() : i32 {{ let m : Maker = new Maker(2); let n : Node = m.make(compute(3)); return n.v; }}"
    ));
    assert_eq!(calls_ending(&program, "main", ".make"), 1);
}

/// The target of a call through a trait names no single body, so no body is
/// opened whatever factory the table holds.
#[test]
fn test_run_trait_method_call_is_not_spliced() {
    let node = TypeId::new(0);
    let mut program = HirProgram::new();
    let mut factory = factory_taking_a_node(OwnershipKind::Borrowed);
    factory.id = FunctionId::new(0);
    program.functions.push(factory);
    let call = HirExpr::new(
        HirNodeId::new(5),
        Span::dummy(),
        HirType::heap_owned_class(node),
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::TraitMethod {
                trait_id: node,
                method_index: 0,
            },
            args: vec![HirExpr::new(
                HirNodeId::new(6),
                Span::dummy(),
                HirType::heap_owned_class(node),
                HirExprKind::Local(LocalId::new(0)),
            )],
            callee_span: Span::dummy(),
            effect: Default::default(),
        }),
    );
    let bind = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(1),
            name: "n".into(),
            ty: HirType::heap_owned_class(node),
            init: Some(call),
            mutability: Mutability::Mutable,
        }),
        Span::dummy(),
    );
    program.functions.push(HirFunction {
        id: FunctionId::new(1),
        name: "main".into(),
        body: HirBlock::new(vec![bind], Span::dummy()),
        ..Default::default()
    });
    run(&mut program);
    let HirStmtKind::VariableDecl(decl) = &program.functions[1].body.stmts[0].kind else {
        panic!("main keeps its binding");
    };
    let init = decl.init.as_ref().expect("the binding keeps its value");
    assert!(matches!(init.kind, HirExprKind::Call(_)));
}

/// A literal meeting a wider parameter is a width change of a literal.
#[test]
fn test_pipeline_factory_allocating_a_widened_literal_is_spliced() {
    let program = analysed(&format!(
        "{WIDE_CLASS}
fn make(x : i32) : Wide {{ return new Wide(x, 9); }}
fn main() : i32 {{ let w : Wide = make(1); return w.a; }}"
    ));
    assert!(is_allocation(init_named(&program, "main", "w")));
    assert_eq!(calls_ending(&program, "main", "make"), 0);
}

/// An `i32` local meeting an `i64` parameter is passed through a width change.
#[test]
fn test_pipeline_factory_call_with_a_widened_argument_is_spliced() {
    let program = analysed(&format!(
        "{WIDE_CLASS}
fn make(x : i64) : Wide {{ return new Wide(1, x); }}
fn main() : i32 {{ let k : i32 = 4; let w : Wide = make(k); return w.a; }}"
    ));
    assert!(is_allocation(init_named(&program, "main", "w")));
    assert_eq!(calls_ending(&program, "main", "make"), 0);
}

/// Scalar bindings ahead of the allocation move into the caller under fresh
/// locals, and a parameter read by two of them is substituted at both.
#[test]
fn test_pipeline_factory_with_a_scalar_prefix_is_spliced() {
    let program = analysed(&format!(
        "{NODE_CLASS}
{OPAQUE_COMPUTE}
fn make(i : i32) : Node {{ let k : i32 = i * i; return new Node(k + i); }}
fn main() : i32 {{ let seed : i32 = compute(2); let n : Node = make(seed); return n.v; }}"
    ));
    assert!(is_allocation(init_named(&program, "main", "n")));
    assert_eq!(calls_ending(&program, "main", "make"), 0);
}

/// A binding initialised by a call runs that call once, in the caller.
#[test]
fn test_pipeline_factory_whose_prefix_calls_a_plain_function_is_spliced() {
    let program = analysed(&format!(
        "{NODE_CLASS}
{OPAQUE_COMPUTE}
fn make(i : i32) : Node {{ let k : i32 = compute(i); return new Node(k); }}
fn main() : i32 {{ let seed : i32 = compute(2); let n : Node = make(seed); return n.v; }}"
    ));
    assert!(is_allocation(init_named(&program, "main", "n")));
    assert_eq!(calls_ending(&program, "main", "make"), 0);
    assert_eq!(
        calls_ending(&program, "main", "compute"),
        2,
        "the factory's call runs once, where the factory stood"
    );
}

/// A call that can raise would put an exception edge in the caller's body.
#[test]
fn test_pipeline_factory_whose_prefix_call_can_raise_is_not_spliced() {
    let program = analysed(&format!(
        "{NODE_CLASS}
{BAD_EXCEPTION}
fn risky(x : i32) : i32 ! Bad {{ if (x < 0) {{ throw Bad(\"negative\"); }} return x; }}
fn make(i : i32) : Node ! Bad {{ let k : i32 = risky(i); return new Node(k); }}
fn main() : i32 {{
    try {{ let n : Node = make(2); return n.v; }} catch e : Bad {{ return 1; }}
}}"
    ));
    assert_eq!(calls_ending(&program, "main", "make"), 1);
}

/// A binding that holds storage would be an owned local the caller did not
/// write.
#[test]
fn test_pipeline_factory_whose_prefix_binds_an_object_is_not_spliced() {
    let program = analysed(&format!(
        "{NODE_CLASS}
fn make(i : i32) : Node {{ let t : Node = new Node(i); return new Node(t.v); }}
fn main() : i32 {{ let n : Node = make(3); return n.v; }}"
    ));
    assert_eq!(calls_ending(&program, "main", "make"), 1);
}

/// The builder shape: the object is built in place, lent to calls that keep
/// nothing of it, and handed back.
#[test]
fn test_pipeline_builder_factory_is_spliced_with_its_calls_on_the_binding() {
    let program = analysed(&format!(
        "{BUF_CLASS}
{OPAQUE_COMPUTE}
fn build(k : i32) : Buf {{ var out : Buf = new Buf(0); out.add(k); out.add(1); return out; }}
fn main() : i32 {{ let seed : i32 = compute(2); let b : Buf = build(seed); return b.n; }}"
    ));
    assert!(is_allocation(init_named(&program, "main", "b")));
    assert_eq!(calls_ending(&program, "main", "build"), 0);
    assert_eq!(
        calls_ending(&program, "main", ".add"),
        2,
        "both lending calls now run on the caller's binding"
    );
}

/// A branch in the body is control flow the splice does not carry.
#[test]
fn test_pipeline_builder_with_a_branch_is_not_spliced() {
    let program = analysed(&format!(
        "{BUF_CLASS}
fn build(k : i32) : Buf {{
    var out : Buf = new Buf(0);
    if (k > 0) {{ out.add(k); }}
    return out;
}}
fn main() : i32 {{ let b : Buf = build(3); return b.n; }}"
    ));
    assert_eq!(calls_ending(&program, "main", "build"), 1);
}

/// An argument that is a call would be evaluated after the allocation instead
/// of before it.
#[test]
fn test_pipeline_builder_with_an_impure_call_argument_is_not_spliced() {
    let program = analysed(&format!(
        "{BUF_CLASS}
{OPAQUE_COMPUTE}
fn build(k : i32) : Buf {{ var out : Buf = new Buf(0); out.add(compute(k)); return out; }}
fn main() : i32 {{ let b : Buf = build(3); return b.n; }}"
    ));
    assert_eq!(calls_ending(&program, "main", "build"), 1);
}

/// A lending call that can raise would leave the object a half-built local on
/// the caller's unwind edge.
#[test]
fn test_pipeline_builder_calling_a_method_that_can_raise_is_not_spliced() {
    let program = analysed(&format!(
        "{BAD_EXCEPTION}
class Buf {{
    pub(file) n : i32;
    constructor(n : i32) {{ self.n = n; }}
    pub fn add(mut self, k : i32) : void ! Bad {{
        if (k < 0) {{ throw Bad(\"negative\"); }}
        self.n = self.n + k;
    }}
}}
fn build(k : i32) : Buf ! Bad {{ var out : Buf = new Buf(0); out.add(k); return out; }}
fn main() : i32 {{
    try {{ let b : Buf = build(3); return b.n; }} catch e : Bad {{ return 1; }}
}}"
    ));
    assert_eq!(calls_ending(&program, "main", "build"), 1);
}

/// `fn build() : Node { let out = new Node(); lend(out); return out; }` over a
/// program holding one class and `lend`, whose parameter's convention is the one
/// thing that varies.
fn builder_lending_to(ownership: OwnershipKind) -> HirProgram {
    let mut program = HirProgram::new();
    let node = program.push_type(HirTypeDef::Class {
        name: "Node".to_string(),
        base: None,
        traits: Vec::new(),
        fields: Vec::new(),
        methods: Vec::new(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
        span: Span::dummy(),
        facts: Default::default(),
    });
    let owned = HirType::heap_owned_class(node);
    let out = LocalId::new(0);
    let read_out = || {
        HirExpr::new(
            HirNodeId::new(20),
            Span::dummy(),
            owned.clone(),
            HirExprKind::Local(out),
        )
    };
    program.functions.push(HirFunction {
        id: FunctionId::new(0),
        name: "lend".into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "o".into(),
            ty: owned.clone(),
            ownership,
            span: Span::dummy(),
            ..Default::default()
        }],
        return_type: HirType::Unit,
        body: HirBlock::empty(Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    });
    let alloc = HirExpr::new(
        HirNodeId::new(10),
        Span::dummy(),
        owned.clone(),
        HirExprKind::HeapAlloc(HirAllocation {
            escape: Default::default(),
            ctor: Default::default(),
            ctor_fid: None,
            ty: node,
            args: Vec::new(),
            strategy: Default::default(),
            unwind: Default::default(),
        }),
    );
    let bind = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: out,
            name: "out".into(),
            ty: owned.clone(),
            init: Some(alloc),
            mutability: Mutability::Mutable,
        }),
        Span::dummy(),
    );
    let lend = HirStmt::new(
        HirStmtKind::Expression(HirExpr::new(
            HirNodeId::new(30),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![read_out()],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        )),
        Span::dummy(),
    );
    let give_back = HirStmt::new(HirStmtKind::Return(Some(read_out())), Span::dummy());
    program.functions.push(HirFunction {
        id: FunctionId::new(1),
        name: "build".into(),
        return_type: owned.clone(),
        body: HirBlock::new(vec![bind, lend, give_back], Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    });
    program
}

fn builder_is_accepted(ownership: OwnershipKind) -> bool {
    let program = builder_lending_to(ownership);
    let builder = program.function(FunctionId::new(1));
    Factory::of(&program, &LazyFacts::over(&program), builder).is_some()
}

/// The object goes to a parameter that keeps nothing of it, so the splice holds.
#[test]
fn test_builder_lending_its_object_to_a_borrowed_parameter_is_accepted() {
    assert!(builder_is_accepted(OwnershipKind::Borrowed));
}

/// The twin: an `own` parameter takes the object, and the caller would then
/// return a value somebody else holds.
#[test]
fn test_builder_handing_its_object_to_an_own_parameter_is_refused() {
    assert!(!builder_is_accepted(OwnershipKind::Owned));
}

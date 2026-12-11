//! Multi-crate (workspace) sema tests — cross-crate `use` / qualified
//! calls, `pub` visibility enforcement, and collision-freedom between
//! crates that declare the same bare name.

use axle_hir_core::ids::{CrateId, TypeId};
use axle_lexer::tokenize;
use axle_parser::parse;

use axle_sema::{analyze_workspace, AnalyzeOptions, CrateInput, EntryPoint, ErrorCode};
use axle_sema_lowering::lowering::TemplateKind;

fn crate_input(id: u32, name: &str, deps: &[(&str, u32)], src: &str) -> CrateInput {
    // The crate that declares dependencies is the entry bin in these
    // fixtures; a leaf lib declares none.
    crate_input_in(id, name, deps, !deps.is_empty(), src)
}

/// [`crate_input`] with the entry-bin flag given rather than inferred, which a
/// three-crate chain needs: a mid-crate façade declares a dependency and is
/// still not the binary being built.
fn crate_input_in(
    id: u32,
    name: &str,
    deps: &[(&str, u32)],
    is_root: bool,
    src: &str,
) -> CrateInput {
    let tokens = tokenize(src).expect("lex");
    let program = parse(tokens).expect("parse");
    CrateInput {
        id: CrateId::new(id),
        name: name.to_string(),
        deps: deps
            .iter()
            .map(|(a, c)| (a.to_string(), CrateId::new(*c)))
            .collect(),
        is_root,
        program,
    }
}

fn analyze(
    crates: Vec<CrateInput>,
) -> Result<axle_sema::HirProgram, Vec<axle_sema::SemanticError>> {
    analyze_workspace(
        &crates,
        AnalyzeOptions::with_stdlib(super::stdlib_metadata())
            .with_entry_point(EntryPoint::Optional),
    )
}

#[test]
fn test_workspace_cross_crate_use_resolves() {
    // `app` imports `triple` from dependency `mathx` and calls it.
    let lib = crate_input(
        0,
        "mathx",
        &[],
        "pub fn triple(x : i32) : i32 { return x * 3; }\n",
    );
    let app = crate_input(
        1,
        "app",
        &[("mathx", 0)],
        "use mathx::triple;\nfn run() : i32 { return triple(7); }\n",
    );
    let hir = analyze(vec![lib, app]).expect("workspace should analyze");
    // Both crates' functions live in the one merged program.
    assert!(hir.functions.iter().any(|f| f.name == "triple"));
    assert!(hir.functions.iter().any(|f| f.name == "run"));
}

/// A `pub exception` is a type a dependent crate can name, like a `pub class`.
/// The export table is keyed by `type_decl_name`, and an `exception` must be
/// keyed there too: otherwise `use lib::ConfigError` resolves to nothing, and
/// the failure reads as a name the dependent crate cannot see rather than as
/// anything that reports itself.
#[test]
fn test_workspace_cross_crate_exception_is_exported() {
    let lib = crate_input(
        0,
        "libx",
        &[],
        // The runtime exception root resolves in this harness, so the fixture
        // declares only the derived exception; the export of the name is what
        // is under test.
        "pub exception ConfigError extends Exception {}
",
    );
    let app = crate_input(
        1,
        "app",
        &[("libx", 0)],
        "use libx::ConfigError;
fn run() : void ! ConfigError { }
",
    );
    let hir = analyze(vec![lib, app]).expect("workspace should analyze");
    assert!(
        hir.types
            .iter()
            .any(|(_, d)| matches!(d, axle_hir::program::HirTypeDef::Exception { name, .. } if name == "ConfigError")),
        "the dependency's exception must reach the merged program"
    );
}

#[test]
fn test_workspace_cross_crate_qualified_call_resolves() {
    // The qualified form `mathx::triple(..)` resolves without a `use`.
    let lib = crate_input(
        0,
        "mathx",
        &[],
        "pub fn triple(x : i32) : i32 { return x * 3; }\n",
    );
    let app = crate_input(
        1,
        "app",
        &[("mathx", 0)],
        "fn run() : i32 { return mathx::triple(7); }\n",
    );
    analyze(vec![lib, app]).expect("qualified cross-crate call should analyze");
}

#[test]
fn test_workspace_two_crates_same_fn_name_coexist() {
    // Two independent libs each declare `add`; `app` depends on both and
    // calls each via its qualified path — no collision.
    let a = crate_input(
        0,
        "a",
        &[],
        "pub fn add(x : i32, y : i32) : i32 { return x + y; }\n",
    );
    let b = crate_input(
        1,
        "b",
        &[],
        "pub fn add(x : i32, y : i32) : i32 { return x - y; }\n",
    );
    let app = crate_input(
        2,
        "app",
        &[("a", 0), ("b", 1)],
        "fn run() : i32 { return a::add(4, 1) + b::add(4, 1); }\n",
    );
    let hir = analyze(vec![a, b, app]).expect("same-named items across crates must coexist");
    // Two distinct `add` functions survive into the merged program.
    let adds = hir.functions.iter().filter(|f| f.name == "add").count();
    assert_eq!(adds, 2, "each crate keeps its own `add`");
}

#[test]
fn test_workspace_non_pub_item_is_rejected() {
    // `secret` is not `pub`, so `app` cannot import it (E0028).
    let lib = crate_input(0, "mathx", &[], "fn secret() : i32 { return 42; }\n");
    let app = crate_input(
        1,
        "app",
        &[("mathx", 0)],
        "use mathx::secret;\nfn run() : i32 { return secret(); }\n",
    );
    let errs = analyze(vec![lib, app]).expect_err("importing a private item must fail");
    assert!(
        errs.iter().any(|e| e.code == ErrorCode::E0028),
        "expected E0028 (item not public), got {:?}",
        errs.iter().map(|e| e.code).collect::<Vec<_>>()
    );
}

#[test]
fn test_workspace_missing_cross_crate_item_is_rejected() {
    // `mathx` exposes no `nope` item (E0036).
    let lib = crate_input(
        0,
        "mathx",
        &[],
        "pub fn triple(x : i32) : i32 { return x * 3; }\n",
    );
    let app = crate_input(
        1,
        "app",
        &[("mathx", 0)],
        "use mathx::nope;\nfn run() : i32 { return 0; }\n",
    );
    let errs = analyze(vec![lib, app]).expect_err("importing a missing item must fail");
    assert!(
        errs.iter().any(|e| e.code == ErrorCode::E0036),
        "expected E0036 (item not found), got {:?}",
        errs.iter().map(|e| e.code).collect::<Vec<_>>()
    );
}

#[test]
fn test_workspace_intra_crate_pub_global_is_not_flagged() {
    // A `pub const` used *within* its own crate is legal and needs no
    // import to be so. `mathx` declares `pub const SCALE` and reads it
    // internally; `app` calls a fn and never names the global.
    let lib = crate_input(
        0,
        "mathx",
        &[],
        "pub const SCALE : i32 = 3;\npub fn triple(x : i32) : i32 { return x * SCALE; }\n",
    );
    let app = crate_input(
        1,
        "app",
        &[("mathx", 0)],
        "use mathx::triple;\nfn run() : i32 { return triple(7); }\n",
    );
    let hir = analyze(vec![lib, app]).expect("an intra-crate pub const must not error");
    assert!(hir.functions.iter().any(|f| f.name == "triple"));
}

#[test]
fn test_workspace_cross_crate_global_import_binds_the_dependencys_slot() {
    // A library publishes a constant and a dependent reads it: the two crates
    // lower into one program, so the global already has a slot — the export
    // entry that lets a `use` find it is what this asserts exists.
    let lib = crate_input(0, "mathx", &[], "pub const SCALE : i32 = 3;\n");
    let app = crate_input(
        1,
        "app",
        &[("mathx", 0)],
        "use mathx::SCALE;\nfn run() : i32 { return SCALE; }\n",
    );
    let hir = analyze(vec![lib, app]).expect("a cross-crate global import resolves");
    assert!(hir.functions.iter().any(|f| f.name == "run"));
}

#[test]
fn test_workspace_cross_crate_private_global_import_is_rejected() {
    // The export is what `pub` grants: a global without it is private to
    // its crate, and reads as private (E0028) rather than as absent —
    // which is the difference between "you may not" and "it is not there".
    let lib = crate_input(0, "mathx", &[], "const SCALE : i32 = 3;\n");
    let app = crate_input(
        1,
        "app",
        &[("mathx", 0)],
        "use mathx::SCALE;\nfn run() : i32 { return SCALE; }\n",
    );
    let errs = analyze(vec![lib, app]).expect_err("a private global stays private");
    assert!(
        errs.iter().any(|e| e.code == ErrorCode::E0028),
        "expected E0028 (not public), got {:?}",
        errs.iter().map(|e| e.code).collect::<Vec<_>>()
    );
}

/// A `pub static` on a `pub exception` rides with it into a dependent crate,
/// exactly as the same field on a `pub class` does.
///
/// The two spell one class body, so the export walk reads the body rather than
/// one of the two nodes: keyed on the class variant alone, an exception's
/// statics were registered in the dependency's own program with real slots and
/// simply never published, which is a constant readable only by the crate that
/// declares it and no diagnostic saying so.
#[test]
fn test_workspace_cross_crate_exception_static_is_exported() {
    let lib = crate_input(
        0,
        "libx",
        &[],
        "pub exception ConfigError extends Exception {
    pub static CODE : i32 = 7;
}
",
    );
    let app = crate_input(
        1,
        "app",
        &[("libx", 0)],
        "use libx::ConfigError;
fn run() : i32 { return ConfigError::CODE; }
",
    );
    let hir = analyze(vec![lib, app]).expect("an exception's pub static must be readable");
    assert!(
        hir.functions.iter().any(|f| f.name == "run"),
        "the dependent's function must survive into the merged program"
    );
}

/// A `pub use` hands on every kind of item the export table carries, not only
/// a function and a type.
///
/// A re-export is not a second mechanism: what a crate publishes is one table,
/// and the name a dependent resolves is the same name whether the crate
/// declared it or imported it. A re-export that covered two of the table's
/// four maps made `use facade::SCALE` fail with E0036 — "the dependency has no
/// such item" — for a constant the façade does publish, which names the wrong
/// crate's mistake.
#[test]
fn test_workspace_reexported_global_reaches_the_dependent() {
    let lib = crate_input(0, "mathx", &[], "pub const SCALE : i32 = 3;\n");
    let facade = crate_input_in(
        1,
        "facade",
        &[("mathx", 0)],
        false,
        "pub use mathx::SCALE;\n",
    );
    let app = crate_input_in(
        2,
        "app",
        &[("facade", 1)],
        true,
        "use facade::SCALE;\nfn run() : i32 { return SCALE; }\n",
    );
    let hir = analyze(vec![lib, facade, app]).expect("a re-exported global resolves");
    assert!(hir.functions.iter().any(|f| f.name == "run"));
}

/// A class re-exported through a façade carries its `pub static` fields, as it
/// does when imported straight from the crate that declares it.
///
/// A dependent never writes `use facade::Flags::RESIZABLE` — it imports the
/// class and writes `Flags::RESIZABLE` — so the statics travel with the class
/// entry. A re-export that moved the type and left the statics behind made
/// `Flags::RESIZABLE` unresolved at the call site, one step away from the
/// declaration that is wrong.
#[test]
fn test_workspace_reexported_class_carries_its_statics() {
    let lib = crate_input(
        0,
        "mathx",
        &[],
        "pub class Flags {
    pub static RESIZABLE : i32 = 1;
}
",
    );
    let facade = crate_input_in(
        1,
        "facade",
        &[("mathx", 0)],
        false,
        "pub use mathx::Flags;\n",
    );
    let app = crate_input_in(
        2,
        "app",
        &[("facade", 1)],
        true,
        "use facade::Flags;
fn run() : i32 { return Flags::RESIZABLE; }
",
    );
    let hir = analyze(vec![lib, facade, app]).expect("a re-exported class carries its statics");
    assert!(hir.functions.iter().any(|f| f.name == "run"));
}

/// The **alias** is what a re-export hands on, not the original name: a
/// dependent that has never heard of `mathx` writes `quad`, the name the
/// façade offers.
#[test]
fn test_workspace_reexport_exports_the_alias_not_the_original() {
    let lib = crate_input(
        0,
        "mathx",
        &[],
        "pub fn quadruple(x : i32) : i32 { return x * 4; }\n",
    );
    let facade = crate_input_in(
        1,
        "facade",
        &[("mathx", 0)],
        false,
        "pub use mathx::quadruple as quad;\n",
    );
    let app = crate_input_in(
        2,
        "app",
        &[("facade", 1)],
        true,
        "use facade::quad;\nfn run() : i32 { return quad(2); }\n",
    );
    let hir = analyze(vec![lib, facade, app]).expect("the alias is the exported name");
    assert!(hir.functions.iter().any(|f| f.name == "run"));
}

/// A façade that only re-exports still offers the function it hands on — the
/// shape every `pub use` had before the other item kinds joined it.
#[test]
fn test_workspace_reexported_function_still_reaches_the_dependent() {
    let lib = crate_input(
        0,
        "mathx",
        &[],
        "pub fn triple(x : i32) : i32 { return x * 3; }\n",
    );
    let facade = crate_input_in(
        1,
        "facade",
        &[("mathx", 0)],
        false,
        "pub use mathx::triple;\n",
    );
    let app = crate_input_in(
        2,
        "app",
        &[("facade", 1)],
        true,
        "use facade::triple;\nfn run() : i32 { return triple(2); }\n",
    );
    let hir = analyze(vec![lib, facade, app]).expect("a re-exported function resolves");
    assert!(hir.functions.iter().any(|f| f.name == "run"));
}

/// Every template shape a dependency can instantiate. A shape added to
/// `TemplateShape` breaks the exhaustive matches below until it has a row.
const ALL_KINDS: [TemplateKind; 2] = [TemplateKind::Class, TemplateKind::Struct];

/// The generic type each shape's fixture declares.
fn template_name(kind: TemplateKind) -> &'static str {
    match kind {
        TemplateKind::Class => "Model",
        TemplateKind::Struct => "Cell",
    }
}

/// A library that declares a generic of the given shape and instantiates it
/// over `i32`, nested, in a signature of its own.
fn dependency_source(kind: TemplateKind) -> &'static str {
    match kind {
        TemplateKind::Class => {
            "pub class Model<T> {
    value : T;

    constructor(value : T) {
        self.value = value;
    }

    pub fn get(self) : T {
        return self.value;
    }
}

pub fn made(items : Model<i32>[]) : Shared<Model<i32>> {
    return share new Model<i32>(1);
}
"
        }
        TemplateKind::Struct => {
            "pub struct Cell<T> { value : T; }

pub fn made(items : Cell<i32>[]) : i32 {
    return 0;
}
"
        }
    }
}

/// The type forms that can nest an instance.
#[derive(Clone, Copy)]
enum NestingForm {
    Shared,
    Weak,
    Array,
    Nullable,
}

const ALL_FORMS: [NestingForm; 4] = [
    NestingForm::Shared,
    NestingForm::Weak,
    NestingForm::Array,
    NestingForm::Nullable,
];

impl NestingForm {
    /// The spelling of this form around `inner`.
    fn around(self, inner: &str) -> String {
        match self {
            Self::Shared => format!("Shared<{inner}>"),
            Self::Weak => format!("Weak<{inner}>"),
            Self::Array => format!("{inner}[]"),
            // Nullable is spelled `T | null`; `?` is an expression operator.
            Self::Nullable => format!("{inner} | null"),
        }
    }
}

/// A dependent that names `nested` in a field, a parameter, a return type and a
/// `let`. No value of the type is built, so the program stays valid whatever
/// the form: the two positions that keep the value (the field and the return)
/// take it with `own`, since a borrowed one may not escape its owner.
fn dependent_source(import: &str, nested: &str) -> String {
    format!(
        "{import}

class Holder {{
    held : {nested};

    constructor(own value : {nested}) {{
        self.held = value;
    }}
}}

fn in_parameter(value : {nested}) : i32 {{ return 0; }}

fn in_return(own value : {nested}) : {nested} {{ return value; }}

fn in_let(value : {nested}) : i32 {{
    let copy : {nested} = value;
    return 0;
}}
"
    )
}

/// The instance cache spans the merged program while the name table is per
/// crate, so a nested occurrence of an instantiation the dependency already made
/// must resolve by name in the dependent — for every shape and every form.
#[test]
fn test_workspace_nested_instantiation_made_by_dependency_resolves() {
    for kind in ALL_KINDS {
        let template = template_name(kind);
        for form in ALL_FORMS {
            let nested = form.around(&format!("{template}<i32>"));
            let lib = crate_input(0, "dep", &[], dependency_source(kind));
            let app = crate_input(
                1,
                "app",
                &[("dep", 0)],
                &dependent_source(&format!("use dep::{template};"), &nested),
            );
            if let Err(errors) = analyze(vec![lib, app]) {
                panic!("`{nested}` ({kind:?}) must resolve, got {errors:?}");
            }
        }
    }
}

/// Control: an instantiation the dependency never made takes the mint path.
#[test]
fn test_workspace_nested_instantiation_unseen_by_dependency_resolves() {
    for kind in ALL_KINDS {
        let template = template_name(kind);
        for form in ALL_FORMS {
            let nested = form.around(&format!("{template}<i16>"));
            let lib = crate_input(0, "dep", &[], dependency_source(kind));
            let app = crate_input(
                1,
                "app",
                &[("dep", 0)],
                &dependent_source(&format!("use dep::{template};"), &nested),
            );
            if let Err(errors) = analyze(vec![lib, app]) {
                panic!("`{nested}` ({kind:?}) must resolve, got {errors:?}");
            }
        }
    }
}

/// One stdlib name, one `TypeId`, whichever crate names it first. The
/// synthesised definition lives in `program.types`, which outlives the
/// per-crate name table; a second crate naming the same class must find it
/// rather than mint a second id.
#[test]
fn test_workspace_one_synthesized_stdlib_type_per_name() {
    let lib = crate_input(
        0,
        "dep",
        &[],
        "use std::text::StringBuilder;\n\npub fn make() : StringBuilder { return new StringBuilder(); }\n",
    );
    let app = crate_input(
        1,
        "app",
        &[("dep", 0)],
        "use std::text::StringBuilder;\n\nfn run() : StringBuilder { return new StringBuilder(); }\nfn main() : i32 { return 0; }\n",
    );
    let hir = analyze(vec![lib, app]).expect("workspace should analyze");
    let ids: Vec<TypeId> = hir
        .types
        .iter()
        .filter(|(_, def)| def.name() == "StringBuilder")
        .map(|(id, _)| *id)
        .collect();
    assert_eq!(
        ids.len(),
        1,
        "one stdlib class must have one TypeId, got {ids:?}"
    );
}

/// A stdlib generic the dependency instantiated is reused by the dependent.
#[test]
fn test_workspace_nested_stdlib_instantiation_made_by_dependency_resolves() {
    let lib = crate_input(
        0,
        "dep",
        &[],
        "use std::collections::ArrayList;

pub fn made(items : ArrayList<i32>[], shared : Shared<ArrayList<string>>) : i32 {
    return 0;
}
",
    );
    let app = crate_input(
        1,
        "app",
        &[("dep", 0)],
        &format!(
            "use std::collections::ArrayList;

{}",
            dependent_source("", "ArrayList<i32>[]")
                + &dependent_source("", "Shared<ArrayList<string>>")
                    .replace("Holder", "SharedHolder")
                    .replace("in_parameter", "shared_in_parameter")
                    .replace("in_return", "shared_in_return")
                    .replace("in_let", "shared_in_let")
        ),
    );
    if let Err(errors) = analyze(vec![lib, app]) {
        panic!("a stdlib instance the dependency made must resolve, got {errors:?}");
    }
}

/// The instance is minted two crates away and handed on by a façade the
/// application alone depends on.
#[test]
fn test_workspace_nested_instantiation_made_by_transitive_dependency_resolves() {
    for kind in ALL_KINDS {
        let template = template_name(kind);
        for form in ALL_FORMS {
            let nested = form.around(&format!("{template}<i32>"));
            let origin = crate_input_in(0, "origin", &[], false, dependency_source(kind));
            let facade = crate_input_in(
                1,
                "facade",
                &[("origin", 0)],
                false,
                &format!("pub use origin::{template};\n"),
            );
            let app = crate_input_in(
                2,
                "app",
                &[("facade", 1)],
                true,
                &dependent_source(&format!("use facade::{template};"), &nested),
            );
            if let Err(errors) = analyze(vec![origin, facade, app]) {
                panic!("`{nested}` ({kind:?}) must resolve through a façade, got {errors:?}");
            }
        }
    }
}

/// A generic trait is not a template: it resolves by its bare name and its
/// arguments ride the program-wide edge table, so no per-crate name is involved.
#[test]
fn test_workspace_generic_trait_declared_by_dependency_is_nameable() {
    let lib = crate_input(
        0,
        "dep",
        &[],
        "pub trait Source<T> {
    fn pull(self) : T;
}

pub class Counter : Source<i32> {
    n : i32;

    constructor() { self.n = 0; }

    pub fn pull(self) : i32 { return self.n; }
}
",
    );
    let app = crate_input(
        1,
        "app",
        &[("dep", 0)],
        "use dep::{Source, Counter};

class Mine : Source<i32> {
    n : i32;

    constructor() { self.n = 1; }

    pub fn pull(self) : i32 { return self.n; }
}

fn drain(source : Source<i32>) : i32 {
    // Naming the trait with its arguments is what this fixture checks, and the
    // call through the value is what proves they reached it: the contract's `T`
    // is bound to `i32` at this site.
    return source.pull();
}

fn run() : i32 {
    let mine : Mine = new Mine();
    return drain(mine);
}
",
    );
    if let Err(errors) = analyze(vec![lib, app]) {
        panic!("a dependency's generic trait must be nameable, got {errors:?}");
    }
}

/// A struct default is lowered at the literal's site, and the site is in another
/// crate that imported the struct and nothing it names. `Mode::On` must still
/// mean the dependency's `Mode`.
#[test]
fn test_workspace_cross_crate_struct_default_names_a_type_the_site_never_imported() {
    let lib = crate_input(
        0,
        "dep",
        &[],
        "pub enum Mode as i8 { Off = 0, On = 1 }

pub struct Rules {
    pub dt : f64 = 0.5;
    pub mode : Mode = Mode::On;
}
",
    );
    let app = crate_input(
        1,
        "app",
        &[("dep", 0)],
        "use dep::Rules;

fn run() : f64 {
    let rules : Rules = Rules { dt: 1.0 };
    return rules.dt;
}
",
    );
    if let Err(errors) = analyze(vec![lib, app]) {
        panic!("a default must resolve the way its declaration spelled it, got {errors:?}");
    }
}

/// The same literal where the site declares a **different** type under the
/// default's name: the declaration's reading wins, because the author of the
/// default never saw the site's `Mode`.
#[test]
fn test_workspace_cross_crate_struct_default_is_not_shadowed_by_the_sites_type() {
    let lib = crate_input(
        0,
        "dep",
        &[],
        "pub enum Mode as i8 { Off = 0, On = 1 }

pub struct Rules {
    pub dt : f64 = 0.5;
    pub mode : Mode = Mode::On;
}
",
    );
    let app = crate_input(
        1,
        "app",
        &[("dep", 0)],
        "use dep::Rules;

enum Mode as i8 { Idle = 0 }

fn run() : f64 {
    let rules : Rules = Rules { dt: 1.0 };
    return rules.dt;
}
",
    );
    if let Err(errors) = analyze(vec![lib, app]) {
        panic!("the site's own `Mode` must not capture the dependency's default, got {errors:?}");
    }
}

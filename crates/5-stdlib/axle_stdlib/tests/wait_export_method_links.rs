//! The stdlib build refuses a class method that carries a link symbol.
//!
//! The guard lives in `build_modules/method_links.rs`, which the build script
//! includes; this test compiles the same file, so what is held here is what the
//! build runs. A build script's own `#[cfg(test)]` items never execute, which
//! is why the check depends on `axle_hir` alone and is tested from here.

use axle_hir_core::ids::{ParamId, TypeId};
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::program::HirFunction;

#[path = "../build_modules/method_links.rs"]
mod method_links;

use method_links::{refuse_linked_methods, refuse_linked_own_methods, LinkedMethod};

fn free_function(name: &str, link_symbol: Option<&str>) -> HirFunction {
    HirFunction {
        name: name.to_string(),
        link_symbol: link_symbol.map(str::to_string),
        ..Default::default()
    }
}

fn method(name: &str, link_symbol: Option<&str>) -> HirFunction {
    HirFunction {
        name: name.to_string(),
        kind: HirFunctionKind::Method {
            class: TypeId::new(1),
            self_param: ParamId::new(0),
        },
        link_symbol: link_symbol.map(str::to_string),
        ..Default::default()
    }
}

#[test]
fn test_method_links_a_method_carrying_a_link_symbol_is_refused() {
    let functions = [
        free_function("open", None),
        method("File.read", None),
        method("File.close", Some("close_it")),
    ];
    assert_eq!(
        refuse_linked_methods(&functions),
        Err(LinkedMethod {
            method: "File.close".to_string(),
            link_symbol: "close_it".to_string(),
        })
    );
}

fn linked(name: &str, kind: HirFunctionKind) -> HirFunction {
    HirFunction {
        name: name.to_string(),
        kind,
        link_symbol: Some("linked".to_string()),
        ..Default::default()
    }
}

#[test]
fn test_method_links_a_static_method_a_constructor_and_a_destructor_are_methods_too() {
    let class = TypeId::new(1);
    let self_param = ParamId::new(0);
    for (name, kind) in [
        ("File.open", HirFunctionKind::StaticMethod { class }),
        (
            "File.__ctor",
            HirFunctionKind::Constructor { class, self_param },
        ),
        (
            "File.__dtor",
            HirFunctionKind::Destructor { class, self_param },
        ),
    ] {
        let function = linked(name, kind);
        assert_eq!(
            refuse_linked_methods([&function]).map_err(|e| e.method),
            Err(name.to_string()),
            "{name}"
        );
    }
}

#[test]
fn test_method_links_only_the_modules_own_declarations_are_refused() {
    let functions = [
        linked(
            "File.close",
            HirFunctionKind::Method {
                class: TypeId::new(1),
                self_param: ParamId::new(0),
            },
        ),
        method("File.read", None),
    ];
    let synthesised_elsewhere = |name: &str| name != "File.close";
    assert_eq!(
        refuse_linked_own_methods(&functions, synthesised_elsewhere),
        Ok(())
    );
    assert_eq!(
        refuse_linked_own_methods(&functions, |_| true).map_err(|e| e.method),
        Err("File.close".to_string())
    );
}

#[test]
fn test_method_links_a_free_function_may_carry_a_link_symbol() {
    let functions = [
        free_function("read", Some("read")),
        method("File.read", None),
    ];
    assert_eq!(refuse_linked_methods(&functions), Ok(()));
}

#[test]
fn test_method_links_the_refusal_names_the_method_and_its_symbol() {
    let refused = LinkedMethod {
        method: "File.close".to_string(),
        link_symbol: "close_it".to_string(),
    };
    let message = refused.to_string();
    assert!(message.contains("File.close"), "{message}");
    assert!(message.contains("close_it"), "{message}");
}

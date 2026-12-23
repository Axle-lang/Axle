//! The suspend-form table held to the stdlib the compiler embeds: every
//! parking native has a row, every row names one, and every twin is a stdlib
//! function taking the native's parameters and returning a `Future` of its
//! result.
//!
//! Read off the metadata blob rather than a lowered program, so a native no
//! fixture imports is still covered.

use std::collections::{BTreeSet, HashMap};

use axle_common::abi::suspend_form::{NativeWait, SuspendForm, PARKING_NATIVES};
use axle_hir_core::verdict::Wait;

use axle_hir_exports::{HirFunctionExport, HirTypeRef};

use crate::test_support::stdlib_metadata;

fn stdlib_functions() -> HashMap<&'static str, &'static HirFunctionExport> {
    stdlib_metadata()
        .modules
        .iter()
        .flat_map(|module| module.hir.functions.iter())
        .map(|f| (f.name.as_str(), f))
        .collect()
}

#[test]
fn test_suspend_form_table_lists_exactly_the_parking_natives() {
    let parking: BTreeSet<&str> = stdlib_functions()
        .into_values()
        .filter(|f| f.is_native && f.wait == Wait::Parks)
        .map(|f| f.name.as_str())
        .collect();
    let listed: BTreeSet<&str> = PARKING_NATIVES.iter().map(|n| n.name).collect();
    assert_eq!(
        parking, listed,
        "a parking native needs a row, and a row needs a parking native"
    );
}

#[test]
fn test_suspend_form_every_twin_takes_the_natives_parameters_and_returns_its_future() {
    let functions = stdlib_functions();
    for native in PARKING_NATIVES {
        let NativeWait::Form(SuspendForm::AwaitTwin(twin)) = native.wait else {
            continue;
        };
        let parked = functions[native.name];
        let twin_fn = functions.get(twin).unwrap_or_else(|| {
            panic!("`{}`'s twin `{twin}` is not a stdlib function", native.name)
        });
        // `HirTypeRef` carries no equality: its printed form is compared.
        assert_eq!(
            format!("{:?}", twin_fn.params),
            format!("{:?}", parked.params),
            "`{twin}` takes `{}`'s parameters",
            native.name
        );
        let future = HirTypeRef::Future(Box::new(parked.return_type.clone()));
        assert_eq!(
            format!("{:?}", twin_fn.return_type),
            format!("{future:?}"),
            "`{twin}` returns a `Future` of `{}`'s result",
            native.name
        );
    }
}

//! Who receives the arguments of a call, and which of them owe a name, asked of programs
//! and of the call targets themselves.

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::naming::OWN_ARGUMENT_TEMP_PREFIX;

use axle_hir::expr::HirCallTarget;

use super::ArgsOwner;
use crate::tests::{analyze_code_uninlined, user_fn};

const SHAPES: &str = "class Tag { pub n : i32; Tag(n : i32) { self.n = n; } drop() {} }
class Keeper { pub tag : Tag; Keeper(own tag : Tag) { self.tag = tag; } }
class Holder { pub held : Shared<Tag>; Holder(own held : Shared<Tag>) { self.held = held; } }
@inline(never)
fn made(v : i32) : Tag { return new Tag(v); }
@inline(never)
fn read(t : Tag) : i32 { return t.n; }
@inline(never)
fn read_shared(s : Shared<Tag>) : i32 { return s.n; }
";

/// How many arguments `job`, whose body is `body`, names.
fn named_in(body: &str) -> usize {
    let source = format!("{SHAPES}fn job(n : i32) : i32 {{ {body} }}\n");
    let program = analyze_code_uninlined(&source);
    user_fn(&program, "job")
        .locals
        .iter()
        .filter(|local| local.name.starts_with(OWN_ARGUMENT_TEMP_PREFIX))
        .count()
}

/// A free function and a constructor are calls of different receivers.
#[test]
fn test_of_target_a_function_is_handed_to_a_call() {
    let target = HirCallTarget::Function(FunctionId::new(0));
    assert_eq!(ArgsOwner::of_target(&target), ArgsOwner::Call);
}

#[test]
fn test_of_target_a_constructor_is_a_constructor_receiver_not_a_call() {
    let target = HirCallTarget::Constructor(TypeId::new(1));
    assert_eq!(ArgsOwner::of_target(&target), ArgsOwner::Call);
}

/// An owned object handed to a function is the caller's to name: the function borrows it.
#[test]
fn test_arg_owner_owned_object_given_to_a_function_is_named() {
    assert_eq!(named_in("return read(made(n));"), 1);
}

/// The same object once it has a name owes nothing more.
#[test]
fn test_arg_owner_owned_object_already_named_is_not_named_again() {
    assert_eq!(named_in("let t = made(n); return read(t);"), 0);
    assert_eq!(named_in("return read(made(n));"), 1);
}

/// A constructor keeps the object it is given, so that object is not the caller's.
#[test]
fn test_arg_owner_object_a_constructor_keeps_is_not_named() {
    assert_eq!(named_in("let k = new Keeper(made(n)); return k.tag.n;"), 0);
    assert_eq!(
        named_in("let k = new Keeper(made(n)); return k.tag.n + read(made(n));"),
        1
    );
}

/// A constructor keeps a counted handle only as its count, and that count is the caller's.
#[test]
fn test_arg_owner_fresh_handle_a_constructor_keeps_is_named() {
    assert_eq!(
        named_in("let h = new Holder(share new Tag(n)); return h.held.n;"),
        1
    );
}

/// A function takes a fresh counted handle the same way it takes an object: it owes the name.
#[test]
fn test_arg_owner_fresh_handle_given_to_a_function_is_named() {
    assert_eq!(named_in("return read_shared(share new Tag(n));"), 1);
}

/// A handle already bound to a name is released by that name.
#[test]
fn test_arg_owner_handle_already_bound_to_a_name_is_not_named() {
    assert_eq!(
        named_in("let s = share new Tag(n); return read_shared(s);"),
        0
    );
    assert_eq!(named_in("return read_shared(share new Tag(n));"), 1);
}

/// Each object handed to its own call owes its own name.
#[test]
fn test_arg_owner_each_owned_argument_of_separate_calls_is_named() {
    assert_eq!(named_in("return read(made(n)) + read(made(n + 1));"), 2);
}

//! Refusals of a class-body member that opens like a constructor but is not one.
//!
//! A constructor is named after its class, so a name followed by `(` that is
//! neither the class's own name nor introduced by `fn` is a method that lost its
//! `fn`, or a constructor spelled with the wrong name. A `self` tells the two
//! apart; without one the text shows both spellings.

use axle_lexer::Token;

/// A constructor written with `pub` or `static` in front.
pub fn marked_constructor(class: &str, marker: &Token) -> String {
    format!("the constructor of `{class}` takes no {marker}")
}

/// The reason and the spelling that answer [`marked_constructor`].
pub fn hint_marked_constructor(class: &str) -> String {
    format!("write `{class}(…) {{ … }}`: `new {class}(…)` is allowed wherever `{class}` is visible")
}

/// A method that takes `self` and has no `fn` in front.
pub fn method_without_fn(name: &str) -> String {
    format!("method `{name}` is missing its `fn`")
}

/// The spelling that answers [`method_without_fn`].
pub fn hint_method_without_fn(name: &str) -> String {
    format!("write `fn {name}(self, …)`")
}

/// A body member `name(…)` where `name` is not the class's name, no `fn`
/// precedes it, and no `self` says it is a method.
pub fn member_call_without_fn(name: &str, class: &str) -> String {
    format!("`{name}` is neither a constructor of `{class}` nor a method")
}

/// The two spellings that answer [`member_call_without_fn`].
pub fn hint_member_call_without_fn(name: &str, class: &str) -> String {
    format!(
        "a constructor has the name of its class: write `{class}(…)`. For a method, write `fn {name}(self, …)`"
    )
}

/// A member written `constructor(…)`: the constructor carries its class's name.
pub fn constructor_keyword_retired(class: &str) -> String {
    format!("the constructor of `{class}` is written `{class}(…)`, not `constructor(…)`")
}

/// The spelling that answers [`constructor_keyword_retired`].
pub fn hint_constructor_keyword_retired(class: &str) -> String {
    format!("write `{class}(…) {{ … }}`: a constructor has the name of its class")
}

//! Refusals of a class-body member that opens like a constructor but is not one.
//!
//! A constructor is named after its class, so a name followed by `(` that is
//! neither the class's own name nor introduced by `fn` is a method that lost its
//! `fn`, or a constructor spelled with the wrong name. The text shows both
//! spellings so the writer picks the one they meant.

/// A body member `name(…)` where `name` is not the class's name and no `fn` precedes it.
pub fn member_call_without_fn(name: &str, class: &str) -> String {
    format!("a constructor is named after its class `{class}`, and `{name}(` is not")
}

/// The two spellings that answer [`member_call_without_fn`].
pub fn hint_member_call_without_fn(name: &str, class: &str) -> String {
    format!("write `{class}(…)` for the constructor, or `fn {name}(…)` if this is a method that lost its `fn`")
}

/// A member written `constructor(…)`: the constructor carries its class's name.
pub fn constructor_keyword_retired(class: &str) -> String {
    format!("a constructor is named after its class, not written `constructor`: `{class}`")
}

/// The spelling that answers [`constructor_keyword_retired`].
pub fn hint_constructor_keyword_retired(class: &str) -> String {
    format!("write `{class}(…) {{ … }}` in place of `constructor(…) {{ … }}`")
}

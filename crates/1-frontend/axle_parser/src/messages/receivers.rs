//! Refusals of a method that names no receiver.
//!
//! A method acts on an object, so it spells `self`; one that needs no object
//! is a `static fn`. The text is built from the method's name so the hint can
//! show the two spellings to write.

/// A class method that spells neither `self` nor `static`.
pub fn class_method_without_receiver(name: &str) -> String {
    format!("method `{name}` takes no `self` and is not `static`")
}

/// The two spellings that answer [`class_method_without_receiver`].
pub fn hint_class_method_without_receiver(name: &str) -> String {
    format!("write `fn {name}(self, …)` to act on the object, or `static fn {name}(…)` if it needs none")
}

/// A trait method whose contract names no `self`.
pub fn trait_method_without_receiver(name: &str) -> String {
    format!("trait method `{name}` takes no `self`")
}

/// The spelling that answers [`trait_method_without_receiver`].
pub fn hint_trait_method_without_receiver(name: &str) -> String {
    format!("write `fn {name}(self, …)`: a trait method is called on an object")
}

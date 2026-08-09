//! Fixture: the factory module itself — where a diagnostic `format!` belongs.
//! Exempt, in both the single-line and the wrapped shape.

/// The dispatcher reached a variant with no lowerer.
pub fn no_lowerer_for(kind: &str) -> String {
    format!("no lowerer for {}", kind)
}

/// The same, naming the enclosing function.
pub fn no_lowerer_for_in(kind: &str, function: &str) -> String {
    format!(
        "no lowerer for {} in {}",
        kind, function
    )
}

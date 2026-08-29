//! `@target(…)` — the conditions a declaration carries.
//!
//! One code, E0757, for every way the annotation can be written wrong.
//! They share it because they share a fix: the predicate's grammar is
//! tiny and closed, so the message's job is always to name the valid
//! spelling rather than to classify the mistake.
//!
//! The axes are closed on purpose. A key nobody recognises is the
//! failure mode that costs the most — the declaration silently applies
//! nowhere, and the program compiles with a function missing — so an
//! unknown key is refused here rather than read as "never".

use super::super::diag::def_error;
use super::super::SemanticError;

impl SemanticError {
    def_error!(
        target_unknown_axis(key: &str, valid: &str) = E0757,
        "`@target` has no axis `{key}`",
        hint = "The axes are {valid}. A key nothing recognises would make \
                the declaration apply nowhere, which is why it is refused \
                rather than read as `never`.",
    );

    def_error!(
        target_unknown_value(axis: &str, value: &str, valid: &str) = E0757,
        "`@target({axis} = {value})` names no {axis} this compiler has",
        hint = "Valid values are {valid}.",
    );

    def_error!(
        target_arg_must_be_named() = E0757,
        "`@target` takes `axis = value` pairs",
        hint = "Write `@target(os = linux)` — a bare value would leave \
                which axis it constrains to the reader.",
    );

    def_error!(
        target_value_not_a_name(axis: &str) = E0757,
        "`@target({axis} = …)` takes a bare name, a string, or a list of \
         them",
        hint = "Write `@target({axis} = linux)`, `@target({axis} = \
                \"linux\")` or `@target({axis} = [linux, macos])`.",
    );

    def_error!(
        target_not_read_here(place: &str) = E0757,
        "`@target` on {place} is not read",
        hint = "This pass selects declarations and class methods. A class                 whose *shape* varies by target is a larger question than a                 declaration that does or does not exist, and refusing here                 is what keeps the annotation from looking like it decided                 something.",
    );

    def_error!(
        target_axis_unknown(name: &str, valid: &str) = E0757,
        "`target` has no axis `{name}`",
        hint = "The axes are {valid}. They are the same closed set \n                `@target(…)` matches on, so a name nothing \n                recognises is refused here rather than read as a \n                value that is quietly nothing.",
    );

    def_error!(
        target_feature_unsupported(feature: &str) = E0757,
        "`@target(feature = {feature})` is not supported yet",
        hint = "A feature is declared in `axle.toml` and this compiler \
                has no way to check that the name exists, so gating a \
                declaration on one would make it silently apply nowhere. \
                Gate a whole file through a `[port]` whose `when` names \
                the feature instead.",
    );
}

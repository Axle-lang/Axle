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

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        target_unknown_axis(key: &str, valid: &str) = E0757,
        "`@target` has no axis `{key}`",
        label = "not an axis",
        hint = "Use one of the axes: {valid}. An unknown key would make the \
                declaration apply nowhere, so it is refused.",
    );

    def_error!(
        target_unknown_value(axis: &str, value: &str, valid: &str) = E0757,
        "`@target({axis} = {value})` names no {axis} this compiler has",
        label = "not a {axis} value",
        hint = "Use one of the values: {valid}.",
    );

    def_error!(
        target_arg_must_be_named() = E0757,
        "`@target` takes `axis = value` pairs",
        label = "a bare value",
        hint = "Write `@target(os = linux)`. A bare value does not say which axis \
                it constrains.",
    );

    def_error!(
        target_value_not_a_name(axis: &str) = E0757,
        "`@target({axis} = …)` takes a bare name, a string, or a list of \
         them",
        hint = "Write `@target({axis} = linux)`, `@target({axis} = \
                \"linux\")` or `@target({axis} = [linux, macos])`.",
    );

    def_error!(
        target_axis_unknown(name: &str, valid: &str) = E0757,
        "`target` has no axis `{name}`",
        label = "not an axis",
        hint = "Use one of the axes: {valid}. A name that is not an axis would \
                match nothing, so it is refused.",
    );

    def_error!(
        target_feature_unsupported(feature: &str) = E0757,
        "`@target(feature = {feature})` is not supported",
        label = "feature gates are not supported here",
        hint = "Gate the whole file with a `[port]` in `axle.toml` whose `when` names \
                the feature. This compiler cannot check that a feature name exists, \
                so a declaration gated on one would apply nowhere.",
    );
}

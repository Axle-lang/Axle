//! The crate-wide fixpoint: which classes each function can arm, once the
//! helpers it calls are resolved.

use std::collections::{BTreeSet, HashMap};

use super::body::{collect_items, CallEdge, FunctionFacts};
use super::classes::{ClassValue, RaisedClasses};

/// The crate-wide class sets, by function name.
pub(crate) struct Fallibility {
    classes: HashMap<String, RaisedClasses>,
}

impl Fallibility {
    /// Resolve every function's classes over `files` to a fixpoint. Each entry
    /// is one parsed source and the module components it occupies under the
    /// native crate (file stem last, `mod.rs` contributing its directory
    /// alone). Callers resolve because a helper may forward the class it was
    /// handed (`fn raise(err, class, msg) { AxleException::raise(class, msg) }`),
    /// so the set depends on the call site, not on the helper alone.
    pub(crate) fn of(files: &[(Vec<String>, syn::File)]) -> Self {
        let mut functions = Vec::new();
        for (module, file) in files {
            collect_items(module, &file.items, &mut functions);
        }
        let resolved = fixpoint(&functions);
        let mut classes: HashMap<String, RaisedClasses> = HashMap::new();
        for (facts, raised) in functions.iter().zip(resolved) {
            let entry = classes.entry(facts.name.clone()).or_default();
            entry.classes.extend(raised.classes);
            // A function that forwards a class parameter is a helper, never a
            // shim; were one queried as a shim its class set would be open, so
            // it is charged as unknown rather than read as empty.
            entry.unknown |= raised.unknown
                || facts
                    .direct
                    .iter()
                    .any(|value| matches!(value, ClassValue::Forwarded(_)));
        }
        Self { classes }
    }

    /// The classes the function named `name` can arm. A name the scan never saw
    /// answers empty: a shim is always in the parsed crate.
    pub(crate) fn classes_of(&self, name: &str) -> RaisedClasses {
        self.classes.get(name).cloned().unwrap_or_default()
    }
}

/// The fixpoint over the crate's call graph. A function's classes are its own
/// direct ones plus, for every local call, the callee's — with any class the
/// callee forwards replaced by the class the call passes in that position.
fn fixpoint(functions: &[FunctionFacts]) -> Vec<RaisedClasses> {
    let mut resolved: Vec<RaisedClasses> = functions
        .iter()
        .map(|facts| RaisedClasses {
            classes: facts
                .direct
                .iter()
                .filter_map(|value| match value {
                    ClassValue::Named(class) => Some(class.clone()),
                    ClassValue::Forwarded(_) => None,
                })
                .collect(),
            unknown: facts.unknown,
        })
        .collect();
    let forwarded: Vec<BTreeSet<usize>> = functions
        .iter()
        .map(|facts| {
            facts
                .direct
                .iter()
                .filter_map(|value| match value {
                    ClassValue::Forwarded(index) => Some(*index),
                    ClassValue::Named(_) => None,
                })
                .collect()
        })
        .collect();

    loop {
        let mut changed = false;
        for (index, facts) in functions.iter().enumerate() {
            let (mut classes, mut unknown) =
                (resolved[index].classes.clone(), resolved[index].unknown);
            for call in &facts.calls {
                let callees = resolve(functions, index, call);
                if callees.is_empty() {
                    // A `raise` that resolves to no local definition is the
                    // runtime's free `raise`, whose first argument is the class.
                    if call.name == "raise" {
                        // An argument position past the end or holding no
                        // constant is a class the build cannot name: it is
                        // charged as unknown so the crossing refuses the shim.
                        match call.arg_classes.first().and_then(Option::as_ref) {
                            Some(class) => {
                                classes.insert(class.clone());
                            }
                            None => unknown = true,
                        }
                    }
                    continue;
                }
                for callee in callees {
                    classes.extend(resolved[callee].classes.iter().cloned());
                    unknown |= resolved[callee].unknown;
                    for position in &forwarded[callee] {
                        match call.arg_classes.get(*position).and_then(Option::as_ref) {
                            Some(class) => {
                                classes.insert(class.clone());
                            }
                            None => unknown = true,
                        }
                    }
                }
            }
            if classes != resolved[index].classes || unknown != resolved[index].unknown {
                resolved[index] = RaisedClasses { classes, unknown };
                changed = true;
            }
        }
        if !changed {
            return resolved;
        }
    }
}

/// The local definitions a call can reach. A qualified path resolves to the
/// module or `impl` type its qualifier names; an unqualified one to the
/// caller's own file, and a method to the same file's impls. An external
/// qualifier (`std`, `AxleString`, …) resolves to nothing, which is the
/// documented bound of the scan.
fn resolve(functions: &[FunctionFacts], caller: usize, call: &CallEdge) -> Vec<usize> {
    let module = &functions[caller].module;
    functions
        .iter()
        .enumerate()
        .filter(|(_, facts)| facts.name == call.name)
        .filter(|(_, facts)| match (&call.qualifier, call.method) {
            (None, true) => facts.module == *module && facts.owner.is_some(),
            (None, false) => facts.module == *module && facts.owner.is_none(),
            (Some(qualifier), _) => {
                facts.module.iter().any(|segment| segment == qualifier)
                    || facts.owner.as_deref() == Some(qualifier.as_str())
            }
        })
        .map(|(index, _)| index)
        .collect()
}

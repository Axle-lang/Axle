//! The roles of the words of `use` statements.
//!
//! A word that goes on with `::` names a module. The last one names what is
//! imported: what the program knows under that name, a module of the stdlib, or what
//! its spelling says. An alias is painted as the name it stands for.
//!
//! Entry: the tokens of a file. Exit: a role for each word, by where it starts.

use std::collections::HashMap;

use axle_lexer::SpannedToken;

use super::legend::Tok;
use super::names::{KnownNames, Spelling};
use super::role::Role;
use crate::session::stdlib;
use crate::session::use_path::UsePath;

pub(super) fn import_roles(tokens: &[SpannedToken], names: &KnownNames) -> HashMap<u32, Role> {
    let mut roles = HashMap::new();
    for path in UsePath::all(tokens) {
        let imported = imported_role(&path, names);
        let Some((leaf, modules)) = path.segments.split_last() else {
            continue;
        };
        for module in modules {
            roles.insert(module.span.start(), Role::of(Tok::Namespace));
        }
        // `use a::{b, b::c}` writes `b` once as a module and once as a name.
        for word in [Some(leaf), path.alias.as_ref()].into_iter().flatten() {
            roles.entry(word.span.start()).or_insert(imported);
        }
    }
    roles
}

fn imported_role(path: &UsePath, names: &KnownNames) -> Role {
    let written = path.names(path.segments.len());
    let Some(name) = written.last() else {
        return Role::of(Tok::Namespace);
    };
    if let Some(known) = names.role(name) {
        return known;
    }
    match Spelling::of(name) {
        Spelling::Type | Spelling::Letter => Role::of(Tok::Class),
        Spelling::Constant => Role::CONSTANT,
        Spelling::Value if stdlib::is_module(&written) => Role::of(Tok::Namespace),
        // The program holds every function of the project, so a name it does not
        // know is the module itself.
        Spelling::Value if !names.is_empty() && !stdlib::is_rooted(&written) => {
            Role::of(Tok::Namespace)
        }
        Spelling::Value => Role::of(Tok::Function),
    }
}

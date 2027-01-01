//! What a name stands for when the text around it does not say.
//!
//! The place of a name in the text gives its role nearly everywhere. Two things are
//! written somewhere else: which kind of type a name declared in another file is,
//! and whether a bare lower-case name is a constant or a function. Those are read
//! off the analysed program, by name; a program that is not analysed yet leaves the
//! spelling to answer.
//!
//! Entry: the program. Exit: [`KnownNames`], asked one word at a time.

use std::collections::{HashMap, HashSet};

use axle_common::limits;
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::program::HirProgram;

use axle_lexer::token::primitive_ty;

use super::legend::Tok;
use super::role::Role;
use crate::navigation::type_refs;

/// Primitive spellings that name no vector lane.
const NON_LANE_PRIMITIVES: [&str; 3] = [
    primitive_ty::BOOLEAN,
    primitive_ty::CHAR,
    primitive_ty::STRING,
];

/// The names a program declares at its top level, by bare spelling.
#[derive(Debug, Default)]
pub(crate) struct KnownNames {
    types: HashMap<String, Tok>,
    functions: HashSet<String>,
    constants: HashSet<String>,
}

impl KnownNames {
    /// The names of `program`, every module of it included.
    pub(crate) fn of(program: &HirProgram) -> Self {
        let mut types = HashMap::new();
        for (id, def) in &program.types {
            if let Some(name) = type_refs::type_short_name(program, *id) {
                types.entry(name).or_insert_with(|| Tok::of_type_def(def));
            }
        }
        let free = program.functions.iter();
        let functions = free
            .filter(|function| matches!(function.kind, HirFunctionKind::Free))
            .map(|function| type_refs::bare_name(&function.name).to_string())
            .collect();
        let constants = program
            .globals
            .iter()
            .map(|global| type_refs::bare_name(&global.name).to_string())
            .collect();
        Self {
            types,
            functions,
            constants,
        }
    }

    /// The kind of the type `word` names, `None` when it names none known.
    pub(super) fn type_kind(&self, word: &str) -> Option<Tok> {
        match self.types.get(word) {
            Some(kind) => Some(*kind),
            None => is_simd_sugar(word).then_some(Tok::BuiltinType),
        }
    }

    /// The role of `word` as far as the program knows it.
    pub(super) fn role(&self, word: &str) -> Option<Role> {
        match self.type_kind(word) {
            Some(kind) => Some(Role::of(kind)),
            None if self.constants.contains(word) => Some(Role::CONSTANT),
            None if self.functions.contains(word) => Some(Role::of(Tok::Function)),
            None => None,
        }
    }

    /// Whether a program was read at all.
    pub(super) fn is_empty(&self) -> bool {
        self.types.is_empty() && self.functions.is_empty() && self.constants.is_empty()
    }
}

/// What the spelling of a name says it is: the surface writes types in PascalCase,
/// constants in CONSTANT_CASE, and everything else from a lower-case letter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Spelling {
    Type,
    Constant,
    /// One capital alone, as a generic parameter is usually written.
    Letter,
    Value,
}

impl Spelling {
    pub(super) fn of(word: &str) -> Self {
        let is_capital = word.starts_with(|c: char| c.is_uppercase());
        let has_lower = word.contains(|c: char| c.is_lowercase());
        match (is_capital, has_lower, word.len()) {
            (true, true, _) => Spelling::Type,
            (true, false, 1) => Spelling::Letter,
            (true, false, _) => Spelling::Constant,
            (false, _, _) => Spelling::Value,
        }
    }
}

/// `true` for `<scalar>x<lanes>` spelling a SIMD vector type — the shape the
/// parser decodes in type position, with the lane counts it accepts
/// ([`limits::SIMD_SURFACE_LANE_COUNTS`]), so a typo like `i32x5` stays an
/// ordinary name.
fn is_simd_sugar(word: &str) -> bool {
    let Some((lane, lanes)) = word.split_once('x') else {
        return false;
    };
    let is_scalar = primitive_ty::ALL.contains(&lane) && !NON_LANE_PRIMITIVES.contains(&lane);
    let has_valid_width = lanes
        .parse::<u32>()
        .is_ok_and(|n| limits::SIMD_SURFACE_LANE_COUNTS.contains(&n));
    is_scalar && has_valid_width
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_simd_sugar_accepts_the_parser_shapes() {
        assert!(is_simd_sugar("i32x4"));
        assert!(is_simd_sugar("f64x2"));
        assert!(is_simd_sugar("u8x64"));
    }

    #[test]
    fn test_simd_sugar_rejects_what_the_parser_refuses() {
        assert!(!is_simd_sugar("i32x5"), "5 lanes is a typo, not a vector");
        assert!(!is_simd_sugar("i32x"));
        assert!(!is_simd_sugar("boolx4"), "bool has no lane");
        assert!(!is_simd_sugar("stringx4"));
        assert!(!is_simd_sugar("Vecx4"));
        assert!(!is_simd_sugar("index"));
    }

    #[test]
    fn test_role_of_each_kind_of_name() {
        let names = KnownNames {
            types: HashMap::from([("Shape".to_string(), Tok::Interface)]),
            functions: HashSet::from(["area".to_string()]),
            constants: HashSet::from(["tau".to_string()]),
        };
        assert_eq!(names.role("Shape"), Some(Role::of(Tok::Interface)));
        assert_eq!(names.role("i32x4"), Some(Role::of(Tok::BuiltinType)));
        assert_eq!(names.role("tau"), Some(Role::CONSTANT));
        assert_eq!(names.role("area"), Some(Role::of(Tok::Function)));
        assert_eq!(names.role("Thing"), None);
    }

    #[test]
    fn test_spelling_reads_the_surface_convention() {
        assert_eq!(Spelling::of("HashMap"), Spelling::Type);
        assert_eq!(Spelling::of("MAX_LEVEL"), Spelling::Constant);
        assert_eq!(Spelling::of("T"), Spelling::Letter);
        assert_eq!(Spelling::of("absI"), Spelling::Value);
        assert_eq!(Spelling::of("_"), Spelling::Value);
    }
}

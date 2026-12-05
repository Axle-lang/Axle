//! The HIR dump read through the whole front end: every rendering arm is
//! exercised by a real lowering, which hand-built nodes cannot vouch for.

/// The dump of programs that reach it through the whole front end: one source
/// carrying a class, an enum, a tuple, a safe-field read and a payload
/// construction, so each rendering arm is exercised by a real lowering.
#[cfg(test)]
mod source_dump_tests {
    use crate::tests::{analyze_code, analyze_code_recovering};
    use axle_hir::pretty::pretty_hir;

    const MIXED_PROGRAM: &str = "class Wrap {\n\
        pub a : i32;\n\
        constructor() { self.a = 1; }\n\
    }\n\
    enum E { Q, K(i64) }\n\
    fn main() : i32 {\n\
        let w : Wrap | null = null;\n\
        let v : i32 | null = w?.a;\n\
        let e : E = E::K(11);\n\
        let t : (i32, bool) = (1, true);\n\
        return 0;\n\
    }\n";

    /// A program that refuses an undefined name recovers with an error node in
    /// place of the expression, which the dump must print rather than skip.
    const RECOVERING_PROGRAM: &str =
        "fn main() : i32 { let x : i32 = undefinedThing + 5; return 0; }";

    #[test]
    fn test_pretty_hir_same_program_dumps_identically_twice() {
        let first = pretty_hir(&analyze_code(MIXED_PROGRAM).expect("the fixture must be accepted"));
        let second =
            pretty_hir(&analyze_code(MIXED_PROGRAM).expect("the fixture must be accepted"));
        assert_eq!(first, second, "the dump must not depend on the run");
    }

    #[test]
    fn test_pretty_hir_names_the_class_and_the_enum_declarations() {
        let out = pretty_hir(&analyze_code(MIXED_PROGRAM).expect("the fixture must be accepted"));
        assert!(out.contains("Class { name: \"Wrap\""), "{out}");
        assert!(
            out.contains("Enum { name: \"E\", variants: [Q, K] }"),
            "{out}"
        );
    }

    /// A safe-field read renders its `?.` separator, which tells it apart from
    /// the plain `.` read the same field would otherwise print as.
    #[test]
    fn test_pretty_hir_renders_a_safe_field_read_with_its_separator() {
        let out = pretty_hir(&analyze_code(MIXED_PROGRAM).expect("the fixture must be accepted"));
        assert!(out.contains("?.field#"), "{out}");
    }

    #[test]
    fn test_pretty_hir_renders_an_enum_payload_by_variant_index() {
        let out = pretty_hir(&analyze_code(MIXED_PROGRAM).expect("the fixture must be accepted"));
        assert!(out.contains("#1(11)"), "{out}");
    }

    #[test]
    fn test_pretty_hir_renders_a_tuple_literal_in_position() {
        let out = pretty_hir(&analyze_code(MIXED_PROGRAM).expect("the fixture must be accepted"));
        assert!(out.contains("(1, true)"), "{out}");
    }

    #[test]
    fn test_pretty_hir_prints_the_error_node_of_a_recovered_program() {
        let (program, errors) = analyze_code_recovering(RECOVERING_PROGRAM);
        assert!(!errors.is_empty(), "the undefined name must be refused");
        let out = pretty_hir(&program);
        assert!(out.contains("<error>"), "{out}");
    }
}

#[cfg(test)]
mod decision_dump_tests {
    use crate::tests::analyze_code;
    use axle_hir::pretty::{pretty_hir, pretty_hir_with, DumpDetail};

    /// The annotated dump states the decision **and** who proved it, where the
    /// field carries provenance. `parent` is bounded by the quotient rule, so
    /// its narrowing cast earns a witness from `relational`.
    #[test]
    fn test_with_decisions_shows_the_value_and_its_provenance() {
        let src = "fn sift(a : i64[], n : i32) : i64 {\n\
                   \x20   var p : i32 = (n - 1) / 2;\n\
                   \x20   return a[p];\n\
                   }";
        let hir = analyze_code(src).expect("the fixture compiles");
        let annotated = pretty_hir_with(&hir, DumpDetail::WithDecisions);
        assert!(
            annotated.contains("// check="),
            "an indexed read must state its bounds-check verdict:\n{annotated}"
        );
        assert!(
            annotated.contains("// len="),
            "…and where its element count comes from:\n{annotated}"
        );
    }

    /// The default is byte-identical to what it always was — the property the
    /// `--emit=hir` guards and the async-lowering tests rest on.
    #[test]
    fn test_default_dump_is_unchanged_by_the_annotated_mode() {
        let src = "fn f(a : i64[]) : i64 { return a[0]; }";
        let hir = analyze_code(src).expect("the fixture compiles");
        assert_eq!(
            pretty_hir(&hir),
            pretty_hir_with(&hir, DumpDetail::CodeOnly)
        );
        assert!(!pretty_hir(&hir).contains("// check="));
    }
}

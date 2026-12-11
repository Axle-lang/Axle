//! What a declaration says must survive a format, compared on the tree.
//!
//! `preserves_the_program.rs` counts three tokens; this file compares what the
//! parser *understood* — every type, bound, annotation argument, modifier and
//! block a declaration carries — before and after, so a lowering that prints
//! something reparsable but different (a bound list read as two parameters, a
//! function type that swallows the suffix after it, a `var` turned into a
//! `const`) is reported as the change it is.
//!
//! Per construct: one input per defect, asserted on the printed text and, where
//! the text could agree while the meaning does not, on the reparsed tree. Over
//! the corpus: the fingerprint of every declaration is equal across a format.

use std::path::{Path, PathBuf};

use axle_ast::declaration::{ClassMember, Declaration, DeclarationKind, FunctionDecl, StructField};
use axle_ast::declaration::{UseItem, UseTree};
use axle_ast::program::Program;
use axle_ast::types::AxleType;
use axle_fmt::{format_source, FmtConfig};

fn fmt(src: &str) -> String {
    format_source(src, &FmtConfig::default()).expect("source should format")
}

/// Format `src`, require the exact `expected` text, and require that formatting
/// it again changes nothing.
fn assert_formats(src: &str, expected: &str) {
    let once = fmt(src);
    assert_eq!(once, expected, "first format");
    assert_eq!(fmt(&once), once, "formatting must be idempotent");
}

fn parse(src: &str) -> Program {
    axle_parser::parse(axle_lexer::tokenize(src).expect("lex")).expect("parse")
}

/// The parameter types of the first function in `src`.
fn first_function_param_types(src: &str) -> Vec<AxleType> {
    let program = parse(src);
    let Some(Declaration {
        kind: DeclarationKind::Function(f),
        ..
    }) = program.declarations.first()
    else {
        panic!("the source starts with a function");
    };
    f.params.iter().map(|p| p.param_type.clone()).collect()
}

#[test]
fn test_field_annotation_keeps_its_named_argument() {
    let out = fmt("class C {\n    @x(field = \"v\")\n    f : i32;\n}\n");
    assert!(
        out.contains("@x(field=\"v\")"),
        "the argument was dropped\n{out}"
    );
    assert_eq!(fmt(&out), out, "idempotent");
}

#[test]
fn test_field_annotation_keeps_its_positional_argument() {
    let out = fmt("class C {\n    @size(8)\n    f : i32;\n}\n");
    assert!(out.contains("@size(8)"), "the argument was dropped\n{out}");
}

#[test]
fn test_struct_field_annotation_keeps_its_argument() {
    let out = fmt("struct S {\n    @size(8)\n    f : i32;\n}\n");
    assert!(out.contains("@size(8)"), "the argument was dropped\n{out}");
}

#[test]
fn test_generic_bounds_stay_joined_by_plus() {
    assert_formats(
        "fn f<T : A + B, U : C>(x : T) : T {\n    return x;\n}\n",
        "fn f<T : A + B, U : C>(x : T) : T {\n    return x;\n}\n",
    );
}

#[test]
fn test_generic_bound_keeps_its_type_arguments() {
    assert_formats(
        "fn f<T : Iterable<i32>>(x : T) : T {\n    return x;\n}\n",
        "fn f<T : Iterable<i32>>(x : T) : T {\n    return x;\n}\n",
    );
}

#[test]
fn test_when_bound_keeps_its_type_arguments() {
    let src = concat!(
        "class Box<T> {\n",
        "    item : T;\n",
        "    when T : Iterable<i32> + Ord {\n",
        "        fn show(self) : void {\n",
        "            return;\n",
        "        }\n",
        "    }\n",
        "}\n"
    );
    let out = fmt(src);
    assert!(
        out.contains("when T : Iterable<i32> + Ord {"),
        "the bound list changed\n{out}"
    );
}

#[test]
fn test_file_scope_var_stays_var() {
    // Sema refuses a file-scope `var` by name; printing it as `const` would turn
    // the refused program into an accepted one.
    assert_formats("var LIMIT : i32 = 1;\n", "var LIMIT : i32 = 1;\n");
}

#[test]
fn test_file_scope_const_stays_const() {
    assert_formats("const LIMIT : i32 = 1;\n", "const LIMIT : i32 = 1;\n");
}

#[test]
fn test_nullable_and_array_of_function_type_keep_their_parentheses() {
    let src = concat!(
        "fn f(cb : ((i32) => i32) | null, cbs : ((i32) => i32)[]) : void {\n",
        "    return;\n",
        "}\n"
    );
    assert_formats(src, src);
    assert_eq!(
        first_function_param_types(&fmt(src)),
        first_function_param_types(src),
        "the parameter types must reparse to the same tree"
    );
}

#[test]
fn test_function_type_returning_nullable_is_not_wrapped() {
    let src = concat!(
        "fn g(cb : (i32) => i32 | null) : void {\n",
        "    return;\n",
        "}\n"
    );
    assert_formats(src, src);
}

#[test]
fn test_empty_extern_block_is_not_deleted() {
    assert_formats(
        "extern \"C\" from \"m\" {}\n",
        "extern \"C\" from \"m\" {}\n",
    );
}

#[test]
fn test_empty_extern_block_keeps_its_place_between_declarations() {
    let src = concat!(
        "fn a() : i32 {\n",
        "    return 0;\n",
        "}\n",
        "\n",
        "extern \"C\" from \"m\" {}\n",
        "\n",
        "fn b() : i32 {\n",
        "    return 1;\n",
        "}\n"
    );
    assert_formats(src, src);
}

#[test]
fn test_empty_extern_block_keeps_its_annotation() {
    let out = fmt("@target(os = windows)\nextern \"C\" from \"m\" {}\n");
    assert!(
        out.contains("@target("),
        "the annotation was dropped\n{out}"
    );
    assert!(
        out.contains("extern \"C\" from \"m\" {}"),
        "the block was dropped\n{out}"
    );
}

#[test]
fn test_adjacent_extern_blocks_over_one_library_stay_two_blocks() {
    let src = concat!(
        "extern \"C\" from \"k\" {\n",
        "    fn a() : i32;\n",
        "}\n",
        "extern \"C\" from \"k\" {\n",
        "    fn b() : i32;\n",
        "}\n"
    );
    assert_formats(src, src);
}

#[test]
fn test_extern_block_members_do_not_repeat_the_marker() {
    let out = fmt("extern \"C\" from \"k\" {\n    fn a() : i32;\n}\n");
    assert!(
        !out.contains("extern \"C\" fn"),
        "a member repeated the block's marker\n{out}"
    );
}

#[test]
fn test_extern_block_keeps_a_comment_written_after_its_last_member() {
    let src = concat!(
        "extern \"C\" from \"k\" {\n",
        "    fn a() : i32;\n",
        "    // tail\n",
        "}\n"
    );
    assert_formats(src, src);
}

#[test]
fn test_extern_block_over_a_library_named_like_the_keyword_keeps_its_head() {
    let src = concat!(
        "extern \"C\" from \"libexterns\" {\n",
        "    fn f() : i32;\n",
        "}\n"
    );
    assert_formats(src, src);
}

/// One line per fact a declaration carries, with no span in it: two sources
/// that mean the same thing fingerprint the same.
fn fingerprint(program: &Program) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut uses: Vec<String> = Vec::new();
    for decl in &program.declarations {
        match &decl.kind {
            DeclarationKind::Use(u) => {
                let prefix: String = u.path.iter().map(|s| format!("{}::", s.name)).collect();
                use_paths(&prefix, &u.tree, &mut uses);
                lines.push(format!("use vis={:?}", decl.visibility));
            }
            _ => lines.push(declaration_line(decl)),
        }
    }
    for block in &program.empty_extern_blocks {
        lines.push(format!(
            "empty extern {:?} {} anns={}",
            block.abi,
            block.lib,
            block.annotations.len()
        ));
    }
    // The use sort reorders imports within a run, so they compare as a set.
    uses.sort();
    lines.extend(uses);
    lines
}

/// The full path of every name a `use` brings in.
fn use_paths(prefix: &str, tree: &UseTree, out: &mut Vec<String>) {
    match tree {
        UseTree::Leaf { name, alias, .. } => out.push(format!("{prefix}{name} as {alias:?}")),
        UseTree::Group(items) => {
            for item in items {
                match item {
                    UseItem::Leaf { name, alias, .. } => {
                        out.push(format!("{prefix}{name} as {alias:?}"));
                    }
                    UseItem::Nested { segment, tree } => {
                        use_paths(&format!("{prefix}{}::", segment.name), tree, out);
                    }
                }
            }
        }
    }
}

fn declaration_line(decl: &Declaration) -> String {
    let annotations: Vec<(&str, usize)> = decl
        .annotations
        .iter()
        .map(|a| (a.name.as_str(), a.args.len()))
        .collect();
    let body = match &decl.kind {
        DeclarationKind::Function(f) => function_line(f),
        DeclarationKind::Variable(v) => format!(
            "var {} {:?} {:?} init={}",
            v.name,
            v.mutability,
            v.var_type,
            v.initializer.is_some()
        ),
        DeclarationKind::Struct(s) => format!(
            "struct {} {:?} {:?} {:?} fields=[{}] methods=[{}]",
            s.name,
            s.generic_params
                .iter()
                .map(|g| (&g.name, &g.constraints, &g.constraint_args))
                .collect::<Vec<_>>(),
            s.implements,
            s.extern_abi,
            s.fields
                .iter()
                .map(field_line)
                .collect::<Vec<_>>()
                .join("; "),
            s.methods
                .iter()
                .map(function_line)
                .collect::<Vec<_>>()
                .join("; "),
        ),
        DeclarationKind::Class(c) => format!(
            "class {} {:?} {:?} {:?} {:?} members=[{}] when=[{}]",
            c.name,
            c.generic_params
                .iter()
                .map(|g| (&g.name, &g.constraints, &g.constraint_args))
                .collect::<Vec<_>>(),
            c.base_class,
            c.traits,
            c.extern_abi,
            c.members
                .iter()
                .map(member_line)
                .collect::<Vec<_>>()
                .join("; "),
            c.when_blocks
                .iter()
                .map(|w| format!(
                    "{} {:?} {:?} [{}]",
                    w.type_param,
                    w.bounds,
                    w.bound_args,
                    w.methods
                        .iter()
                        .map(function_line)
                        .collect::<Vec<_>>()
                        .join("; ")
                ))
                .collect::<Vec<_>>()
                .join("; "),
        ),
        DeclarationKind::Exception(e) => format!(
            "exception {} {:?} {:?} members=[{}]",
            e.name,
            e.base,
            e.traits,
            e.members
                .iter()
                .map(member_line)
                .collect::<Vec<_>>()
                .join("; "),
        ),
        DeclarationKind::Enum(e) => format!(
            "enum {} {:?} {:?} variants=[{}] methods=[{}]",
            e.name,
            e.backing,
            e.implements,
            e.variants
                .iter()
                .map(|v| format!("{} {:?} d={}", v.name, v.fields, v.discriminant.is_some()))
                .collect::<Vec<_>>()
                .join("; "),
            e.written_methods()
                .map(function_line)
                .collect::<Vec<_>>()
                .join("; "),
        ),
        DeclarationKind::TypeAlias(t) => format!("type {} {:?}", t.name, t.target),
        DeclarationKind::Trait(t) => format!("trait {}", t.name),
        DeclarationKind::Impl(_) => "impl".to_string(),
        DeclarationKind::Use(_) => "use".to_string(),
    };
    format!("{:?} {:?} {body}", decl.visibility, annotations)
}

fn function_line(f: &FunctionDecl) -> String {
    let params: Vec<String> = f
        .params
        .iter()
        .map(|p| {
            format!(
                "{}:{:?}:{:?}:{}",
                p.name, p.param_type, p.ownership, p.noalias
            )
        })
        .collect();
    let generics: Vec<_> = f
        .generic_params
        .iter()
        .map(|g| (&g.name, &g.constraints, &g.constraint_args))
        .collect();
    let annotations: Vec<(&str, usize)> = f
        .annotations
        .iter()
        .map(|a| (a.name.as_str(), a.args.len()))
        .collect();
    format!(
        "fn {} vis={:?} static={} async={} link={:?} from={:?} generics={generics:?} \
         params=[{}] ret={:?} written={} throws={:?} anns={annotations:?}",
        f.name,
        f.visibility,
        f.is_static,
        f.is_async,
        f.extern_link,
        f.extern_from.as_ref().map(|origin| &origin.lib),
        params.join(","),
        f.return_type,
        f.return_clause_written,
        f.throws,
    )
}

fn field_line(f: &StructField) -> String {
    let annotations: Vec<(&str, usize)> = f
        .annotations
        .iter()
        .map(|a| (a.name.as_str(), a.args.len()))
        .collect();
    format!(
        "{} {:?} vis={:?} {:?} static={} readonly={} default={} anns={annotations:?}",
        f.name,
        f.field_type,
        f.visibility,
        f.mutability,
        f.is_static,
        f.is_readonly,
        f.default.is_some(),
    )
}

fn member_line(m: &ClassMember) -> String {
    match m {
        ClassMember::Field(f) => field_line(f),
        ClassMember::Method(f) => function_line(f),
        ClassMember::Constructor(c) => format!("constructor {:?} {:?}", c.params.len(), c.throws),
        ClassMember::Destructor(_) => "drop".to_string(),
    }
}

/// Every `.axle` file under `dir`.
fn axle_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            axle_files(&p, out);
        } else if p.extension().and_then(|s| s.to_str()) == Some("axle") {
            out.push(p);
        }
    }
}

/// The repository root, from this crate's manifest directory.
fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("the crate sits three levels under the repository root")
        .to_path_buf()
}

#[test]
fn test_repo_corpus_keeps_every_declaration_fact_across_a_format() {
    let root = repo_root();
    let mut files = Vec::new();
    axle_files(&root.join("tests/samples/compile_pass"), &mut files);
    axle_files(&root.join("examples"), &mut files);
    axle_files(&root.join("crates/5-stdlib"), &mut files);
    assert!(
        files.len() > 100,
        "the corpus is the assertion: {} files found under {}",
        files.len(),
        root.display()
    );

    let cfg = FmtConfig::default();
    let mut changed: Vec<String> = Vec::new();
    for path in &files {
        let Ok(src) = std::fs::read_to_string(path) else {
            continue;
        };
        // A file the front end rejects is not this test's business: the
        // formatter declines it, and declining is the documented answer.
        let Ok(out) = format_source(&src, &cfg) else {
            continue;
        };
        let before = fingerprint(&parse(&src));
        let after = fingerprint(&parse(&out));
        if before == after {
            continue;
        }
        let first_difference = before
            .iter()
            .zip(&after)
            .find(|(b, a)| b != a)
            .map(|(b, a)| format!("\n  before: {b}\n  after:  {a}"))
            .unwrap_or_else(|| format!("\n  {} lines became {}", before.len(), after.len()));
        changed.push(format!("{}{first_difference}", path.display()));
    }
    assert!(
        changed.is_empty(),
        "formatting changed what these files declare:\n{}",
        changed.join("\n")
    );
}

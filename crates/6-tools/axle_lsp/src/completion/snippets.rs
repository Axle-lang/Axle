//! Snippet completions, served by the LSP in bare (expression /
//! top-level) context only.
//!
//! These were a VS Code-native `snippets/*.json` contribution, but a
//! native snippet shows in *every* completion position — including after
//! `.` / `::`, where only members make sense. Serving them through the
//! server instead makes them context-aware: [`super::scope::bare_items`]
//! is the sole caller, so they never pollute member / scoped / type
//! positions. Bodies use the LSP snippet grammar (`${1:…}` tabstops,
//! identical to the VS Code one).

use tower_lsp::lsp_types::{CompletionItem, CompletionItemKind, InsertTextFormat};

use super::{ranked, CompletionRank};

/// `(prefix, body, description)` — one row per snippet.
const SNIPPETS: &[(&str, &str, &str)] = &[
    (
        "main",
        "fn main() : i32 {\n\t$0\n\treturn 0;\n}",
        "Entry-point function returning i32.",
    ),
    (
        "mainv",
        "fn main() : void {\n\t$0\n}",
        "Entry-point function returning void.",
    ),
    (
        "fn",
        "fn ${1:name}(${2:args}) : ${3:void} {\n\t$0\n}",
        "Free function.",
    ),
    (
        "fnt",
        "fn ${1:name}(${2:args}) : ${3:void} ! ${4:Exception} {\n\t$0\n}",
        "Free function with an error set (`! E`).",
    ),
    (
        "class",
        "class ${1:Name} {\n\t${2:field} : ${3:i32},\n\n\tconstructor(${4:args}) {\n\t\tself.${2:field} = ${5:value};\n\t}\n\n\t$0\n}",
        "Class with one field + constructor.",
    ),
    (
        "trait",
        "trait ${1:Name} {\n\tfn ${2:method}(self${3:, args}) : ${4:void};$0\n}",
        "Trait declaration (capability contract).",
    ),
    (
        "method",
        "fn ${1:name}(${2:args}) : ${3:void} {\n\t$0\n}",
        "Method body (inside a class).",
    ),
    ("let", "let ${1:name} : ${2:i32} = ${3:0};$0", "Binding never reassigned."),
    ("var", "var ${1:name} : ${2:i32} = ${3:0};$0", "Binding the body reassigns."),
    (
        "const",
        "const ${1:NAME} : ${2:i32} = ${3:0};$0",
        "File-scope constant.",
    ),
    ("if", "if (${1:cond}) {\n\t$0\n}", "If statement."),
    (
        "ife",
        "if (${1:cond}) {\n\t$2\n} else {\n\t$0\n}",
        "If / else.",
    ),
    ("while", "while (${1:cond}) {\n\t$0\n}", "While loop."),
    (
        "for",
        "for (${1:i} of ${2:0}..${3:n}) {\n\t$0\n}",
        "Range for-loop (exclusive upper bound).",
    ),
    (
        "match",
        "match ${1:value} {\n\t${2:0} => ${3:result},\n\t_ => ${4:default},\n}$0",
        "Match expression.",
    ),
    (
        "matchm",
        "match ${1:value} {\n\t${2:Variant1} => ${3:result1},\n\t${4:Variant2} => ${5:result2},\n\t_ => ${6:default},\n}$0",
        "Match with three explicit arms.",
    ),
    (
        "try",
        "try {\n\t$1\n} catch ${3:e} : ${2:Exception} {\n\t$0\n}",
        "Try / catch.",
    ),
    (
        "throw",
        "throw ${1:Exception}(${2:\"message\"});$0",
        "Throw an exception (no `new`).",
    ),
    (
        "catche",
        "${1:expr} catch ${2:e} {\n\t$0\n}",
        "Inline catch expression.",
    ),
    (
        "defer",
        "defer ${1:cleanup}();$0",
        "Schedule cleanup at the end of the block.",
    ),
    (
        "spawn",
        "let ${1:future} : Future<${2:i32}> = spawn ${3:work}(${4:args});\nlet ${5:result} : ${2:i32} = await ${1:future};$0",
        "Spawn a future + await its result.",
    ),
    (
        "awaitall",
        "let ${1:results} : ${2:i32}[] = await Future::all(${3:futures});$0",
        "Join a `Future<T>[]` into one storable `Future<T[]>`, awaited now.",
    ),
    (
        "spread",
        "let ${1:merged} : ${2:i32}[] = [ ...${3:a}, ...${4:b} ];$0",
        "Concatenate two arrays via a spread literal.",
    ),
    (
        "sync",
        "synchronized (${1:lock}) {\n\t$0\n}",
        "Synchronized block.",
    ),
    (
        "share",
        "let ${1:name} : Shared<${2:T}> = share new ${2:T}(${3:args});$0",
        "Refcounted allocation.",
    ),
    (
        "use",
        "use std::${1:collections::ArrayList};$0",
        "Import a stdlib symbol.",
    ),
    (
        "println",
        "Console::println(${1:value});$0",
        "Print a line to stdout.",
    ),
    (
        "vfor",
        "@vectorize\nfor (${1:i} of ${2:0}..${3:n}) {\n\t$0\n}",
        "Hint LLVM to vectorise the loop.",
    ),
    (
        "ufor",
        "@unroll(${1:4})\nfor (${2:i} of ${3:0}..${4:n}) {\n\t$0\n}",
        "Pin the unroll factor.",
    ),
    (
        "extern",
        "extern \"C\" fn ${1:symbol}(${2:args}) : ${3:void};$0",
        "Import a C-ABI function under its own symbol name.",
    ),
    (
        "externas",
        "@link(symbol = \"${1:c_symbol}\")\nextern \"C\" fn ${2:axle_name}(${3:args}) : ${4:void};$0",
        "Import a C-ABI function under a different Axle name.",
    ),
    (
        "struct",
        "struct ${1:Name} {\n\t${2:field} : ${3:i32},$0\n}",
        "Struct declaration.",
    ),
    (
        "slit",
        "${1:Type} { ${2:field}: ${3:value} }$0",
        "Struct literal.",
    ),
    (
        "gfn",
        "fn ${1:name}<${2:T}>(${3:args}) : ${4:T} {\n\t$0\n}",
        "Generic free function.",
    ),
    (
        "gclass",
        "class ${1:Name}<${2:T}> {\n\t${3:value} : ${2:T},\n\n\tconstructor(${4:v} : ${2:T}) {\n\t\tself.${3:value} = ${4:v};\n\t}\n\n\t$0\n}",
        "Generic class with one field + constructor.",
    ),
    (
        "doc",
        "/** ${1:Brief.}\n *\n * @param ${2:name} ${3:description}\n * @return ${4:description}\n */$0",
        "Doc-comment skeleton.",
    ),
    (
        "enum",
        "enum ${1:Name} {\n\t${2:Alpha},\n\t${3:Beta},\n\t${4:Gamma},$0\n}",
        "Enum with three variants.",
    ),
];

/// Snippets that write a declaration. Inside a function body no declaration
/// may start, so they are left out there.
const DECLARATION_SNIPPETS: [&str; 14] = [
    "main", "mainv", "fn", "fnt", "class", "trait", "method", "use", "extern", "externas",
    "struct", "gfn", "gclass", "enum",
];

/// Snippet completion items for bare context; `inside_body` hides the ones
/// that write a declaration.
pub(super) fn items(inside_body: bool) -> Vec<CompletionItem> {
    SNIPPETS
        .iter()
        .filter(|(prefix, _, _)| !(inside_body && DECLARATION_SNIPPETS.contains(prefix)))
        .map(|(prefix, body, detail)| {
            ranked(
                CompletionItem {
                    label: (*prefix).into(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some((*detail).into()),
                    insert_text: Some((*body).into()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    ..Default::default()
                },
                CompletionRank::Snippet,
            )
        })
        .collect()
}

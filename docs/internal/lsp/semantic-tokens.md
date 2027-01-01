# LSP — semantic tokens

**What it is.** The colour of every word, sent to the editor. **Why it matters.** One thing has one colour wherever it is written, and the colours are there before the first analysis. **How to use it.** Read the three rules, then the order of the questions asked of a name.

The role of a word is read off the **place** it stands in. The program is asked only what the text cannot say.

```text
 text ──► tokens ──► painter ──► encode ──► 5-tuples (deltaLine, deltaStart, length, type, modifiers)
   (session/code_tokens.rs)  ▲     (encode.rs)
                             │
              known names ───┘   which kind of type a name of another file is,
              (names.rs)         which bare name is a constant
                             ▲
                    the last program analysed, none at first
```

Three properties follow, and a change must keep them:

| Property | Held by |
|---|---|
| Two tokens never overlap, and none covers more than one word | one pass over the tokens, one role per token (`painter.rs`) |
| A name has one colour at its declaration, its reads, its writes and its labels | the same function answers for all of them (`name_role.rs`) |
| The colours do not wait for an analysis, and do not blink during one | nothing is looked up by byte offset in the program |

## Legend (21 token types, ordered)

The order is `Tok::ALL` in `legend.rs`; a `tok_all_in_discriminant_order` test enforces `ALL[i] as u32 == i`. Indices 0 to 14 are the original legend and never move. Indices 15 to 20 were appended.

| Index | Id | Kind | Paints |
|---:|---|---|---|
| 0 | `variable` | standard | a local, a captured value; with `readonly`, a `const` |
| 1 | `parameter` | standard | a parameter, of a function or of a lambda |
| 2 | `function` | standard | a function outside any type, declared or called |
| 3 | `method` | standard | a function of a type or a trait, declared or called |
| 4 | `property` | standard | a field: declared, read, assigned, or named in a struct literal |
| 5 | `type` | standard | a type `alias` |
| 6 | `string` | standard | a string or a character literal; the code of a `${…}` has its own tokens |
| 7 | `number` | standard | a number literal |
| 8 | `keyword` | standard | every reserved word that has no type of its own below, and the words that are keywords in their place only (`impl`, `extends`, `copy`, …) |
| 9 | `class` | standard | a `class` or an `exception`, its constructor included; a capitalised name nothing else settles |
| 10 | `interface` | standard | a `trait` |
| 11 | `enum` | standard | an `enum` |
| 12 | `enumMember` | standard | a variant, declared, built or matched |
| 13 | `namespace` | standard | a word of a path followed by `::` that names no type |
| 14 | `typeParameter` | standard | a generic parameter, declared or used |
| 15 | `struct` | standard | a `struct` |
| 16 | `decorator` | standard | an annotation, `@` included, and the words of its arguments |
| 17 | `builtinType` | custom | a primitive type, `void` included, and a SIMD spelling (`i32x4`) |
| 18 | `selfKeyword` | custom | `self`, in the signature and in the body |
| 19 | `boolean` | custom | `true`, `false` |
| 20 | `nullLiteral` | custom | `null` |

A custom id is one no standard list carries. The client maps it to a scope; a client that does not know it paints nothing, so the TextMate grammar stays the floor. See [`vscode-extension.md`](vscode-extension.md).

## Modifiers (11, ordered by bit)

`Mod::ALL` in `legend.rs` (bit `i` = `1 << i`), advertised so a client can resolve each token's `token_modifiers_bitset`. Bits 0 to 5 are the original legend and never move. Bits 6 to 10 were appended.

| Bit | Id | Kind | Carried by |
|---:|---|---|---|
| 0 | `declaration` | standard | the name that introduces a binding or a type |
| 1 | `definition` | standard | a function with a body; a trait method with a default |
| 2 | `readonly` | standard | a `const`, and what a file declares with `let`, at the declaration and at each read |
| 3 | `static` | standard | a `static fn`, at its declaration |
| 4 | `async` | standard | **Advertised, never emitted**: the bit keeps its position |
| 5 | `abstract` | standard | a trait method with no default, at its declaration |
| 6 | `mutable` | custom | a `var` local or a `mut` parameter, at its declaration and at every use |
| 7 | `defaultLibrary` | standard | **Advertised, never emitted** (see limits) |
| 8 | `controlFlow` | custom | `if else match for while do break continue return try catch finally throw defer await` |
| 9 | `unsafe` | custom | the `unsafe` keyword |
| 10 | `ownership` | custom | `own mut var drop` |

The legend is the public contract between the server and any client. **Re-ordering or removing indices is breaking.** New types and modifiers append to the end. Two tests (`legend_keeps_the_original_types_and_appends_the_new_ones`, `legend_keeps_the_original_modifiers_and_appends_the_new_ones`) pin the whole list, and the `server/capabilities.rs` test pins that the advertised legend carries the custom ids.

## The role of a name

`Painter::name_role` asks from the most certain to the least. The first answer is kept.

| # | Question | Example |
|---:|---|---|
| 1 | Is it after a dot? | `p.level` is a field, `p.fill()` a method |
| 2 | Which word introduces it? | `fn f`, `class A`, `let x`, `const LIMIT` |
| 3 | What does the bracket around it hold? | a parameter list, the body of a type, the fields of a literal, a variant's payload |
| 4 | Does it start a `match` arm? | `Red => …`, `other => …` |
| 5 | Is it in a path? | `shapes::Disc`, `Color::Red`, `i32::MAX` |
| 6 | Is it a keyword in this place? | `impl`, `extends`, `copy x` |
| 7 | Which binding in sight has this name? | a local, a parameter |
| 8 | What does the program declare under it? | `KnownNames` |
| 9 | What does its spelling say? | `PascalCase` a type, `UPPER_CASE` a constant, otherwise a variable, or a function when it is called |

Questions 3 and 7 are answered by `scopes.rs`, which follows the open brackets. Each word announces what the next bracket holds, so the `{` of `class A {` and the one of `if (x) {` are told apart. A closing bracket that matches nothing is ignored, because a file being typed is often broken.

**`use` statements** have their own rules (`imports.rs`): a word followed by `::` is a module, and the last one is what the program knows under that name, or what its spelling says.

**The code of a string** is code. `session/code_tokens.rs` lists the tokens of each `${…}` after the string that holds them, so a name has in a template the colour it has outside. The `${` and the `}` get no token.

## Modifiers do not choose a colour

A modifier says more about a word, for a theme that asks. The two themes of this repository read only the ones that change *what the word is*: `readonly` on a variable, and `unsafe`. A `var` is painted as a `let`. See [`vscode-extension.md`](vscode-extension.md) for the palette.

## Keywords

`keywords.rs` gives the role of each reserved word, and a test feeds it every entry of `KEYWORDS`, so a word added to the lexer alone reddens it.

**SIMD sugar** mirrors the parser's decoder: `<numeric scalar>x<lanes>` with the lane counts of `axle_common::limits::SIMD_SURFACE_LANE_COUNTS`, the table the parser reads too. `i32x5` and `boolx4` stay ordinary names.

## Wire encoding

`encode.rs` walks the text once. The pieces come in the order they start, so the cost is the length of the file however many tokens it has.

- Columns and lengths count UTF-16 code units, never bytes.
- A string over several lines is cut at each line, because one token cannot span two.
- A `range` request paints the same file and keeps the lines of the window, so the two requests never disagree.

## Status

Implemented for the legend above, over the whole file and over a range. Tests: `crates/6-tools/axle_lsp/tests/semantic_tokens_roles.rs` and `semantic_tokens_lexical.rs`.

## See also

- [`vscode-extension.md`](vscode-extension.md): the palette, and the mapping of these ids to scopes.
- [`jetbrains-extension.md`](jetbrains-extension.md): the same palette in the JetBrains plugin.
- [`identifier-spans.md`](identifier-spans.md): the spans navigation and hover read.
- `crates/6-tools/axle_lsp/src/semantic_tokens/`: implementation.

## Limits / Uncabled

| Item | State | Evidence |
|---|---|---|
| A type and a value of the same spelling | Resolved by place, then by spelling: a lower-case `type` alias read where no rule settles it is a variable. | `crates/6-tools/axle_lsp/src/semantic_tokens/name_role.rs` |
| The kind of a type declared in another file | Painted as a class until the first analysis tells a trait. In the shipped themes only the italics of a trait change. | `crates/6-tools/axle_lsp/src/semantic_tokens/names.rs` |
| `defaultLibrary` modifier | Unwired: it keeps its bit and is set by no token. | `crates/6-tools/axle_lsp/src/semantic_tokens/legend.rs` |
| Operator tokens | Not sent: the grammar of the editor paints them. | `crates/6-tools/axle_lsp/src/semantic_tokens/painter.rs` |
| `semanticTokens/full/delta` | Not started | `crates/6-tools/axle_lsp/src/server/capabilities.rs` |

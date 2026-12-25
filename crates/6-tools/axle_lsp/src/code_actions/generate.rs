//! Context-driven generative quick fixes — offered from the cursor
//! position, independent of any diagnostic.
//!
//! Three constructs are recognised from the HIR under the cursor:
//!
//! - **Fill function arguments** — on a free-function call carrying fewer
//!   arguments than the callee declares, insert the missing parameter names
//!   as placeholders just inside the closing paren.
//! - **Generate constructor** — on a class header that has fields but no
//!   constructor, insert one, named after the class, that takes and assigns
//!   every field.
//! - **Implement trait methods** — on a class header whose declared
//!   traits require methods the class does not yet define, insert a stub
//!   for each missing method.
//!
//! Each action builds a single insertion `TextEdit`; an edit is offered only
//! when its position and text are recovered in full, so an action never
//! corrupts the source.

use std::collections::HashSet;
use std::iter;

use tower_lsp::lsp_types::{CodeActionOrCommand, CodeActionParams, TextEdit, Url, WorkspaceEdit};

use axle_diagnostics::{SourceId, SourceMap, Span};
use axle_hir_core::ids::TypeId;
use axle_hir_core::naming;

use axle_hir::expr::{HirCallTarget, HirExprKind};
use axle_hir::program::{HirField, HirProgram, HirTypeDef};

use axle_lexer::Token;

use crate::code_actions;
use crate::code_actions::edit::CodeActionBuilder;
use crate::hover::render;
use crate::navigation::goto;
use crate::navigation::identifier_at::IdentifierAt;
use crate::navigation::type_refs;
use crate::session::analysis::Analysis;
use crate::session::conversions;
use crate::session::document::Document;

/// Quick fixes derived from the cursor's HIR context (no diagnostic needed).
pub fn context_actions(doc: &Document, params: &CodeActionParams) -> Vec<CodeActionOrCommand> {
    // These actions recognise a construct from the HIR under the cursor, so
    // they read the current analysis only — a stale last-good HIR would
    // resolve the cursor's offset against a rope it never measured.
    let Some((report, analysis)) = doc.current_analysis() else {
        return Vec::new();
    };
    let Some(offset) = conversions::position_to_offset(&doc.rope, params.range.start) else {
        return Vec::new();
    };
    let uri = &params.text_document.uri;
    let doc_text = doc.rope.to_string();
    let mut out = Vec::new();

    let site = CursorSite {
        analysis,
        source_map: &report.source_map,
        source_id: report.source_id,
        offset,
        uri,
    };
    site.fill_arguments(&mut out);
    site.type_member_actions(&doc_text, &mut out);
    out
}

/// The cursor in the active file, with the analysis it is read against.
struct CursorSite<'a> {
    analysis: &'a Analysis,
    source_map: &'a SourceMap,
    source_id: SourceId,
    offset: u32,
    uri: &'a Url,
}

impl CursorSite<'_> {
    fn insertion(&self) -> Insertion<'_> {
        Insertion {
            source_map: self.source_map,
            fallback_uri: self.uri,
        }
    }

    /// Offer the type-scoped actions (constructor / trait stubs) when the
    /// cursor sits on a class / struct *header* — between the declaration
    /// keyword and its opening brace, in the active file — so a mere `: T`
    /// annotation use doesn't trigger it.
    fn type_member_actions(&self, doc_text: &str, out: &mut Vec<CodeActionOrCommand>) {
        let Ok(word) = IdentifierAt::locate(doc_text, self.source_id, self.offset) else {
            return;
        };
        let hir = &self.analysis.hir;
        let Some(tid) = type_refs::type_by_name(hir, &word.name) else {
            return;
        };
        let Some(decl) = hir.type_def_span(tid) else {
            return;
        };
        // The header guard compares byte offsets, so the declaration must live in
        // the active file (whose coordinates `offset` is keyed to).
        if decl.source() != self.source_id {
            return;
        }
        let Some(body) = ClassBody::recover(self.source_map, decl) else {
            return;
        };
        if self.offset < decl.start() || self.offset > body.header_brace {
            return;
        }
        let target = ClassTarget {
            hir,
            insertion: self.insertion(),
            tid,
            body,
        };
        target.generate_constructor(out);
        target.implement_methods(out);
    }

    /// Insert the missing trailing arguments of a free-function call. Method
    /// and constructor calls are out of scope — their receiver / synthetic
    /// `self` blurs the arg-to-parameter count this relies on.
    fn fill_arguments(&self, out: &mut Vec<CodeActionOrCommand>) {
        let hir = &self.analysis.hir;
        let Some(node) = self
            .analysis
            .span_index
            .smallest_enclosing(self.source_id, self.offset)
        else {
            return;
        };
        let Some((expr, _)) = goto::find_expr_with_fn(hir, node) else {
            return;
        };
        let HirExprKind::Call(call) = &expr.kind else {
            return;
        };
        let Some(fid) = (match call.target {
            HirCallTarget::Function(fid) => Some(fid),
            _ => None,
        }) else {
            return;
        };
        let Some(f) = hir.try_function(fid) else {
            return;
        };
        let names = render::param_names(f);
        let have = call.args.len();
        if names.len() <= have {
            return;
        }
        let insertion = self.insertion();
        let Some(at) = insertion.close_paren_offset(expr.span) else {
            return;
        };
        let lead = if have == 0 { "" } else { ", " };
        let text = format!("{lead}{}", names[have..].join(", "));
        if let Some(edit) = insertion.edit(expr.span.source(), at, text) {
            out.push(action("Fill function arguments", edit));
        }
    }
}

/// Where an insertion lands: the source map that resolves ranges and file
/// URIs, and the document's own URI for a source the map does not name.
struct Insertion<'a> {
    source_map: &'a SourceMap,
    fallback_uri: &'a Url,
}

impl Insertion<'_> {
    /// Build a single-insertion `WorkspaceEdit` at byte offset `at` in
    /// `source`, resolving the edit's file URI from the source map.
    fn edit(&self, source: SourceId, at: u32, text: String) -> Option<WorkspaceEdit> {
        let span = Span::with_source(source, at, at);
        let range = conversions::to_tower_range(self.source_map.span_to_lsp_range(span)?);
        let uri = conversions::uri_for_source(self.source_map, source)
            .unwrap_or_else(|| self.fallback_uri.clone());
        let insertion = TextEdit {
            range,
            new_text: text,
        };
        Some(code_actions::edit::one_file(uri, vec![insertion]))
    }

    /// Byte offset of the call's closing paren — the last `)` token inside the
    /// call's span, the insertion point for trailing arguments.
    fn close_paren_offset(&self, call: Span) -> Option<u32> {
        let file = self.source_map.file(call.source())?;
        let (s, e) = (call.start() as usize, call.end() as usize);
        let slice = file.text.get(s..e)?;
        let toks = axle_lexer::tokenize(slice).ok()?;
        toks.iter()
            .rev()
            .find(|t| matches!(t.token, Token::RParen))
            .map(|t| s as u32 + t.span.start())
    }
}

/// A class / struct whose body receives generated members.
struct ClassTarget<'a> {
    hir: &'a HirProgram,
    insertion: Insertion<'a>,
    tid: TypeId,
    body: ClassBody,
}

impl ClassTarget<'_> {
    /// The declared fields of the type, empty for the field-less shapes.
    fn fields(&self) -> &[HirField] {
        self.hir
            .try_type_def(self.tid)
            .map_or(&[], HirTypeDef::declared_fields)
    }

    /// Insert a constructor initialising every field, when the class has
    /// fields and declares none. A struct has no constructor: it is built by a
    /// literal.
    fn generate_constructor(&self, out: &mut Vec<CodeActionOrCommand>) {
        if self.body.has_ctor {
            return;
        }
        if matches!(
            self.hir.types.get(self.tid.0 as usize),
            Some((_, HirTypeDef::Struct { .. }))
        ) {
            return;
        }
        let hir = self.hir;
        let fields = self.fields();
        if fields.is_empty() {
            return;
        }
        let params = fields
            .iter()
            .map(|f| format!("{} : {}", f.name, render::render_type(hir, &f.ty)))
            .collect::<Vec<_>>()
            .join(", ");
        let assigns = fields
            .iter()
            .map(|f| format!("        self.{} = {};", f.name, f.name))
            .collect::<Vec<_>>()
            .join("\n");
        let name = &self.body.name;
        let text = format!("\n    {name}({params}) {{\n{assigns}\n    }}\n");
        if let Some(edit) = self
            .insertion
            .edit(self.body.source, self.body.insert_at, text)
        {
            out.push(action("Generate constructor", edit));
        }
    }

    /// Insert a stub for every trait method of a trait the class declares
    /// but does not yet define.
    fn implement_methods(&self, out: &mut Vec<CodeActionOrCommand>) {
        let hir = self.hir;
        let Some(HirTypeDef::Class {
            traits, methods, ..
        }) = hir.try_type_def(self.tid)
        else {
            return;
        };
        let existing: HashSet<&str> = methods
            .iter()
            .filter_map(|m| hir.try_function(*m))
            .map(|f| short_name(&f.name))
            .collect();

        let mut stubs = String::new();
        for iface in traits {
            let Some(HirTypeDef::Trait { methods: req, .. }) = hir.try_type_def(*iface) else {
                continue;
            };
            for m in req {
                if existing.contains(m.name.as_str()) {
                    continue;
                }
                // Every trait instance method declares an explicit `self`
                // receiver; the generated stub leads with `self` (read-only — an
                // empty body mutates nothing) followed by the contract's user
                // params (the receiver was already stripped from `m.params`).
                let params = iter::once("self".to_string())
                    .chain(
                        m.params
                            .iter()
                            .filter(|p| p.name != naming::SELF_PARAM_NAME)
                            .map(|p| format!("{} : {}", p.name, render::render_type(hir, &p.ty))),
                    )
                    .collect::<Vec<_>>()
                    .join(", ");
                let ret = render::render_type(hir, &m.return_type);
                stubs.push_str(&format!(
                    "\n    fn {}({params}) : {ret} {{\n    }}\n",
                    m.name
                ));
            }
        }
        if stubs.is_empty() {
            return;
        }
        if let Some(edit) = self
            .insertion
            .edit(self.body.source, self.body.insert_at, stubs)
        {
            out.push(action("Implement trait methods", edit));
        }
    }
}

/// The opening brace of a type body and whether it already holds a
/// constructor, which is named after the type. Recovered by lexing forward from
/// the declaration head and tracking brace depth, so string / char content
/// can't fool the scan.
struct ClassBody {
    /// The declared type's name, which the constructor repeats.
    name: String,
    source: SourceId,
    /// Byte offset of the opening `{` — the upper bound of the header guard.
    header_brace: u32,
    /// Byte offset just past the opening `{` — where members are inserted.
    insert_at: u32,
    has_ctor: bool,
}

impl ClassBody {
    /// The body of the declaration at `decl`, or `None` when its source is
    /// unknown, does not lex, or holds no opening brace.
    fn recover(source_map: &SourceMap, decl: Span) -> Option<Self> {
        let file = source_map.file(decl.source())?;
        let start = decl.start() as usize;
        let slice = file.text.get(start..)?;
        let toks = axle_lexer::tokenize(slice).ok()?;
        let mut depth = 0i32;
        let mut brace: Option<(u32, u32)> = None;
        let mut has_ctor = false;
        let keyword = toks
            .iter()
            .position(|t| matches!(t.token, Token::Class | Token::Exception | Token::Struct))?;
        let name = match &toks.get(keyword + 1)?.token {
            Token::Identifier(name) => name.clone(),
            _ => return None,
        };
        for (index, t) in toks.iter().enumerate() {
            let opens_call = matches!(toks.get(index + 1).map(|n| &n.token), Some(Token::LParen));
            match &t.token {
                Token::LBrace => {
                    if brace.is_none() {
                        brace = Some((start as u32 + t.span.start(), start as u32 + t.span.end()));
                    }
                    depth += 1;
                }
                Token::RBrace => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                Token::Identifier(word) if depth == 1 && opens_call && *word == name => {
                    has_ctor = true
                }
                _ => {}
            }
        }
        let (header_brace, insert_at) = brace?;
        Some(Self {
            name,
            source: decl.source(),
            header_brace,
            insert_at,
            has_ctor,
        })
    }
}

/// The bare final segment of a possibly-qualified name (`inc` of `C::inc`).
fn short_name(name: &str) -> &str {
    name.rsplit([':', '.']).next().unwrap_or(name)
}

/// Wrap an insertion edit in a `REFACTOR` code action with `title`.
fn action(title: &str, edit: WorkspaceEdit) -> CodeActionOrCommand {
    CodeActionOrCommand::CodeAction(CodeActionBuilder::refactor(title).with_edit(edit).build())
}

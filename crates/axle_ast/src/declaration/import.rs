//! Import and export declarations.

use axle_common::Span;

#[derive(Debug, Clone)]
pub struct ImportDecl {
    pub items: Vec<ImportItem>,
    pub source: String,
}

#[derive(Debug, Clone)]
pub struct ImportItem {
    pub name: String,
    pub alias: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ExportItem {
    pub name: String,
    pub alias: Option<String>,
    pub span: Span,
}

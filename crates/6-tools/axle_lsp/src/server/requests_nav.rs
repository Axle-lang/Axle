//! Navigation request handlers — type hierarchy, code lens, document
//! links. Split from [`super::requests`] to keep each request module
//! under the file-size cap; these are additional inherent `on_*` methods
//! on [`AxleLanguageServer`] the `LanguageServer` trait forwards to.

use tower_lsp::jsonrpc::Result as LspResult;
use tower_lsp::lsp_types::{
    CodeLens, CodeLensParams, DocumentLink, DocumentLinkParams, TypeHierarchyItem,
    TypeHierarchyPrepareParams, TypeHierarchySubtypesParams, TypeHierarchySupertypesParams,
};
use tracing::instrument;

use super::AxleLanguageServer;
use crate::navigation::type_hierarchy;
use crate::outline::{code_lens, document_link};

impl AxleLanguageServer {
    #[instrument(skip_all)]
    pub(crate) fn on_prepare_type_hierarchy(
        &self,
        params: TypeHierarchyPrepareParams,
    ) -> LspResult<Option<Vec<TypeHierarchyItem>>> {
        let uri = params
            .text_document_position_params
            .text_document
            .uri
            .clone();
        let pos = params.text_document_position_params.position;
        let out = self.with_doc(&uri, None, |doc| type_hierarchy::prepare(doc, &uri, pos));
        Ok(out)
    }

    #[instrument(skip_all)]
    pub(crate) fn on_type_hierarchy_supertypes(
        &self,
        params: TypeHierarchySupertypesParams,
    ) -> LspResult<Option<Vec<TypeHierarchyItem>>> {
        let uri = params.item.uri.clone();
        let item = params.item;
        let out = self.with_doc(&uri, Vec::new(), |doc| {
            type_hierarchy::supertypes(doc, &item)
        });
        Ok(Some(out))
    }

    #[instrument(skip_all)]
    pub(crate) fn on_type_hierarchy_subtypes(
        &self,
        params: TypeHierarchySubtypesParams,
    ) -> LspResult<Option<Vec<TypeHierarchyItem>>> {
        let uri = params.item.uri.clone();
        let item = params.item;
        let out = self.with_doc(&uri, Vec::new(), |doc| type_hierarchy::subtypes(doc, &item));
        Ok(Some(out))
    }

    #[instrument(skip_all)]
    pub(crate) fn on_code_lens(&self, params: CodeLensParams) -> LspResult<Option<Vec<CodeLens>>> {
        let uri = params.text_document.uri.clone();
        let out = self.with_doc(&uri, Vec::new(), |doc| code_lens::code_lens(doc, &uri));
        Ok(Some(out))
    }

    #[instrument(skip_all)]
    pub(crate) fn on_code_lens_resolve(&self, lens: CodeLens) -> LspResult<CodeLens> {
        // The resolve request carries no URI; recover the one stashed in
        // the lens `data` by `code_lens::code_lens`.
        let Some(uri) = code_lens::lens_uri(&lens) else {
            return Ok(lens);
        };
        let resolved = self.with_doc(&uri, lens.clone(), |doc| {
            code_lens::resolve(doc, &uri, lens.clone())
        });
        Ok(resolved)
    }

    #[instrument(skip_all)]
    pub(crate) fn on_document_link(
        &self,
        params: DocumentLinkParams,
    ) -> LspResult<Option<Vec<DocumentLink>>> {
        let uri = params.text_document.uri.clone();
        let out = self.with_doc(&uri, Vec::new(), document_link::links);
        Ok(Some(out))
    }
}

//! Project-model → config resolution — the one conversion every driver
//! shares.
//!
//! Three drivers format (`axle fmt`, the LSP's `textDocument/formatting`,
//! the MCP's `axle_fmt` tool) and each must reach the same config for the
//! same file, or two drivers disagree about what "formatted" means. The
//! manifest's `[fmt]` table is parsed by `axle_project` into plain data —
//! that crate stays free of this one — and the conversion to a resolved
//! [`FmtConfig`] lives here, next to the types it builds. The layer table
//! is the reason a function owns the job rather than a field copy: the
//! `use` layers name this project's dependency crates, and the manifest
//! cannot carry what the project model knows.
//!
//! Entry: a discovered [`ProjectModel`]. Exit: a fully-resolved
//! [`FmtConfig`], or an error naming the `[fmt]` key that could not be
//! read — an unknown spelling is the manifest's problem to surface, never
//! a silent default.

use crate::config::config_check::FmtConfigError;
use crate::config::{FmtConfig, FmtOverrides, UseLayers, UseSort};

/// The config the project that owns a file resolves to: its `[fmt]`
/// section folded onto the documented defaults, the `use` layer table
/// filled from the model's dependency crates (the layer question is the
/// project's, not the manifest's), and an unknown `[fmt] use_sort`
/// spelling or an out-of-range width returned as an error the driver
/// surfaces.
///
/// A model discovered from a malformed manifest carries an empty `[fmt]`
/// table; a driver that rewrites files resolves through
/// [`crate::config_for_file`], which refuses that case.
pub fn config_for_project(model: &axle_project::model::ProjectModel) -> Result<FmtConfig, String> {
    FmtConfig::for_project(model).map_err(|e| e.to_string())
}

impl FmtConfig {
    /// The config `model`'s `[fmt]` section resolves to, with the refusal as
    /// a typed value ([`config_for_project`] renders it as text).
    pub(crate) fn for_project(
        model: &axle_project::model::ProjectModel,
    ) -> Result<FmtConfig, FmtConfigError> {
        let section = &model.fmt;
        let use_sort = match section.use_sort.as_deref() {
            None => None,
            Some(spelling) => Some(
                UseSort::from_spelling(spelling)
                    .map_err(|message| FmtConfigError::UseSort { message })?,
            ),
        };
        FmtConfig::from_overrides(&FmtOverrides {
            max_line_width: section.max_line_width,
            indent_width: section.indent_width,
            use_tabs: section.use_tabs,
            brace_on_same_line: section.brace_on_same_line,
            trailing_comma: section.trailing_comma,
            max_blank_lines: section.max_blank_lines,
            single_line_if_max_width: section.single_line_if_max_width,
            use_sort,
            use_layers: Some(UseLayers {
                workspace_deps: model.deps.iter().map(|d| d.name.clone()).collect(),
                ..Default::default()
            }),
        })
        .validated()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process;

    /// A scratch project on disk whose manifest is `body`, discovered the
    /// way a driver discovers it. `ActivePorts` is opaque outside
    /// `axle_project`, so the model is built by discovery rather than by
    /// struct literal.
    fn discovered(tag: &str, body: &str) -> axle_project::model::ProjectModel {
        let dir = std::env::temp_dir().join(format!("axle_fmt_cfg_{}_{}", process::id(), tag));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("scratch project dir");
        fs::write(dir.join("axle.toml"), body).expect("write manifest");
        axle_project::model::discover(&dir.join("src").join("lib.axle"))
    }

    #[test]
    fn test_config_for_project_folds_the_section_and_names_the_deps() {
        let model = discovered(
            "fold",
            "[package]\n\
             name = \"demo\"\n\
             \n\
             [fmt]\n\
             max_line_width = 80\n\
             use_sort = \"none\"\n\
             \n\
             [dependencies]\n\
             mathx = { path = \"../mathx\" }\n",
        );
        let cfg = config_for_project(&model).expect("a well-formed section resolves");
        assert_eq!(cfg.max_line_width, 80);
        assert_eq!(cfg.use_sort, UseSort::None);
        assert_eq!(cfg.use_layers.workspace_deps, vec!["mathx".to_string()]);
        assert_eq!(cfg.use_layers.stdlib_roots, vec!["std".to_string()]);
    }

    #[test]
    fn test_config_for_project_refuses_an_out_of_range_width() {
        let model = discovered(
            "range",
            "[package]\nname = \"demo\"\n\n[fmt]\nindent_width = 0\n",
        );
        let err = config_for_project(&model).expect_err("a zero indent is refused");
        assert!(err.contains("indent_width"), "got: {err}");
    }

    #[test]
    fn test_config_for_file_refuses_a_manifest_that_does_not_load() {
        let dir = std::env::temp_dir().join(format!("axle_fmt_cfg_{}_typo", process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).expect("scratch project dir");
        fs::write(
            dir.join("axle.toml"),
            "[package]\nname = \"demo\"\n\n[fmt]\nmax_line_wdith = 80\n",
        )
        .expect("write manifest");
        let err = crate::config_for_file(&dir.join("src").join("main.axle"))
            .expect_err("a misspelled key must refuse, not format under defaults");
        assert!(matches!(
            err,
            crate::FmtConfigError::ManifestUnreadable { .. }
        ));
    }

    #[test]
    fn test_config_for_file_without_a_manifest_resolves_the_defaults() {
        let dir = std::env::temp_dir().join(format!("axle_fmt_cfg_{}_loose", process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("scratch dir");
        let cfg = crate::config_for_file(&dir.join("loose.axle")).expect("no manifest, no refusal");
        assert_eq!(cfg.max_line_width, crate::config::DEFAULT_MAX_LINE_WIDTH);
    }

    #[test]
    fn test_config_for_project_names_an_unknown_use_sort_spelling() {
        let model = discovered(
            "spelling",
            "[package]\n\
             name = \"demo\"\n\
             \n\
             [fmt]\n\
             use_sort = \"alphabetical\"\n",
        );
        let err = config_for_project(&model).expect_err("an unknown spelling is an error");
        assert!(
            err.contains("use_sort") && err.contains("alphabetical"),
            "the error must name the key and the spelling, got: {err}"
        );
    }
}

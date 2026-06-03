//! Sitemap emitter — produces `sitemap.xml` + `robots.txt` from a
//! built mdBook HTML tree.
//!
//! ## Pipeline role
//!
//! This runs in the GitLab Pages job **after** `mdbook build`, over
//! the rendered HTML (`book/book/` → `public/`). It is intentionally
//! a separate mode from the markdown extraction: `axle_doc` runs
//! *before* mdBook and never sees the final HTML, whereas a sitemap
//! must enumerate the actual published pages. Walking the built tree
//! also captures the hand-written narrative pages, not only the
//! auto-generated stdlib reference.
//!
//! ## Entry / exit invariants
//!
//! - **Entry**: `site_dir` is an existing directory of rendered HTML
//!   (the mdBook output). `base_url` is the site origin; it is
//!   normalised here (trailing slash removed) before any join.
//! - **Exit**: `site_dir/sitemap.xml` and `site_dir/robots.txt` are
//!   written. The URL set is sorted for deterministic output across
//!   runs and platforms. `404.html` and mdBook's `print.html`
//!   (duplicate printable content) are excluded.

use std::fs;
use std::path::{Path, PathBuf};

const SITEMAP_NS: &str = "http://www.sitemaps.org/schemas/sitemap/0.9";

/// HTML files that must never appear in the sitemap: the error page
/// is not real content, and mdBook's single-page `print.html`
/// duplicates every chapter.
const EXCLUDED_FILES: [&str; 2] = ["404.html", "print.html"];

/// Walk `site_dir`, emit `sitemap.xml` + `robots.txt` rooted at
/// `base_url`.
///
/// # Arguments
/// * `site_dir` - Directory of rendered mdBook HTML.
/// * `base_url` - Site origin (e.g. `https://doc.axle-lang.dev`);
///   a trailing slash is tolerated and stripped.
///
/// # Errors
/// Returns a human-readable message if `site_dir` cannot be walked
/// or either output file cannot be written.
pub fn generate(site_dir: &Path, base_url: &str) -> Result<(), String> {
    let base = base_url.trim_end_matches('/');

    let mut html: Vec<PathBuf> = Vec::new();
    collect_html(site_dir, &mut html)?;

    let mut urls: Vec<String> = html
        .iter()
        .filter_map(|p| relative_slashed(p, site_dir))
        .filter(|rel| !is_excluded(rel))
        .map(|rel| url_for(&rel, base))
        .collect();
    // Deterministic order so the artifact is byte-stable across runs.
    urls.sort();
    urls.dedup();

    let sitemap = render_sitemap(&urls);
    let sitemap_path = site_dir.join("sitemap.xml");
    fs::write(&sitemap_path, sitemap)
        .map_err(|e| format!("writing {}: {e}", sitemap_path.display()))?;

    let robots = render_robots(base);
    let robots_path = site_dir.join("robots.txt");
    fs::write(&robots_path, robots)
        .map_err(|e| format!("writing {}: {e}", robots_path.display()))?;

    println!(
        "axle_doc: wrote sitemap.xml ({} url(s)) + robots.txt to {}",
        urls.len(),
        site_dir.display()
    );
    Ok(())
}

/// Recursively gather every `*.html` file under `dir`.
fn collect_html(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let read = fs::read_dir(dir).map_err(|e| format!("reading dir {}: {e}", dir.display()))?;
    for entry in read {
        let entry = entry.map_err(|e| format!("dir entry in {}: {e}", dir.display()))?;
        let path = entry.path();
        if path.is_dir() {
            collect_html(&path, out)?;
        } else if path.extension().and_then(|s| s.to_str()) == Some("html") {
            out.push(path);
        }
    }
    Ok(())
}

/// Path relative to `root`, with platform separators normalised to
/// `/`. Returns `None` if `path` is not under `root` (cannot happen
/// for the walk results, but keeps the mapping total).
fn relative_slashed(path: &Path, root: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    let parts: Vec<&str> = rel
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect();
    Some(parts.join("/"))
}

/// A relative slug is excluded when its final segment is a known
/// non-content page (`404.html`, `print.html`).
fn is_excluded(rel: &str) -> bool {
    let leaf = rel.rsplit('/').next().unwrap_or(rel);
    EXCLUDED_FILES.contains(&leaf)
}

/// Map a relative HTML slug to its canonical URL under `base`.
///
/// `index.html` collapses to a directory URL with a trailing slash
/// (`a/index.html` → `<base>/a/`, root `index.html` → `<base>/`);
/// every other page keeps its `.html` suffix.
fn url_for(rel: &str, base: &str) -> String {
    let tail = if rel == "index.html" {
        String::new()
    } else if let Some(dir) = rel.strip_suffix("/index.html") {
        format!("{dir}/")
    } else {
        rel.to_string()
    };
    let joined = if tail.is_empty() {
        format!("{base}/")
    } else {
        format!("{base}/{tail}")
    };
    xml_escape(&joined)
}

/// Escape the five XML entities relevant inside a `<loc>` text node.
fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\'', "&apos;")
        .replace('"', "&quot;")
}

/// Render the `<urlset>` document. An empty URL set still yields a
/// well-formed (empty) urlset.
fn render_sitemap(urls: &[String]) -> String {
    let mut out = String::new();
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str(&format!("<urlset xmlns=\"{SITEMAP_NS}\">\n"));
    for url in urls {
        out.push_str(&format!("  <url><loc>{url}</loc></url>\n"));
    }
    out.push_str("</urlset>\n");
    out
}

/// Render `robots.txt` allowing everything and pointing crawlers at
/// the sitemap.
fn render_robots(base: &str) -> String {
    format!("User-agent: *\nAllow: /\nSitemap: {base}/sitemap.xml\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_url_from_index_html_strips_to_dir() {
        assert_eq!(url_for("index.html", "https://x.dev"), "https://x.dev/");
        assert_eq!(
            url_for("stdlib/index.html", "https://x.dev"),
            "https://x.dev/stdlib/"
        );
    }

    #[test]
    fn test_url_from_regular_html_keeps_extension() {
        assert_eq!(
            url_for("stdlib/reference/text.html", "https://x.dev"),
            "https://x.dev/stdlib/reference/text.html"
        );
    }

    #[test]
    fn test_excludes_404_and_print() {
        assert!(is_excluded("404.html"));
        assert!(is_excluded("print.html"));
        assert!(is_excluded("stdlib/print.html"));
        assert!(!is_excluded("stdlib/reference/text.html"));
        assert!(!is_excluded("index.html"));
    }

    #[test]
    fn test_loc_xml_escapes_ampersand() {
        assert_eq!(
            url_for("a&b/page.html", "https://x.dev"),
            "https://x.dev/a&amp;b/page.html"
        );
    }

    #[test]
    fn test_base_url_trailing_slash_normalised() {
        // generate() normalises with trim_end_matches; mirror that
        // here so the join never produces a double slash.
        let base = "https://x.dev/".trim_end_matches('/');
        assert_eq!(url_for("index.html", base), "https://x.dev/");
    }

    #[test]
    fn test_render_sitemap_empty_is_well_formed() {
        let xml = render_sitemap(&[]);
        assert!(xml.contains("<urlset"));
        assert!(xml.contains("</urlset>"));
        assert!(!xml.contains("<url>"));
    }

    #[test]
    fn test_render_sitemap_lists_each_url() {
        let xml = render_sitemap(&["https://x.dev/".to_string()]);
        assert!(xml.contains("<url><loc>https://x.dev/</loc></url>"));
    }

    #[test]
    fn test_render_robots_points_at_sitemap() {
        let robots = render_robots("https://x.dev");
        assert!(robots.contains("Sitemap: https://x.dev/sitemap.xml"));
    }
}

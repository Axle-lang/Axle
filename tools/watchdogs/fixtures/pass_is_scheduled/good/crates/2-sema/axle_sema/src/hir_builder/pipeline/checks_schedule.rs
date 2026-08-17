//! A table file: naming passes is its job, so the gate must not scan it. A row
//! here spelling an unlisted pass is a row, not a bypass.

fn blocking_checks() -> Vec<CheckEntry> {
    vec![
        check("ownership", &[], checks::ownership::check),
        transform("brand_new_idiom", &[], transforms::brand_new_idiom::run),
    ]
}

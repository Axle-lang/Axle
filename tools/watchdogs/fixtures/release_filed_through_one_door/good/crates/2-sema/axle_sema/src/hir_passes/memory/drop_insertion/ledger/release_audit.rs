//! The one place an ownership trace is printed.

fn report_field_decisions(scope: &str, field: &str) {
    eprintln!("[own] `{scope}` leaves `{field}`");
}

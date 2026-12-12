//! A field verdict printed where it is found instead of filed in a table: the
//! audit lists the site decisions and this line beside them, by two routes.

fn check_written_fields(name: &str, index: u32) {
    eprintln!(
        "[own] `{}` names field #{} for release on a raise, but filed none",
        name, index
    );
}

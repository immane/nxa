//! Presentation text shared by the child-backed and local Skills catalogs.

/// Formats the bounded local Skills list shown without starting a run.
#[must_use]
pub fn skill_list_text<'a>(entries: impl Iterator<Item = (&'a str, &'a str)>) -> String {
    use std::fmt::Write as _;

    let mut text = "Local user Skills. Previewing does not send anything to the model.\n\
                    To preview one, close this dialog and enter :skills user:<name>.\n\n"
        .to_owned();
    let mut any = false;
    for (id, description) in entries {
        any = true;
        let _ = writeln!(text, "{id} — {description}");
    }
    if !any {
        text.push_str("No local user Skills found.");
    }
    text
}

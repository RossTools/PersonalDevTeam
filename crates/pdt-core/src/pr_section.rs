//! A named section of a pull request's description (PDT-879): an agent rewrites only the text between its markers, so
//! what others wrote around it stays. The markers are HTML comments, which the forge's page doesn't show:
//! `<!-- name:start -->` and `<!-- name:end -->`.

/// The longest section name.
const MAX_NAME: usize = 40;

/// The section name trimmed, or why it can't be one: letters, digits, `-`, `_` and `.` only, so no name can close the
/// comment it is in.
pub fn valid_name(name: &str) -> Result<String, String> {
    let n = name.trim();
    if n.is_empty() || n.chars().count() > MAX_NAME {
        return Err(format!("a section's name is 1 to {MAX_NAME} characters"));
    }
    if !n.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) {
        return Err(format!("a section's name is letters, digits, -, _ and . only, not {n}"));
    }
    Ok(n.to_string())
}

/// The markers around section `name`.
pub fn markers(name: &str) -> (String, String) {
    (format!("<!-- {name}:start -->"), format!("<!-- {name}:end -->"))
}

/// Why `text` can't be section `name`'s, if it can't: with either of its markers in it, a later replacement would end
/// (or start) inside it.
pub fn valid_text(name: &str, text: &str) -> Result<(), String> {
    let (start, end) = markers(name);
    match [&start, &end].into_iter().find(|m| text.contains(m.as_str())) {
        Some(m) => Err(format!("the section's text can't hold its own marker {m}")),
        None => Ok(()),
    }
}

/// `body` with the text between section `name`'s markers replaced by `text`. A body without the section (or with only
/// one of its markers, or the end before the start) gets it added at the end, after a blank line.
pub fn replace(body: &str, name: &str, text: &str) -> String {
    let (start, end) = markers(name);
    let text = text.trim_matches('\n');
    if let Some(s) = body.find(&start)
        && let Some(e) = body[s + start.len()..].find(&end).map(|e| s + start.len() + e)
    {
        return format!("{}{start}\n{text}\n{}", &body[..s], &body[e..]);
    }
    let before = body.trim_end();
    let gap = if before.is_empty() { "" } else { "\n\n" };
    format!("{before}{gap}{start}\n{text}\n{end}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_section_is_replaced_between_its_markers_and_the_rest_is_kept() {
        let body = "Intro by al.\n\n<!-- pdt:start -->\nold\n<!-- pdt:end -->\n\nFooter by bot.\n";
        assert_eq!(
            replace(body, "pdt", "new\nlines\n"),
            "Intro by al.\n\n<!-- pdt:start -->\nnew\nlines\n<!-- pdt:end -->\n\nFooter by bot.\n"
        );
        // Another section's markers are left alone.
        let two = "<!-- a:start -->\nA\n<!-- a:end -->\n<!-- b:start -->\nB\n<!-- b:end -->";
        assert_eq!(
            replace(two, "b", "BB"),
            "<!-- a:start -->\nA\n<!-- a:end -->\n<!-- b:start -->\nBB\n<!-- b:end -->"
        );
    }

    #[test]
    fn a_missing_section_is_added_at_the_end() {
        assert_eq!(replace("", "pdt", "x"), "<!-- pdt:start -->\nx\n<!-- pdt:end -->\n");
        assert_eq!(replace("Theirs.\n\n", "pdt", "x"), "Theirs.\n\n<!-- pdt:start -->\nx\n<!-- pdt:end -->\n");
        // Only an end, or the end first: not a section; a new one goes at the end.
        let odd = "<!-- pdt:end --> then <!-- pdt:start -->";
        assert!(replace(odd, "pdt", "x").starts_with(odd));
        assert!(replace(odd, "pdt", "x").ends_with("<!-- pdt:start -->\nx\n<!-- pdt:end -->\n"));
    }

    #[test]
    fn a_section_cannot_hold_its_own_markers() {
        assert!(valid_text("pdt", "plain <!-- other:end --> text").is_ok());
        assert!(valid_text("pdt", "x <!-- pdt:end --> y").unwrap_err().contains("pdt:end"));
        assert!(valid_text("pdt", "<!-- pdt:start -->").is_err());
    }

    #[test]
    fn names_cannot_close_their_comment() {
        assert_eq!(valid_name(" summary ").unwrap(), "summary");
        assert!(valid_name("pdt.ci-notes_2").is_ok());
        for bad in ["", "a -->", "a b", "<x>", &"x".repeat(41)] {
            assert!(valid_name(bad).is_err(), "{bad}");
        }
    }
}

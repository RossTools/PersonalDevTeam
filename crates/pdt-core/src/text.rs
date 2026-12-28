//! Small text helpers shared across PDT's messages and notes (PDT-660): Markdown code blocks that hold any text, and
//! text cut short with "…", lists in a sentence.

/// `text` in a Markdown code block tagged `lang` (empty for none), its fence longer than any run of backticks in the
/// text, so a fence inside it (a Markdown file's, a diff of one) can't end the block early.
pub fn code_block(lang: &str, text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    format!("{fence}{lang}\n{}\n{fence}", text.trim_end_matches('\n'))
}

/// `text` cut to `max` characters, the last one "…" (with no space before it). Text within `max` stays whole.
pub fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

/// Like [`clip`], but cut at the last space when one is in the second half, so no word is cut in two.
pub fn clip_words(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max.saturating_sub(1)).collect();
    let cut = match cut.rfind(char::is_whitespace) {
        Some(i) if i > max / 2 => cut[..i].trim_end(),
        _ => cut.trim_end(),
    };
    format!("{cut}…")
}

/// The start of `text` of at most `bytes` bytes, ending on a character's boundary.
pub fn head_bytes(text: &str, bytes: usize) -> &str {
    &text[..text.floor_char_boundary(bytes)]
}

/// The longest note a saved version takes (a workflow's or a persona's), in characters.
pub const MAX_NOTE: usize = 500;

/// `text` trimmed, or why not when it is longer than `max` characters (`field` names it, for the user).
pub fn bounded(field: &str, text: &str, max: usize) -> Result<String, String> {
    let t = text.trim();
    if t.chars().count() > max {
        return Err(format!("{field} can be at most {max} characters"));
    }
    Ok(t.to_string())
}

/// `a`, `a and b`, `a, b and c`.
pub fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_text_is_trimmed_and_names_its_field_when_too_long() {
        assert_eq!(bounded("note", "  ok ", 5).unwrap(), "ok");
        assert_eq!(bounded("note", &format!(" {} ", "é".repeat(5)), 5).unwrap(), "ééééé", "characters, not bytes");
        assert_eq!(bounded("note", "toolong", 5).unwrap_err(), "note can be at most 5 characters");
    }

    #[test]
    fn a_list_reads_as_a_sentence() {
        let l = |s: &[&str]| and_list(&s.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(l(&[]), "");
        assert_eq!(l(&["a"]), "a");
        assert_eq!(l(&["a", "b"]), "a and b");
        assert_eq!(l(&["a", "b", "c"]), "a, b and c");
    }

    #[test]
    fn a_code_block_outlasts_the_fences_inside_it() {
        assert_eq!(code_block("diff", "-a\n+b\n"), "```diff\n-a\n+b\n```");
        assert_eq!(code_block("", "x"), "```\nx\n```");
        assert_eq!(code_block("diff", "+````x"), "`````diff\n+````x\n`````");
        // A Markdown file's fence in a conflict hunk stays inside the block.
        let b = code_block("diff", "+```rust\n+let x = 1;\n+```");
        assert!(b.starts_with("````diff\n") && b.ends_with("\n````"), "{b}");
    }

    #[test]
    fn clipped_text_is_at_most_max_characters() {
        assert_eq!(clip("short", 5), "short");
        assert_eq!(clip("abcdef", 5), "abcd…");
        assert_eq!(clip("ab   cdef", 5), "ab…", "no space before the …");
        assert_eq!(clip("éééééé", 3), "éé…");
        assert_eq!(clip("abc", 0), "…");
        assert_eq!(clip_words("Fix the login page on Safari", 20), "Fix the login page…");
        assert_eq!(clip_words("Supercalifragilistic word", 10), "Supercali…", "no space late enough: cut the word");
        assert_eq!(clip_words("fits", 10), "fits");
    }

    #[test]
    fn head_bytes_ends_on_a_character() {
        assert_eq!(head_bytes("ééé", 3), "é");
        assert_eq!(head_bytes("abc", 5), "abc");
        assert_eq!(head_bytes("abc", 0), "");
    }
}

//! Labels to add, checked against a repository's (PDT-916): GitHub and GitLab make a label that is missing, so a typo
//! would make a stray one. A name matches the repository's case-insensitively and is sent as the repository spells it;
//! one that matches none is refused, with the repository's labels close to it.

/// The most close labels named for one that doesn't exist.
const MAX_CLOSE: usize = 5;

/// A label to add that the repository doesn't have, and its labels close to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownLabel {
    pub name: String,
    pub close: Vec<String>,
}

/// `want` as `have` spells them (duplicates dropped), or each of `want` that `have` lacks.
pub fn resolve(have: &[String], want: &[String]) -> Result<Vec<String>, Vec<UnknownLabel>> {
    let mut known: Vec<String> = vec![];
    let mut unknown = vec![];
    for w in want {
        match have.iter().find(|h| h.to_lowercase() == w.to_lowercase()) {
            Some(h) if !known.contains(h) => known.push(h.clone()),
            Some(_) => {}
            None if unknown.iter().any(|u: &UnknownLabel| u.name == *w) => {}
            None => unknown.push(UnknownLabel { name: w.clone(), close: close_to(have, w) }),
        }
    }
    if unknown.is_empty() { Ok(known) } else { Err(unknown) }
}

/// Why `unknown` (from [`resolve`]) can't go on: `label `x` doesn't exist on o/r (close: `y`)`, one sentence per label.
pub fn refusal(repo: &str, unknown: &[UnknownLabel]) -> String {
    unknown
        .iter()
        .map(|u| {
            let close = if u.close.is_empty() {
                String::new()
            } else {
                let names: Vec<String> = u.close.iter().map(|c| format!("`{c}`")).collect();
                format!(" (close: {})", names.join(", "))
            };
            format!("label `{}` doesn't exist on {repo}{close}", u.name)
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Those of `have` close to `name`: the same letters and digits (case, spaces and punctuation aside), one inside the
/// other, or a couple of typos apart; the closest first.
fn close_to(have: &[String], name: &str) -> Vec<String> {
    let n = squash(name);
    let mut scored: Vec<(usize, &String)> = have
        .iter()
        .filter_map(|h| {
            let s = squash(h);
            if n.is_empty() || s.is_empty() {
                return None;
            }
            let d = distance(&n, &s);
            let inside = n.len().min(s.len()) >= 3 && (s.contains(&n) || n.contains(&s));
            (d <= 2 || inside).then_some((d, h))
        })
        .collect();
    scored.sort_by_key(|(d, h)| (*d, h.to_lowercase()));
    scored.into_iter().take(MAX_CLOSE).map(|(_, h)| h.clone()).collect()
}

/// `s` in lower case, letters and digits only.
fn squash(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The Levenshtein distance between `a` and `b`.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let here = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != *cb)).min(row[j] + 1).min(here + 1);
            prev = here;
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &[&str]) -> Vec<String> {
        s.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn known_labels_match_case_insensitively_and_take_the_repository_spelling() {
        let have = v(&["bug", "Windows", "needs review"]);
        assert_eq!(resolve(&have, &v(&["BUG", "windows", "bug"])), Ok(v(&["bug", "Windows"])));
        assert_eq!(resolve(&have, &[]), Ok(vec![]));
    }

    #[test]
    fn unknown_labels_are_refused_with_close_ones() {
        let have = v(&["bug", "needs-review", "windows", "macos", "documentation"]);
        let e = resolve(&have, &v(&["Bug ", "ready-for-review", "Windows-CI", "bug", "zzz", "zzz"])).unwrap_err();
        assert_eq!(
            e,
            vec![
                UnknownLabel { name: "Bug ".into(), close: v(&["bug"]) },
                UnknownLabel { name: "ready-for-review".into(), close: vec![] },
                UnknownLabel { name: "Windows-CI".into(), close: v(&["windows"]) },
                UnknownLabel { name: "zzz".into(), close: vec![] },
            ]
        );
        let e = resolve(&have, &v(&["needs reveiw", "document"])).unwrap_err();
        assert_eq!(e[0].close, ["needs-review"]);
        assert_eq!(e[1].close, ["documentation"]);
    }

    #[test]
    fn the_refusal_names_each_label_and_its_close_ones() {
        let unknown = vec![
            UnknownLabel { name: "Bug ".into(), close: v(&["bug", "bugfix"]) },
            UnknownLabel { name: "zzz".into(), close: vec![] },
        ];
        assert_eq!(
            refusal("o/r", &unknown),
            "label `Bug ` doesn't exist on o/r (close: `bug`, `bugfix`); label `zzz` doesn't exist on o/r"
        );
    }

    #[test]
    fn distance_counts_edits() {
        assert_eq!(distance("kitten", "sitting"), 3);
        assert_eq!(distance("", "ab"), 2);
        assert_eq!(distance("same", "same"), 0);
    }
}

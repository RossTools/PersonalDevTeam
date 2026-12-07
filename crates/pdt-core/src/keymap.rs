//! The user's keyboard shortcuts (PDT-805): what they changed from PDT's defaults. The shortcuts themselves, their
//! defaults and how a key is matched live in the web app (`web/src/keymap`); PDT keeps only the changes, so a new
//! shortcut or a new default reaches a user who never touched it.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use ts_rs::TS;

/// At most this many changed shortcuts (there are a few dozen).
pub const MAX_KEYS: usize = 200;
const MAX_ID: usize = 64;
const MAX_KEY: usize = 40;

/// The changes to PDT's shortcuts: a shortcut not listed keeps its default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct KeymapOverrides {
    /// The prefix the chords follow ("Ctrl+]" by default); none keeps the default.
    #[serde(default)]
    pub prefix: Option<String>,
    /// Shortcut id → its key ("Ctrl+Shift+P", or "c" for a chord), or null for turned off.
    #[serde(default)]
    #[ts(type = "Record<string, string | null>")]
    pub keys: BTreeMap<String, Option<String>>,
}

impl KeymapOverrides {
    /// Why these can't be saved: a malformed id, a key the web app can never match, too many, or a key that would
    /// catch typing (a one-step key or the prefix without Ctrl, Alt or Meta).
    pub fn validate(&self) -> Result<(), String> {
        if self.keys.len() > MAX_KEYS {
            return Err(format!("at most {MAX_KEYS} shortcuts can be changed"));
        }
        for (id, key) in &self.keys {
            let id_ok = !id.is_empty()
                && id.len() <= MAX_ID
                && id.starts_with(|c: char| c.is_ascii_lowercase())
                && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
            if !id_ok {
                return Err(format!("“{id}” is not a shortcut id"));
            }
            if let Some(k) = key {
                key_ok(Kind::of(id), k).map_err(|e| format!("{id}: {e}"))?;
            }
        }
        if let Some(p) = &self.prefix {
            key_ok(Kind::Prefix, p).map_err(|e| format!("prefix: {e}"))?;
        }
        Ok(())
    }
}

/// How a key is pressed, which says what it may be. The web app's ids say it: a chord's ends `.chord`, an Inbox
/// key's starts `inbox.`, the rest are one-step keys (web/src/keymap/shortcuts.ts keeps to this).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Prefix,
    Chord,
    Inbox,
    Direct,
}

impl Kind {
    fn of(id: &str) -> Self {
        if id.ends_with(".chord") {
            Kind::Chord
        } else if id.starts_with("inbox.") {
            Kind::Inbox
        } else {
            Kind::Direct
        }
    }
}

/// The modifiers, in the order a combination writes them.
const MODIFIERS: [&str; 4] = ["Ctrl", "Alt", "Shift", "Meta"];
/// The punctuation keys a combination may end in (each unshifted, on a US layout).
const PUNCTUATION: &str = "][.,/;'`-=\\";
/// The named keys (web/src/keymap/combo.ts `NAMED`, and Space).
const NAMED: [&str; 15] = [
    "Tab",
    "Enter",
    "Space",
    "Backspace",
    "Delete",
    "Insert",
    "Home",
    "End",
    "PageUp",
    "PageDown",
    "ArrowUp",
    "ArrowDown",
    "ArrowLeft",
    "ArrowRight",
    "Escape",
];

fn named(k: &str) -> bool {
    NAMED.contains(&k) || function_key(k)
}

fn function_key(k: &str) -> bool {
    k.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()).is_some_and(|n| (1..=12).contains(&n))
        && !k.starts_with("F0")
}

/// Whether `k` is a key as the web app reads a press, so one it can match: modifiers in order (Ctrl, Alt, Shift,
/// Meta), then a capital letter, a digit, an unshifted punctuation mark or a named key.
/// Returns whether it holds Ctrl, Alt or Meta, and its key.
fn parse_combo(k: &str) -> Option<(bool, &str)> {
    let mut parts: Vec<&str> = k.split('+').collect();
    let key = parts.pop()?;
    let mut last = None;
    for m in &parts {
        let i = MODIFIERS.iter().position(|x| x == m)?;
        if last.is_some_and(|l| i <= l) {
            return None;
        }
        last = Some(i);
    }
    let key_ok = matches!(key.as_bytes(), [b'A'..=b'Z' | b'0'..=b'9'])
        || (key.len() == 1 && PUNCTUATION.contains(key))
        || named(key);
    key_ok.then(|| (parts.iter().any(|m| matches!(*m, "Ctrl" | "Alt" | "Meta")), key))
}

fn key_ok(kind: Kind, k: &str) -> Result<(), String> {
    if k.is_empty() || k.chars().count() > MAX_KEY || k.chars().any(char::is_control) {
        return Err(format!("“{k}” is not a key"));
    }
    if kind == Kind::Chord {
        // As typed after the prefix: one character ("c", "?"), or a named key.
        let mut chars = k.chars();
        let one = chars.next().is_some_and(|c| !c.is_whitespace()) && chars.next().is_none();
        return if one || named(k) { Ok(()) } else { Err(format!("“{k}” is not a key")) };
    }
    let Some((command, key)) = parse_combo(k) else {
        return Err(format!("“{k}” is not a key (write it as “Ctrl+Shift+P”)"));
    };
    match kind {
        Kind::Prefix if !command => Err("the prefix needs Ctrl, Alt or ⌘ with its key".into()),
        Kind::Direct if !command && !function_key(key) => {
            Err(format!("“{k}” needs Ctrl, Alt or ⌘, or it catches typing"))
        }
        Kind::Inbox if command => Err(format!("“{k}”: an Inbox key is a key on its own, or with Shift")),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(keys: &[(&str, Option<&str>)], prefix: Option<&str>) -> KeymapOverrides {
        KeymapOverrides {
            prefix: prefix.map(String::from),
            keys: keys.iter().map(|(i, k)| (i.to_string(), k.map(String::from))).collect(),
        }
    }

    #[test]
    fn empty_and_ordinary_changes_are_valid() {
        assert_eq!(KeymapOverrides::default().validate(), Ok(()));
        let o = with(
            &[("tab.close", Some("Ctrl+Shift+Q")), ("tab.rename.chord", Some("e")), ("notes", None)],
            Some("Ctrl+B"),
        );
        assert_eq!(o.validate(), Ok(()));
    }

    #[test]
    fn bad_ids_and_keys_are_refused() {
        assert!(with(&[("", Some("c"))], None).validate().is_err());
        assert!(with(&[("Tab.close", Some("c"))], None).validate().is_err());
        assert!(with(&[("tab close", Some("c"))], None).validate().is_err());
        assert!(with(&[("tab.close", Some(""))], None).validate().is_err());
        assert!(with(&[("tab.close", Some("Ctrl+\n"))], None).validate().is_err());
        let many: Vec<(String, Option<String>)> = (0..=MAX_KEYS).map(|i| (format!("k{i}"), None)).collect();
        let o = KeymapOverrides { prefix: None, keys: many.into_iter().collect() };
        assert!(o.validate().is_err());
    }

    #[test]
    fn the_prefix_needs_a_modifier() {
        assert_eq!(with(&[], Some("Ctrl+]")).validate(), Ok(()));
        assert_eq!(with(&[], Some("Alt+Shift+A")).validate(), Ok(()));
        assert!(with(&[], Some("]")).validate().is_err());
        assert!(with(&[], Some("Shift+A")).validate().is_err());
        assert!(with(&[], Some("F7")).validate().is_err());
    }

    #[test]
    fn keys_the_web_app_can_never_match_are_refused() {
        let key = |id: &str, k: &str| with(&[(id, Some(k))], None).validate();
        for k in [
            "Ctrl+Shift+P",
            "Meta+K",
            "Ctrl+`",
            "Ctrl+Shift+]",
            "Ctrl+Tab",
            "Alt+Space",
            "Ctrl+Alt+Shift+Meta+9",
            "F7",
            "Shift+F12",
            "Ctrl+\\",
        ] {
            assert_eq!(key("tab.close", k), Ok(()), "{k}");
        }
        // Lower-case letters, "+" (read as "="), unknown modifiers or keys, modifiers out of order or twice, junk.
        for k in [
            "Ctrl+k",
            "Ctrl++",
            "+",
            "Ctrl+",
            "Cmd+K",
            "Ctrl+F13",
            "Ctrl+F0",
            "Ctrl+Up",
            "Shift+Ctrl+P",
            "Ctrl+Ctrl+P",
            "garbage!!",
            "Ctrl+}",
        ] {
            assert!(key("tab.close", k).is_err(), "{k}");
        }
        assert!(with(&[], Some("Ctrl++")).validate().is_err());
        assert!(with(&[], Some("Ctrl+k")).validate().is_err());
    }

    #[test]
    fn a_one_step_key_needs_a_modifier_and_an_inbox_key_none() {
        let key = |id: &str, k: &str| with(&[(id, Some(k))], None).validate();
        assert!(key("tab.close", "X").is_err());
        assert!(key("tab.close", "Shift+X").is_err());
        assert_eq!(key("inbox.next", "J"), Ok(()));
        assert_eq!(key("inbox.next", "Shift+J"), Ok(()));
        assert!(key("inbox.next", "Ctrl+J").is_err());
        assert!(key("inbox.next", "j").is_err());
    }

    #[test]
    fn a_chord_key_is_one_character_as_typed_or_a_named_key() {
        let key = |k: &str| with(&[("tab.rename.chord", Some(k))], None).validate();
        for k in ["e", "?", "E", "1", "é", "Space", "Enter", "ArrowUp", "F5"] {
            assert_eq!(key(k), Ok(()), "{k}");
        }
        for k in ["ee", " ", "Ctrl+e", "Unidentified", "garbage!!"] {
            assert!(key(k).is_err(), "{k}");
        }
    }

    #[test]
    fn a_turned_off_shortcut_reads_and_writes_as_null() {
        let o: KeymapOverrides = serde_json::from_str(r#"{"keys":{"notes":null,"tab.close":"Ctrl+Q"}}"#).unwrap();
        assert_eq!(o, with(&[("notes", None), ("tab.close", Some("Ctrl+Q"))], None));
        assert_eq!(serde_json::to_string(&o).unwrap(), r#"{"prefix":null,"keys":{"notes":null,"tab.close":"Ctrl+Q"}}"#);
        assert_eq!(serde_json::from_str::<KeymapOverrides>("{}").unwrap(), KeymapOverrides::default());
    }
}

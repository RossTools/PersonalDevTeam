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
    /// Why these can't be saved: a malformed id or key, too many, or a prefix without a modifier.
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
                key_ok(k).map_err(|e| format!("{id}: {e}"))?;
            }
        }
        if let Some(p) = &self.prefix {
            key_ok(p).map_err(|e| format!("prefix: {e}"))?;
            if !has_modifier(p) {
                return Err("the prefix needs Ctrl, Alt or ⌘ with its key".into());
            }
        }
        Ok(())
    }
}

fn key_ok(k: &str) -> Result<(), String> {
    if k.is_empty() || k.chars().count() > MAX_KEY || k.chars().any(char::is_control) {
        return Err(format!("“{k}” is not a key"));
    }
    Ok(())
}

/// "Ctrl+]", "Alt+X", "Meta+K": a modifier other than Shift before the key ("Ctrl++" is Ctrl and +).
fn has_modifier(k: &str) -> bool {
    let mods = match k.strip_suffix("++") {
        Some(m) => m,
        None => k.rsplit_once('+').map_or("", |(m, _)| m),
    };
    !mods.is_empty() && mods.split('+').any(|m| matches!(m, "Ctrl" | "Alt" | "Meta"))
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
        assert_eq!(with(&[], Some("Ctrl++")).validate(), Ok(()));
        assert!(with(&[], Some("]")).validate().is_err());
        assert!(with(&[], Some("Shift+A")).validate().is_err());
        assert!(with(&[], Some("+")).validate().is_err());
    }

    #[test]
    fn a_turned_off_shortcut_reads_and_writes_as_null() {
        let o: KeymapOverrides = serde_json::from_str(r#"{"keys":{"notes":null,"tab.close":"Ctrl+Q"}}"#).unwrap();
        assert_eq!(o, with(&[("notes", None), ("tab.close", Some("Ctrl+Q"))], None));
        assert_eq!(serde_json::to_string(&o).unwrap(), r#"{"prefix":null,"keys":{"notes":null,"tab.close":"Ctrl+Q"}}"#);
        assert_eq!(serde_json::from_str::<KeymapOverrides>("{}").unwrap(), KeymapOverrides::default());
    }
}

//! Secrets agents and workflows use by name, never pasted into the chat (PDT-158). The values live in the OS keychain only; PDT keeps each secret's
//! name, description, who may use it and its uses. Agents and workflows name a secret (`secret:<name>` in an
//! environment, `{{secret.<name>}}` in a template, `{"$secret": "<name>"}` in JSON) and PDT fills it in at the moment
//! of the call. Every known value is replaced by `[secret:<name>]` ([`Redactor`]) in what PDT stores, shows or logs.
//! Pure types and rules; pdt-store keeps the rows, pdt-api the keychain and the tools.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::RwLock;
use ts_rs::TS;

/// The shortest value PDT keeps: a shorter one would be found (and redacted) all over ordinary text.
pub const MIN_VALUE_LEN: usize = 6;
pub const MAX_VALUE_LEN: usize = 16 * 1024;

/// What a credential an agent wrote into a tool call reads as wherever the call is shown or logged.
pub const REDACTED: &str = "[redacted]";
const MAX_NAME: usize = 64;
const MAX_DESCRIPTION: usize = 500;

/// A secret as PDT lists it: never its value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Secret {
    pub id: String,
    pub name: String,
    pub description: String,
    /// The projects whose agents and workflows may use it (ids; the host project is the PM's); every project when
    /// empty.
    pub projects: Vec<String>,
    /// The personas whose sessions may use it (ids); every agent when empty. Workflows are not held to it.
    pub personas: Vec<String>,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number")]
    pub updated_at: i64,
    #[ts(type = "number | null")]
    pub last_used_at: Option<i64>,
    /// Who used it last ([`SecretUse::by`]).
    pub last_used_by: Option<String>,
}

/// `POST /api/secrets`.
#[derive(Debug, Clone, Default, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NewSecret {
    pub name: String,
    #[serde(default)]
    #[ts(optional)]
    pub description: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub projects: Option<Vec<String>>,
    #[serde(default)]
    #[ts(optional)]
    pub personas: Option<Vec<String>>,
    pub value: String,
}

/// `PATCH /api/secrets/{id}`: what is given changes; a value replaces the stored one.
#[derive(Debug, Clone, Default, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SecretPatch {
    #[serde(default)]
    #[ts(optional)]
    pub description: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub projects: Option<Vec<String>>,
    #[serde(default)]
    #[ts(optional)]
    pub personas: Option<Vec<String>>,
    #[serde(default)]
    #[ts(optional)]
    pub value: Option<String>,
}

/// One use of a secret (the audit list).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SecretUse {
    #[ts(type = "number")]
    pub id: i64,
    pub secret_id: String,
    #[ts(type = "number")]
    pub at: i64,
    /// Who: a session's title, or `workflow <name>`.
    pub by: String,
    /// How: the tool or node kind (`run_with_secrets`, `http.request`).
    pub how: String,
    pub session_id: Option<String>,
    pub run_id: Option<String>,
    /// The remote instance the value was forwarded to, for one call of a session running there (PDT-637); None:
    /// used on this instance.
    #[serde(default)]
    pub instance: Option<String>,
}

/// Who wants to use a secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum User<'a> {
    /// An agent session: its project and persona.
    Agent { project: &'a str, persona: Option<&'a str> },
    /// A workflow run, on behalf of a project (the host project for host and personal workflows).
    Workflow { project: &'a str },
}

impl Secret {
    /// Whether `who` may use it.
    pub fn allows(&self, who: User<'_>) -> bool {
        let in_projects = |p: &str| self.projects.is_empty() || self.projects.iter().any(|x| x == p);
        match who {
            User::Agent { project, persona } => {
                in_projects(project)
                    && (self.personas.is_empty() || persona.is_some_and(|p| self.personas.iter().any(|x| x == p)))
            }
            User::Workflow { project } => in_projects(project),
        }
    }
}

/// A secret's name, trimmed: letters, digits, `_` and `-`, starting with a letter (it goes in `{{secret.<name>}}`
/// and `secret:<name>`).
pub fn valid_name(name: &str) -> Result<String, String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("the secret's name is empty".into());
    }
    if n.len() > MAX_NAME {
        return Err(format!("the secret's name is longer than {MAX_NAME} characters"));
    }
    if !n.starts_with(|c: char| c.is_ascii_alphabetic())
        || !n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(format!(
            "{n:?} is not a secret name: use letters, digits, _ and -, starting with a letter (GITHUB_TOKEN)"
        ));
    }
    Ok(n.to_string())
}

/// A value PDT can keep (and redact).
pub fn valid_value(value: &str) -> Result<(), String> {
    if value.trim().is_empty() {
        return Err("the secret's value is empty".into());
    }
    if value.chars().count() < MIN_VALUE_LEN {
        return Err(format!("the secret's value is shorter than {MIN_VALUE_LEN} characters: too short to redact"));
    }
    if value.len() > MAX_VALUE_LEN {
        return Err(format!("the secret's value is longer than {} KB", MAX_VALUE_LEN / 1024));
    }
    Ok(())
}

pub fn valid_description(d: &str) -> Result<String, String> {
    let d = d.trim();
    if d.len() > MAX_DESCRIPTION {
        return Err(format!("the description is longer than {MAX_DESCRIPTION} characters"));
    }
    Ok(d.to_string())
}

/// What stands in for a secret's value.
pub fn placeholder(name: &str) -> String {
    format!("[secret:{name}]")
}

/// The secret an environment value names (`secret:<name>`).
pub fn env_ref(v: &str) -> Option<&str> {
    v.trim().strip_prefix("secret:").map(str::trim).filter(|n| !n.is_empty())
}

/// The secret a `{"$secret": "<name>"}` object names.
pub fn json_ref(v: &Value) -> Option<&str> {
    let m = v.as_object().filter(|m| m.len() == 1)?;
    m.get("$secret")?.as_str().map(str::trim).filter(|s| !s.is_empty())
}

/// Where a secret tool writes or runs (PDT-404): `given` under `base`, the session's checkout (relative, or absolute
/// inside it; none is `base` itself), with no `..` and no `.git` folder in it. Lexical only: pdt-api then checks
/// the folders on disk, so a symlink can't lead it out.
pub fn checkout_path(base: &Path, given: Option<&str>) -> Result<PathBuf, String> {
    let Some(g) = given.map(str::trim).filter(|g| !g.is_empty()) else { return Ok(base.to_path_buf()) };
    let p = Path::new(g);
    let rel = if p.is_absolute() {
        p.strip_prefix(base).map_err(|_| format!("{g} is outside this session's folder ({})", base.display()))?
    } else {
        p
    };
    let mut out = base.to_path_buf();
    for c in rel.components() {
        match c {
            Component::CurDir => {}
            Component::Normal(n) if n.eq_ignore_ascii_case(".git") => {
                return Err(format!("{g} is in a .git folder: secret tools never write there"));
            }
            Component::Normal(n) => out.push(n),
            Component::ParentDir => {
                return Err(format!("{g} goes up with ..: give a path inside this session's folder"));
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(format!("{g} is outside this session's folder ({})", base.display()));
            }
        }
    }
    Ok(out)
}

/// The secrets `{{secret.<name>}}` names in `s`, in order.
pub fn template_names(s: &str) -> Vec<String> {
    let mut out = vec![];
    let mut rest = s;
    while let Some(start) = rest.find("{{") {
        let Some(len) = rest[start..].find("}}") else { break };
        if let Some(n) = rest[start + 2..start + len].trim().strip_prefix("secret.") {
            out.push(n.trim().to_string());
        }
        rest = &rest[start + len + 2..];
    }
    out
}

/// `s` with each `{{secret.<name>}}` replaced by `values[name]` (a name missing from `values` stays as written).
pub fn fill_template(s: &str, values: &HashMap<String, String>) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(start) = rest.find("{{") {
        let Some(len) = rest[start..].find("}}") else { break };
        out.push_str(&rest[..start]);
        let whole = &rest[start..start + len + 2];
        let value = rest[start + 2..start + len].trim().strip_prefix("secret.").and_then(|n| values.get(n.trim()));
        out.push_str(value.map(String::as_str).unwrap_or(whole));
        rest = &rest[start + len + 2..];
    }
    out.push_str(rest);
    out
}

/// The secrets a JSON value names: `{{secret.<name>}}` in its strings (which must exist), and `{"$secret": ...}`
/// references (which may also name a connection, PDT's older use of them: those are left alone).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Named {
    pub templates: Vec<String>,
    pub refs: Vec<String>,
}

pub fn names_in(v: &Value) -> Named {
    fn walk(v: &Value, out: &mut Named) {
        if let Some(n) = json_ref(v) {
            out.refs.push(n.to_string());
            return;
        }
        match v {
            Value::String(s) => out.templates.extend(template_names(s)),
            Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
            Value::Object(m) => m.values().for_each(|x| walk(x, out)),
            _ => {}
        }
    }
    let mut out = Named::default();
    walk(v, &mut out);
    for l in [&mut out.templates, &mut out.refs] {
        l.sort();
        l.dedup();
    }
    out
}

/// A node's `config` resolved against its run's `ctx`, with the config's own secret references filled in from
/// `values` (keyed by name as written): `{{secret.<name>}}` in the same single pass as every other reference, so text
/// a reference brings in (a trigger's payload, a ticket, an earlier step's output) is never read as a reference, and
/// `{"$secret": "<name>"}` only where the config itself has one. References under `keep` stay as written, and so do
/// `$secret` references to names not in `values` (a connection's, for an integration's nodes).
pub fn resolve_with_secrets(config: &Value, ctx: &Value, keep: &[&str], values: &HashMap<String, String>) -> Value {
    let mut ctx = ctx.clone();
    if let Value::Object(m) = &mut ctx {
        m.insert("secret".into(), serde_json::to_value(values).unwrap_or_default());
    }
    let resolved = crate::workflow::refs::resolve_keeping(config, &ctx, keep);
    place_refs(config, resolved, values)
}

/// `resolved` with each `$secret` reference of `config` (at the same place: resolving changes strings only) filled in.
fn place_refs(config: &Value, resolved: Value, values: &HashMap<String, String>) -> Value {
    if let Some(n) = json_ref(config)
        && let Some(v) = values.get(n)
    {
        return Value::String(v.clone());
    }
    match (config, resolved) {
        (Value::Object(c), Value::Object(mut r)) => {
            for (k, cv) in c {
                if let Some(rv) = r.get_mut(k) {
                    *rv = place_refs(cv, rv.take(), values);
                }
            }
            Value::Object(r)
        }
        (Value::Array(c), Value::Array(r)) => Value::Array(
            r.into_iter()
                .enumerate()
                .map(|(i, rv)| match c.get(i) {
                    Some(cv) => place_refs(cv, rv, values),
                    None => rv,
                })
                .collect(),
        ),
        (_, r) => r,
    }
}

/// Every known secret's value, to replace by its [`placeholder`] wherever text is stored, shown or logged. Shared
/// (one per pdtd) by the store, the API and the log writer; pdt-api keeps it in step with the keychain.
///
/// Each value is matched as it is and in the forms a command most often turns it into ([`forms`]): written inside a
/// JSON string, hex, URL-encoded and base64 (wherever it starts in the encoded text). It is a safety net, not a
/// guarantee: a value split up, reversed or encoded some other way still gets through.
#[derive(Default)]
pub struct Redactor {
    /// (form, what replaces it), longest form first, so a form holding another is replaced whole.
    known: RwLock<Vec<(String, String)>>,
    /// Each key's (value, the name its placeholder shows).
    names: RwLock<HashMap<String, (String, String)>>,
    /// Values no key holds any more (a secret changed or deleted), each with its name, still replaced: the old value
    /// can still be in a file an agent wrote or a transcript it reads back.
    retired: RwLock<HashMap<String, String>>,
}

impl Redactor {
    /// Knows `name`'s value (replacing an earlier one), shown as `[secret:<name>]`.
    pub fn set(&self, name: &str, value: &str) {
        self.set_labelled(name, value, name);
    }

    /// Knows `key`'s value (replacing an earlier one), shown as `[secret:<label>]`: for secrets PDT keeps for itself
    /// (a connection's, a login), whose keys mean nothing to the user.
    pub fn set_labelled(&self, key: &str, value: &str, label: &str) {
        let entry = (value.to_string(), label.to_string());
        if self.names.read().unwrap_or_else(|e| e.into_inner()).get(key) == Some(&entry) {
            return; // Known already (a poller reading the keychain again).
        }
        let mut names = self.names.write().unwrap_or_else(|e| e.into_inner());
        names.insert(key.to_string(), entry);
        self.rebuild(&names);
    }

    /// Forgets `name`.
    pub fn remove(&self, name: &str) {
        let mut names = self.names.write().unwrap_or_else(|e| e.into_inner());
        if names.remove(name).is_some() {
            self.rebuild(&names);
        }
    }

    /// Forgets `key`'s value as its value, but keeps replacing it (for the daemon's life), shown as before.
    pub fn retire(&self, key: &str) {
        let mut names = self.names.write().unwrap_or_else(|e| e.into_inner());
        if let Some((value, label)) = names.remove(key) {
            self.retired.write().unwrap_or_else(|e| e.into_inner()).insert(value, label);
            self.rebuild(&names);
        }
    }

    /// The value of `name`, when known.
    pub fn value(&self, name: &str) -> Option<String> {
        self.names.read().unwrap_or_else(|e| e.into_inner()).get(name).map(|(v, _)| v.clone())
    }

    fn rebuild(&self, names: &HashMap<String, (String, String)>) {
        let mut known = vec![];
        let retired = self.retired.read().unwrap_or_else(|e| e.into_inner());
        for (value, label) in names.values().map(|(v, l)| (v, l)).chain(retired.iter()) {
            let p = placeholder(label);
            known.extend(forms(value).into_iter().map(|f| (f, p.clone())));
        }
        known.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)).then_with(|| a.1.cmp(&b.1)));
        // The same value known twice (a login PDT keeps and a secret holding it too) is replaced one way.
        known.dedup_by(|a, b| a.0 == b.0);
        *self.known.write().unwrap_or_else(|e| e.into_inner()) = known;
    }

    pub fn is_empty(&self) -> bool {
        self.known.read().unwrap_or_else(|e| e.into_inner()).is_empty()
    }

    /// `s` with every known value replaced (borrowed when there is none in it). Safe on JSON text: a placeholder
    /// needs no escaping.
    pub fn text<'a>(&self, s: &'a str) -> Cow<'a, str> {
        let known = self.known.read().unwrap_or_else(|e| e.into_inner());
        let mut out = Cow::Borrowed(s);
        for (value, with) in known.iter() {
            if out.contains(value.as_str()) {
                out = Cow::Owned(out.replace(value.as_str(), with));
            }
        }
        out
    }

    /// `s` redacted, owned.
    pub fn string(&self, s: &str) -> String {
        self.text(s).into_owned()
    }

    /// `s`, the start of a longer text cut short (`cut`), redacted: also without what it ends in that could be the
    /// start of a value, so cutting never leaves part of one. Redact before cutting, else a value across the cut is
    /// left half there.
    pub fn string_cut(&self, s: &str, cut: bool) -> String {
        let mut out = self.string(s);
        if cut {
            let keep = out.len() - self.partial_end(&out);
            out.truncate(keep);
        }
        out
    }

    /// How many bytes at the end of `s` are the start of a known form (not all of it), the longest such.
    fn partial_end(&self, s: &str) -> usize {
        let known = self.known.read().unwrap_or_else(|e| e.into_inner());
        let mut best = 0;
        for (form, _) in known.iter() {
            let first = form.as_bytes()[0];
            let from = s.len().saturating_sub(form.len() - 1);
            let found = (from..s.len())
                .filter(|&i| s.as_bytes()[i] == first && s.is_char_boundary(i))
                .find(|&i| form.starts_with(&s[i..]));
            if let Some(i) = found {
                best = best.max(s.len() - i);
            }
        }
        best
    }

    /// `v` with every string (and key) redacted.
    pub fn json(&self, v: &Value) -> Value {
        if self.is_empty() {
            return v.clone();
        }
        match v {
            Value::String(s) => Value::String(self.string(s)),
            Value::Array(a) => Value::Array(a.iter().map(|x| self.json(x)).collect()),
            Value::Object(m) => Value::Object(m.iter().map(|(k, x)| (self.string(k), self.json(x))).collect()),
            other => other.clone(),
        }
    }

    /// `t` redacted, through JSON (for any serializable value: a typed event, a step's output).
    pub fn typed<T: Serialize + serde::de::DeserializeOwned + Clone>(&self, t: &T) -> T {
        if self.is_empty() {
            return t.clone();
        }
        match serde_json::to_value(t) {
            Ok(v) => serde_json::from_value(self.json(&v)).unwrap_or_else(|_| t.clone()),
            Err(_) => t.clone(),
        }
    }
}

/// The forms a value is matched in: as it is; inside a JSON string; hex (either case); URL-encoded; and base64 (standard
/// and URL-safe), whole with its padding and, for each of the three places it can start in a longer encoded text, the
/// part only it decides (all but a byte or two at either end). Forms too short to be told apart from ordinary text
/// are left out.
fn forms(value: &str) -> Vec<String> {
    let mut out = vec![value.to_string()];
    let escaped = serde_json::to_string(value).unwrap_or_default();
    out.push(escaped.trim_matches('"').to_string());
    let hex: String = value.bytes().map(|b| format!("{b:02x}")).collect();
    out.push(hex.to_uppercase());
    out.push(hex);
    out.push(url_encode(value));
    let bytes = value.as_bytes();
    for alphabet in [B64_STD, B64_URL] {
        out.push(base64(bytes, alphabet, true));
        for skip in 0..3.min(bytes.len()) {
            let rest = &bytes[skip..];
            let whole = rest.len() / 3 * 3;
            if whole >= MIN_B64_BYTES {
                out.push(base64(&rest[..whole], alphabet, false));
            }
        }
    }
    out.retain(|f| f.chars().count() >= MIN_VALUE_LEN);
    out.sort();
    out.dedup();
    out
}

/// The fewest of a value's bytes a base64 form must stand for (8 characters), so it is no common word.
const MIN_B64_BYTES: usize = 6;
const B64_STD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const B64_URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn base64(bytes: &[u8], alphabet: &[u8; 64], pad: bool) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
        for i in 0..=chunk.len() {
            out.push(alphabet[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
        if pad {
            out.extend(std::iter::repeat_n('=', 3 - chunk.len()));
        }
    }
    out
}

/// Every byte but the unreserved ones (`A-Z a-z 0-9 - . _ ~`) as `%XX`.
fn url_encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

// ---- sessions on a remote instance (PDT-637) ----

/// On the owner's Secrets page: the secrets a joined instance keeps for one of its projects, by name only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RemoteSecretSet {
    pub instance_id: String,
    pub instance_name: String,
    pub project_id: String,
    pub project_key: String,
    pub project_name: String,
    pub secrets: Vec<RemoteSecretName>,
}

/// A secret a joined instance keeps for a project, and its last use there as the instance reported it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RemoteSecretName {
    pub name: String,
    #[ts(type = "number | null")]
    pub last_used_at: Option<i64>,
    pub last_used_by: Option<String>,
}

/// Whether a secret kept on a remote instance is one of the remote project `project_id`'s own: only those named for
/// it (never one any project may use) serve its owner's sessions there.
pub fn for_remote_project(s: &Secret, project_id: &str) -> bool {
    s.projects.iter().any(|p| p == project_id)
}

/// The names the owner forwards its own values for: those the remote instance doesn't keep itself (it said so with
/// its last heartbeat), ignoring case as secret names do. The remote instance's own win on a name clash, so the
/// owner's value never crosses the link for those.
pub fn to_forward(names: &[String], kept_there: &[String]) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for n in names {
        let there = kept_there.iter().any(|k| k.eq_ignore_ascii_case(n));
        if !there && !out.iter().any(|o| o.eq_ignore_ascii_case(n)) {
            out.push(n.clone());
        }
    }
    out
}

/// The values a call of a session on a remote instance uses, as the remote instance puts them together.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteValues {
    /// By name as the call wrote it.
    pub values: HashMap<String, String>,
    /// The names it took from its own secrets for the project.
    pub local: Vec<String>,
    /// The names it took from the owner's, forwarded for this call.
    pub forwarded: Vec<String>,
}

/// The values for `names` on a remote instance: its own secret for the project when it keeps one by that name
/// (`local`, by name ignoring case), else the owner's forwarded one (`forwarded`, by name as written). A name in
/// neither fails with the owner's reason for not sending it (`refused`: unknown there, or not allowed for this
/// session), else as unknown.
pub fn remote_values(
    names: &[String],
    local: &HashMap<String, String>,
    forwarded: &HashMap<String, String>,
    refused: &HashMap<String, String>,
) -> Result<RemoteValues, String> {
    let mut out = RemoteValues::default();
    for n in names {
        if out.values.contains_key(n) {
            continue;
        }
        if let Some(v) = local.iter().find(|(k, _)| k.eq_ignore_ascii_case(n)).map(|(_, v)| v) {
            out.values.insert(n.clone(), v.clone());
            out.local.push(n.clone());
        } else if let Some(v) = forwarded.get(n) {
            out.values.insert(n.clone(), v.clone());
            out.forwarded.push(n.clone());
        } else {
            return Err(refused.get(n).cloned().unwrap_or_else(|| {
                format!(
                    "no secret is called {n}: the user adds it in Settings → Secrets (agents ask with request_secret), \
                     or to the project on the instance it runs on"
                )
            }));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn names(l: &[&str]) -> Vec<String> {
        l.iter().map(|s| s.to_string()).collect()
    }

    fn map(l: &[(&str, &str)]) -> HashMap<String, String> {
        l.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn only_secrets_named_for_the_remote_project_serve_it() {
        let mut s = Secret {
            id: "1".into(),
            name: "CERT".into(),
            description: String::new(),
            projects: vec![],
            personas: vec![],
            created_at: 0,
            updated_at: 0,
            last_used_at: None,
            last_used_by: None,
        };
        assert!(!for_remote_project(&s, "val"), "one any project may use stays this instance's");
        s.projects = vec!["other".into(), "val".into()];
        assert!(for_remote_project(&s, "val"));
        assert!(!for_remote_project(&s, "va"));
    }

    #[test]
    fn the_owner_forwards_only_what_the_remote_instance_doesnt_keep() {
        let got = to_forward(&names(&["NPM_TOKEN", "CERT", "npm_token", "API"]), &names(&["cert"]));
        assert_eq!(got, names(&["NPM_TOKEN", "API"]));
        assert_eq!(to_forward(&names(&["A"]), &[]), names(&["A"]));
    }

    #[test]
    fn the_remote_instances_own_secret_wins_a_name_clash() {
        let local = map(&[("cert", "local-cert-value")]);
        let forwarded = map(&[("CERT", "owner-cert-value"), ("NPM_TOKEN", "owner-npm-value")]);
        let got = remote_values(&names(&["CERT", "NPM_TOKEN", "CERT"]), &local, &forwarded, &HashMap::new()).unwrap();
        assert_eq!(got.values, map(&[("CERT", "local-cert-value"), ("NPM_TOKEN", "owner-npm-value")]));
        assert_eq!((got.local, got.forwarded), (names(&["CERT"]), names(&["NPM_TOKEN"])));
    }

    #[test]
    fn a_name_neither_end_has_fails_with_the_owners_reason() {
        let refused = map(&[("API", "the secret API may not be used here")]);
        let err = remote_values(&names(&["API"]), &HashMap::new(), &HashMap::new(), &refused).unwrap_err();
        assert_eq!(err, "the secret API may not be used here");
        let err = remote_values(&names(&["NOPE"]), &HashMap::new(), &HashMap::new(), &refused).unwrap_err();
        assert!(err.starts_with("no secret is called NOPE"), "{err}");
    }

    #[test]
    fn secret_tools_stay_in_the_checkout() {
        let base = std::env::temp_dir().join("pdt-checkout");
        assert_eq!(checkout_path(&base, None).unwrap(), base);
        assert_eq!(checkout_path(&base, Some("  ")).unwrap(), base);
        assert_eq!(checkout_path(&base, Some("./web/.env")).unwrap(), base.join("web").join(".env"));
        let inside = base.join("a.env");
        assert_eq!(checkout_path(&base, inside.to_str()).unwrap(), inside);
        // Out of it: up, elsewhere, or into git's own files (its hooks and config run commands).
        for bad in ["../x", "a/../../x", ".git/config", "sub/.GIT/hooks/pre-commit", ".git"] {
            assert!(checkout_path(&base, Some(bad)).is_err(), "{bad}");
        }
        let outside = std::env::temp_dir().join("elsewhere").join(".zshrc");
        assert!(checkout_path(&base, outside.to_str()).is_err());
        let sibling = std::env::temp_dir().join("pdt-checkout-2").join("x");
        assert!(checkout_path(&base, sibling.to_str()).is_err());
    }

    fn secret(projects: &[&str], personas: &[&str]) -> Secret {
        Secret {
            id: "s1".into(),
            name: "TOKEN".into(),
            description: String::new(),
            projects: projects.iter().map(|s| s.to_string()).collect(),
            personas: personas.iter().map(|s| s.to_string()).collect(),
            created_at: 1,
            updated_at: 1,
            last_used_at: None,
            last_used_by: None,
        }
    }

    #[test]
    fn names_are_identifiers() {
        assert_eq!(valid_name(" GITHUB_TOKEN ").unwrap(), "GITHUB_TOKEN");
        assert_eq!(valid_name("npm-token2").unwrap(), "npm-token2");
        for bad in ["", "1abc", "a.b", "a b", "tok$", &"a".repeat(65)] {
            assert!(valid_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn values_are_long_enough_to_redact() {
        assert!(valid_value("abcdef").is_ok());
        assert!(valid_value("abcde").is_err());
        assert!(valid_value("      ").is_err());
        assert!(valid_value(&"x".repeat(MAX_VALUE_LEN + 1)).is_err());
    }

    #[test]
    fn access_is_by_project_and_persona() {
        let any = secret(&[], &[]);
        assert!(any.allows(User::Agent { project: "p", persona: None }));
        assert!(any.allows(User::Workflow { project: "p" }));
        let p = secret(&["p"], &[]);
        assert!(p.allows(User::Agent { project: "p", persona: Some("coder") }));
        assert!(!p.allows(User::Agent { project: "q", persona: None }));
        assert!(!p.allows(User::Workflow { project: "q" }));
        let coder = secret(&[], &["coder"]);
        assert!(coder.allows(User::Agent { project: "q", persona: Some("coder") }));
        assert!(!coder.allows(User::Agent { project: "q", persona: Some("qa") }));
        assert!(!coder.allows(User::Agent { project: "q", persona: None }), "a plain session is no persona");
        assert!(coder.allows(User::Workflow { project: "q" }), "workflows are held to the projects only");
    }

    #[test]
    fn references() {
        assert_eq!(env_ref("secret:TOKEN"), Some("TOKEN"));
        assert_eq!(env_ref(" secret: TOKEN "), Some("TOKEN"));
        assert_eq!(env_ref("TOKEN"), None);
        assert_eq!(env_ref("secret:"), None);
        assert_eq!(json_ref(&json!({"$secret": "A"})), Some("A"));
        assert_eq!(json_ref(&json!({"$secret": "A", "x": 1})), None);
        assert_eq!(template_names("Bearer {{secret.A}} and {{ secret.B }} {{steps.x}}"), vec!["A", "B"]);
    }

    #[test]
    fn fills_templates_and_references() {
        let values: HashMap<String, String> = [("A".to_string(), "aaaaaa".to_string())].into();
        assert_eq!(
            fill_template("Bearer {{secret.A}} {{secret.B}} {{x}}", &values),
            "Bearer aaaaaa {{secret.B}} {{x}}"
        );
        let v = json!({"h": {"Authorization": "Bearer {{ secret.A }}"}, "b": [{"$secret": "A"}, {"$secret": "conn"}]});
        assert_eq!(names_in(&v), Named { templates: vec!["A".into()], refs: vec!["A".into(), "conn".into()] });
        assert_eq!(
            resolve_with_secrets(&v, &json!({}), &[], &values),
            json!({"h": {"Authorization": "Bearer aaaaaa"}, "b": ["aaaaaa", {"$secret": "conn"}]})
        );
    }

    #[test]
    fn references_that_come_in_as_data_are_never_filled() {
        let values: HashMap<String, String> = [("A".to_string(), "aaaaaa".to_string())].into();
        let ctx = json!({"trigger": {
            "text": "see {{secret.A}}",
            "obj": {"$secret": "A"},
            "list": [{"$secret": "A"}],
        }});
        let config = json!({
            "auth": "Bearer {{secret.A}} for {{trigger.text}}",
            "whole": "{{trigger.text}}",
            "obj": "{{trigger.obj}}",
            "list": "{{trigger.list}}",
            "mine": {"$secret": "A"},
            "wait": "{{event.pr}}",
        });
        assert_eq!(
            resolve_with_secrets(&config, &ctx, &["event"], &values),
            json!({
                "auth": "Bearer aaaaaa for see {{secret.A}}",
                "whole": "see {{secret.A}}",
                "obj": {"$secret": "A"},
                "list": [{"$secret": "A"}],
                "mine": "aaaaaa",
                "wait": "{{event.pr}}",
            })
        );
    }

    #[test]
    fn redacts_known_values_longest_first() {
        let r = Redactor::default();
        assert_eq!(r.text("nothing"), "nothing");
        r.set("SHORT", "abcdef");
        r.set("LONG", "abcdef-123456");
        assert_eq!(r.text("x abcdef-123456 y abcdef"), "x [secret:LONG] y [secret:SHORT]");
        assert!(matches!(r.text("clean"), Cow::Borrowed(_)));
        r.remove("LONG");
        assert_eq!(r.text("abcdef-123456"), "[secret:SHORT]-123456");
        assert_eq!(r.value("SHORT").as_deref(), Some("abcdef"));
    }

    #[test]
    fn a_retired_value_stays_redacted_but_is_no_value() {
        let r = Redactor::default();
        r.set_labelled("secret:1", "old-value-123", "TOKEN");
        // A new value: the old one is retired first, as the vault does.
        r.retire("secret:1");
        r.set_labelled("secret:1", "new-value-456", "TOKEN");
        assert_eq!(r.text("old-value-123 new-value-456"), "[secret:TOKEN] [secret:TOKEN]");
        assert_eq!(r.value("secret:1").as_deref(), Some("new-value-456"));
        // Deleted: no value, still redacted.
        r.retire("secret:1");
        assert_eq!(r.value("secret:1"), None);
        assert_eq!(r.text("old-value-123 new-value-456"), "[secret:TOKEN] [secret:TOKEN]");
        assert!(!r.is_empty());
    }

    #[test]
    fn redacts_values_written_inside_json() {
        let r = Redactor::default();
        r.set("Q", "pa\"ss\\word");
        let text = serde_json::to_string(&json!({"out": "the pa\"ss\\word is"})).unwrap();
        let red = r.string(&text);
        assert_eq!(serde_json::from_str::<Value>(&red).unwrap(), json!({"out": "the [secret:Q] is"}));
        assert_eq!(r.json(&json!({"a": ["pa\"ss\\word"]})), json!({"a": ["[secret:Q]"]}));
    }

    #[test]
    fn encodes_like_the_tools_do() {
        // `printf %s … | base64`, `| xxd -p`, `| base64 -w0`.
        assert_eq!(base64(b"hunter2-value", B64_STD, true), "aHVudGVyMi12YWx1ZQ==");
        assert_eq!(base64(b"ab?", B64_STD, true), "YWI/");
        assert_eq!(base64(b"ab?", B64_URL, true), "YWI_");
        assert_eq!(base64(b"ab", B64_STD, false), "YWI");
        assert_eq!(url_encode("a b/c~"), "a%20b%2Fc~");
    }

    #[test]
    fn redacts_common_encodings() {
        let r = Redactor::default();
        r.set("T", "hunter2-value");
        assert_eq!(r.string("x 68756e746572322d76616c7565 y"), "x [secret:T] y");
        assert_eq!(r.string("68756E746572322D76616C7565"), "[secret:T]");
        assert_eq!(r.string("aHVudGVyMi12YWx1ZQ=="), "[secret:T]");
        r.set("U", "p@ss word/1");
        assert_eq!(r.string("?pw=p%40ss%20word%2F1&x"), "?pw=[secret:U]&x");
        // `echo "$T" | base64` (a newline after it), and the value anywhere in a longer encoded text: whatever is
        // left beside the placeholder stands for a byte or two at most.
        for text in ["hunter2-value\n", "a hunter2-value b", "ab hunter2-value", "abc:hunter2-value:abc"] {
            let enc = base64(text.as_bytes(), B64_STD, true);
            let red = r.string(&enc);
            assert!(red.contains("[secret:T]"), "{text}: {red}");
            assert!(red.replace("[secret:T]", "").len() <= enc.len() - 12, "{text}: {red}");
        }
    }

    #[test]
    fn short_values_have_no_short_base64_forms() {
        assert!(forms("abcdef").iter().all(|f| f.len() >= MIN_VALUE_LEN));
        assert!(!forms("abcdefg").iter().any(|f| f.len() < 8 && f != "abcdefg"));
    }

    #[test]
    fn cutting_leaves_no_part_of_a_value() {
        let r = Redactor::default();
        r.set("T", "hunter2-value");
        assert_eq!(r.string_cut("out: hunter2-value and hunt", true), "out: [secret:T] and ");
        assert_eq!(r.string_cut("out: aHVudGVy", true), "out: ");
        assert_eq!(r.string_cut("out: hunt", false), "out: hunt", "a whole text keeps its end");
        assert_eq!(r.string_cut("nothing here", true), "nothing here");
    }

    #[test]
    fn labels() {
        let r = Redactor::default();
        r.set_labelled("connection:1", "conn-secret-1", "connection");
        assert_eq!(r.string("x conn-secret-1"), "x [secret:connection]");
        r.set("A", "conn-secret-1");
        assert_eq!(r.string("conn-secret-1"), "[secret:A]", "one value, one placeholder (the first by name)");
    }
}

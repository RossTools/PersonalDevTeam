//! Git worktree records. Validation here is a fast pre-check; `git check-ref-format` is the final word.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Worktree {
    pub id: String,
    pub project_id: String,
    pub branch: String,
    /// Absolute path, native separators.
    pub path: String,
    pub base_commit: String,
    #[ts(type = "number")]
    pub created_at: i64,
    /// The folder is gone (removed outside PDT). Filled in by the API, never stored.
    #[serde(default)]
    pub missing: bool,
    /// The remote instance it is on (a remote attempt's, on the project's owner; `path` is on that instance); None:
    /// this instance.
    #[serde(default)]
    pub instance: Option<crate::placement::InstanceRef>,
}

impl Worktree {
    /// Its folder on this instance. None for one on a remote instance: its `path` is the one that instance reported,
    /// never a folder to read, run in or clean here (PDT-941).
    pub fn local_path(&self) -> Option<PathBuf> {
        self.instance.is_none().then(|| PathBuf::from(&self.path))
    }
}

#[derive(Debug, Clone, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NewWorktree {
    pub branch: String,
    /// Branch or commit to start from; defaults to the project's base branch.
    #[serde(default)]
    #[ts(optional)]
    pub base: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ValidWorktree {
    pub branch: String,
    pub base: Option<String>,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum WorktreeValidationError {
    #[error("branch name must not be empty")]
    EmptyBranch,
    #[error("invalid branch name: {0}")]
    InvalidBranch(String),
}

impl NewWorktree {
    pub fn validate(&self) -> Result<ValidWorktree, WorktreeValidationError> {
        let branch = self.branch.trim();
        if branch.is_empty() {
            return Err(WorktreeValidationError::EmptyBranch);
        }
        // One rule for every branch PDT takes (git's, capped); `HEAD` is a name git takes but a worktree can't use.
        if !crate::branch_name::valid_branch_name(branch) || branch == "HEAD" {
            return Err(WorktreeValidationError::InvalidBranch(branch.into()));
        }
        let base = self.base.as_deref().map(str::trim).filter(|b| !b.is_empty()).map(String::from);
        Ok(ValidWorktree { branch: branch.into(), base })
    }
}

/// Directory (relative to the repo root) that holds a project's worktrees. pdt-git keeps it in `.git/info/exclude`.
pub const WORKTREES_DIR: &str = ".worktrees";

/// `<repo>/.worktrees/<branch, with '/' replaced by '-'>`.
pub fn worktree_path(repo_root: &Path, branch: &str) -> PathBuf {
    repo_root.join(WORKTREES_DIR).join(branch.replace('/', "-"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nw(branch: &str, base: Option<&str>) -> NewWorktree {
        NewWorktree { branch: branch.into(), base: base.map(Into::into) }
    }

    #[test]
    fn trims_and_defaults_base() {
        assert_eq!(
            nw(" feature/x ", Some(" ")).validate().unwrap(),
            ValidWorktree { branch: "feature/x".into(), base: None }
        );
        assert_eq!(nw("a", Some("dev")).validate().unwrap().base.as_deref(), Some("dev"));
    }

    #[test]
    fn rejects_bad_branch_names() {
        assert_eq!(nw("  ", None).validate(), Err(WorktreeValidationError::EmptyBranch));
        for bad in [
            "has space",
            "-flag",
            "a..b",
            "x.lock",
            "a~b",
            "a^b",
            "a:b",
            "a?b",
            "a*b",
            "a[b",
            "a\\b",
            "a@{b",
            "a/",
            "/a",
            "a//b",
            "a.",
            "HEAD",
            "@",
            ".a",
            "a/.b",
            "a.lock/b",
            "tab\tin",
            "nbsp\u{a0}in",
        ] {
            assert!(matches!(nw(bad, None).validate(), Err(WorktreeValidationError::InvalidBranch(_))), "{bad}");
        }
        let long = "a".repeat(crate::branch_name::MAX_BRANCH + 1);
        assert!(matches!(nw(&long, None).validate(), Err(WorktreeValidationError::InvalidBranch(_))));
    }

    #[test]
    fn a_remote_worktree_has_no_folder_here() {
        let mut wt = Worktree {
            id: "w".into(),
            project_id: "p".into(),
            branch: "b".into(),
            path: std::env::temp_dir().to_string_lossy().into_owned(),
            base_commit: String::new(),
            created_at: 0,
            missing: false,
            instance: None,
        };
        assert_eq!(wt.local_path(), Some(std::env::temp_dir()));
        wt.instance =
            Some(crate::placement::InstanceRef { id: "i".into(), name: "win-box".into(), last_seen_at: None });
        assert_eq!(wt.local_path(), None);
    }

    #[test]
    fn path_is_inside_the_repo() {
        let repo = Path::new("work").join("my repo");
        assert_eq!(worktree_path(&repo, "feature/x"), repo.join(".worktrees").join("feature-x"));
    }
}

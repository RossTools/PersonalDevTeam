//! GitHub Actions as a CI provider (PDT-242): a branch's workflow runs, their jobs and logs, re-runs, starting a
//! workflow by hand (`workflow_dispatch`), and the merge queue's runs, through the same signed-in [`GithubApi`] as
//! the forge. The GitHub plugin registers it as GitHub's own CI.

use crate::transport::encode;
use crate::{
    CI_DIRS, GhError, GithubApi, RUN_LIMIT, failed, job_list, log_tail_lines, parse_runs, parse_workflow_run, s,
};
use pdt_core::pr::{CiJob, CiRun, CiState, GITHUB_ACTIONS};
use pdt_core::workflow_runs::WorkflowRun;
use pdt_forge::ci::numeric_id;
use pdt_forge::{CiCapabilities, CiConfig, CiProvider, ForgeError, JobsRetryError};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

/// What Actions can do: everything but report on branches without a pull request (PDT reads it for one's head).
pub const CAPABILITIES: CiCapabilities =
    CiCapabilities { branches: false, logs: true, retry: true, retry_jobs: true, trigger: true, merge_queue: true };

pub struct GithubActions {
    api: Arc<GithubApi>,
}

/// How many of a workflow's completed runs one look reads (PDT-292): a check every half hour sees far fewer.
const WORKFLOW_RUN_LIMIT: u32 = 50;

impl GithubActions {
    pub fn new(api: Arc<GithubApi>) -> Self {
        Self { api }
    }

    /// The workflow's id for the API: its file name (`release.yml`) or id as given, else the one whose name
    /// (`release`) it is.
    fn workflow_id(&self, repo: &str, workflow: &str) -> Result<String, ForgeError> {
        let w = workflow.trim();
        let file = w.rsplit('/').next().unwrap_or(w);
        if file.ends_with(".yml") || file.ends_with(".yaml") || w.chars().all(|c| c.is_ascii_digit()) {
            return Ok(file.to_string());
        }
        let v = self.api.get(&format!("repos/{repo}/actions/workflows?per_page=100"))?;
        let list = v["workflows"].as_array().ok_or_else(|| GhError::BadAnswer("no workflows".into()))?;
        list.iter()
            .find(|x| x["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(w)))
            .and_then(|x| x["id"].as_u64())
            .map(|id| id.to_string())
            .ok_or_else(|| ForgeError::Failed(format!("{repo} has no workflow named {w:?}")))
    }
}

/// A job of a jobs answer.
pub fn parse_job(j: &Value) -> Option<CiJob> {
    let state = match CiRun::state_of(j["status"].as_str().unwrap_or(""), j["conclusion"].as_str().unwrap_or("")) {
        // Only these fail a run; another conclusion (`action_required`) is not a failure to fix.
        CiState::Failed if !failed(j) => CiState::Cancelled,
        st => st,
    };
    Some(CiJob {
        id: j["id"].as_u64()?.to_string(),
        name: s(j, "name"),
        state,
        url: s(j, "html_url"),
        key: None,
        // GitHub re-runs a finished job of a finished run (with the jobs it needs).
        retryable: j["status"].as_str() == Some("completed"),
    })
}

/// Whether run `r` is of a branch of `repo` itself, not of a fork's (its `head_repository`). A pull request's run
/// without one is a deleted fork's (one from the repository always names it); another run without one is taken as
/// the repository's.
fn own_head(r: &Value, repo: &str) -> bool {
    match r["head_repository"]["full_name"].as_str() {
        Some(n) => n.eq_ignore_ascii_case(repo),
        None => !r["event"].as_str().is_some_and(|e| e.starts_with("pull_request")),
    }
}

/// A run's id in an API path: a number (PDT-756).
fn run_id(id: &str) -> Result<&str, ForgeError> {
    numeric_id("GitHub Actions", "run", id)
}

impl CiProvider for GithubActions {
    fn id(&self) -> &str {
        GITHUB_ACTIONS
    }
    fn label(&self) -> &str {
        "GitHub Actions"
    }
    fn capabilities(&self) -> CiCapabilities {
        CAPABILITIES
    }
    fn config_paths(&self) -> CiConfig {
        CiConfig::Paths(CI_DIRS)
    }
    /// The branch's recent runs, whatever their commit (one conditional read, unchanged while no run is). GitHub
    /// matches `branch` on the head's branch name, a fork's pull request's included (its `main`, or a branch named
    /// like this one): only runs of the repository's own branch are kept (PDT-827).
    fn runs(&self, repo: &str, branch: &str, _sha: Option<&str>) -> Result<Vec<CiRun>, ForgeError> {
        let path = format!("repos/{repo}/actions/runs?branch={}&per_page={RUN_LIMIT}", encode(branch));
        let mut v = self.api.get(&path)?;
        if let Some(list) = v["workflow_runs"].as_array_mut() {
            list.retain(|r| own_head(r, repo));
        }
        Ok(parse_runs(&v)?)
    }
    fn jobs(&self, repo: &str, run: &CiRun) -> Result<Vec<CiJob>, ForgeError> {
        let (id, attempt) = (run_id(&run.id)?, run.attempt);
        let v = self.api.get(&format!("repos/{repo}/actions/runs/{id}/attempts/{attempt}/jobs?per_page=100"))?;
        Ok(job_list(&v)?.iter().filter_map(parse_job).collect())
    }
    fn job_log_tail(&self, repo: &str, _run: &CiRun, job: &CiJob, lines: usize) -> Result<String, ForgeError> {
        let path = format!("repos/{repo}/actions/jobs/{}/logs", numeric_id(self.label(), "job", &job.id)?);
        match self.api.call("GET", &path, None, false) {
            Ok(res) => Ok(log_tail_lines(&res.body, lines)),
            // Logs expire (and a job that never started has none): say so instead of failing.
            Err(GhError::Status(404 | 410, _)) => Ok("(no log: GitHub has none for this job)".into()),
            Err(e) => Err(e.into()),
        }
    }
    fn retry(&self, repo: &str, run: &CiRun, failed_only: bool) -> Result<(), ForgeError> {
        let what = if failed_only { "rerun-failed-jobs" } else { "rerun" };
        self.api.send_json("POST", &format!("repos/{repo}/actions/runs/{}/{what}", run_id(&run.id)?), json!({}))?;
        Ok(())
    }
    /// One job on its own (`POST /actions/jobs/{id}/rerun`): GitHub runs it again with the jobs it needs, in a new
    /// attempt of its run. Once that attempt runs, GitHub re-runs no other job of the run until it finishes, so more
    /// than one job are the run's failed jobs together (`rerun-failed-jobs`), when they are exactly those; others are
    /// refused.
    fn retry_jobs(&self, repo: &str, run: &CiRun, job_ids: &[String]) -> Result<(), JobsRetryError> {
        if let [id] = job_ids {
            let path = format!("repos/{repo}/actions/jobs/{}/rerun", numeric_id(self.label(), "job", id)?);
            self.api.send_json("POST", &path, json!({})).map_err(ForgeError::from)?;
            return Ok(());
        }
        let jobs = self.jobs(repo, run)?;
        let failed: Vec<&str> = jobs.iter().filter(|j| j.state == CiState::Failed).map(|j| j.id.as_str()).collect();
        let mut asked: Vec<&str> = job_ids.iter().map(String::as_str).collect();
        asked.sort_unstable();
        asked.dedup();
        let mut all_failed = failed.clone();
        all_failed.sort_unstable();
        if asked != all_failed {
            let name = |id: &str| jobs.iter().find(|j| j.id == id).map_or(id.to_string(), |j| j.name.clone());
            let names = job_ids.iter().map(|id| name(id)).collect::<Vec<_>>().join(", ");
            return Err(ForgeError::Failed(format!(
                "GitHub re-runs one job of run {} at a time (another waits until the run's new attempt finishes), or \
                 all its failed jobs together: retry one of {names} now, or every failed job with `failed: true`",
                run.id
            ))
            .into());
        }
        self.retry(repo, run, true)?;
        Ok(())
    }
    /// `workflow_dispatch`: the workflow must declare it, and the token needs the Actions write permission. `workflow`
    /// is its file, id or name (a run's, PDT-984).
    fn trigger(
        &self,
        repo: &str,
        git_ref: &str,
        workflow: &str,
        inputs: &BTreeMap<String, String>,
    ) -> Result<(), ForgeError> {
        let id = self.workflow_id(repo, workflow)?;
        let path = format!("repos/{repo}/actions/workflows/{}/dispatches", encode(&id));
        match self.api.send_json("POST", &path, json!({"ref": git_ref, "inputs": inputs})) {
            Ok(_) => Ok(()),
            Err(GhError::Status(404, m)) => Err(ForgeError::Failed(format!(
                "GitHub has no workflow {workflow} in {repo} (or PDT's GitHub login can't start it): {m}"
            ))),
            Err(e) => Err(e.into()),
        }
    }
    fn workflow_runs(
        &self,
        repo: &str,
        workflow: &str,
        branch: Option<&str>,
        completed: bool,
    ) -> Result<Vec<WorkflowRun>, ForgeError> {
        let id = self.workflow_id(repo, workflow)?;
        let status = if completed { "status=completed&" } else { "" };
        let mut path =
            format!("repos/{repo}/actions/workflows/{}/runs?{status}per_page={WORKFLOW_RUN_LIMIT}", encode(&id));
        if let Some(b) = branch.map(str::trim).filter(|b| !b.is_empty()) {
            path.push_str(&format!("&branch={}", encode(b)));
        }
        let v = match self.api.get(&path) {
            Ok(v) => v,
            Err(GhError::Status(404, m)) => {
                return Err(ForgeError::Failed(format!("GitHub has no workflow {workflow} in {repo}: {m}")));
            }
            Err(e) => return Err(e.into()),
        };
        let list = v["workflow_runs"].as_array().ok_or_else(|| GhError::BadAnswer("no workflow_runs".into()))?;
        Ok(list.iter().filter_map(parse_workflow_run).collect())
    }
    fn workflow_run(&self, repo: &str, id: &str) -> Result<Option<WorkflowRun>, ForgeError> {
        // An id that isn't a number names no run.
        let Ok(id) = run_id(id) else { return Ok(None) };
        match self.api.get(&format!("repos/{repo}/actions/runs/{id}")) {
            Ok(v) => Ok(parse_workflow_run(&v)),
            Err(GhError::Status(404, _)) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
    fn queue_runs(&self, repo: &str) -> Result<Vec<CiRun>, ForgeError> {
        Ok(parse_runs(&self.api.get(&format!("repos/{repo}/actions/runs?event=merge_group&per_page={RUN_LIMIT}"))?)?)
    }
}

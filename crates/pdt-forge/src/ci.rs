//! CI providers (PDT-242): where a project's CI runs, apart from its forge. GitHub Actions (registered by the GitHub
//! forge plugin), the local CI command (`[ci] command`, the local forge's) and Buildkite (an integration) each are a
//! [`CiProvider`]; a project has a list of them (`.pdt/project.toml`'s `[ci] providers`, else its forge's own CI and
//! the CI integrations set up for it), and its badge and merge gate combine them. Blocking, as [`crate::Forge`] is.

use crate::ForgeError;
use pdt_core::pr::{CiJob, CiRun};
use pdt_core::workflow_runs::WorkflowRun;
use std::collections::BTreeMap;

/// What a CI provider can do beyond reading runs and their jobs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CiCapabilities {
    /// Its runs of a branch are read before the branch has a change request (Buildkite builds every pushed branch;
    /// GitHub Actions is read only for a change request's head).
    pub branches: bool,
    /// [`CiProvider::job_log_tail`].
    pub logs: bool,
    /// [`CiProvider::retry`].
    pub retry: bool,
    /// [`CiProvider::retry_jobs`] runs only the jobs named (else it runs every failed job again).
    pub retry_jobs: bool,
    /// [`CiProvider::trigger`].
    pub trigger: bool,
    /// [`CiProvider::queue_runs`]: the forge's merge queue runs here.
    pub merge_queue: bool,
}

impl CiCapabilities {
    /// Runs and jobs only.
    pub const NONE: CiCapabilities = CiCapabilities {
        branches: false,
        logs: false,
        retry: false,
        retry_jobs: false,
        trigger: false,
        merge_queue: false,
    };
}

/// Whether a repository has a provider's CI ([`CiProvider::config_paths`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CiConfig {
    /// Known without looking at the repository's files (the local CI command; a CI integration set up for the
    /// project).
    Known(bool),
    /// The repository has it when a commit has files under one of these folders (GitHub: `.github/workflows`), or one
    /// of these files (GitLab: `.gitlab-ci.yml`): it has CI to come even before its first run.
    Paths(&'static [&'static str]),
}

/// A CI provider. `repo` is the project's forge's name for the repository (GitHub's `owner/name`); providers set up
/// per project (Buildkite's pipelines, the local command) ignore it.
pub trait CiProvider: Send + Sync {
    /// Its id, which `[ci] providers` names and events carry (`github_actions`).
    fn id(&self) -> &str;
    /// Its name for people (`GitHub Actions`).
    fn label(&self) -> &str;
    fn capabilities(&self) -> CiCapabilities;
    /// Whether, and where, a repository keeps its configuration.
    fn config_paths(&self) -> CiConfig;
    /// Recent runs on `branch`; with `sha`, those of that commit (a provider may give others too: callers filter).
    fn runs(&self, repo: &str, branch: &str, sha: Option<&str>) -> Result<Vec<CiRun>, ForgeError>;
    /// The jobs of `run` (of its attempt).
    fn jobs(&self, repo: &str, run: &CiRun) -> Result<Vec<CiJob>, ForgeError>;
    /// The last `lines` lines of `job`'s log (of `run`), timestamps dropped ([`CiCapabilities::logs`]).
    fn job_log_tail(&self, _repo: &str, _run: &CiRun, _job: &CiJob, _lines: usize) -> Result<String, ForgeError> {
        unsupported(self.label(), "logs to read")
    }
    /// Runs `run` again: only its failed jobs with `failed_only` ([`CiCapabilities::retry`]).
    fn retry(&self, _repo: &str, _run: &CiRun, _failed_only: bool) -> Result<(), ForgeError> {
        unsupported(self.label(), "runs to retry")
    }
    /// Runs jobs of `run` again, by their ids ([`CiJob::id`], each [`CiJob::retryable`]): only those with
    /// [`CiCapabilities::retry_jobs`], else every failed job of the run ([`CiProvider::retry`]). Failing partway, the
    /// error says which ran again all the same.
    fn retry_jobs(&self, repo: &str, run: &CiRun, _job_ids: &[String]) -> Result<(), JobsRetryError> {
        Ok(self.retry(repo, run, true)?)
    }
    /// Starts `workflow` (an Actions workflow's file, a Buildkite pipeline) on `git_ref` with `inputs`
    /// ([`CiCapabilities::trigger`]).
    fn trigger(
        &self,
        _repo: &str,
        _git_ref: &str,
        _workflow: &str,
        _inputs: &BTreeMap<String, String>,
    ) -> Result<(), ForgeError> {
        unsupported(self.label(), "workflows to start")
    }
    /// Recent merge-queue runs in `repo` ([`CiCapabilities::merge_queue`]).
    fn queue_runs(&self, _repo: &str) -> Result<Vec<CiRun>, ForgeError> {
        unsupported(self.label(), "merge queue")
    }
    /// The recent runs of one workflow (its file name, `release.yml`, or its name), on `branch` or any, however they
    /// were started, newest first (PDT-292): only the completed ones with `completed`, else queued and running ones
    /// too (PDT-488).
    fn workflow_runs(
        &self,
        _repo: &str,
        _workflow: &str,
        _branch: Option<&str>,
        _completed: bool,
    ) -> Result<Vec<WorkflowRun>, ForgeError> {
        unsupported(self.label(), "workflow runs to read")
    }
    /// One run by its id, as its newest attempt stands (PDT-292); None when there is no such run.
    fn workflow_run(&self, _repo: &str, _id: &str) -> Result<Option<WorkflowRun>, ForgeError> {
        unsupported(self.label(), "workflow runs to read")
    }
}

/// A [`CiProvider::retry_jobs`] that failed, with the jobs it ran again before it did (by id).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{error}")]
pub struct JobsRetryError {
    pub retried: Vec<String>,
    pub error: ForgeError,
}

impl From<ForgeError> for JobsRetryError {
    fn from(error: ForgeError) -> Self {
        JobsRetryError { retried: vec![], error }
    }
}

fn unsupported<T>(provider: &str, what: &str) -> Result<T, ForgeError> {
    Err(ForgeError::Unsupported(format!("{provider} has no {what}")))
}

/// `id` as one segment of an API path when it is a number, as GitHub Actions' and GitLab's run and job ids are, else
/// refused: an id an agent gave (`../`, `?`, `#`) must not reach another endpoint of the same API (PDT-756).
pub fn numeric_id<'a>(provider: &str, what: &str, id: &'a str) -> Result<&'a str, ForgeError> {
    if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(id);
    }
    Err(ForgeError::Refused(format!("{provider} has no {what} {id:?}: its {what} ids are numbers")))
}

/// The failed jobs' names of `run` ([`CiProvider::jobs`]).
pub fn failed_job_names(p: &dyn CiProvider, repo: &str, run: &CiRun) -> Result<Vec<String>, ForgeError> {
    Ok(p.jobs(repo, run)?.into_iter().filter(|j| j.state == pdt_core::pr::CiState::Failed).map(|j| j.name).collect())
}

/// How many lines of a failed job's log `ci_failed_logs` gives.
pub const LOG_LINES: usize = 200;

/// The most characters of a job's log [`log_tail`] keeps: a minified line can be megabytes.
pub const LOG_CHARS: usize = 30_000;

/// The end of a job's log, as every provider's [`CiProvider::job_log_tail`] gives it: its last `keep` lines, each
/// through the provider's `clean_line` (its timestamps, overwritten progress) and without terminal escapes, at most
/// [`LOG_CHARS`] characters of them.
pub fn log_tail(raw: &str, keep: usize, clean_line: fn(&str) -> &str) -> String {
    let lines: Vec<&str> = raw.lines().collect();
    let skipped = lines.len().saturating_sub(keep);
    let mut out = String::new();
    for l in &lines[skipped..] {
        strip_escapes(clean_line(l), &mut out);
        out.push('\n');
    }
    let chars = out.chars().count();
    if chars > LOG_CHARS {
        out = out.chars().skip(chars - LOG_CHARS).collect();
    }
    if skipped > 0 {
        out = format!("… ({skipped} earlier lines)\n{out}");
    }
    out
}

/// Pushes `l` without its terminal escapes: colours (`ESC [ … m`) and other CSI sequences, and OSC/APC strings
/// (`ESC ] …` links, Buildkite's `ESC _ bk;t=… BEL` timestamps) up to their BEL or `ESC \`.
fn strip_escapes(l: &str, out: &mut String) {
    let mut chars = l.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('[') => {
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() || c == '~' || c == '@' {
                        break;
                    }
                }
            }
            Some(']' | '_' | 'P' | '^') => {
                while let Some(c) = chars.next() {
                    if c == '\u{7}' || (c == '\u{1b}' && chars.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            // A character set (`ESC ( B`).
            Some('(' | ')') => {
                chars.next();
            }
            // A two-character escape (`ESC =`) or a lone ESC at the end.
            _ => {}
        }
    }
}

pub mod testing {
    use super::*;
    use pdt_core::pr::CiState;
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// An in-memory CI provider for tests: set a branch's runs, a run's jobs and their logs; count the calls. By
    /// default it is GitHub Actions ([`FakeCi::actions`]).
    pub struct FakeCi {
        pub id: String,
        pub label: String,
        pub capabilities: Mutex<CiCapabilities>,
        pub config: CiConfig,
        /// Runs by branch.
        pub runs: Mutex<HashMap<String, Vec<CiRun>>>,
        pub queue: Mutex<Vec<CiRun>>,
        /// Jobs by run id: name and state.
        pub jobs: Mutex<HashMap<String, Vec<CiJob>>>,
        /// Logs by job id.
        pub logs: Mutex<HashMap<String, String>>,
        /// Reads of runs fail with this.
        pub error: Mutex<Option<String>>,
        /// Starts of workflows fail with this (reads don't).
        pub trigger_error: Mutex<Option<String>>,
        /// Workflows started: repo, workflow, ref, inputs.
        pub triggered: Mutex<Vec<Triggered>>,
        /// Runs retried: id, failed only.
        pub retried: Mutex<Vec<(String, bool)>>,
        /// Jobs retried on their own: the run's id and the jobs' ids.
        pub retried_jobs: Mutex<Vec<(String, Vec<String>)>>,
        /// `retry_jobs` runs only the first job again, then fails with this.
        pub retry_partway: Mutex<Option<String>>,
        /// Workflow runs, whatever their branch ([`CiProvider::workflow_runs`]): the newest attempt of each.
        pub workflow_runs: Mutex<Vec<WorkflowRun>>,
        pub calls: Mutex<Vec<String>>,
    }

    /// A workflow started ([`CiProvider::trigger`]): repo, workflow, ref, inputs.
    pub type Triggered = (String, String, String, BTreeMap<String, String>);

    impl Default for FakeCi {
        fn default() -> Self {
            Self::actions()
        }
    }

    impl FakeCi {
        /// As GitHub Actions: every capability, configured under `.github/workflows`.
        pub fn actions() -> Self {
            Self::new(
                pdt_core::pr::GITHUB_ACTIONS,
                "GitHub Actions",
                CiCapabilities {
                    branches: false,
                    logs: true,
                    retry: true,
                    retry_jobs: true,
                    trigger: true,
                    merge_queue: true,
                },
                CiConfig::Paths(&[".github/workflows"]),
            )
        }

        pub fn new(id: &str, label: &str, capabilities: CiCapabilities, config: CiConfig) -> Self {
            FakeCi {
                id: id.into(),
                label: label.into(),
                capabilities: Mutex::new(capabilities),
                config,
                runs: Default::default(),
                queue: Default::default(),
                jobs: Default::default(),
                logs: Default::default(),
                error: Default::default(),
                trigger_error: Default::default(),
                triggered: Default::default(),
                retried: Default::default(),
                retried_jobs: Default::default(),
                retry_partway: Default::default(),
                workflow_runs: Default::default(),
                calls: Default::default(),
            }
        }

        /// A run of this provider, id `id`, of `name` on `branch` at `sha`, created at `at`.
        pub fn run(&self, id: &str, name: &str, branch: &str, sha: &str, state: CiState, at: &str) -> CiRun {
            CiRun {
                provider: self.id.clone(),
                id: id.into(),
                attempt: 1,
                name: name.into(),
                state,
                url: format!("https://ci.example/{}/runs/{id}", self.id),
                head_sha: sha.into(),
                branch: branch.into(),
                created_at: at.into(),
                failed_jobs: vec![],
                stopped_by_user: false,
                started_at: String::new(),
            }
        }

        /// A completed run `id` of the workflow in `path` (`.github/workflows/release.yml`), on `branch`, started by
        /// `event`, its attempt `attempt` ending at `at`.
        #[allow(clippy::too_many_arguments)]
        pub fn workflow_run(
            &self,
            id: &str,
            attempt: u32,
            path: &str,
            branch: &str,
            event: &str,
            state: CiState,
            at: &str,
        ) -> WorkflowRun {
            let name = path.rsplit('/').next().unwrap_or(path).trim_end_matches(".yml").trim_end_matches(".yaml");
            let mut run = self.run(id, name, branch, "abc123", state, at);
            run.attempt = attempt;
            WorkflowRun {
                run,
                path: path.into(),
                event: event.into(),
                title: format!("{name} run {id}"),
                updated_at: at.into(),
            }
        }

        /// Puts `run` in (in place of an earlier attempt of it).
        pub fn put_workflow_run(&self, run: WorkflowRun) {
            let mut all = self.workflow_runs.lock().unwrap();
            all.retain(|r| r.run.id != run.run.id);
            all.push(run);
        }

        pub fn set_runs(&self, branch: &str, runs: Vec<CiRun>) {
            self.runs.lock().unwrap().insert(branch.into(), runs);
        }

        /// Run `run_id`'s failed jobs, by name (each with a log saying which it is).
        pub fn set_jobs(&self, run_id: &str, failed: &[&str]) {
            let jobs = failed
                .iter()
                .enumerate()
                .map(|(i, name)| CiJob {
                    id: format!("{run_id}-{i}"),
                    name: name.to_string(),
                    state: CiState::Failed,
                    url: format!("https://ci.example/{}/jobs/{run_id}-{i}", self.id),
                    key: None,
                    retryable: true,
                })
                .collect::<Vec<_>>();
            let mut logs = self.logs.lock().unwrap();
            for j in &jobs {
                logs.entry(j.id.clone()).or_insert_with(|| format!("{} failed", j.name));
            }
            self.jobs.lock().unwrap().insert(run_id.into(), jobs);
        }

        fn call(&self, what: String) {
            self.calls.lock().unwrap().push(what);
        }

        fn can(&self, on: impl Fn(&CiCapabilities) -> bool, what: &str) -> Result<(), ForgeError> {
            if on(&self.capabilities.lock().unwrap()) {
                Ok(())
            } else {
                Err(ForgeError::Unsupported(format!("the fake CI has no {what}")))
            }
        }
    }

    impl CiProvider for FakeCi {
        fn id(&self) -> &str {
            &self.id
        }
        fn label(&self) -> &str {
            &self.label
        }
        fn capabilities(&self) -> CiCapabilities {
            *self.capabilities.lock().unwrap()
        }
        fn config_paths(&self) -> CiConfig {
            self.config
        }
        fn runs(&self, repo: &str, branch: &str, _sha: Option<&str>) -> Result<Vec<CiRun>, ForgeError> {
            self.call(format!("runs {repo} {branch}"));
            if let Some(e) = self.error.lock().unwrap().clone() {
                return Err(ForgeError::Failed(e));
            }
            Ok(self.runs.lock().unwrap().get(branch).cloned().unwrap_or_default())
        }
        fn jobs(&self, repo: &str, run: &CiRun) -> Result<Vec<CiJob>, ForgeError> {
            self.call(format!("jobs {repo} {}", run.key()));
            Ok(self.jobs.lock().unwrap().get(&run.id).cloned().unwrap_or_default())
        }
        fn job_log_tail(&self, repo: &str, _run: &CiRun, job: &CiJob, _lines: usize) -> Result<String, ForgeError> {
            self.call(format!("log {repo} {}", job.id));
            self.can(|c| c.logs, "logs to read")?;
            Ok(self.logs.lock().unwrap().get(&job.id).cloned().unwrap_or_default())
        }
        fn retry(&self, repo: &str, run: &CiRun, failed_only: bool) -> Result<(), ForgeError> {
            self.call(format!("retry {repo} {}", run.id));
            self.can(|c| c.retry, "runs to retry")?;
            self.retried.lock().unwrap().push((run.id.clone(), failed_only));
            Ok(())
        }
        fn retry_jobs(&self, repo: &str, run: &CiRun, job_ids: &[String]) -> Result<(), JobsRetryError> {
            if !self.capabilities().retry_jobs {
                return Ok(self.retry(repo, run, true)?);
            }
            self.call(format!("retry jobs {repo} {} {}", run.id, job_ids.join(",")));
            if let Some(e) = self.retry_partway.lock().unwrap().clone() {
                let first = job_ids[..1.min(job_ids.len())].to_vec();
                self.retried_jobs.lock().unwrap().push((run.id.clone(), first.clone()));
                return Err(JobsRetryError { retried: first, error: ForgeError::Failed(e) });
            }
            self.retried_jobs.lock().unwrap().push((run.id.clone(), job_ids.to_vec()));
            Ok(())
        }
        fn trigger(
            &self,
            repo: &str,
            git_ref: &str,
            workflow: &str,
            inputs: &BTreeMap<String, String>,
        ) -> Result<(), ForgeError> {
            self.call(format!("trigger {repo} {workflow} {git_ref}"));
            self.can(|c| c.trigger, "workflows to start")?;
            if let Some(e) = self.error.lock().unwrap().clone().or(self.trigger_error.lock().unwrap().clone()) {
                return Err(ForgeError::Failed(e));
            }
            self.triggered.lock().unwrap().push((repo.into(), workflow.into(), git_ref.into(), inputs.clone()));
            Ok(())
        }
        fn queue_runs(&self, repo: &str) -> Result<Vec<CiRun>, ForgeError> {
            self.call(format!("queue {repo}"));
            self.can(|c| c.merge_queue, "merge queue")?;
            Ok(self.queue.lock().unwrap().clone())
        }
        fn workflow_runs(
            &self,
            repo: &str,
            workflow: &str,
            branch: Option<&str>,
            completed: bool,
        ) -> Result<Vec<WorkflowRun>, ForgeError> {
            self.call(format!("workflow runs {repo} {workflow}"));
            if let Some(e) = self.error.lock().unwrap().clone() {
                return Err(ForgeError::Failed(e));
            }
            let mut out: Vec<WorkflowRun> = self
                .workflow_runs
                .lock()
                .unwrap()
                .iter()
                .filter(|r| r.is_of(workflow) && branch.is_none_or(|b| r.run.branch == b))
                .filter(|r| !completed || !matches!(r.run.state, CiState::Queued | CiState::Running))
                .cloned()
                .collect();
            out.sort_by(|a, b| b.run.created_at.cmp(&a.run.created_at));
            Ok(out)
        }
        fn workflow_run(&self, repo: &str, id: &str) -> Result<Option<WorkflowRun>, ForgeError> {
            self.call(format!("workflow run {repo} {id}"));
            if let Some(e) = self.error.lock().unwrap().clone() {
                return Err(ForgeError::Failed(e));
            }
            Ok(self.workflow_runs.lock().unwrap().iter().find(|r| r.run.id == id).cloned())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::FakeCi;
    use super::*;
    use pdt_core::pr::CiState;

    fn same(l: &str) -> &str {
        l
    }

    #[test]
    fn a_log_tail_keeps_the_last_lines_without_escapes() {
        let raw = "one\n\u{1b}[31mtwo\u{1b}[0m\n\u{1b}_bk;t=1700000000000\u{7}three\n\u{1b}]8;;https://x\u{1b}\\four\u{1b}(B\n";
        assert_eq!(log_tail(raw, 10, same), "one\ntwo\nthree\nfour\n");
        assert_eq!(log_tail(raw, 2, same), "… (2 earlier lines)\nthree\nfour\n");
        assert_eq!(log_tail("a\n", 10, |l| l.trim_start_matches('a')), "\n", "the provider's cleaner runs first");
        assert_eq!(log_tail("cut \u{1b}", 10, same), "cut \n", "a lone ESC at the end");
    }

    #[test]
    fn a_log_tail_keeps_at_most_its_characters() {
        let raw = format!("{}\nend\n", "é".repeat(LOG_CHARS * 2));
        let tail = log_tail(&raw, 10, same);
        assert_eq!(tail.chars().count(), LOG_CHARS);
        assert!(tail.ends_with("é\nend\n"));
    }

    #[test]
    fn a_provider_without_a_capability_refuses_its_calls() {
        let ci = FakeCi::new("plain", "Plain CI", CiCapabilities::NONE, CiConfig::Known(true));
        let run = ci.run("1", "ci", "b", "h", CiState::Failed, "t");
        assert!(matches!(ci.queue_runs("o/r"), Err(ForgeError::Unsupported(_))));
        assert!(matches!(ci.retry("o/r", &run, true), Err(ForgeError::Unsupported(_))));
        assert!(
            matches!(
                ci.retry_jobs("o/r", &run, &["1-0".into()]),
                Err(JobsRetryError { error: ForgeError::Unsupported(_), .. })
            ),
            "without job retries: the run's failed jobs, which it can't either"
        );
        assert!(matches!(ci.trigger("o/r", "main", "release.yml", &BTreeMap::new()), Err(ForgeError::Unsupported(_))));
        ci.set_jobs("1", &["test"]);
        let job = &ci.jobs("o/r", &run).unwrap()[0];
        assert!(matches!(ci.job_log_tail("o/r", &run, job, 10), Err(ForgeError::Unsupported(_))));
        assert_eq!(failed_job_names(&ci, "o/r", &run).unwrap(), ["test"]);
        assert!(ci.runs("o/r", "b", None).unwrap().is_empty(), "runs and jobs are every provider's");
    }

    #[test]
    fn the_fake_is_github_actions_by_default() {
        let ci = FakeCi::default();
        assert_eq!((ci.id(), ci.label()), ("github_actions", "GitHub Actions"));
        let run = ci.run("7", "ci", "b", "h", CiState::Failed, "t");
        ci.set_jobs("7", &["lint"]);
        let job = &ci.jobs("o/r", &run).unwrap()[0];
        assert_eq!(ci.job_log_tail("o/r", &run, job, 10).unwrap(), "lint failed");
        ci.trigger("o/r", "main", "release.yml", &BTreeMap::new()).unwrap();
        assert_eq!(ci.triggered.lock().unwrap()[0].1, "release.yml");
        ci.retry_jobs("o/r", &run, std::slice::from_ref(&job.id)).unwrap();
        assert_eq!(*ci.retried_jobs.lock().unwrap(), [("7".to_string(), vec!["7-0".to_string()])]);
        assert!(ci.retried.lock().unwrap().is_empty(), "only that job");
    }
}

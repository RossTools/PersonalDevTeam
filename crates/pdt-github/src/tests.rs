//! The forge against recorded GitHub answers ([`Recorded`]): never the network.

use super::*;
use pdt_core::pr::CiState;
use pdt_forge::CiProvider;
use pdt_forge::rest::{RECENT_CALLS, now_ms, now_secs};
use std::collections::BTreeMap;
use std::sync::Mutex;
use transport::Request;
use transport::testing::Recorded;

/// The Actions calls of a forge's login, as tests make them.
trait Actions {
    fn branch_runs(&self, repo: &str, branch: &str) -> Result<Vec<CiRun>, ForgeError>;
}

impl Actions for Arc<GithubApi> {
    fn branch_runs(&self, repo: &str, branch: &str) -> Result<Vec<CiRun>, ForgeError> {
        GithubActions::new(self.clone()).runs(repo, branch, None)
    }
}

const API: &str = "https://api.github.com";
const GQL: &str = "https://api.github.com/graphql";

fn forge() -> (Arc<GithubApi>, Arc<Recorded>) {
    let t = Arc::new(Recorded::new());
    let g = Arc::new(GithubApi::new(t.clone()));
    g.set_account(Some(Account {
        token: "gho_t".into(),
        api_url: API.into(),
        login: "me".into(),
        signed_in_at: None,
        ..Default::default()
    }));
    (g, t)
}

fn body_of(r: &Request) -> Value {
    serde_json::from_str(r.body.as_deref().unwrap_or("null")).unwrap()
}

#[test]
fn without_a_login_nothing_is_sent_and_the_inbox_is_asked() {
    let t = Arc::new(Recorded::new());
    let g = Arc::new(GithubApi::new(t.clone()));
    assert!(!g.login_needed(), "nothing wanted GitHub yet");
    let e = g.branch_runs("o/r", "b").unwrap_err();
    assert!(matches!(&e, ForgeError::Unavailable(m) if m.contains("GitHub is not connected")), "{e:?}");
    assert!(g.login_needed());
    assert!(t.sent().is_empty());
    g.set_account(Some(Account {
        token: "x".into(),
        api_url: API.into(),
        login: "me".into(),
        signed_in_at: None,
        ..Default::default()
    }));
    assert!(!g.login_needed());
    assert_eq!(GithubApi::offline().change_request("o/r", "b"), Err(GhError::NotConnected.into()));
}

#[test]
fn calls_carry_the_token_and_a_rejected_one_asks_to_connect_again() {
    let (g, t) = forge();
    t.on("GET", &format!("{API}/user"), Response::new(401, r#"{"message":"Bad credentials"}"#));
    t.on("GET", &format!("{API}/user"), Response::new(401, r#"{"message":"Bad credentials"}"#));
    let e = g.viewer_login().unwrap_err();
    assert!(matches!(&e, ForgeError::Unavailable(m) if m.contains("connect GitHub again")), "{e:?}");
    let sent = &t.sent()[0];
    assert!(sent.headers.contains(&("Authorization", "Bearer gho_t".into())));
    assert!(sent.headers.contains(&("X-GitHub-Api-Version", "2022-11-28".into())));
}

#[test]
fn a_rejected_login_is_kept_and_nothing_more_is_sent_until_the_user_signs_in_again() {
    let (g, t) = forge();
    assert_eq!((g.login_needed(), g.login_rejected_at()), (false, None));
    t.on("POST", GQL, Response::new(401, r#"{"message":"Bad credentials"}"#));
    t.on("GET", &format!("{API}/user"), Response::new(401, r#"{"message":"Bad credentials"}"#));
    let e = g.change_request("o/r", "b").unwrap_err();
    assert!(matches!(&e, ForgeError::Unavailable(m) if m.contains("connect GitHub again")), "{e:?}");
    assert_eq!(t.urls(), [format!("POST {GQL}"), format!("GET {API}/user")], "GET /user made sure");
    let at = g.login_rejected_at().expect("marked rejected");
    assert!(g.login_needed(), "the Inbox asks to reconnect");
    assert_eq!(g.account().unwrap().login, "me", "the login is kept");

    // The pollers back off: every call fails the same way without reaching GitHub.
    assert!(matches!(g.branch_runs("o/r", "b"), Err(ForgeError::Unavailable(_))));
    assert!(matches!(g.change_request("o/r", "b"), Err(ForgeError::Unavailable(_))));
    assert_eq!(t.sent().len(), 2, "no more calls reached GitHub");
    assert_eq!(g.login_rejected_at(), Some(at), "the first refusal's time");

    // Signing in again clears it, and calls go out again.
    g.set_account(Some(Account {
        token: "gho_new".into(),
        api_url: API.into(),
        login: "me".into(),
        signed_in_at: None,
        ..Default::default()
    }));
    assert_eq!((g.login_needed(), g.login_rejected_at()), (false, None));
    t.ok("GET", &format!("{API}/repos/o/r/actions/runs?branch=b&per_page={RUN_LIMIT}"), r#"{"workflow_runs":[]}"#);
    assert_eq!(g.branch_runs("o/r", "b").unwrap(), vec![]);
    assert_eq!(t.sent().len(), 3);
}

#[test]
fn a_401_github_takes_back_when_asked_again_does_not_mark_the_login() {
    let (g, t) = forge();
    t.on("POST", GQL, Response::new(401, r#"{"message":"Bad credentials"}"#));
    t.ok("GET", &format!("{API}/user"), r#"{"login":"me"}"#);
    let e = g.change_request("o/r", "b").unwrap_err();
    assert!(matches!(&e, ForgeError::Refused(m) if m.contains("401") && m.contains("Bad credentials")), "{e:?}");
    assert_eq!((g.login_needed(), g.login_rejected_at()), (false, None));
}

#[test]
fn a_401_from_a_redirect_to_another_host_does_not_mark_the_login() {
    let (g, t) = forge();
    let mut storage = Response::new(401, "<Error>no auth</Error>");
    storage.url = "https://results-receiver.actions.githubusercontent.com/logs/3".into();
    t.on("GET", &format!("{API}/repos/o/r/actions/jobs/3/logs"), storage);
    let job = pdt_core::pr::CiJob {
        id: "3".into(),
        name: "test".into(),
        state: CiState::Failed,
        url: "h".into(),
        key: None,
        retryable: true,
    };
    let run = GithubActions::new(g.clone());
    let r = run.runs("o/r", "b", None);
    assert!(r.is_err(), "nothing recorded for it");
    let some = CiRun {
        provider: String::new(),
        id: "7".into(),
        attempt: 1,
        name: String::new(),
        state: CiState::Failed,
        url: String::new(),
        head_sha: String::new(),
        branch: String::new(),
        created_at: String::new(),
        failed_jobs: vec![],
        stopped_by_user: false,
        started_at: String::new(),
    };
    assert!(run.job_log_tail("o/r", &some, &job, 10).is_err());
    assert_eq!(g.login_rejected_at(), None);
    assert!(!t.urls().iter().any(|u| u.ends_with("/user")), "nothing asked again: {:?}", t.urls());
}

#[test]
fn the_last_calls_are_kept_without_queries() {
    let (g, t) = forge();
    t.ok("GET", &format!("{API}/repos/o/r/actions/runs"), r#"{"workflow_runs":[]}"#);
    let _ = g.branch_runs("o/r", "b");
    let _ = g.viewer_login();
    let calls: Vec<_> = g.recent_calls().into_iter().map(|c| (c.method, c.path, c.status)).collect();
    assert_eq!(
        calls,
        [("GET", "/repos/o/r/actions/runs".to_string(), Some(200)), ("GET", "/user".to_string(), Some(404))]
    );
    for _ in 0..RECENT_CALLS {
        let _ = g.viewer_login();
    }
    assert_eq!(g.recent_calls().len(), RECENT_CALLS);
}

#[test]
fn the_login_check_finds_a_refused_login_and_clears_the_mark_once_github_accepts_it_again() {
    let (g, t) = forge();
    assert_eq!(GithubApi::new(t.clone()).check_login(), None, "no login, no check");
    t.ok("GET", &format!("{API}/rate_limit"), r#"{"resources":{}}"#);
    assert_eq!(g.check_login(), Some(LoginCheck::Ok));

    t.on("GET", &format!("{API}/rate_limit"), Response::new(401, r#"{"message":"Bad credentials"}"#));
    t.on("GET", &format!("{API}/user"), Response::new(401, r#"{"message":"Bad credentials"}"#));
    assert_eq!(g.check_login(), Some(LoginCheck::Rejected));
    assert!(g.login_rejected_at().is_some());

    // While marked, the check asks `GET /user`.
    t.on("GET", &format!("{API}/user"), Response::new(401, r#"{"message":"Bad credentials"}"#));
    assert_eq!(g.check_login(), Some(LoginCheck::Rejected));
    assert!(g.login_rejected_at().is_some());
    t.ok("GET", &format!("{API}/user"), r#"{"login":"me"}"#);
    assert_eq!(g.check_login(), Some(LoginCheck::Recovered));
    assert_eq!((g.login_needed(), g.login_rejected_at()), (false, None));
    let paths: Vec<_> = t.urls().into_iter().map(|u| u.replace(API, "")).collect();
    assert_eq!(paths, ["GET /rate_limit", "GET /rate_limit", "GET /user", "GET /user", "GET /user"]);
}

#[test]
fn a_stored_login_without_a_sign_in_time_still_reads() {
    let a: Account = serde_json::from_str(r#"{"token":"t","apiUrl":"u","login":"me"}"#).unwrap();
    assert_eq!(a.signed_in_at, None);
}

#[test]
fn a_repo_that_refuses_the_login_is_not_a_rejected_login() {
    let (g, t) = forge();
    let runs = format!("{API}/repos/o/r/actions/runs?branch=b&per_page={RUN_LIMIT}");
    t.on("GET", &runs, Response::new(403, r#"{"message":"Resource not accessible by personal access token"}"#));
    let e = g.branch_runs("o/r", "b").unwrap_err();
    assert!(matches!(&e, ForgeError::Refused(m) if m.contains("403") && m.contains("not accessible")), "{e:?}");
    assert_eq!((g.login_needed(), g.login_rejected_at()), (false, None));
    let _ = g.branch_runs("o/r", "b");
    assert_eq!(t.sent().len(), 2, "still calling");
}

#[test]
fn a_refusal_of_the_old_token_does_not_mark_a_new_login() {
    let (g, _) = forge();
    g.set_account(Some(Account {
        token: "gho_new".into(),
        api_url: API.into(),
        login: "me".into(),
        signed_in_at: None,
        ..Default::default()
    }));
    g.reject("gho_t");
    assert_eq!(g.login_rejected_at(), None);
    g.reject("gho_new");
    assert!(g.login_rejected_at().is_some());
}

#[test]
fn reads_the_branch_pr_preferring_an_open_one() {
    let (g, t) = forge();
    t.ok(
        "POST",
        GQL,
        r#"{"data":{"repository":{"pullRequests":{"nodes":[
      {"number":45,"url":"u45","title":"Old","state":"CLOSED","isDraft":false,"headRefOid":"a","baseRefName":"main",
       "mergeable":"UNKNOWN","mergeStateStatus":"UNKNOWN","isInMergeQueue":false,"mergeQueueEntry":null,"autoMergeRequest":null},
      {"number":44,"url":"u44","title":"New","state":"OPEN","isDraft":true,"headRefOid":"b","baseRefName":"main",
       "mergeable":"CONFLICTING","mergeStateStatus":"BEHIND","isInMergeQueue":true,"mergeQueueEntry":{"position":0},
       "autoMergeRequest":{"enabledAt":"2026-10-18T00:00:00Z"}}]}}}}"#,
    );
    let pr = g.change_request("example-org/PersonalDevTeam", "pdt/PDT-1-x").unwrap().unwrap();
    assert_eq!(pr.number, 44);
    assert_eq!(pr.state, PrState::Open);
    assert!(pr.draft && pr.behind && pr.auto_merge && pr.in_merge_queue);
    assert_eq!(pr.queue_position, Some(1));
    assert_eq!(pr.mergeable, Mergeable::Conflicting);
    assert_eq!((pr.head_sha.as_str(), pr.base_branch.as_str()), ("b", "main"));
    assert_eq!((pr.queue_removal.clone(), pr.created_at), (None, None));
    let vars = &body_of(&t.sent()[0])["variables"];
    assert_eq!(vars, &json!({"owner": "example-org", "name": "PersonalDevTeam", "head": "pdt/PDT-1-x", "after": null}));
    assert!(g.change_request("nope", "b").is_err(), "not owner/name");

    t.ok("POST", GQL, r#"{"data":{"repository":{"pullRequests":{"nodes":[]}}}}"#);
    assert_eq!(g.change_request("o/r", "b").unwrap(), None);
    t.ok("POST", GQL, r#"{"data":null,"errors":[{"message":"Could not resolve to a Repository"}]}"#);
    assert!(matches!(g.change_request("o/r", "b"), Err(ForgeError::Failed(m)) if m.contains("Could not resolve")));
}

/// A fork's pull request from a branch of the same name is not the branch's: GitHub's `headRefName` filter returns it
/// too.
#[test]
fn a_forks_pr_on_the_same_branch_name_is_not_the_branchs() {
    let (g, t) = forge();
    let node = |n: u32, state: &str, cross: bool| {
        json!({"number":n,"url":format!("u{n}"),"title":"t","state":state,"isDraft":false,"headRefOid":format!("h{n}"),
            "baseRefName":"main","mergeable":"MERGEABLE","mergeStateStatus":"CLEAN","isInMergeQueue":false,
            "mergeQueueEntry":null,"autoMergeRequest":null,"isCrossRepository":cross})
    };
    let answer = |nodes: Value| json!({"data":{"repository":{"pullRequests":{"nodes":nodes}}}}).to_string();
    t.ok("POST", GQL, &answer(json!([node(9, "OPEN", true), node(8, "CLOSED", false), node(7, "OPEN", false)])));
    assert_eq!(g.change_request("o/r", "pdt-1-x").unwrap().unwrap().number, 7);
    assert!(body_of(&t.sent()[0])["query"].as_str().unwrap().contains("isCrossRepository"));
    t.ok("POST", GQL, &answer(json!([node(9, "OPEN", true), node(8, "CLOSED", false)])));
    assert_eq!(g.change_request("o/r", "pdt-1-x").unwrap().unwrap().number, 8, "its own closed one, not the fork's");
    t.ok("POST", GQL, &answer(json!([node(9, "OPEN", true)])));
    assert_eq!(g.change_request("o/r", "pdt-1-x").unwrap(), None);
}

/// Enough forks' pull requests from a branch of the same name fill a page; the lookup pages on to the repository's
/// own (PDT-961).
#[test]
fn forks_pull_requests_filling_a_page_do_not_hide_the_branchs() {
    let (g, t) = forge();
    let node = |n: u32, state: &str, cross: bool| {
        json!({"number":n,"url":format!("u{n}"),"title":"t","state":state,"isDraft":false,"headRefOid":format!("h{n}"),
            "baseRefName":"main","mergeable":"MERGEABLE","mergeStateStatus":"CLEAN","isInMergeQueue":false,
            "mergeQueueEntry":null,"autoMergeRequest":null,"isCrossRepository":cross})
    };
    let page = |nodes: Vec<Value>, next: Option<&str>| {
        json!({"data":{"repository":{"pullRequests":{
            "pageInfo":{"hasNextPage":next.is_some(),"endCursor":next},"nodes":nodes}}}})
        .to_string()
    };
    let forks = |from: u32| (from..from + 20).map(|n| node(n, "OPEN", true)).collect::<Vec<_>>();
    t.ok("POST", GQL, &page(forks(100), Some("c1")));
    t.ok("POST", GQL, &page([forks(200), vec![node(7, "OPEN", false)]].concat(), Some("c2")));
    assert_eq!(g.change_request("o/r", "pdt-1-x").unwrap().unwrap().number, 7);
    let sent = t.sent();
    assert_eq!(sent.len(), 2, "stops at an open one of its own");
    assert_eq!(body_of(&sent[0])["variables"]["after"], Value::Null);
    assert_eq!(body_of(&sent[1])["variables"]["after"], "c1");

    // Its own closed one is the answer only once no page holds an open one of its own.
    t.ok("POST", GQL, &page([vec![node(8, "CLOSED", false)], forks(100)].concat(), Some("c1")));
    t.ok("POST", GQL, &page([forks(200), vec![node(6, "OPEN", false)]].concat(), None));
    assert_eq!(g.change_request("o/r", "pdt-1-x").unwrap().unwrap().number, 6);
    t.ok("POST", GQL, &page([vec![node(8, "CLOSED", false)], forks(100)].concat(), Some("c1")));
    t.ok("POST", GQL, &page(forks(200), None));
    assert_eq!(g.change_request("o/r", "pdt-1-x").unwrap().unwrap().number, 8);
    assert_eq!(t.sent().len(), 6);
}

#[test]
fn pr_nodes_parse_merged_and_queue_removals() {
    let merged = json!({"number":3,"url":"u","title":"t","createdAt":"2026-10-18T00:00:01Z","state":"MERGED",
        "isDraft":false,"headRefOid":"c","baseRefName":"main","mergeable":"UNKNOWN","mergeStateStatus":"UNKNOWN",
        "isInMergeQueue":false,"mergeQueueEntry":null,"autoMergeRequest":null});
    let pr = parse_pr(&merged);
    assert_eq!((pr.state, pr.auto_merge, pr.queue_position), (PrState::Merged, false, None));
    assert_eq!(pr.created_at, pdt_core::conversation::devin::iso_ms("2026-10-18T00:00:01Z"));
    let mut removed = merged.clone();
    removed["state"] = json!("OPEN");
    removed["timelineItems"] = json!({"nodes":[{"__typename":"RemovedFromMergeQueueEvent","id":"RFMQE_x",
        "reason":"merge_conflict","actor":{"login":"github-merge-queue"}}]});
    let r = parse_pr(&removed).queue_removal.unwrap();
    assert_eq!((r.id.as_str(), &r.reason, r.by_queue), ("RFMQE_x", &QueueRemovalReason::Conflict, true));
    removed["timelineItems"]["nodes"][0]["actor"]["login"] = json!("someone");
    assert!(!parse_pr(&removed).queue_removal.unwrap().by_queue);
    removed["timelineItems"]["nodes"][0]["__typename"] = json!("AddedToMergeQueueEvent");
    assert_eq!(parse_pr(&removed).queue_removal, None, "queued again since");
}

#[test]
fn merge_queue_reasons_actors_and_refs_are_githubs() {
    assert_eq!(queue_removal_reason("failed_checks"), QueueRemovalReason::FailedChecks);
    assert_eq!(queue_removal_reason("merged"), QueueRemovalReason::Merged);
    assert_eq!(queue_removal_reason("timeout"), QueueRemovalReason::Other("timeout".into()));
    assert!(is_queue_actor("github-merge-queue[bot]") && !is_queue_actor("someone"));
    let g = GithubApi::offline();
    assert_eq!(g.queue_ref("main", 12).as_deref(), Some("gh-readonly-queue/main/pr-12-"));
    assert_eq!(g.queue_name(), "merge queue");
}

#[test]
fn reads_a_pr_by_number() {
    let (g, t) = forge();
    t.ok("POST", GQL, r#"{"data":{"repository":{"pullRequest":{"number":7,"state":"OPEN","url":"u7"}}}}"#);
    t.ok(
        "POST",
        GQL,
        r#"{"data":{"repository":{"pullRequest":null}},"errors":[{"type":"NOT_FOUND",
        "message":"Could not resolve to a PullRequest with the number of 8."}]}"#,
    );
    assert_eq!(g.change_request_number("o/r", 7).unwrap().unwrap().url, "u7");
    assert_eq!(body_of(&t.sent()[0])["variables"]["number"], 7);
    assert_eq!(g.change_request_number("o/r", 8).unwrap(), None);
}

#[test]
fn reads_runs_and_failed_jobs_from_actions() {
    let (g, t) = forge();
    t.ok(
        "GET",
        &format!("{API}/repos/o/r/actions/runs?branch=pdt%2Fx&per_page=30"),
        r#"{"total_count":2,"workflow_runs":[
          {"id":391,"run_attempt":2,"name":"ci","status":"completed","conclusion":"failure","head_sha":"abc",
           "head_branch":"pdt/x","html_url":"https://r/391","created_at":"2026-10-19T02:00:10Z",
           "run_started_at":"2026-10-20T08:00:00Z"},
          {"id":392,"run_attempt":1,"name":"bench","status":"in_progress","conclusion":null,"head_sha":"abc",
           "head_branch":"pdt/x","html_url":"https://r/392","created_at":"2026-10-19T02:01:10Z"}]}"#,
    );
    let ci = GithubActions::new(g.clone());
    let runs = ci.runs("o/r", "pdt/x", Some("abc")).unwrap();
    assert_eq!(runs.len(), 2);
    assert_eq!((runs[0].provider.as_str(), runs[0].id.as_str()), ("github_actions", "391"));
    assert_eq!((runs[0].attempt, runs[0].state), (2, CiState::Failed));
    assert_eq!(
        (runs[0].name.as_str(), runs[0].head_sha.as_str(), runs[0].url.as_str(), runs[0].branch.as_str()),
        ("ci", "abc", "https://r/391", "pdt/x")
    );
    assert_eq!(runs[1].state, CiState::Running);
    assert_eq!(runs[0].started(), "2026-10-20T08:00:00Z", "its second attempt's start");
    assert_eq!(runs[1].started(), "2026-10-19T02:01:10Z");

    t.ok(
        "GET",
        &format!("{API}/repos/o/r/actions/runs/391/attempts/2/jobs"),
        r#"{"jobs":[{"id":1,"name":"changes","status":"completed","conclusion":"success"},
          {"id":2,"name":"test (linux)","status":"completed","conclusion":"failure","html_url":"j2"},
          {"id":3,"name":"release","status":"completed","conclusion":"skipped"},
          {"id":4,"name":"approve","status":"completed","conclusion":"action_required"}]}"#,
    );
    let jobs = ci.jobs("o/r", &runs[0]).unwrap();
    assert_eq!(jobs.len(), 4);
    assert_eq!((jobs[1].id.as_str(), jobs[1].state, jobs[1].url.as_str()), ("2", CiState::Failed, "j2"));
    assert_eq!(jobs[3].state, CiState::Cancelled, "only real failures are failures");
    t.ok("GET", &format!("{API}/repos/o/r/actions/runs?event=merge_group"), r#"{"workflow_runs":[]}"#);
    assert!(ci.queue_runs("o/r").unwrap().is_empty());
    t.on("POST", &format!("{API}/repos/o/r/actions/runs/391/rerun-failed-jobs"), Response::new(201, "{}"));
    ci.retry("o/r", &runs[0], true).unwrap();
    t.on("POST", &format!("{API}/repos/o/r/actions/runs/391/rerun"), Response::new(201, "{}"));
    ci.retry("o/r", &runs[0], false).unwrap();
    // PDT-629: one job on its own.
    assert!(jobs[1].retryable && ci.capabilities().retry_jobs);
    t.on("POST", &format!("{API}/repos/o/r/actions/jobs/2/rerun"), Response::new(201, "{}"));
    ci.retry_jobs("o/r", &runs[0], &["2".into()]).unwrap();
    assert!(t.sent().last().unwrap().url.ends_with("/actions/jobs/2/rerun"));
    assert_eq!(ci.config_paths(), pdt_forge::CiConfig::Paths(&[".github/workflows"]));
    // PDT-756: an id that isn't a number never reaches an API path.
    let sent = t.sent().len();
    let odd = CiRun { id: "../../../../user/repos#".into(), ..runs[0].clone() };
    assert!(matches!(ci.jobs("o/r", &odd), Err(ForgeError::Refused(_))));
    assert!(matches!(ci.retry("o/r", &odd, true), Err(ForgeError::Refused(_))));
    assert!(ci.retry_jobs("o/r", &runs[0], &["2/../../x".into()]).is_err());
    let odd_job = pdt_core::pr::CiJob { id: "1?x".into(), ..jobs[0].clone() };
    assert!(matches!(ci.job_log_tail("o/r", &runs[0], &odd_job, 5), Err(ForgeError::Refused(_))));
    assert_eq!(ci.workflow_run("o/r", "../user").unwrap(), None, "names no run");
    assert_eq!(t.sent().len(), sent, "nothing sent");
}

/// PDT-629: two jobs of one run are its failed jobs together (GitHub re-runs one job of a run at a time), and only
/// when they are exactly those.
#[test]
fn two_jobs_of_one_run_are_its_failed_jobs_together() {
    let (g, t) = forge();
    let ci = GithubActions::new(g.clone());
    let run = CiRun {
        provider: "github_actions".into(),
        id: "77".into(),
        attempt: 1,
        name: "ci".into(),
        state: CiState::Failed,
        url: "https://r/77".into(),
        head_sha: "abc".into(),
        branch: "pdt/x".into(),
        created_at: "2026-10-19T02:00:10Z".into(),
        failed_jobs: vec![],
        stopped_by_user: false,
        started_at: String::new(),
    };
    let jobs = || {
        t.ok(
            "GET",
            &format!("{API}/repos/o/r/actions/runs/77/attempts/1/jobs"),
            r#"{"jobs":[{"id":1,"name":"lint","status":"completed","conclusion":"success"},
              {"id":2,"name":"test (linux)","status":"completed","conclusion":"failure"},
              {"id":5,"name":"test (windows)","status":"completed","conclusion":"failure"}]}"#,
        )
    };
    jobs();
    t.on("POST", &format!("{API}/repos/o/r/actions/runs/77/rerun-failed-jobs"), Response::new(201, "{}"));
    ci.retry_jobs("o/r", &run, &["5".into(), "2".into()]).unwrap();
    assert!(t.sent().last().unwrap().url.ends_with("/actions/runs/77/rerun-failed-jobs"));
    let posts = || t.sent().iter().filter(|r| r.method == "POST").count();
    assert_eq!(posts(), 1, "one request, no job on its own");
    jobs();
    let e = ci.retry_jobs("o/r", &run, &["2".into(), "1".into()]).unwrap_err();
    assert!(e.retried.is_empty() && e.to_string().contains("one of test (linux), lint now"), "{e}");
    assert_eq!(posts(), 1, "refused before asking GitHub");
}

#[test]
fn failed_logs_are_the_tails_of_the_failed_jobs() {
    let (g, t) = forge();
    let ci = GithubActions::new(g.clone());
    let job = |id: &str| pdt_core::pr::CiJob {
        id: id.into(),
        name: "test".into(),
        state: CiState::Failed,
        url: "j".into(),
        key: None,
        retryable: true,
    };
    let run = CiRun {
        provider: "github_actions".into(),
        id: "391".into(),
        attempt: 1,
        name: "ci".into(),
        state: CiState::Failed,
        url: String::new(),
        head_sha: String::new(),
        branch: String::new(),
        created_at: String::new(),
        failed_jobs: vec![],
        stopped_by_user: false,
        started_at: String::new(),
    };
    let log: String = (1..=250).map(|i| format!("2026-10-19T02:00:10.1234567Z line {i}\n")).collect();
    t.ok(
        "GET",
        &format!("{API}/repos/o/r/actions/jobs/2/logs"),
        &format!("{log}2026-10-19T02:00:11.0Z \u{1b}[31merror\u{1b}[0m: boom\n"),
    );
    let lines = format!("{log}2026-10-19T02:00:11.0Z \u{1b}[31merror\u{1b}[0m: boom\n");
    t.ok("GET", &format!("{API}/repos/o/r/actions/jobs/2/logs"), &lines);
    let log = ci.job_log_tail("o/r", &run, &job("2"), 200).unwrap();
    assert!(log.starts_with("… (51 earlier lines)\nline 52\n"), "{}", &log[..60]);
    assert!(log.ends_with("line 250\nerror: boom\n"), "timestamps and colours dropped");
    assert!(ci.job_log_tail("o/r", &run, &job("2"), 10).unwrap().starts_with("… (241 earlier lines)"));
    assert!(ci.job_log_tail("o/r", &run, &job("3"), 200).unwrap().contains("no log"), "job 3's log is gone (404)");
    assert!(!t.sent()[0].headers.iter().any(|(k, _)| *k == "If-None-Match"), "logs are not cached");
}

#[test]
fn a_fork_pull_requests_runs_on_a_same_named_branch_are_not_the_branchs() {
    let (g, t) = forge();
    t.ok(
        "GET",
        &format!("{API}/repos/o/r/actions/runs?branch=main&per_page=30"),
        r#"{"workflow_runs":[
          {"id":1,"name":"ci","status":"completed","conclusion":"failure","head_branch":"main",
           "event":"pull_request","head_repository":{"full_name":"fork/r"}},
          {"id":2,"name":"ci","status":"completed","conclusion":"success","head_branch":"main",
           "event":"push","head_repository":{"full_name":"O/R"}},
          {"id":3,"name":"ci","status":"completed","conclusion":"failure","head_branch":"main",
           "event":"pull_request_target","head_repository":null},
          {"id":4,"name":"ci","status":"completed","conclusion":"success","head_branch":"main","event":"push"}]}"#,
    );
    let runs = g.branch_runs("o/r", "main").unwrap();
    // A deleted fork's pull request's run names no head repository: still not the branch's.
    assert_eq!(runs.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["2", "4"]);
}

#[test]
fn unchanged_answers_come_from_the_etag_cache() {
    let (g, t) = forge();
    let url = format!("{API}/repos/o/r/actions/runs?branch=b&per_page=30");
    let body = r#"{"workflow_runs":[{"id":1,"run_attempt":1,"name":"ci","status":"queued","conclusion":null}]}"#;
    t.on("GET", &url, Response::new(200, body).with_header("ETag", "W/\"e1\""));
    t.on("GET", &url, Response::new(304, ""));
    assert_eq!(g.branch_runs("o/r", "b").unwrap().len(), 1);
    assert_eq!(g.branch_runs("o/r", "b").unwrap().len(), 1, "a 304 gives the cached answer");
    let second = &t.sent()[1];
    assert!(second.headers.contains(&("If-None-Match", "W/\"e1\"".into())));
}

#[test]
fn a_used_up_rate_limit_stops_calls_until_it_resets() {
    let (g, t) = forge();
    let reset = now_secs() + 600;
    t.on(
        "GET",
        &format!("{API}/user"),
        Response::new(403, r#"{"message":"API rate limit exceeded"}"#)
            .with_header("x-ratelimit-remaining", "0")
            .with_header("x-ratelimit-reset", &reset.to_string()),
    );
    let e = g.viewer_login().unwrap_err();
    assert!(matches!(&e, ForgeError::Failed(m) if m.contains("rate limit is used up until")), "{e:?}");
    assert!(g.branch_runs("o/r", "b").is_err());
    assert_eq!(t.sent().len(), 1, "nothing is sent while the limit is used up");
    let (g, t) = forge();
    t.on("GET", &format!("{API}/user"), Response::new(429, "{}").with_header("retry-after", "30"));
    assert!(matches!(g.viewer_login(), Err(ForgeError::Failed(m)) if m.contains("rate limit")));
    assert_eq!(
        next_link(r#"<https://api.github.com/x?page=2>; rel="next", <https://api.github.com/x?page=5>; rel="last""#),
        Some("https://api.github.com/x?page=2".into())
    );
    assert_eq!(next_link(r#"<https://api.github.com/x?page=1>; rel="prev""#), None);
}

#[test]
fn comments_and_reviews_follow_their_pages() {
    let (g, t) = forge();
    let c = format!("{API}/repos/o/r/issues/3/comments?per_page=100");
    t.on(
        "GET",
        &c,
        Response::new(200, r#"[{"id":1,"user":{"login":"al","type":"User"},"body":"hi","html_url":"u1","author_association":"MEMBER"}]"#)
            .with_header("Link", &format!("<{API}/repositories/9/issues/3/comments?page=2>; rel=\"next\"")),
    );
    t.ok(
        "GET",
        &format!("{API}/repositories/9/issues/3/comments?page=2"),
        r#"[{"id":2,"user":{"login":"ci[bot]","type":"Bot"},"body":"green","html_url":"u2"}]"#,
    );
    t.ok(
        "GET",
        &format!("{API}/repos/o/r/pulls/3/comments"),
        r#"[{"id":11,"user":{"login":"x","type":"User"},"body":"nit","html_url":"u","path":"src/a.rs","line":40,
            "author_association":"CONTRIBUTOR"}]"#,
    );
    let read = g.change_comments("o/r", 3).unwrap();
    assert!(!read.truncated);
    let all = read.comments;
    assert_eq!(all.iter().map(|c| c.id).collect::<Vec<_>>(), [1, 2, 11]);
    assert!(!all[0].is_bot && all[1].is_bot);
    assert_eq!((all[2].path.as_deref(), all[2].line, all[2].in_review), (Some("src/a.rs"), Some(40), true));
    // PDT-202: only the owner, members and collaborators are insiders (a contributor or no association is not).
    assert_eq!(all.iter().map(|c| c.collaborator).collect::<Vec<_>>(), [true, false, false]);

    t.ok(
        "GET",
        &format!("{API}/repos/o/r/pulls/3/reviews"),
        r#"[{"id":5,"user":{"login":"al"},"state":"CHANGES_REQUESTED","body":"no","html_url":"u","author_association":"OWNER"},
           {"id":6,"user":{"login":"al"},"state":"PENDING","body":"","html_url":"u"}]"#,
    );
    let r = g.change_reviews("o/r", 3).unwrap();
    assert_eq!((r.len(), r[0].state.as_str(), r[0].collaborator), (1, "changes_requested", true));
}

#[test]
fn comments_and_replies_on_a_pr() {
    let (g, t) = forge();
    t.ok(
        "POST",
        &format!("{API}/repos/o/r/issues/3/comments"),
        r#"{"html_url":"https://github.com/o/r/pull/3#issuecomment-1"}"#,
    );
    t.ok(
        "POST",
        &format!("{API}/repos/o/r/pulls/3/comments/11/replies"),
        r#"{"html_url":"https://github.com/o/r/pull/3#discussion_r2"}"#,
    );
    assert!(g.comment_change_request("o/r", 3, "done").unwrap().ends_with("issuecomment-1"));
    assert!(g.reply_review_comment("o/r", 3, 11, "fixed").unwrap().ends_with("discussion_r2"));
    assert_eq!(body_of(&t.sent()[0]), json!({"body": "done"}));
    assert_eq!(body_of(&t.sent()[1]), json!({"body": "fixed"}));
    t.ok("POST", &format!("{API}/repos/o/r/issues/3/comments"), "{}");
    g.comment_change_request("o/r", 3, &"x".repeat(MAX_COMMENT + 5)).unwrap();
    assert_eq!(body_of(&t.sent()[2])["body"].as_str().unwrap().chars().count(), MAX_COMMENT, "cut to the limit");
}

/// PDT-269: an outside pull request is read as its files' diffs, reviewed and closed through the API.
#[test]
fn reads_a_prs_files_reviews_and_closes_it() {
    let (g, t) = forge();
    t.ok(
        "GET",
        &format!("{API}/repos/o/r/pulls/7/files?per_page=100"),
        r#"[{"filename":"src/a.rs","status":"modified","additions":2,"deletions":1,"patch":"@@ -1 +1,2 @@\n-a\n+b\n+c"},
            {"filename":"logo.png","status":"added","additions":0,"deletions":0},
            {"filename":"new.rs","previous_filename":"old.rs","status":"renamed","additions":0,"deletions":0,"patch":""}]"#,
    );
    let files = g.change_request_files("o/r", 7).unwrap();
    assert_eq!(files.len(), 3);
    assert_eq!((files[0].path.as_str(), files[0].status.as_str(), files[0].additions), ("src/a.rs", "modified", 2));
    assert_eq!(files[0].patch.as_deref(), Some("@@ -1 +1,2 @@\n-a\n+b\n+c"));
    assert_eq!(files[1].patch, None, "a binary file has no patch");
    assert_eq!(files[2].previous_path.as_deref(), Some("old.rs"));

    t.ok(
        "POST",
        &format!("{API}/repos/o/r/pulls/7/reviews"),
        r#"{"html_url":"https://github.com/o/r/pull/7#pullrequestreview-9"}"#,
    );
    let url = g.review_change_request("o/r", 7, ReviewVerdict::RequestChanges, "Add a test").unwrap();
    assert!(url.ends_with("pullrequestreview-9"));
    let sent = t.sent();
    assert_eq!(body_of(sent.last().unwrap()), json!({"event": "REQUEST_CHANGES", "body": "Add a test"}));

    t.ok("PATCH", &format!("{API}/repos/o/r/pulls/7"), r#"{"state":"closed"}"#);
    g.close_change_request("o/r", 7).unwrap();
    let sent = t.sent();
    let last = sent.last().unwrap();
    assert_eq!((last.method, body_of(last)), ("PATCH", json!({"state": "closed"})));
}

#[test]
fn opens_a_pull_request_and_names_an_unpushed_head() {
    let (g, t) = forge();
    let url = format!("{API}/repos/o/r/pulls");
    t.ok("POST", &url, r#"{"number":42,"html_url":"https://github.com/o/r/pull/42"}"#);
    let new = NewChangeRequest {
        head: "pdt/x".into(),
        base: "main".into(),
        title: "Fix it".into(),
        body: "Why".into(),
        draft: true,
    };
    let opened = g.open_change_request("o/r", &new).unwrap();
    assert_eq!(opened, OpenedChangeRequest { number: 42, url: "https://github.com/o/r/pull/42".into() });
    assert_eq!(
        body_of(&t.sent()[0]),
        json!({"title": "Fix it", "head": "pdt/x", "base": "main", "body": "Why", "draft": true})
    );
    t.on(
        "POST",
        &url,
        Response::new(
            422,
            r#"{"message":"Validation Failed","errors":[{"resource":"PullRequest","code":"invalid","field":"head"}]}"#,
        ),
    );
    let e = g.open_change_request("o/r", &new).unwrap_err().to_string();
    assert!(e.contains("Validation Failed (invalid)") && e.contains("Is pdt/x pushed"), "{e}");
}

#[test]
fn issue_pages_are_read_back_to_the_last_issue_seen() {
    // 250 issues and PRs, newest first, 100 a page.
    let page = |n: u32| -> Result<Vec<Value>, GhError> {
        let top = 250 - u64::from(n - 1) * 100;
        Ok((top.saturating_sub(99).max(1)..=top)
            .rev()
            .map(|i| if i % 10 == 0 { json!({"number": i, "pull_request": {}}) } else { json!({"number": i}) })
            .collect())
    };
    let mut asked = vec![];
    let first = read_issue_pages(None, |n| {
        asked.push(n);
        page(n)
    })
    .unwrap();
    assert_eq!((asked.as_slice(), first.len()), (&[1][..], 90), "the first look reads one page, PRs left out");
    asked.clear();
    let since = read_issue_pages(Some(120), |n| {
        asked.push(n);
        page(n)
    })
    .unwrap();
    assert_eq!(asked, [1, 2], "page 2 reaches #120");
    assert!(since.iter().any(|i| i.number == 121) && since.iter().all(|i| i.number % 10 != 0));
    asked.clear();
    read_issue_pages(Some(0), |n| {
        asked.push(n);
        page(n)
    })
    .unwrap();
    assert_eq!(asked, [1, 2, 3], "the third page is the last");
}

#[test]
fn pull_request_lists_are_read_back_to_the_last_look() {
    let (g, t) = forge();
    let fork = r#"{"number":7,"title":"Fix typo","body":null,"html_url":"https://github.com/o/r/pull/7",
      "user":{"login":"al","type":"User"},"author_association":"FIRST_TIME_CONTRIBUTOR","state":"open","draft":true,
      "head":{"ref":"patch-1","sha":"abc","repo":{"full_name":"al/r"}},"base":{"ref":"main"},
      "labels":[{"name":"docs"}],"created_at":"2026-10-20T00:00:00Z","updated_at":"2026-10-21T00:00:00Z"}"#;
    let bot = r#"{"number":6,"title":"Bump x from 1.0.0 to 1.0.1","html_url":"u","state":"closed",
      "merged_at":"2026-10-19T00:00:00Z","user":{"login":"dependabot[bot]","type":"Bot"},
      "author_association":"NONE","head":{"ref":"dependabot/x","sha":"def","repo":null},"base":{"ref":"main"},
      "created_at":"2026-10-18T00:00:00Z","updated_at":"2026-10-19T00:00:00Z"}"#;
    let list = format!("{API}/repos/o/r/pulls?state=all&sort=updated&direction=desc&per_page=100&page=1");
    t.ok("GET", &list, &format!("[{fork}, {bot}]"));
    t.ok("GET", &list, &format!("[{fork}, {bot}]"));
    let all = g.recent_change_requests("o/r", None).unwrap();
    let (a, b) = (&all[0], &all[1]);
    assert_eq!((a.number, a.author.as_str(), a.body.as_str(), a.draft), (7, "al", "", true));
    assert_eq!((a.head_repo.as_deref(), a.head_branch.as_str(), a.head_sha.as_str()), (Some("al/r"), "patch-1", "abc"));
    assert_eq!(
        (a.state, a.collaborator, a.is_bot, a.labels.clone()),
        (PrState::Open, false, false, vec!["docs".into()])
    );
    assert_eq!((b.state, b.is_bot, b.head_repo.as_deref()), (PrState::Merged, true, None));
    let since = g.recent_change_requests("o/r", Some("2026-10-20T00:00:00Z")).unwrap();
    assert_eq!(since.iter().map(|p| p.number).collect::<Vec<_>>(), [7], "updated before the last look");

    t.ok("GET", &format!("{API}/repos/o/r/pulls/7"), r#"{"changed_files":2,"additions":10,"deletions":3}"#);
    let st = g.change_request_stats("o/r", 7).unwrap();
    assert_eq!((st.changed_files, st.additions, st.deletions), (2, 10, 3));
}

#[test]
fn pull_pages_stop_at_the_first_one_updated_before_the_last_look() {
    let at = |d: u32| format!("2026-10-{d:02}T00:00:00Z");
    // 150 pull requests, 100 a page; page 1 updated on day 28, page 2 on day 10.
    let page = |n: u32| -> Result<Vec<Value>, GhError> {
        let (count, day) = if n == 1 { (100, 28) } else { (50, 10) };
        Ok((0..count).map(|i| json!({"number": n * 1000 + i, "updated_at": at(day)})).collect())
    };
    let mut asked = vec![];
    let got = read_pull_pages(Some(&at(20)), |n| {
        asked.push(n);
        page(n)
    })
    .unwrap();
    assert_eq!((asked.as_slice(), got.len()), (&[1, 2][..], 100));
    asked.clear();
    read_pull_pages(None, |n| {
        asked.push(n);
        page(n)
    })
    .unwrap();
    assert_eq!(asked, [1], "the first look reads one page");
}

#[test]
fn issues_are_read_commented_labelled_and_closed() {
    let (g, t) = forge();
    let one = r#"{"id":901,"number":12,"title":"Crash","body":null,"html_url":"https://github.com/o/r/issues/12",
      "user":{"login":"al"},"labels":[{"name":"from-pdt"}],"created_at":"t","state":"closed","state_reason":"not_planned"}"#;
    t.ok("GET", &format!("{API}/repos/o/r/issues/12"), one);
    let i = g.issue("o/r", 12).unwrap().unwrap();
    assert_eq!((i.id, i.issue.number, i.closed, i.state_reason.as_deref()), (901, 12, true, Some("not_planned")));
    assert_eq!(
        (i.issue.body.as_str(), i.issue.labels.clone(), i.issue.author.as_str()),
        ("", vec!["from-pdt".to_string()], "al")
    );
    assert!(!i.change_request);
    assert_eq!(g.issue("o/r", 13).unwrap(), None, "a 404");
    assert!(parse_issue(&json!({})).is_err());

    t.ok(
        "GET",
        &format!("{API}/repos/o/r/issues?state=all&sort=created&direction=desc&per_page=100&page=1"),
        &format!(r#"[{one}, {{"number":11,"pull_request":{{"url":"x"}}}}]"#),
    );
    let list = g.recent_issues("o/r", None).unwrap();
    assert_eq!(list.iter().map(|i| i.number).collect::<Vec<_>>(), [12], "pull requests are left out");

    t.ok(
        "GET",
        &format!("{API}/repos/o/r/issues/12/comments"),
        r#"[{"id":4,"user":{"login":"al"},"body":"same here"}]"#,
    );
    assert_eq!(g.issue_comments("o/r", 12).unwrap()[0].body, "same here");

    t.ok("POST", &format!("{API}/repos/o/r/issues/12/comments"), r#"{"html_url":"https://c/1"}"#);
    assert_eq!(g.comment_issue("o/r", 12, "@here: hi").unwrap(), "https://c/1");

    t.ok("GET", &format!("{API}/repos/o/r/labels?per_page=100"), r#"[{"name":"Bug"},{"name":"P1"}]"#);
    t.ok("POST", &format!("{API}/repos/o/r/issues"), &one.replace("\"closed\"", "\"open\""));
    let new = NewIssue { title: "Crash".into(), body: "It fell over".into(), labels: vec!["bug".into()] };
    let made = g.create_issue("o/r", &new).unwrap();
    assert_eq!((made.number, made.url.as_str()), (12, "https://github.com/o/r/issues/12"));
    assert_eq!(
        body_of(t.sent().last().unwrap()),
        json!({"title": "Crash", "body": "It fell over", "labels": ["Bug"]}),
        "as the repository spells it"
    );
    // PDT-931: GitHub would drop a label it lacks without saying so.
    t.ok("GET", &format!("{API}/repos/o/r/labels?per_page=100"), r#"[{"name":"bug"}]"#);
    let e = g.create_issue("o/r", &NewIssue { labels: vec!["bgu".into()], ..new.clone() });
    assert!(
        matches!(&e, Err(ForgeError::Refused(m)) if m == "label `bgu` doesn't exist on o/r (close: `bug`)"),
        "{e:?}"
    );
    assert_eq!(t.sent().last().unwrap().method, "GET", "no issue is opened");
    t.ok("POST", &format!("{API}/repos/o/r/issues"), one);
    g.create_issue("o/r", &NewIssue { labels: vec![], ..new }).unwrap();
    assert_eq!(body_of(t.sent().last().unwrap()), json!({"title": "Crash", "body": "It fell over"}), "no labels");

    t.ok("GET", &format!("{API}/repos/o/r/labels?per_page=100"), r#"[{"name":"bug"},{"name":"P1"}]"#);
    t.ok("POST", &format!("{API}/repos/o/r/issues/12/labels"), "[]");
    g.add_labels("o/r", 12, &["bug".into(), "p1".into()]).unwrap();
    g.add_labels("o/r", 12, &[]).unwrap();

    t.ok("PATCH", &format!("{API}/repos/o/r/issues/12"), "{}");
    t.ok("PATCH", &format!("{API}/repos/o/r/issues/12"), "{}");
    g.close_issue("o/r", 12, CloseReason::Duplicate, Some(901)).unwrap();
    g.close_issue("o/r", 12, CloseReason::NotPlanned, Some(901)).unwrap();
    let sent = t.sent();
    let n = sent.len();
    assert_eq!(
        body_of(&sent[n - 3]),
        json!({"labels": ["bug", "P1"]}),
        "added (POST) as the repository spells them, not replaced; none sends nothing"
    );
    assert_eq!(
        body_of(&sent[n - 2]),
        json!({"state": "closed", "state_reason": "duplicate", "duplicate_issue_id": 901})
    );
    assert_eq!(body_of(&sent[n - 1]), json!({"state": "closed", "state_reason": "not_planned"}));

    // PDT-916: GitHub would make a label it lacks.
    t.ok("GET", &format!("{API}/repos/o/r/labels?per_page=100"), r#"[{"name":"bug"},{"name":"P1"}]"#);
    let e = g.add_labels("o/r", 12, &["bug".into(), "Bgu".into()]);
    assert!(
        matches!(&e, Err(ForgeError::Refused(m)) if m == "label `Bgu` doesn't exist on o/r (close: `bug`)"),
        "{e:?}"
    );
    assert_eq!(t.sent().last().unwrap().method, "GET", "nothing is added");
}

/// PDT-968: a label is looked up by name, so one past the list's last page read (1,000 labels) is still found; only one
/// the lookup misses reads the list, for the close ones.
#[test]
fn labels_are_looked_up_by_name_past_the_lists_pages() {
    let (g, t) = forge();
    let list = format!("{API}/repos/o/r/labels?per_page=100");
    for n in 1..=pdt_forge::rest::MAX_PAGES + 1 {
        let next = format!("<{API}/repos/o/r/labels?per_page=100&page={}>; rel=\"next\"", n + 1);
        let page = format!(r#"[{{"name":"label-{n}"}}]"#);
        let res = Response::new(200, page);
        t.on("GET", &list, if n <= pdt_forge::rest::MAX_PAGES { res.with_header("Link", &next) } else { res });
    }
    t.ok("GET", &format!("{API}/repos/o/r/labels/area%3A%20ui"), r#"{"name":"Area: UI"}"#);
    t.ok("POST", &format!("{API}/repos/o/r/issues/12/labels"), "[]");
    g.add_labels("o/r", 12, &["area: ui".into(), "AREA: UI".into()]).unwrap();
    assert_eq!(
        t.urls(),
        [format!("GET {API}/repos/o/r/labels/area%3A%20ui"), format!("POST {API}/repos/o/r/issues/12/labels")],
        "one lookup for both spellings, and no list"
    );
    assert_eq!(body_of(t.sent().last().unwrap()), json!({"labels": ["Area: UI"]}));

    // Not found by name: the list is read (as far as it goes) to name the close ones.
    let e = g.add_labels("o/r", 12, &["label-12".into()]);
    assert!(
        matches!(&e, Err(ForgeError::Refused(m)) if m.starts_with("label `label-12` doesn't exist on o/r (close: `label-1`")),
        "{e:?}"
    );
    assert_eq!(t.sent().last().unwrap().method, "GET", "nothing is added");

    // A name of dots alone would be another path: it is matched in the list only.
    let before = t.sent().len();
    assert!(g.add_labels("o/r", 12, &["..".into()]).is_err());
    assert!(t.urls()[before..].iter().all(|u| !u.contains("/labels/")), "{:?}", t.urls());
}

#[test]
fn reads_releases_and_starts_workflows() {
    let (g, t) = forge();
    t.ok(
        "GET",
        &format!("{API}/repos/o/r/releases/latest"),
        r#"{"tag_name":"v0.2.0","name":"","html_url":"https://github.com/o/r/releases/tag/v0.2.0",
          "published_at":"2026-10-28T10:00:00Z","body":"Added things","draft":false,"prerelease":false}"#,
    );
    let r = g.release("o/r", None).unwrap().unwrap();
    assert_eq!((r.tag.as_str(), r.name.as_str(), r.notes.as_str()), ("v0.2.0", "v0.2.0", "Added things"));
    assert_eq!(r.published_at.as_deref(), Some("2026-10-28T10:00:00Z"));
    t.on("GET", &format!("{API}/repos/o/r/releases/tags/v9.9.9"), Response::new(404, r#"{"message":"Not Found"}"#));
    assert_eq!(g.release("o/r", Some("v9.9.9")).unwrap(), None, "a 404");
    t.ok("GET", &format!("{API}/repos/o/r/releases/tags/v1.0.0"), r#"{"tag_name":"v1.0.0","prerelease":true}"#);
    assert_eq!(g.release("o/r", Some("v1.0.0")).unwrap(), None, "a pre-release is not a release");
    t.ok(
        "GET",
        &format!("{API}/repos/o/r/releases?per_page=10"),
        r#"[{"tag_name":"v0.3.0","draft":true},{"tag_name":"v0.2.1-exp.2","prerelease":true,"draft":false},
            {"tag_name":"v0.2.0"}]"#,
    );
    let r = g.newest_release("o/r").unwrap().unwrap();
    assert_eq!(r.tag, "v0.2.1-exp.2", "the newest, a pre-release too, never a draft");

    // PDT-288: the recent ones (no drafts), and how far main is from a tag.
    t.ok(
        "GET",
        &format!("{API}/repos/o/r/releases?per_page=30"),
        r#"[{"tag_name":"v0.3.0","draft":true},{"tag_name":"v0.2.1-nightly.20261030","prerelease":true},
            {"tag_name":"v0.2.0"}]"#,
    );
    let tags: Vec<String> = g.recent_releases("o/r").unwrap().into_iter().map(|r| r.tag).collect();
    assert_eq!(tags, ["v0.2.1-nightly.20261030", "v0.2.0"]);
    t.ok("GET", &format!("{API}/repos/o/r/compare/v0.2.0...main?per_page=1"), r#"{"ahead_by":3,"behind_by":0}"#);
    assert_eq!(g.commits_ahead("o/r", "v0.2.0", "main").unwrap(), Some(3));
    t.on("GET", &format!("{API}/repos/o/r/compare/nope...main?per_page=1"), Response::new(404, "{}"));
    assert_eq!(g.commits_ahead("o/r", "nope", "main").unwrap(), None, "an unknown tag");

    t.on("POST", &format!("{API}/repos/o/r/actions/workflows/release.yml/dispatches"), Response::new(204, ""));
    let inputs = BTreeMap::from([("bump".to_string(), "minor".to_string())]);
    let ci = GithubActions::new(g.clone());
    ci.trigger("o/r", "main", "release.yml", &inputs).unwrap();
    assert_eq!(body_of(t.sent().last().unwrap()), json!({"ref": "main", "inputs": {"bump": "minor"}}));
    t.on(
        "POST",
        &format!("{API}/repos/o/r/actions/workflows/nope.yml/dispatches"),
        Response::new(404, r#"{"message":"Not Found"}"#),
    );
    let e = ci.trigger("o/r", "main", "nope.yml", &inputs).unwrap_err();
    assert!(matches!(&e, ForgeError::Failed(m) if m.contains("no workflow nope.yml")), "{e:?}");
    // By a run's name: the workflow's id is looked up.
    t.ok(
        "GET",
        &format!("{API}/repos/o/r/actions/workflows?per_page=100"),
        r#"{"workflows":[{"id":5,"name":"audit"}]}"#,
    );
    t.on("POST", &format!("{API}/repos/o/r/actions/workflows/5/dispatches"), Response::new(204, ""));
    ci.trigger("o/r", "main", "audit", &BTreeMap::new()).unwrap();
    assert_eq!(t.sent().last().unwrap().url, format!("{API}/repos/o/r/actions/workflows/5/dispatches"));
}

#[test]
fn merges_turn_on_auto_merge_or_merge_a_clean_pr() {
    let (g, t) = forge();
    let id = r#"{"data":{"repository":{"pullRequest":{"id":"PR_7"}}}}"#;
    t.ok("POST", GQL, id).ok("POST", GQL, r#"{"data":{"enablePullRequestAutoMerge":{"clientMutationId":null}}}"#);
    g.merge("o/r", 7, Some(MergeStrategy::Squash)).unwrap();
    assert_eq!(body_of(&t.sent()[1])["variables"], json!({"id": "PR_7", "method": "SQUASH"}));

    let clean = r#"{"errors":[{"message":"Pull request Pull request is in clean status"}]}"#;
    t.ok("POST", GQL, id).ok("POST", GQL, clean);
    t.ok("PUT", &format!("{API}/repos/o/r/pulls/7/merge"), r#"{"merged":true}"#);
    g.merge("o/r", 7, Some(MergeStrategy::Rebase)).unwrap();
    let sent = t.sent();
    assert_eq!(sent.last().unwrap().method, "PUT");
    assert_eq!(body_of(sent.last().unwrap()), json!({"merge_method": "rebase"}));

    // A merge queue picks the strategy: a clean PR joins the queue.
    t.ok("POST", GQL, id).ok("POST", GQL, clean).ok(
        "POST",
        GQL,
        r#"{"data":{"enqueuePullRequest":{"clientMutationId":null}}}"#,
    );
    g.merge("o/r", 7, None).unwrap();
    let sent = t.sent();
    assert_eq!(body_of(&sent[sent.len() - 2])["variables"]["method"], Value::Null);
    assert!(body_of(sent.last().unwrap())["query"].as_str().unwrap().contains("enqueuePullRequest"));

    let refused = r#"{"errors":[{"message":"Pull request is in unstable status"}]}"#;
    t.ok("POST", GQL, id).ok("POST", GQL, refused);
    assert!(
        matches!(g.merge("o/r", 7, None), Err(ForgeError::NotReady(m)) if m.contains("checks o/r doesn't require"))
    );

    // PDT-297: a repository that turned auto-merge off since PDT read it merges the PR at once.
    t.ok("POST", GQL, id).ok(
        "POST",
        GQL,
        r#"{"errors":[{"message":"Auto merge is not allowed for this repository"}]}"#,
    );
    t.ok("PUT", &format!("{API}/repos/o/r/pulls/7/merge"), r#"{"merged":true}"#);
    g.merge("o/r", 7, Some(MergeStrategy::Squash)).unwrap();
    assert_eq!(body_of(t.sent().last().unwrap()), json!({"merge_method": "squash"}));

    // PDT-269: only while the head is the one approved.
    t.ok("POST", GQL, id).ok("POST", GQL, r#"{"data":{"enablePullRequestAutoMerge":{"clientMutationId":null}}}"#);
    g.merge_head("o/r", 7, Some(MergeStrategy::Squash), Some("abc")).unwrap();
    let sent = t.sent();
    let last = body_of(sent.last().unwrap());
    assert_eq!(last["variables"], json!({"id": "PR_7", "method": "SQUASH", "head": "abc"}));
    assert!(last["query"].as_str().unwrap().contains("expectedHeadOid:$head"));
    t.ok("POST", GQL, id).ok("POST", GQL, clean);
    t.ok("PUT", &format!("{API}/repos/o/r/pulls/7/merge"), r#"{"merged":true}"#);
    g.merge_head("o/r", 7, Some(MergeStrategy::Squash), Some("abc")).unwrap();
    assert_eq!(body_of(t.sent().last().unwrap()), json!({"merge_method": "squash", "sha": "abc"}));
}

/// PDT-297: a repository without auto-merge never asks for it: the PR joins its merge queue, or merges at once.
#[test]
fn merges_without_auto_merge_go_straight_in() {
    let (g, t) = forge();
    let id = r#"{"data":{"repository":{"autoMergeAllowed":false,"pullRequest":{"id":"PR_7"}}}}"#;
    t.ok("POST", GQL, id);
    t.ok("PUT", &format!("{API}/repos/o/r/pulls/7/merge"), r#"{"merged":true}"#);
    g.merge_head("o/r", 7, Some(MergeStrategy::Merge), Some("abc")).unwrap();
    let sent = t.sent();
    assert_eq!(sent.len(), 2, "no auto-merge mutation: {sent:?}");
    assert_eq!(body_of(&sent[1]), json!({"merge_method": "merge", "sha": "abc"}));

    t.ok("POST", GQL, id).ok("POST", GQL, r#"{"data":{"enqueuePullRequest":{"clientMutationId":null}}}"#);
    g.merge("o/r", 7, None).unwrap();
    let sent = t.sent();
    assert!(body_of(sent.last().unwrap())["query"].as_str().unwrap().contains("enqueuePullRequest"));
    assert!(!sent.iter().any(|r| r.body.as_deref().unwrap_or_default().contains("enablePullRequestAutoMerge")));

    // GitHub refuses the merge (required checks pending, a required review): its reason.
    t.ok("POST", GQL, id);
    t.on(
        "PUT",
        &format!("{API}/repos/o/r/pulls/7/merge"),
        Response::new(405, r#"{"message":"Required status check \"ci\" is expected."}"#),
    );
    let e = g.merge("o/r", 7, Some(MergeStrategy::Squash)).unwrap_err();
    assert!(matches!(&e, ForgeError::Refused(m) if m.contains("Required status check")), "{e:?}");
}

#[test]
fn reads_merge_settings() {
    let (g, t) = forge();
    t.ok(
        "POST",
        GQL,
        r#"{"data":{"repository":{"squashMergeAllowed":true,"mergeCommitAllowed":false,
      "rebaseMergeAllowed":true,"autoMergeAllowed":false,"mergeQueue":{"id":"MQ_1"}}}}"#,
    );
    assert_eq!(
        g.merge_settings("o/r", "main").unwrap(),
        MergeSettings { squash: true, merge: false, rebase: true, queue: true, auto_merge: false }
    );
    assert_eq!(body_of(&t.sent()[0])["variables"]["base"], "main");
    let unsaid = parse_merge_settings(&json!({"repository":{"mergeQueue":null}})).unwrap();
    assert!(!unsaid.queue && unsaid.auto_merge, "auto-merge allowed when the answer doesn't say");
    assert!(parse_merge_settings(&json!({})).is_err());
}

#[test]
fn enterprise_calls_go_to_its_api() {
    let t = Arc::new(Recorded::new());
    let g = GithubApi::new(t.clone());
    g.set_account(Some(Account {
        token: "t".into(),
        api_url: "https://ghe.example.com/api/v3".into(),
        login: "me".into(),
        signed_in_at: None,
        ..Default::default()
    }));
    let _ = g.viewer_login();
    let _ = g.change_request("o/r", "b");
    assert_eq!(t.urls(), ["GET https://ghe.example.com/api/v3/user", "POST https://ghe.example.com/api/graphql"]);
}

/// What agents on ticket work are told about GitHub: PDT's tools, never `gh`.
#[test]
fn agents_read_ci_and_answer_with_pdt_tools() {
    use pdt_core::agent_context::{SessionContext, TicketWork, session_instructions};
    use pdt_core::workflow::events as ev;
    let notes = agent_notes();
    let news = [ev::CI_RUN_FAILED, ev::PR_COMMENTED].into_iter().collect();
    let ctx = SessionContext {
        port: 7420,
        session_id: "s1",
        project_id: "p1",
        project_name: "Work App",
        project_key: "WA",
        checkout: "/r/.worktrees/x",
        branch: Some("pdt-WA-7-x"),
        repo_path: "/r",
        base_branch: "main",
        ticket: Some(TicketWork { ticket_id: "t7", key: "WA-7", branch: "pdt-WA-7-x", base: "main", news }),
        personal: false,
        tools: &[],
        step: None,
        ci_branch: Some("pdt-WA-7-x"),
        forge: Some(&notes),
    };
    let t = session_instructions(&ctx, None);
    assert!(t.contains("`ci_runs` (the runs on pdt-WA-7-x and their failed jobs)"), "{t}");
    assert!(t.contains("`ci_failed_logs`") && t.contains("`change_request_view`"), "{t}");
    assert!(t.contains("answer it on the pull request (`change_request_comment`, with `replyTo`"), "{t}");
    assert!(t.contains("watch CI in a shell (sleep loops)"), "{t}");
    assert!(!t.contains("`gh "), "no gh commands: {t}");
    assert_eq!(GithubApi::offline().agent_notes(), notes);
    assert_eq!(GithubApi::offline().capabilities(), Capabilities::ALL);
}

/// The accounts a renewal stored, with the token each replaced.
type Stored = Arc<Mutex<Vec<(String, Account)>>>;

/// PDT-260: a login on an OAuth App with token expiration on, its token expiring `in_ms` from now.
fn expiring(in_ms: i64) -> (Arc<GithubApi>, Arc<Recorded>, Stored) {
    let t = Arc::new(Recorded::new());
    let g = Arc::new(GithubApi::new(t.clone()));
    g.set_account(Some(Account {
        token: "ghu_1".into(),
        api_url: API.into(),
        login: "me".into(),
        expires_at: Some(now_ms() + in_ms),
        refresh: Some(pdt_forge::login::Refresh {
            token: "ghr_1".into(),
            client_id: "Iv1.own".into(),
            expires_at: Some(now_ms() + 86_400_000),
        }),
        ..Default::default()
    }));
    let stored: Stored = Arc::default();
    let s = stored.clone();
    g.on_renewed(Some(Arc::new(move |old: &str, a: &Account| s.lock().unwrap().push((old.to_string(), a.clone())))));
    (g, t, stored)
}

const TOKEN_URL: &str = "https://github.com/login/oauth/access_token";
const RENEWED: &str = r#"{"access_token":"ghu_2","expires_in":28800,"refresh_token":"ghr_2",
    "refresh_token_expires_in":15724799,"token_type":"bearer","scope":""}"#;

fn refreshes(t: &Recorded) -> Vec<Request> {
    t.sent().into_iter().filter(|r| r.url == TOKEN_URL).collect()
}

#[test]
fn a_login_about_to_expire_is_renewed_before_the_call_and_its_new_refresh_token_stored() {
    let (g, t, stored) = expiring(5 * 60_000);
    t.ok("POST", TOKEN_URL, RENEWED);
    t.ok("GET", &format!("{API}/user"), r#"{"login":"me"}"#);
    t.ok("GET", &format!("{API}/user"), r#"{"login":"me"}"#);
    assert_eq!(g.viewer_login().unwrap(), "me");
    let sent = t.sent();
    assert_eq!(t.urls(), [format!("POST {TOKEN_URL}"), format!("GET {API}/user")], "renewed first");
    assert_eq!(sent[0].body.as_deref(), Some("client_id=Iv1.own&grant_type=refresh_token&refresh_token=ghr_1"));
    assert!(sent[1].headers.contains(&("Authorization", "Bearer ghu_2".into())), "the new token");

    // The rotated refresh token is stored at once, over the account it renewed.
    let a = g.account().unwrap();
    assert_eq!((a.token.as_str(), a.refresh.as_ref().unwrap().token.as_str()), ("ghu_2", "ghr_2"));
    assert!(a.expires_at.unwrap() > now_ms() + 7 * 3_600_000, "8 hours from now");
    assert_eq!(*stored.lock().unwrap(), [("ghu_1".to_string(), a.clone())]);

    // The new token lasts: the next call renews nothing.
    assert_eq!(g.viewer_login().unwrap(), "me");
    assert_eq!(refreshes(&t).len(), 1);
    assert_eq!(g.login_rejected_at(), None);
}

#[test]
fn a_login_far_from_expiry_is_not_renewed_and_the_login_check_renews_it_in_time() {
    let (g, t, _) = expiring(3_600_000);
    t.ok("GET", &format!("{API}/rate_limit"), "{}");
    assert_eq!(g.check_login(), Some(LoginCheck::Ok));
    assert!(refreshes(&t).is_empty());

    let (g, t, stored) = expiring(10 * 60_000);
    t.ok("POST", TOKEN_URL, RENEWED);
    t.ok("GET", &format!("{API}/rate_limit"), "{}");
    assert_eq!(g.check_login(), Some(LoginCheck::Ok), "the 5-minute check renews it with nothing else calling");
    assert_eq!((refreshes(&t).len(), stored.lock().unwrap().len()), (1, 1));
}

#[test]
fn a_401_on_a_login_that_renews_is_recovered_by_one_renewal_and_a_retry() {
    let (g, t, stored) = expiring(3_600_000);
    t.on("GET", &format!("{API}/user"), Response::new(401, r#"{"message":"Bad credentials"}"#));
    t.ok("POST", TOKEN_URL, RENEWED);
    t.ok("GET", &format!("{API}/user"), r#"{"login":"me"}"#);
    assert_eq!(g.viewer_login().unwrap(), "me");
    assert_eq!(t.urls(), [format!("GET {API}/user"), format!("POST {TOKEN_URL}"), format!("GET {API}/user")]);
    assert!(t.sent()[2].headers.contains(&("Authorization", "Bearer ghu_2".into())));
    assert_eq!((g.login_rejected_at(), stored.lock().unwrap().len()), (None, 1));

    // Refused again with the new token: no second renewal, and the login is refused as before.
    t.on("GET", &format!("{API}/user"), Response::new(401, r#"{"message":"Bad credentials"}"#));
    t.ok("POST", TOKEN_URL, RENEWED);
    t.on("GET", &format!("{API}/user"), Response::new(401, r#"{"message":"Bad credentials"}"#));
    t.on("GET", &format!("{API}/user"), Response::new(401, r#"{"message":"Bad credentials"}"#));
    let e = g.viewer_login().unwrap_err();
    assert!(matches!(&e, ForgeError::Unavailable(m) if m.contains("connect GitHub again")), "{e:?}");
    assert_eq!(refreshes(&t).len(), 2, "one renewal per call");
}

#[test]
fn a_refused_or_expired_refresh_token_asks_to_reconnect() {
    let (g, t, stored) = expiring(60_000);
    t.ok(
        "POST",
        TOKEN_URL,
        r#"{"error":"bad_refresh_token","error_description":"The refresh token passed is incorrect or expired."}"#,
    );
    let e = g.viewer_login().unwrap_err();
    assert!(matches!(&e, ForgeError::Unavailable(m) if m.contains("connect GitHub again")), "{e:?}");
    assert!(g.login_needed() && g.login_rejected_at().is_some(), "the Inbox asks to reconnect");
    assert!(stored.lock().unwrap().is_empty());
    assert_eq!(t.urls(), [format!("POST {TOKEN_URL}")], "the expiring token was not sent");
    // The login check tries the refresh token again, and it stays refused.
    t.ok("POST", TOKEN_URL, r#"{"error":"bad_refresh_token"}"#);
    assert_eq!(g.check_login(), Some(LoginCheck::Rejected));

    // A refresh token past its own expiry is not even sent.
    let (g, t, _) = expiring(60_000);
    let mut a = g.account().unwrap();
    a.refresh.as_mut().unwrap().expires_at = Some(now_ms() - 1);
    g.set_account(Some(a));
    assert!(matches!(g.viewer_login(), Err(ForgeError::Unavailable(_))));
    assert!(g.login_rejected_at().is_some());
    assert!(t.sent().is_empty(), "{:?}", t.urls());
}

#[test]
fn a_renewal_without_an_answer_keeps_the_token_until_it_expires_and_tries_again_later() {
    let (g, t, _) = expiring(5 * 60_000);
    t.on("POST", TOKEN_URL, Response::new(502, "<html>"));
    t.ok("GET", &format!("{API}/user"), r#"{"login":"me"}"#);
    t.ok("GET", &format!("{API}/user"), r#"{"login":"me"}"#);
    assert_eq!(g.viewer_login().unwrap(), "me", "the old token still works");
    assert_eq!(g.viewer_login().unwrap(), "me");
    assert_eq!(refreshes(&t).len(), 1, "no second try within a minute");
    assert!(t.sent()[1].headers.contains(&("Authorization", "Bearer ghu_1".into())));
    assert_eq!(g.login_rejected_at(), None, "not refused: GitHub didn't answer");

    // Already expired, and no answer: nothing is sent with the dead token, and the login isn't marked.
    let (g, t, _) = expiring(-1);
    t.on("POST", TOKEN_URL, Response::new(503, ""));
    assert!(matches!(g.viewer_login(), Err(ForgeError::Failed(_))));
    assert_eq!((t.urls(), g.login_rejected_at()), (vec![format!("POST {TOKEN_URL}")], None));
}

#[test]
fn two_calls_at_once_renew_the_token_once() {
    let (g, t, stored) = expiring(60_000);
    t.ok("POST", TOKEN_URL, RENEWED);
    for _ in 0..4 {
        t.ok("GET", &format!("{API}/user"), r#"{"login":"me"}"#);
    }
    let calls: Vec<_> = (0..4)
        .map(|_| {
            let g = g.clone();
            std::thread::spawn(move || g.viewer_login())
        })
        .collect();
    for c in calls {
        assert_eq!(c.join().unwrap().unwrap(), "me");
    }
    assert_eq!(refreshes(&t).len(), 1, "{:?}", t.urls());
    assert_eq!(stored.lock().unwrap().len(), 1);
    assert!(
        t.sent()
            .iter()
            .filter(|r| r.method == "GET")
            .all(|r| r.headers.contains(&("Authorization", "Bearer ghu_2".into())))
    );
}

#[test]
fn a_login_that_does_not_expire_never_renews() {
    let (g, t) = forge();
    assert_eq!((g.account().unwrap().expires_at, g.account().unwrap().refresh), (None, None));
    t.on("GET", &format!("{API}/user"), Response::new(401, r#"{"message":"Bad credentials"}"#));
    t.on("GET", &format!("{API}/user"), Response::new(401, r#"{"message":"Bad credentials"}"#));
    assert!(g.viewer_login().is_err());
    assert!(refreshes(&t).is_empty());
    t.on("GET", &format!("{API}/user"), Response::new(401, r#"{"message":"Bad credentials"}"#));
    assert_eq!(g.check_login(), Some(LoginCheck::Rejected));
    assert!(refreshes(&t).is_empty(), "{:?}", t.urls());
}

/// PDT-292: a workflow's completed runs (by file or by name), one run by id, and its failed jobs re-run.
#[test]
fn reads_a_workflows_completed_runs_and_one_run() {
    let (g, t) = forge();
    let run = r#"{"id":77,"run_attempt":1,"name":"release","status":"completed","conclusion":"failure",
        "head_sha":"abc","head_branch":"v1.2.0","html_url":"https://github.com/o/r/actions/runs/77",
        "created_at":"2026-10-30T08:17:00Z","updated_at":"2026-10-30T08:40:00Z","event":"workflow_dispatch",
        "display_title":"Release v1.2.0","path":".github/workflows/release.yml"}"#;
    t.ok(
        "GET",
        &format!("{API}/repos/o/r/actions/workflows/release.yml/runs?status=completed&per_page=50&branch=main"),
        &format!(r#"{{"total_count":1,"workflow_runs":[{run}]}}"#),
    );
    let ci = GithubActions::new(g.clone());
    let runs = ci.workflow_runs("o/r", "release.yml", Some("main"), true).unwrap();
    assert_eq!(runs.len(), 1);
    let r = &runs[0];
    assert_eq!((r.run.id.as_str(), r.run.state, r.run.branch.as_str()), ("77", CiState::Failed, "v1.2.0"));
    assert_eq!(
        (r.event.as_str(), r.title.as_str(), r.path.as_str()),
        ("workflow_dispatch", "Release v1.2.0", ".github/workflows/release.yml")
    );
    assert_eq!((r.updated_at.as_str(), r.version().as_deref()), ("2026-10-30T08:40:00Z", Some("v1.2.0")));

    // By name: its id from the workflow list.
    t.ok(
        "GET",
        &format!("{API}/repos/o/r/actions/workflows?per_page=100"),
        r#"{"workflows":[{"id":5,"name":"ci"},{"id":9,"name":"Release"}]}"#,
    );
    t.ok("GET", &format!("{API}/repos/o/r/actions/workflows/9/runs?status=completed"), r#"{"workflow_runs":[]}"#);
    assert!(ci.workflow_runs("o/r", "release", None, true).unwrap().is_empty());
    t.ok("GET", &format!("{API}/repos/o/r/actions/workflows?per_page=100"), r#"{"workflows":[{"id":5,"name":"ci"}]}"#);
    let e = ci.workflow_runs("o/r", "nightly", None, true).unwrap_err();
    assert!(matches!(&e, ForgeError::Failed(m) if m.contains("no workflow named")), "{e:?}");
    // Not only the completed ones (PDT-488): no status filter.
    t.ok(
        "GET",
        &format!("{API}/repos/o/r/actions/workflows/release.yml/runs?per_page=50&branch=release"),
        &format!(r#"{{"total_count":1,"workflow_runs":[{run}]}}"#),
    );
    assert_eq!(ci.workflow_runs("o/r", "release.yml", Some("release"), false).unwrap().len(), 1);

    t.ok("GET", &format!("{API}/repos/o/r/actions/runs/77"), run);
    assert_eq!(ci.workflow_run("o/r", "77").unwrap().unwrap().run.attempt, 1);
    t.on("GET", &format!("{API}/repos/o/r/actions/runs/78"), Response::new(404, r#"{"message":"Not Found"}"#));
    assert_eq!(ci.workflow_run("o/r", "78").unwrap(), None);
    t.on("POST", &format!("{API}/repos/o/r/actions/runs/77/rerun-failed-jobs"), Response::new(201, "{}"));
    ci.retry("o/r", &r.run, true).unwrap();
    assert!(t.sent().last().unwrap().url.ends_with("/actions/runs/77/rerun-failed-jobs"));
}

/// PDT-373: a file read, a branch made from another, and a commit of the file to it.
#[test]
fn reads_and_writes_a_file_on_a_new_branch() {
    let (g, t) = forge();
    t.ok("GET", &format!("{API}/repos/o/tap"), r#"{"default_branch":"trunk"}"#);
    assert_eq!(g.default_branch("o/tap").unwrap(), "trunk");
    t.ok(
        "GET",
        &format!("{API}/repos/o/tap/contents/Casks/thing.rb?ref=trunk"),
        r#"{"type":"file","path":"Casks/thing.rb","sha":"blob1","content":"Y2FzayAi\ndGhpbmci\n"}"#,
    );
    let f = g.file("o/tap", "Casks/thing.rb", "trunk").unwrap().unwrap();
    assert_eq!((f.text.as_str(), f.id.as_str()), ("cask \"thing\"", "blob1"));
    t.on("GET", &format!("{API}/repos/o/tap/contents/Casks/none.rb?ref=trunk"), Response::new(404, "{}"));
    assert_eq!(g.file("o/tap", "Casks/none.rb", "trunk").unwrap(), None);

    t.ok("GET", &format!("{API}/repos/o/tap/git/ref/heads/trunk"), r#"{"object":{"sha":"abc"}}"#);
    t.ok("POST", &format!("{API}/repos/o/tap/git/refs"), r#"{"ref":"refs/heads/thing-1.0.0"}"#);
    assert!(g.create_branch("o/tap", "thing-1.0.0", "trunk").unwrap());
    assert_eq!(body_of(t.sent().last().unwrap()), json!({"ref": "refs/heads/thing-1.0.0", "sha": "abc"}));
    t.ok("GET", &format!("{API}/repos/o/tap/git/ref/heads/trunk"), r#"{"object":{"sha":"abc"}}"#);
    t.on(
        "POST",
        &format!("{API}/repos/o/tap/git/refs"),
        Response::new(422, r#"{"message":"Reference already exists"}"#),
    );
    assert!(!g.create_branch("o/tap", "thing-1.0.0", "trunk").unwrap(), "already there");

    t.ok("PUT", &format!("{API}/repos/o/tap/contents/Casks/thing.rb"), r#"{"commit":{"sha":"c0ffee"}}"#);
    let w = FileWrite {
        branch: "thing-1.0.0".into(),
        path: "Casks/thing.rb".into(),
        text: "cask \"thing\"".into(),
        message: "thing 1.0.0".into(),
        replaces: Some("blob1".into()),
    };
    assert_eq!(g.write_file("o/tap", &w).unwrap(), "c0ffee");
    assert_eq!(
        body_of(t.sent().last().unwrap()),
        json!({"message": "thing 1.0.0", "content": "Y2FzayAidGhpbmci", "branch": "thing-1.0.0", "sha": "blob1"})
    );
}

/// PDT-879: a pull request's description, base, draft state, labels, reviewers and threads, and an issue's edits.
#[test]
fn edits_a_pull_request_and_its_threads_and_an_issue() {
    let (g, t) = forge();
    let pr = format!("{API}/repos/o/r/pulls/7");
    t.ok("GET", &pr, r#"{"number":7,"body":"Theirs."}"#);
    assert_eq!(g.change_request_body("o/r", 7).unwrap(), "Theirs.");
    t.ok("PATCH", &pr, "{}");
    let edit = ChangeRequestEdit { title: Some("New".into()), body: Some("Body".into()), base: None };
    g.edit_change_request("o/r", 7, &edit).unwrap();
    assert_eq!(body_of(t.sent().last().unwrap()), json!({"title": "New", "body": "Body"}), "only what changes");
    t.on("PATCH", &pr, Response::new(422, r#"{"message":"Validation Failed","errors":[{"message":"no base"}]}"#));
    let e = g.edit_change_request("o/r", 7, &ChangeRequestEdit { base: Some("gone".into()), ..Default::default() });
    assert!(matches!(&e, Err(ForgeError::Refused(m)) if m.contains("no base")), "{e:?}");
    t.ok("PATCH", &pr, "{}");
    g.reopen_change_request("o/r", 7).unwrap();
    assert_eq!(body_of(t.sent().last().unwrap()), json!({"state": "open"}));

    let id = r#"{"data":{"repository":{"autoMergeAllowed":true,"pullRequest":{"id":"PR_7"}}}}"#;
    t.ok("POST", GQL, id);
    t.ok("POST", GQL, r#"{"data":{"convertPullRequestToDraft":{"clientMutationId":null}}}"#);
    g.set_change_request_draft("o/r", 7, true).unwrap();
    t.ok("POST", GQL, id);
    t.ok("POST", GQL, r#"{"data":{"markPullRequestReadyForReview":{"clientMutationId":null}}}"#);
    g.set_change_request_draft("o/r", 7, false).unwrap();
    let sent = t.sent();
    let n = sent.len();
    assert!(body_of(&sent[n - 3])["query"].as_str().unwrap().contains("convertPullRequestToDraft"));
    assert!(body_of(&sent[n - 1])["query"].as_str().unwrap().contains("markPullRequestReadyForReview"));
    assert_eq!(body_of(&sent[n - 1])["variables"], json!({"id": "PR_7"}));

    let labels = format!("{API}/repos/o/r/issues/7/labels");
    t.ok("GET", &format!("{API}/repos/o/r/labels?per_page=100"), r#"[{"name":"bug"},{"name":"Ready"}]"#);
    t.ok("POST", &labels, "[]");
    t.ok("DELETE", &format!("{labels}/needs%20work"), "[]");
    t.on("DELETE", &format!("{labels}/gone"), Response::new(404, r#"{"message":"Label does not exist"}"#));
    t.ok("GET", &format!("{labels}?per_page=100"), r#"[{"name":"bug"},{"name":"ready"}]"#);
    let now = g.label_change_request("o/r", 7, &["ready".into()], &["needs work".into(), "gone".into()]).unwrap();
    assert_eq!(now, ["bug", "ready"], "a label it didn't have is no error");
    assert!(t.sent().iter().any(|r| r.method == "POST" && body_of(r) == json!({"labels": ["Ready"]})));
    t.ok("GET", &format!("{API}/repos/o/r/labels?per_page=100"), r#"[{"name":"bug"},{"name":"Ready"}]"#);
    let e = g.label_change_request("o/r", 7, &["ready-for-review".into()], &[]);
    assert!(matches!(&e, Err(ForgeError::Refused(m)) if m.contains("`ready-for-review` doesn't exist")), "{e:?}");

    let reviewers = format!("{API}/repos/o/r/pulls/7/requested_reviewers");
    t.ok("POST", &reviewers, "{}");
    t.ok("DELETE", &reviewers, "{}");
    let al = Reviewer { name: "@al".into(), team: false };
    let team = Reviewer { name: "o/core".into(), team: true };
    g.request_reviewers("o/r", 7, &[al.clone(), team], &[Reviewer { name: "bo".into(), team: false }]).unwrap();
    let sent = t.sent();
    let n = sent.len();
    assert_eq!(body_of(&sent[n - 2]), json!({"reviewers": ["al"], "team_reviewers": ["core"]}));
    assert_eq!(
        (sent[n - 1].method, body_of(&sent[n - 1])),
        ("DELETE", json!({"reviewers": ["bo"], "team_reviewers": []}))
    );
    t.on("POST", &reviewers, Response::new(422, r#"{"message":"Reviews may only be requested from collaborators."}"#));
    let e = g.request_reviewers("o/r", 7, std::slice::from_ref(&al), &[]);
    assert!(matches!(&e, Err(ForgeError::Refused(m)) if m.contains("collaborators")), "{e:?}");
    assert!(!format!("{e:?}").contains("already done"), "nothing had changed");
    // A call that fails after another changed something says what had (PDT-969).
    t.ok("POST", &reviewers, "{}");
    t.on("DELETE", &reviewers, Response::new(502, "Bad Gateway"));
    let e = g.request_reviewers("o/r", 7, &[al], &[Reviewer { name: "bo".into(), team: false }]).unwrap_err();
    assert!(e.to_string().contains("(already done: reviews requested: @al)"), "{e}");
    t.ok("GET", &format!("{API}/repos/o/r/labels?per_page=100"), r#"[{"name":"bug"},{"name":"Ready"}]"#);
    t.ok("POST", &labels, "[]");
    t.ok("DELETE", &format!("{labels}/needs%20work"), "[]");
    t.on("DELETE", &format!("{labels}/gone"), Response::new(502, "Bad Gateway"));
    let e = g.label_change_request("o/r", 7, &["ready".into()], &["needs work".into(), "gone".into()]).unwrap_err();
    assert!(e.to_string().contains("(already done: labels added: Ready, label removed: needs work)"), "{e}");

    t.ok(
        "POST",
        GQL,
        r#"{"data":{"repository":{"pullRequest":{"reviewThreads":{"nodes":[
            {"id":"RT_1","isResolved":false,"isOutdated":true,"path":"a.rs","line":3,"comments":{"nodes":[
              {"databaseId":55,"url":"u","body":"nit","authorAssociation":"MEMBER","author":{"__typename":"User","login":"al"}},
              {"databaseId":56,"url":"u2","body":"ok","authorAssociation":"NONE","author":{"__typename":"Bot","login":"ci"}}]}}]}}}}}"#,
    );
    let threads = g.review_threads("o/r", 7).unwrap();
    assert!(!threads.truncated);
    let threads = threads.threads;
    assert_eq!(threads.len(), 1);
    let th = &threads[0];
    assert_eq!(
        (th.id.as_str(), th.resolved, th.outdated, th.path.as_deref(), th.line),
        ("RT_1", false, true, Some("a.rs"), Some(3))
    );
    assert_eq!((th.comments[0].id, th.comments[0].collaborator, th.comments[0].in_review), (55, true, true));
    assert!(th.comments[1].is_bot && !th.comments[1].collaborator);
    // More than a page of threads, and a thread with more than a page of comments (PDT-922): every one is read.
    let comment = |id: u32| {
        json!({"databaseId": id, "url": "u", "body": "b", "authorAssociation": "MEMBER",
                                   "author": {"__typename": "User", "login": "al"}})
    };
    let page = |threads: Value, more: Option<&str>| {
        json!({"data": {"repository": {"pullRequest": {"reviewThreads": {
            "pageInfo": {"hasNextPage": more.is_some(), "endCursor": more}, "nodes": threads}}}}})
        .to_string()
    };
    let thread = |id: &str, comments: Value, more: Option<&str>| {
        json!({"id": id, "isResolved": false, "isOutdated": false, "path": "a.rs", "line": 1,
               "comments": {"pageInfo": {"hasNextPage": more.is_some(), "endCursor": more}, "nodes": comments}})
    };
    t.ok("POST", GQL, &page(json!([thread("RT_1", json!([comment(1)]), Some("c1"))]), Some("t1")));
    t.ok(
        "POST",
        GQL,
        &json!({"data": {"node": {"comments": {"pageInfo": {"hasNextPage": false}, "nodes": [comment(2)]}}}})
            .to_string(),
    );
    t.ok("POST", GQL, &page(json!([thread("RT_2", json!([comment(3)]), None)]), None));
    let before = t.sent().len();
    let threads = g.review_threads("o/r", 7).unwrap();
    assert!(!threads.truncated, "every one was read");
    let ids: Vec<_> =
        threads.threads.iter().map(|t| (t.id.as_str(), t.comments.iter().map(|c| c.id).collect::<Vec<_>>())).collect();
    assert_eq!(ids, [("RT_1", vec![1, 2]), ("RT_2", vec![3])]);
    let sent = t.sent();
    assert_eq!(sent.len(), before + 3);
    assert_eq!(body_of(&sent[before + 1])["variables"], json!({"id": "RT_1", "after": "c1"}));
    assert_eq!(body_of(&sent[before + 2])["variables"]["after"], "t1");
    // PDT-968: past the pages read, the rest is left out, and the answer says so.
    for n in 0..THREAD_PAGES {
        t.ok("POST", GQL, &page(json!([thread(&format!("RT_{n}"), json!([comment(1)]), None)]), Some("more")));
    }
    let threads = g.review_threads("o/r", 7).unwrap();
    assert_eq!((threads.threads.len(), threads.truncated), (THREAD_PAGES, true));

    // Update-branch: GitHub's 422 (a conflict, or a head that moved) is the forge saying no.
    let update = format!("{API}/repos/o/r/pulls/7/update-branch");
    t.on("PUT", &update, Response::new(202, "{}"));
    g.update_change_request_branch("o/r", 7, Some("abc")).unwrap();
    assert_eq!(body_of(t.sent().last().unwrap()), json!({"expected_head_sha": "abc"}));
    t.on("PUT", &update, Response::new(422, r#"{"message":"merge conflict between base and head"}"#));
    let e = g.update_change_request_branch("o/r", 7, Some("abc"));
    assert!(matches!(&e, Err(ForgeError::Refused(m)) if m.contains("merge conflict")), "{e:?}");
    t.ok("POST", GQL, r#"{"data":{"resolveReviewThread":{"thread":{"isResolved":true}}}}"#);
    g.resolve_review_thread("o/r", 7, "RT_1", true).unwrap();
    t.ok("POST", GQL, r#"{"data":{"unresolveReviewThread":{"thread":{"isResolved":false}}}}"#);
    g.resolve_review_thread("o/r", 7, "RT_1", false).unwrap();
    let sent = t.sent();
    let n = sent.len();
    assert!(body_of(&sent[n - 2])["query"].as_str().unwrap().contains("resolveReviewThread"));
    assert!(body_of(&sent[n - 1])["query"].as_str().unwrap().contains("unresolveReviewThread"));

    let issue = format!("{API}/repos/o/r/issues/12");
    t.ok("GET", &format!("{API}/repos/o/r/labels?per_page=100"), r#"[{"name":"bug"},{"name":"Ready"}]"#);
    t.ok("POST", &format!("{issue}/labels"), "[]");
    t.ok("DELETE", &format!("{issue}/labels/triage"), "[]");
    t.ok("POST", &format!("{issue}/assignees"), "{}");
    t.ok("DELETE", &format!("{issue}/assignees"), "{}");
    t.ok("PATCH", &issue, "{}");
    let edit = IssueEdit {
        title: Some("Crash on start".into()),
        add_labels: vec!["bug".into()],
        remove_labels: vec!["triage".into()],
        add_assignees: vec!["al".into()],
        remove_assignees: vec!["bo".into()],
        state: Some(IssueStateChange::Close(CloseReason::NotPlanned)),
        ..Default::default()
    };
    g.edit_issue("o/r", 12, &edit).unwrap();
    let sent = t.sent();
    let n = sent.len();
    assert_eq!(body_of(&sent[n - 5]), json!({"labels": ["bug"]}));
    assert_eq!((sent[n - 4].method, sent[n - 4].body.as_deref()), ("DELETE", None));
    assert_eq!(body_of(&sent[n - 3]), json!({"assignees": ["al"]}));
    assert_eq!(body_of(&sent[n - 2]), json!({"assignees": ["bo"]}));
    assert_eq!(
        (sent[n - 1].method, body_of(&sent[n - 1])),
        ("PATCH", json!({"title": "Crash on start", "state": "closed", "state_reason": "not_planned"})),
        "the title and the close last"
    );
    // An assignee GitHub refuses: the close isn't made, and the error says what already changed.
    t.ok("GET", &format!("{API}/repos/o/r/labels?per_page=100"), r#"[{"name":"bug"}]"#);
    t.ok("POST", &format!("{issue}/labels"), "[]");
    t.on("POST", &format!("{issue}/assignees"), Response::new(422, r#"{"message":"Validation Failed"}"#));
    let before = t.sent().len();
    let e = g.edit_issue("o/r", 12, &IssueEdit { remove_assignees: vec![], ..edit }).unwrap_err();
    assert!(matches!(&e, ForgeError::Refused(m) if m.contains("already done: labels added")), "{e:?}");
    assert!(t.sent()[before..].iter().all(|r| r.method != "PATCH"), "not closed");
    t.ok("PATCH", &issue, "{}");
    g.edit_issue("o/r", 12, &IssueEdit { state: Some(IssueStateChange::Reopen), ..Default::default() }).unwrap();
    assert_eq!(body_of(t.sent().last().unwrap()), json!({"state": "open", "state_reason": "reopened"}));
    let before = t.sent().len();
    g.edit_issue("o/r", 12, &IssueEdit::default()).unwrap();
    assert_eq!(t.sent().len(), before, "nothing to change sends nothing");
}

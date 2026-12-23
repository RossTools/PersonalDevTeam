//! The GitHub forge: [`Forge`] for [`GithubApi`], one method per forge operation.

use super::*;

impl Forge for GithubApi {
    fn name(&self) -> &'static str {
        "GitHub"
    }
    fn capabilities(&self) -> Capabilities {
        CAPABILITIES
    }
    fn agent_notes(&self) -> ForgeNotes {
        agent_notes()
    }
    fn queue_ref(&self, base: &str, number: u32) -> Option<String> {
        Some(queue_branch_prefix(base, number))
    }
    fn login_needed(&self) -> bool {
        (self.account().is_none() && self.wanted()) || self.rejected_at().is_some()
    }
    fn login_rejected_at(&self) -> Option<i64> {
        self.rejected_at()
    }
    fn change_request(&self, repo: &str, branch: &str) -> Result<Option<ChangeRequest>, ForgeError> {
        Ok(self.branch_pr(repo, branch)?)
    }
    fn change_request_number(&self, repo: &str, number: u32) -> Result<Option<ChangeRequest>, ForgeError> {
        let (owner, name) = owner_name(repo)?;
        match self.graphql(&pr_number_query(), json!({"owner": owner, "name": name, "number": number})) {
            Ok(d) => Ok(Some(&d["repository"]["pullRequest"]).filter(|n| n.is_object()).map(parse_pr)),
            Err(GhError::Status(200, m)) if m.contains("Could not resolve to a PullRequest") => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
    fn open_change_request(&self, repo: &str, new: &NewChangeRequest) -> Result<OpenedChangeRequest, ForgeError> {
        let body = json!({
            "title": new.title,
            "head": new.head,
            "base": new.base,
            "body": comment_body(&new.body),
            "draft": new.draft,
        });
        match self.send_json("POST", &format!("repos/{repo}/pulls"), body) {
            Ok(v) => Ok(parse_opened(&v)?),
            // A head GitHub doesn't have, or one with nothing the base lacks.
            Err(GhError::Status(422, m)) => Err(ForgeError::Refused(format!(
                "GitHub refused the pull request: {m}. Is {} pushed, with commits {} doesn't have?",
                new.head, new.base
            ))),
            Err(e) => Err(e.into()),
        }
    }
    fn merge_settings(&self, repo: &str, base: &str) -> Result<MergeSettings, ForgeError> {
        let (owner, name) = owner_name(repo)?;
        Ok(parse_merge_settings(
            &self.graphql(MERGE_SETTINGS_QUERY, json!({"owner": owner, "name": name, "base": base}))?,
        )?)
    }
    fn merge(&self, repo: &str, number: u32, strategy: Option<MergeStrategy>) -> Result<(), ForgeError> {
        self.merge_head(repo, number, strategy, None)
    }
    /// GraphQL's `expectedHeadOid`, and REST's `sha` for a merge at once. Auto-merge where the repository allows it;
    /// otherwise (PDT-297), and for a pull request that could merge now, into the merge queue (no strategy) or merged
    /// at once. A repository without auto-merge can't hold a merge for its checks: PDT's callers wait for CI first.
    fn merge_head(
        &self,
        repo: &str,
        number: u32,
        strategy: Option<MergeStrategy>,
        head: Option<&str>,
    ) -> Result<(), ForgeError> {
        let (id, auto_merge) = self.pr_node_id(repo, number)?;
        let method = strategy.map(merge_method);
        let (auto, enqueue, vars, queue_vars) = match head {
            Some(h) => (
                AUTO_MERGE_AT,
                ENQUEUE_AT,
                json!({"id": id, "method": method, "head": h}),
                json!({"id": id, "head": h}),
            ),
            None => (AUTO_MERGE, ENQUEUE, json!({"id": id, "method": method}), json!({"id": id})),
        };
        if auto_merge {
            match self.graphql(auto, vars) {
                Ok(_) => return Ok(()),
                // GitHub refuses auto-merge for a PR that could merge now ("is in clean status"), and where the
                // repository turned it off since: merge it as a repository without auto-merge does.
                Err(GhError::Status(200, m))
                    if m.contains("clean status") || m.contains("Auto merge is not allowed") => {}
                // Checks that aren't required still running (or failing): auto-merge can't wait for them.
                Err(GhError::Status(200, m)) if m.contains("unstable status") => {
                    return Err(ForgeError::NotReady(format!(
                        "GitHub can't hold the merge of #{number} for checks {repo} doesn't require"
                    )));
                }
                Err(e) => return Err(e.into()),
            }
        }
        // Through the merge queue when no strategy is given (a queue picks it), else at once.
        if strategy.is_none() && self.graphql(enqueue, queue_vars).is_ok() {
            return Ok(());
        }
        Ok(self.merge_now(repo, number, strategy, head)?)
    }
    fn viewer_login(&self) -> Result<String, ForgeError> {
        let login = s(&self.get("user")?, "login");
        if login.is_empty() { Err(GhError::BadAnswer("no login".into()).into()) } else { Ok(login) }
    }
    fn recent_issues(&self, repo: &str, after: Option<u64>) -> Result<Vec<Issue>, ForgeError> {
        Ok(read_issue_pages(after, |n| {
            let path =
                format!("repos/{repo}/issues?state=all&sort=created&direction=desc&per_page={ISSUE_PAGE}&page={n}");
            match self.get(&path)? {
                Value::Array(items) => Ok(items),
                _ => Err(GhError::BadAnswer("issues are not an array".into())),
            }
        })?)
    }
    fn recent_change_requests(&self, repo: &str, since: Option<&str>) -> Result<Vec<RepoChangeRequest>, ForgeError> {
        Ok(read_pull_pages(since, |n| {
            let path =
                format!("repos/{repo}/pulls?state=all&sort=updated&direction=desc&per_page={ISSUE_PAGE}&page={n}");
            match self.get(&path)? {
                Value::Array(items) => Ok(items),
                _ => Err(GhError::BadAnswer("pull requests are not an array".into())),
            }
        })?)
    }
    fn change_request_stats(&self, repo: &str, number: u32) -> Result<ChangeStats, ForgeError> {
        let v = self.get(&format!("repos/{repo}/pulls/{number}"))?;
        let n = |k: &str| v[k].as_u64().unwrap_or(0);
        Ok(ChangeStats { changed_files: n("changed_files"), additions: n("additions"), deletions: n("deletions") })
    }
    fn change_comments(&self, repo: &str, number: u32) -> Result<ChangeComments, ForgeError> {
        let (talk, talk_whole) = self.newest_pages(&format!("repos/{repo}/issues/{number}/comments?per_page=100"))?;
        let (lines, lines_whole) = self.newest_pages(&format!("repos/{repo}/pulls/{number}/comments?per_page=100"))?;
        let mut comments = parse_comments(&talk, false);
        comments.extend(parse_comments(&lines, true));
        Ok(ChangeComments { comments, truncated: !(talk_whole && lines_whole) })
    }
    fn change_reviews(&self, repo: &str, number: u32) -> Result<Vec<ChangeReview>, ForgeError> {
        Ok(parse_reviews(&self.get_pages(&format!("repos/{repo}/pulls/{number}/reviews?per_page=100"))?))
    }
    fn comment_change_request(&self, repo: &str, number: u32, body: &str) -> Result<String, ForgeError> {
        Ok(self.post_comment(&format!("repos/{repo}/issues/{number}/comments"), body)?)
    }
    fn reply_review_comment(&self, repo: &str, number: u32, comment_id: u64, body: &str) -> Result<String, ForgeError> {
        Ok(self.post_comment(&format!("repos/{repo}/pulls/{number}/comments/{comment_id}/replies"), body)?)
    }
    /// GitHub lists at most 3000 files, 100 a page ([`pdt_forge::rest::MAX_PAGES`] pages are read).
    fn change_request_files(&self, repo: &str, number: u32) -> Result<Vec<ChangeFile>, ForgeError> {
        Ok(parse_files(&self.get_pages(&format!("repos/{repo}/pulls/{number}/files?per_page=100"))?))
    }
    fn change_request_files_whole(&self, repo: &str, number: u32) -> Result<Option<Vec<ChangeFile>>, ForgeError> {
        Ok(self.get_whole_pages(&format!("repos/{repo}/pulls/{number}/files?per_page=100"))?.map(|f| parse_files(&f)))
    }
    fn review_change_request(
        &self,
        repo: &str,
        number: u32,
        verdict: ReviewVerdict,
        body: &str,
    ) -> Result<String, ForgeError> {
        let body = json!({"event": review_event(verdict), "body": comment_body(body)});
        let v = self.send_json("POST", &format!("repos/{repo}/pulls/{number}/reviews"), body)?;
        Ok(s(&v, "html_url"))
    }
    /// GitHub merges the base in (202 Accepted; the push follows). 422 when it can't: a conflict, or a fork's branch it
    /// may not push to.
    fn update_change_request_branch(&self, repo: &str, number: u32, head: Option<&str>) -> Result<(), ForgeError> {
        let body = match head {
            Some(h) => json!({"expected_head_sha": h}),
            None => json!({}),
        };
        match self.send_json("PUT", &format!("repos/{repo}/pulls/{number}/update-branch"), body) {
            Ok(_) => Ok(()),
            Err(GhError::Status(422, m)) => {
                Err(ForgeError::Refused(format!("GitHub can't bring the base into #{number}: {m}")))
            }
            Err(e) => Err(e.into()),
        }
    }
    fn close_change_request(&self, repo: &str, number: u32) -> Result<(), ForgeError> {
        self.send_json("PATCH", &format!("repos/{repo}/pulls/{number}"), json!({"state": "closed"}))?;
        Ok(())
    }
    fn reopen_change_request(&self, repo: &str, number: u32) -> Result<(), ForgeError> {
        self.send_json("PATCH", &format!("repos/{repo}/pulls/{number}"), json!({"state": "open"}))?;
        Ok(())
    }
    fn change_request_body(&self, repo: &str, number: u32) -> Result<String, ForgeError> {
        Ok(s(&self.get(&format!("repos/{repo}/pulls/{number}"))?, "body"))
    }
    /// 422 when GitHub won't: a base branch it doesn't have, say.
    fn edit_change_request(&self, repo: &str, number: u32, edit: &ChangeRequestEdit) -> Result<(), ForgeError> {
        let mut body = json!({});
        if let Some(t) = &edit.title {
            body["title"] = json!(t);
        }
        if let Some(b) = &edit.body {
            body["body"] = json!(comment_body(b));
        }
        if let Some(b) = &edit.base {
            body["base"] = json!(b);
        }
        match self.send_json("PATCH", &format!("repos/{repo}/pulls/{number}"), body) {
            Ok(_) => Ok(()),
            Err(GhError::Status(422, m)) => {
                Err(ForgeError::Refused(format!("GitHub refused the edit of #{number}: {m}")))
            }
            Err(e) => Err(e.into()),
        }
    }
    fn set_change_request_draft(&self, repo: &str, number: u32, draft: bool) -> Result<(), ForgeError> {
        let (id, _) = self.pr_node_id(repo, number)?;
        self.graphql(if draft { TO_DRAFT } else { TO_READY }, json!({"id": id}))?;
        Ok(())
    }
    /// A pull request's labels are its issue's: added with a POST, removed one by one (one it doesn't have is a 404).
    fn label_change_request(
        &self,
        repo: &str,
        number: u32,
        add: &[String],
        remove: &[String],
    ) -> Result<Vec<String>, ForgeError> {
        let add = self.known_labels(repo, add)?;
        let path = format!("repos/{repo}/issues/{number}/labels");
        let mut done = vec![];
        let mut steps = || -> Result<Vec<Value>, GhError> {
            if !add.is_empty() {
                self.send_json("POST", &path, json!({"labels": add}))?;
                done.push(format!("labels added: {}", add.join(", ")));
            }
            remove_labels(self, &path, remove, &mut done)?;
            self.get_pages(&format!("{path}?per_page=100"))
        };
        let now = steps().map_err(|e| already(e.into(), &done))?;
        Ok(now.iter().filter_map(|l| l["name"].as_str().map(String::from)).collect())
    }
    /// 422 for someone who can't review (not a collaborator, the author).
    fn request_reviewers(
        &self,
        repo: &str,
        number: u32,
        add: &[Reviewer],
        remove: &[Reviewer],
    ) -> Result<(), ForgeError> {
        let path = format!("repos/{repo}/pulls/{number}/requested_reviewers");
        let mut done = vec![];
        for (method, who, what) in
            [("POST", add, "reviews requested"), ("DELETE", remove, "review requests taken back")]
        {
            if who.is_empty() {
                continue;
            }
            match self.send_json(method, &path, reviewers_body(who)) {
                Ok(_) => {
                    let names: Vec<&str> = who.iter().map(|r| r.name.as_str()).collect();
                    done.push(format!("{what}: {}", names.join(", ")));
                }
                Err(GhError::Status(422, m)) => {
                    let e = ForgeError::Refused(format!("GitHub refused the reviewers of #{number}: {m}"));
                    return Err(already(e, &done));
                }
                Err(e) => return Err(already(e.into(), &done)),
            }
        }
        Ok(())
    }
    /// Every thread with every comment, a page of 100 at a time, up to [`THREAD_PAGES`] pages of each: past 2,000
    /// threads, or 2,000 comments in one thread, the rest is left out and the answer says so.
    fn review_threads(&self, repo: &str, number: u32) -> Result<ReviewThreads, ForgeError> {
        let (owner, name) = owner_name(repo)?;
        let mut out = ReviewThreads::default();
        let mut after: Option<String> = None;
        for _ in 0..THREAD_PAGES {
            let vars = json!({"owner": owner, "name": name, "number": number, "after": after});
            let (page, next) = parse_threads(&self.graphql(THREADS_QUERY, vars)?);
            for (mut thread, mut more) in page {
                for _ in 0..THREAD_PAGES {
                    let Some(cursor) = more.take() else { break };
                    let d = self.graphql(THREAD_COMMENTS_QUERY, json!({"id": thread.id, "after": cursor}))?;
                    let comments = &d["node"]["comments"];
                    thread.comments.extend(parse_thread_comments(comments, thread.path.as_deref(), thread.line));
                    more = next_page(comments);
                }
                out.truncated |= more.is_some();
                out.threads.push(thread);
            }
            after = next;
            if after.is_none() {
                break;
            }
        }
        out.truncated |= after.is_some();
        Ok(out)
    }
    fn resolve_review_thread(&self, _repo: &str, _number: u32, thread: &str, resolved: bool) -> Result<(), ForgeError> {
        self.graphql(if resolved { RESOLVE } else { UNRESOLVE }, json!({"id": thread}))?;
        Ok(())
    }
    /// Labels and assignees added and removed with their own calls, so the others' stay; then the title, description
    /// and state with one PATCH, last, so a call that fails before it leaves them (and a close) undone. A failure after
    /// the first change says what had changed (PDT-922).
    fn edit_issue(&self, repo: &str, number: u64, edit: &IssueEdit) -> Result<(), ForgeError> {
        let add = self.known_labels(repo, &edit.add_labels)?;
        let mut body = json!({});
        if let Some(t) = &edit.title {
            body["title"] = json!(t);
        }
        if let Some(b) = &edit.body {
            body["body"] = json!(comment_body(b));
        }
        match edit.state {
            Some(IssueStateChange::Close(r)) => {
                body["state"] = json!("closed");
                body["state_reason"] = json!(r.as_str());
            }
            Some(IssueStateChange::Reopen) => {
                body["state"] = json!("open");
                body["state_reason"] = json!("reopened");
            }
            None => {}
        }
        let issue = format!("repos/{repo}/issues/{number}");
        let mut done: Vec<String> = vec![];
        let steps = || -> Result<(), GhError> {
            if !add.is_empty() {
                self.send_json("POST", &format!("{issue}/labels"), json!({"labels": add}))?;
                done.push(format!("labels added: {}", add.join(", ")));
            }
            remove_labels(self, &format!("{issue}/labels"), &edit.remove_labels, &mut done)?;
            for (method, who, what) in [
                ("POST", &edit.add_assignees, "assignees added"),
                ("DELETE", &edit.remove_assignees, "assignees removed"),
            ] {
                if !who.is_empty() {
                    self.send_json(method, &format!("{issue}/assignees"), json!({"assignees": who}))?;
                    done.push(what.into());
                }
            }
            if body.as_object().is_some_and(|o| !o.is_empty()) {
                self.send_json("PATCH", &issue, body)?;
            }
            Ok(())
        };
        steps().map_err(|e| already(e.into(), &done))
    }
    /// GitHub finds a label by name in any case.
    fn repo_label(&self, repo: &str, name: &str) -> Result<Option<String>, ForgeError> {
        match self.get(&format!("repos/{repo}/labels/{}", encode(name))) {
            Ok(v) => Ok(v["name"].as_str().map(String::from)),
            Err(GhError::Status(404, _)) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
    fn repo_labels(&self, repo: &str) -> Result<Vec<String>, ForgeError> {
        let all = self.get_pages(&format!("repos/{repo}/labels?per_page=100"))?;
        Ok(all.iter().filter_map(|l| l["name"].as_str().map(String::from)).collect())
    }
    fn issue(&self, repo: &str, number: u64) -> Result<Option<IssueDetail>, ForgeError> {
        match self.get(&format!("repos/{repo}/issues/{number}")) {
            Ok(v) => Ok(Some(parse_issue(&v)?)),
            Err(GhError::Status(404 | 410, _)) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
    fn issue_comments(&self, repo: &str, number: u64) -> Result<Vec<ChangeComment>, ForgeError> {
        Ok(parse_comments(&self.get_pages(&format!("repos/{repo}/issues/{number}/comments?per_page=100"))?, false))
    }
    /// Labels the login can't set (no push access) or the repository lacks are dropped by GitHub, not refused.
    /// GitHub would drop a label the repository lacks without saying so: it is refused first.
    fn create_issue(&self, repo: &str, new: &NewIssue) -> Result<Issue, ForgeError> {
        let labels = self.known_labels(repo, &new.labels)?;
        let mut body = json!({"title": new.title, "body": comment_body(&new.body)});
        if !labels.is_empty() {
            body["labels"] = json!(labels);
        }
        Ok(parse_issue(&self.send_json("POST", &format!("repos/{repo}/issues"), body)?)?.issue)
    }
    fn comment_issue(&self, repo: &str, number: u64, body: &str) -> Result<String, ForgeError> {
        Ok(self.post_comment(&format!("repos/{repo}/issues/{number}/comments"), body)?)
    }
    /// A POST adds them to the issue's (a PATCH of `labels` would replace the set).
    fn add_labels(&self, repo: &str, number: u64, labels: &[String]) -> Result<(), ForgeError> {
        let labels = self.known_labels(repo, labels)?;
        if labels.is_empty() {
            return Ok(());
        }
        self.send_json("POST", &format!("repos/{repo}/issues/{number}/labels"), json!({"labels": labels}))?;
        Ok(())
    }
    /// `state_reason`, and `duplicate_issue_id` for a duplicate (GitHub's "Close as duplicate").
    fn close_issue(
        &self,
        repo: &str,
        number: u64,
        reason: CloseReason,
        duplicate_of: Option<u64>,
    ) -> Result<(), ForgeError> {
        let mut body = json!({"state": "closed", "state_reason": reason.as_str()});
        if let (CloseReason::Duplicate, Some(id)) = (reason, duplicate_of) {
            body["duplicate_issue_id"] = json!(id);
        }
        self.send_json("PATCH", &format!("repos/{repo}/issues/{number}"), body)?;
        Ok(())
    }
    fn release(&self, repo: &str, tag: Option<&str>) -> Result<Option<Release>, ForgeError> {
        let path = match tag {
            Some(t) => format!("repos/{repo}/releases/tags/{}", encode(t)),
            None => format!("repos/{repo}/releases/latest"),
        };
        match self.get(&path) {
            Ok(v) => Ok(parse_release(&v)?),
            Err(GhError::Status(404, _)) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
    /// GitHub lists releases newest first; drafts are skipped.
    fn newest_release(&self, repo: &str) -> Result<Option<Release>, ForgeError> {
        let list = self.get(&format!("repos/{repo}/releases?per_page=10"))?;
        for v in list.as_array().into_iter().flatten() {
            if let Some(r) = parse_release_or_pre(v, true)? {
                return Ok(Some(r));
            }
        }
        Ok(None)
    }
    fn recent_releases(&self, repo: &str) -> Result<Vec<Release>, ForgeError> {
        let list = self.get(&format!("repos/{repo}/releases?per_page=30"))?;
        let mut out = vec![];
        for v in list.as_array().into_iter().flatten() {
            out.extend(parse_release_or_pre(v, true)?);
        }
        Ok(out)
    }
    /// GitHub's comparison of `base...head` (one commit asked for: only the count is read).
    fn commits_ahead(&self, repo: &str, base: &str, head: &str) -> Result<Option<u64>, ForgeError> {
        match self.get(&format!("repos/{repo}/compare/{}...{}?per_page=1", encode(base), encode(head))) {
            Ok(v) => Ok(Some(
                v["ahead_by"].as_u64().ok_or_else(|| GhError::BadAnswer("a comparison without ahead_by".into()))?,
            )),
            Err(GhError::Status(404, _)) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
    fn default_branch(&self, repo: &str) -> Result<String, ForgeError> {
        let v = self.get(&format!("repos/{repo}"))?;
        Ok(v["default_branch"]
            .as_str()
            .map(String::from)
            .ok_or_else(|| GhError::BadAnswer("a repository without default_branch".into()))?)
    }
    /// The contents API: the text comes base64-encoded, its blob sha is the id.
    fn file(&self, repo: &str, path: &str, branch: &str) -> Result<Option<RepoFile>, ForgeError> {
        match self.get(&format!("repos/{repo}/contents/{}?ref={}", path_segments(path), encode(branch))) {
            Ok(v) => Ok(Some(parse_file(&v)?)),
            Err(GhError::Status(404, _)) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
    fn create_branch(&self, repo: &str, branch: &str, from: &str) -> Result<bool, ForgeError> {
        let head = self.get(&format!("repos/{repo}/git/ref/heads/{}", path_segments(from)))?;
        let sha = head["object"]["sha"].as_str().ok_or_else(|| GhError::BadAnswer(format!("no head for {from}")))?;
        let body = json!({"ref": format!("refs/heads/{branch}"), "sha": sha});
        match self.send_json("POST", &format!("repos/{repo}/git/refs"), body) {
            Ok(_) => Ok(true),
            Err(GhError::Status(422, m)) if m.contains("already exists") => Ok(false),
            Err(e) => Err(e.into()),
        }
    }
    fn write_file(&self, repo: &str, write: &FileWrite) -> Result<String, ForgeError> {
        use base64::Engine;
        let mut body = json!({
            "message": write.message,
            "content": base64::engine::general_purpose::STANDARD.encode(&write.text),
            "branch": write.branch,
        });
        if let Some(id) = &write.replaces {
            body["sha"] = json!(id);
        }
        match self.send_json("PUT", &format!("repos/{repo}/contents/{}", path_segments(&write.path)), body) {
            Ok(v) => Ok(v["commit"]["sha"]
                .as_str()
                .map(String::from)
                .ok_or_else(|| GhError::BadAnswer("a file write without its commit".into()))?),
            Err(GhError::Status(409 | 422, m)) => {
                Err(ForgeError::Failed(format!("GitHub refused to write {}: {m}. Did it change since?", write.path)))
            }
            Err(e) => Err(e.into()),
        }
    }
}

/// Takes each of `labels` off at `path` (an issue's labels), adding to `done` each it took off; one it doesn't have is
/// a 404, and fine.
fn remove_labels(gh: &GithubApi, path: &str, labels: &[String], done: &mut Vec<String>) -> Result<(), GhError> {
    for l in labels {
        match gh.delete(&format!("{path}/{}", encode(l))) {
            Ok(_) => done.push(format!("label removed: {l}")),
            Err(GhError::Status(404, _)) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// `e`, saying what had already changed when a call fails after the first change (PDT-922, PDT-969): the caller then
/// knows what not to do again.
fn already(e: ForgeError, done: &[String]) -> ForgeError {
    if done.is_empty() { e } else { e.map_message(|m| format!("{m} (already done: {})", done.join(", "))) }
}

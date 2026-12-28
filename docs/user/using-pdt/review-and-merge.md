# Review and merge

When an agent has worked on a ticket, you read what it changed, send it feedback, approve and merge, all in PDT. With a
forge (GitHub, GitLab or PDT's local forge) the merge goes through the pull request or change request.

## The Changes view

Open a ticket's **Changes** tab (it shows the change's size, `+120 −8`), or **Changes** in a session's header, **Review
changes** in a branch's menu, or a project's **Worktrees** in **Settings**.

It shows everything on the branch against the base branch, committed or not, including new untracked files, on one
scrolling page like GitHub's **Files changed**. Each file's sticky header has its path (`old → new` for a rename),
`+added −removed`, **Uncommitted** when it has uncommitted changes, and its options.

- The file list on the left jumps to a file and highlights the one you're reading, with its comment count and a tick
  once viewed. The button at its top hides it.
- **Split** or **Unified** sets the layout (narrow windows are always unified).
- In a file's header: **Changes only** or **Whole file**; **Diff** or **Rendered** for Markdown; the arrow collapses it.
- **Viewed** marks a file read and collapses it, until the file changes again (remembered in this browser).
- Generated files (lockfiles, paths marked `linguist-generated` in `.gitattributes`), very large diffs and binary
  files start collapsed: **Load diff** shows one.
- Keys: **]** / **[** next and previous file, **v** mark viewed and move on, **c** comment on the picked lines.
- Leave the page and come back, and it is as you left it: the same file and place in it, **Rendered** where you chose
  it, collapsed files and a comment you were writing. When new commits changed the file, it opens at the file's top.
- The address follows the file you pick, so a reload or copied link opens at that file. Add `&line=12` to point at a
  line (`&side=old` for a removed one).

## Comment and send feedback

1. Click a line number to pick it; **Shift+click** another for a range.
2. Click **+** (or press **c**) and write your comment (Markdown). Comments stay drafts; the top bar counts them ("3
   draft comments").
3. Click **Send feedback**. Every draft goes to the branch's agent in one message, with each comment's file and lines,
   and is recorded on the ticket's **Activity**.

Threads follow their lines as the file changes; if the lines are gone, the thread says "The lines this was on have
changed". **Reply** to a thread, or **Resolve** it. **Delete** on a draft removes it at once; **Undo** on the toast
puts it back.

## Approve

Click **Approve** to approve the branch as it is now; commits pushed afterwards aren't covered.

With **A person approves before an automated merge** on in the project's settings, workflows and agents can only merge
branches you approved.

## Merge

Click **Merge…** (on the Changes view or in the ticket's menu). The dialog says what will happen and what's in the
way.

**With a pull request or change request** (a project with a forge: GitHub, GitLab, or PDT's
[local forge](../automation/run-configuration.md#without-github-the-local-forge)), the merge waits for CI, and the
button depends on the repository:

- **Add to merge queue** (**Add to merge train** on GitLab), if it uses one: the queue tests the change on the latest
  base branch and merges it.
- **Turn on auto-merge**, if it allows auto-merge: the forge merges once the required checks pass (at once if they
  already have).
- **Merge when CI passes**, otherwise, and always on the local forge: PDT merges it itself once CI passes (on the
  local forge, into the base branch on your machine). The badge says **Merging when CI passes** meanwhile.
- **Move to Done and clean up once it merges** (on by default): when it merges, the ticket moves to **Done**, its
  sessions and runs stop, and its worktree and workspace go. **Delete the branch** removes the branch too.

If the branch has no pull request yet, the dialog says **No pull request yet**; **Ask the agent to open one**.

A ticket's pull request is always one from its branch in your repository: a pull request from a fork whose branch has
the same name is never taken for it. Merge also refuses when the pull request's newest commit isn't the branch's
(local or pushed): push the branch, or check that the pull request is the ticket's.

If the pull request now merges into another branch than the ticket's base branch (the one its work started from and
was reviewed against), the dialog says **The base branch changed**, and its button names that branch (**Merge into
release when CI passes**, for example). Workflows and agents can't merge it until you have; once you have, PDT finishes
that merge (after CI, or after a merge queue drops it) only while the pull request still targets the branch you
confirmed.

**Without a forge** (`forge = "none"`, or a repository whose `origin` is on no forge PDT knows), PDT merges into the
base branch on your machine at once, with your git identity: **Merge commit** or **Squash** (remembered per project),
plus **Remove the worktree** and **Delete the branch**.

Your own **Merge…** doesn't wait for approvals or project policy. What workflows and agents may merge, and whether they wait for CI or
your approval, is project policy: see [Personas and approvals](../automation/personas-and-approvals.md).

### Waiting on your answer

While an agent's question about the ticket is open in the Inbox, workflows and agents don't merge it or move it to
**Done**: the ticket and its card on the board say **Waiting on your answer**, and the Pipeline waits at its merge.
Once you answer (or dismiss the question), it merges and finishes by itself. You can still merge it yourself with
**Merge…** (the dialog says the question is open) or move it to **Done**; moving it to **Done** closes the question.

## After the merge

PDT checks every minute whether each ticket's branch has merged, whichever way it was merged. When it has:

- if you chose to clean up once it merges, the ticket moves to **Done** and its worktree goes;
- otherwise the ticket shows **Move to Done and remove the worktree**: PDT stops what still runs there (asking first),
  removes the worktree and pulls the base branch into your main checkout.

A worktree with uncommitted changes is never thrown away without asking.

## Pull request and CI status

On projects with a forge, each ticket in progress shows its pull request or change request: a badge on its card and in the Sessions sidebar,
and details in the ticket's **Attempt** section. The badge reads **Draft**, open with its CI result, **Auto-merge**,
**Merging**, **Set to merge**, **In queue**, **CI failed**, **Conflict**, **Conflict (deferred)**, **Updating**,
**Resolving conflicts**, **Queue failed**, **Merged** or **Closed**; the
details list each CI run and its failed jobs, with links.

PDT checks the forge about once a minute (and when you open the ticket). If it can't reach the forge, the badge shows a
warning and the details say when it last checked.

When a pull request runs into trouble, PDT tells the agent working on it, which fixes it and pushes:

- **CI failed**: the agent gets the failed jobs and reads their logs. A failure that isn't the change's (a flaky
  step) it can retry: just that job (a Buildkite step or a GitHub Actions job), never the whole build, only on the
  pull request's newest commit and at most twice per job and commit (on GitLab, where a retry runs every failed job
  again, each of them counts). Each retry shows on the ticket's timeline, and
  the agent needs no confirmation for it;
- **a conflict** with the base branch: resolved once, at merge time (see [Conflicts](#conflicts));
- **dropped from the merge queue**, or **behind** its base while waiting to merge: PDT brings the branch up to date
  itself first, and the agent gets only what's left. When the queue dropped it because its own checks failed there,
  the agent always gets it next, since the same checks would fail again.

A pull request that was set to merge is set to merge again after the fix. If no agent is running on the ticket, you
get the news instead, as a ticket comment and an [Inbox](the-inbox.md) item that says what went wrong (which checks
failed, on which commit). **Hand to the Coder** on the item gives it to the ticket's agent, reopening its conversation
or starting a new one. This is the **PR notices** workflow; turn it off in **Workflows** to handle these yourself.

## When CI is cancelled

CI on the pull request's newest commit can end **cancelled** rather than passed or failed, for example when a newer run
on the same branch cancels it. Nothing would move the ticket on, so PDT re-runs that commit's CI once and notes it on
the ticket. If it is cancelled again, or can't be re-run, the ticket shows as stalled and goes to the
[Inbox](the-inbox.md) with **Re-run CI** and a link to the pull request; the item goes away by itself once a new
commit is pushed or CI runs again. Only the newest commit counts: a cancelled run on an older commit is left alone.

To re-run CI yourself, re-run the newest commit's run. Re-running an older commit's jobs can cancel the newest one's.
This is the **When CI is cancelled** workflow; turn it off in **Workflows** to handle cancelled CI yourself.

## Conflicts

A conflict means the base branch changed the same lines as the ticket's branch. The base keeps moving while a ticket
is worked on, so conflicts are fixed once, when the ticket is next to merge, not each time the base moves.

- **Before the merge** (while the ticket is in Code, Review, QA or Accept), a conflict is shown on the ticket as
  **Conflicts with main (deferred)** and recorded on its **Activity**, but its agent isn't interrupted. The Reviewer
  and QA work on the branch as it is.
- **At the merge**, the Pipeline first brings the branch up to date (**Updating with main…**): PDT merges the base in
  itself and pushes once.
  - No conflicts: it merges, with one CI run.
  - Only generated files conflict (lockfiles, generated code): PDT takes the base's version, runs the command you set
    for them, and commits. See [Generated files at merge time](../automation/run-configuration.md#generated-files-at-merge-time).
  - Real conflicts: only then does an agent get them (**Resolving conflicts (agent)**), with the files, the conflicting
    lines and the tickets merged into the base since. It resolves them, runs the checks and pushes.
- The same happens when the merge queue drops a pull request, or it falls behind while waiting to merge.

The ticket's **Activity** says how each update went: merged cleanly, regenerated, or resolved by the agent. Git
remembers each resolution (`git rerere`), so a conflict resolved once resolves itself the next time.

To have the agent told as soon as a conflict appears instead, set **When to resolve conflicts** to **Immediately** in
the project's settings, under **Pipeline and policies**.

Merging locally, the **Merge…** dialog lists the files under **The merge conflicts**; **Send to agent** asks the agent
to merge the base in and resolve them. Or just tell the agent in its session.

## On a phone

The Changes view is the same page, with sticky file headers. **Jump** goes straight to a file. Each file's header
keeps to one row: its checkbox marks it viewed, and its **⋯** holds **Whole file** (and **Rendered** for Markdown).
The review's actions sit at the bottom of the screen: **Approve** and **Merge…**, and **Send** once you have draft
comments. Tap a line number, tap another to extend the pick, then **+** to comment.

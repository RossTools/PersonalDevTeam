# Invariants that are easy to break

Rules the code relies on that a reasonable-looking change can quietly break. Each says where it is enforced, so a
change near it can keep it. The map of the code is in [architecture.md](architecture.md).

## The user's machine

- **The user's own agent settings and config files are never edited.** Claude gets per-session `--settings` and
  `--mcp-config` files, Codex `-c` flags and thread config, Devin a copy of its config with PDT's hook added. Codex's
  `notify` and `developer_instructions` are chained or prepended, never replaced (pdt-agents `hooks.rs`, `mcp.rs`,
  `adapter/`).
- **"Always allow" is session-only for every agent** (Claude `destination: "session"`, Codex `acceptForSession`,
  ACP `allow_session`), including switching mode after a plan. An agent's own option that saves a rule beyond the
  session (Cursor's "Allow always", Grok's `always-allow`) is never offered or picked; one kept for the session only
  (Antigravity's "Allow Always", in its server's memory) may be.
- **Children never inherit pdtd's `PDT_*` variables** (PDT sets the session's own afterwards), so a dev pdtd started
  in a stable-hosted terminal can't pick up the stable port or data folder. Agents also lose
  `ANTHROPIC_API_KEY`/`OPENAI_API_KEY` under the subscription policy (pdt-core `session.rs`). Claude conversations
  never get `--bare` (it drops the plan login).
- **The stable instance (port 7420) is the user's.** Agents never stop, restart or update it, never call its
  `/api/shutdown`, and tests never touch it or the real data folders ([testing.md](testing.md)). Only pdt-host and the
  user's Update do. A dev instance never updates; updates never install an older version.
- **Nothing from a release runs before it is verified.** pdt-update's `fetch_verified` trusts a release's
  `SHA256SUMS` only once `SHA256SUMS.sig` verifies against `brand::RELEASE_SIGNING_KEY` (when one is pinned), over the
  release's tag and `SHA256SUMS`, and the asset only once it matches. On macOS pdt-host also runs `codesign --verify`
  against `brand::MACOS_TEAM_ID` on the extracted `.app` before it removes quarantine and swaps it in. The install
  scripts pin the same key (a test checks) and check the same signature, and install.sh checks a fresh `.app` against
  the same Team ID and bundle id. A signature binds a release, not that it is current, so the install scripts also
  refuse a newest release that isn't a plain `vX.Y.Z` (on the stable channel) or is older than the floor the website's
  build writes into them (`site/src/install-floor.mjs`); only an exact `--version` gets past it. Pinning a key or changing it:
  [SDLC.md](../SDLC.md) "Release signing". Downloads follow redirects only to https, and pdt-host extracts an update
  into a fresh owner-only folder (`install::staging_beside`), never one with a fixed name another user could prepare.
- **A clone by URL is never left half-made where the user's retry goes.** git writes into a staging folder beside the
  destination (`.pdt-cloning-<repo>`), renamed into place once complete; each clone under way has a record in the
  data folder's `clones/`. Shutdown cancels the clones (`shutdown_clones`: git killed, staging removed) before
  anything else, and startup removes the staging folders of records a killed pdtd left (`remove_unfinished_clones`,
  only folders named as staging folders, never in a rehearsal). Adding a staging folder by path is refused
  (`clone_unfinished`). git runs in its own process group (process tree on Windows), and cancelling, a stall or
  shutdown kills the whole group (`cloning::kill_tree`), so no transport helper goes on downloading into the removed
  folder. It never prompts: `GIT_TERMINAL_PROMPT=0`, `GCM_INTERACTIVE=never`, `credential.interactive=never`, and
  `-o BatchMode=yes` on ssh. Clone, fetch and push run the user's own ssh, picked as their terminal's git would
  (`ssh::ssh_command`: `GIT_SSH_COMMAND`, then `core.sshCommand` from the user's global or system config, then
  `GIT_SSH`, else PDT's own), with BatchMode added when it runs ssh. PDT always sets `GIT_SSH_COMMAND`, a `GIT_SSH`
  that isn't ssh (plink) included: without it git would take the repository's own `core.sshCommand` before `GIT_SSH`.
- **A clone by URL checks what would refuse its project before git starts.** The key in use and a repository that is
  a remote project here are checked in `project_clones::clone` before the job starts, and again by `projects::add`
  (a race), so a long download is never thrown away over them. A finished clone stays on `GET /projects/clones`
  for ten minutes with its `result` (a cancelled one leaves at once), so a page that reloaded mid-clone still hears
  how it ended; `DELETE` dismisses it. The form sends its own job `id` and dismisses that job only once it is listed
  with the result its request answered (a `DELETE` on a running job cancels it).
- **CI and the release build run third-party actions only by commit SHA.** A tag can be moved to other code, which
  would build or upload a different release whose checksums still match. `scripts/check-action-pins.sh` enforces it;
  [SDLC.md](../SDLC.md) "Dependabot" says how to pin one.

## Talking to agents

- **Nothing is sent to an agent without the user's click or a workflow the user enabled.** Built-ins such as PR
  notices are enabled by default and can be turned off. Messages from workflows go through the outbox
  (pdt-api `workflow/outbox.rs`), which waits until a terminal has been idle with nobody typing, or a conversation is
  idle with nothing open; a message that can't be delivered ends `untold` and notifies the user. A session whose
  state is unknown (its hooks never fired) is never typed into.
  **The one exception is a watch** (pdt-api `watches.rs`): a PM conversation that set one with its `watch` tool is
  told about its target without asking anyone, since it only tells the conversation that asked. Its messages still
  go through the outbox, and a closed conversation's go to the user's Inbox instead.
- **Conversations are never auto-resumed**, and never as terminals. After a pdtd restart their running turn ends as
  interrupted; the UI offers Continue. Only interrupted terminal sessions are resumed by themselves. Background
  tasks a restart stopped (kept per session, `sessions.background_tasks`, moved to `stopped_background` by
  `recover_conversations`) are told to the agent only along with the next message the user or a workflow sends
  (pdt-api `conversations/mod.rs` `tell_stopped_background`); a workflow step waiting on them gets that message at
  once, as an automatic nudge (`workflow/agent/recovery.rs` `restarted_while_waiting`). Terminals don't report
  background tasks, so their agents aren't told.
- **Text from outside is fenced.** A tool's answer fences what it quotes through pdt-core `fence::Outside` (one fence
  per answer, `outsideText` only when it was used, `wrap_paths` for values by path); don't hand-roll another. Issue and PR text (titles too, a linked issue's on any ticket: `get_ticket`,
  `link_issue`; an external ticket's title wherever an agent reads it, through `fence::Outside`: searches, the
  overview, `get_ticket`'s parent, parts, links and overlaps, the PM's briefing and daily update, watch messages and the watch tools, the edit tools' answers, and the
  Inbox items about it, `list_todos`, and a workflow step's first message (`workflow::agent::first_message`, with
  its own fence), and an external ticket's title and description in Start's first prompt
  (`start::outside_start_prompt`, cut inside its block), as are a part's external parent's (and external other parts'
  titles: `PartContext`, from `parts::context`); a PR's title and its
  files' names in the forge tools), CI logs (`ci_failed_logs`, `ci_jobs`; a run that isn't the session's branch's has
  its job names fenced too, and `ci_runs` fences another branch's workflow and job names; GitHub Actions' `runs`
  keeps only runs whose head is the repository's own, never a fork's same-named branch; `Forge::change_request` likewise never answers a fork's PR, and Merge merges the PR only at the branch's own head, pinned with `Forge::merge_head`: `review::pr_at_branch_head`), a ticket comment a workflow
  step wrote, or an agent wrote with `add_ticket_comment` (its data records the session's run, and `outsideInput`
  when the session `triaging`: `untrusted::comment_origin`), and an agent step's outcome (summary and line
  comments), in a run that `untrusted_run` says outside input started, or whose run is gone (`get_ticket`; such a
  comment in Start's first prompt too, both through `untrusted::OutsideRuns`), an Inbox item's title and an open
  question (`get_ticket`'s `openQuestions`) from such a run or a session `triaging` says reads outside input
  (`untrusted::OutsideItems`: the PM's briefing, update and `get_overview`), the
  messages of a session `untrusted::triaging` says reads outside input or that runs on a linked remote instance
  (`get_session`), step and run errors in `list_workflow_runs` when the run is outside input or the step's kind reads
  outside text (`outside_output`, or a `command`), and a failed run's `error` (`run.failed`), documents' titles, content and comments (the document tools, `get_ticket`'s `documents`), webhook
  payloads and other outside fields (`EventType.outside`: an outside PR's head repository and branch too), what an integration's read tools return from its service
  (Jira's summaries, descriptions, comments and mapped fields: `Action::tool_output`), and the outside parts of a
  step's output (`NodeKind::outside_output`, paths with `*` for list items; a reference that holds one, such as
  `{{steps.search.issues}}`, is fenced as JSON; `engine::step_outside`) are fenced when they reach an agent (pdt-core `fence.rs`, pdt-api `untrusted.rs`), and sessions
  that read untrusted input run locked down (`untrusted::triaging`: a `persona::locked_down` persona, or any persona in
  a run `untrusted::untrusted_run` says outside input started): `mcp::locked_down` gives no user MCP servers and
  Claude's read tools only, `mcp::session_tools` cuts other personas to `persona::untrusted_tool_set`, a step's new
  session is Ask/Plan (Devin and ACP refused) and doesn't reuse the attempt's session, and no secrets. A session that
  `untrusted::triaging` says reads outside input never changes documents unasked, whatever the project's
  `agent_documents` (`documents::access::unasked`). Bots' comments and
  reviews are outside text whatever their role on the repository (they relay others' text). Fenced trigger text in a
  step's agent text is cut to a budget (`fence::BUDGET`, halved while the field is over `fence::PROMPT_MAX`;
  `engine::fence_input`), so outside text alone can never push a message over `conversation::MAX_MESSAGE`: only the
  fenced parts are cut, with a note after the block. A sub-workflow's run
  inherits its `workflow.call` chain's first run (`untrusted::origin`, `StepCx::origin`): when that run's trigger
  carries outside text, all of the child's `{{trigger…}}` is fenced, its sessions are locked down and
  outsiders' text is refused as in the caller; the triage cap counts a workflow whose calls reach an agent step, or
  a step that messages a session (`session.send`, `agent.nudge`: `engine::reaches_agent`). A run that outside input
  started (`untrusted::started_by_outside`: its or its origin's trigger, or a call with outside text) sends a message
  only into a session `untrusted::triaging` says is locked down (`untrusted::unlocked_refusal`): `session.send` to an
  attempt (its agent has its shell and secrets) or to any other session is `skipped`, a nudge is `no_session`.
  `started_by_outside` leaves out `untrusted_run`'s fenced step inputs, so a collaborator's PR comment still reaches
  the Coder. Outside text can't be laundered through a step that isn't an agent's: a step whose input
  takes some in (`engine::carries_outside`, `StepCx::outside_input`) passes the mark on. `state.set` marks its key
  (`_pdt.outside.<key>`, cleared when the key is set again from inside PDT), so `{{state.<key>}}` is fenced in this
  run and later ones (`engine::outside_paths`); `workflow.call` records it in its wait (`call::OUTSIDE`), so the child
  is treated as called with outside text (`untrusted::called_with_outside`: all of its trigger fenced, the run
  outside input). A run one of whose steps was given fenced text counts as outside input too
  (`untrusted::untrusted_run`). A new node kind that returns what someone outside PDT wrote (an HTTP body, an MCP
  tool's answer, a PR's or CI run's title) declares it in `NodeKind::outside_output`. New code that reads "was this run started by outside input" goes through
  `untrusted::untrusted_run` / `run_source`, never the run's own trigger alone.
- **An outside pull request merges only on the user's approval of its own diff, or the Dependabot rule.** In "Review
  outside pull requests" (`workflow/outside_prs.rs`) every `github.pr.merge` and `github.pr.update` is reached only
  through a gate's Approve & merge or Run full CI, then merge (which records the approval as Approve does, in its own
  `approved_full`, then adds only the labels the template's `ciLabels` allows, and only ones the repository has
  (`Forge::known_labels`, a setup error otherwise: a made label would start CI with its jobs skipped); the CI wait reads their `at` from `pass`,
  so a later Approve & merge isn't held by them), the Dependabot condition, or `github.pr.approval` `kept`, which holds only when the
  new head's own diff id (`base_ci::diff_id`: per-file patches without hunk positions; None for no files or a file
  without a patch, or for a file list the forge cut off: `Forge::change_request_files_whole`) equals the one recorded at the approval (the test `merges_and_posts_are_gated` checks the paths).
  `record` saves a diff only while the PR's head is the approved one (read before and after its files), and Request
  changes and Close `forget` it, as does the `closed` trigger in both variants (a close or merge on GitHub), so only
  the user's last word counts. `check` drops an approval older than 30 days (`APPROVAL_MAX_AGE_MS`) and one followed
  by the user's own `changes_requested` review on the forge (a review id above the newest one at `record`).
  An approval is also for the base branch read at `record`: `check` answers `changed` once the PR targets another
  (one recorded without a base holds for none), the template checks again (`still_approved`) just before the merge,
  and `github.pr.merge` takes that check's `base` and refuses (`retargeted`) a PR retargeted in between.
  A ticket attempt's PR is pinned to the attempt's base the same way: `review::preview` reports `retargeted` when the
  PR's base is another, and `merge_attempt` refuses it (`retargeted`) unless the user's own Merge… names that base
  (`MergeRequest.base`). That merge records the base (`attempts.merge_base`, forgotten with `merge_requested`), so
  the merge PDT holds for CI and a merge again accept it while the PR still targets it, and nothing else. A draft or
  conflicting PR reports `pr_not_mergeable` before `retargeted`. An agent's `change_request_edit` with `base`, and `change_request_open` into another base
  than the attempt's, ask the user each call (`Approval::EachTime`), in a step too.
  What these nodes remember (the approval, the base fix a pull request was updated for) is workflow state under
  `_pdt.` keys (`schedule::RESERVED_STATE`), which `state.set` refuses, so a workflow can't forge an approval. The
  update is asked once per base fix (`github.pr.update`'s `key`).
- **What every user's agents read is about their project, not PDT's development.** The built-in personas'
  instructions, the PM's prompt, the tools' descriptions and schemas (doc comments on their argument types too), the
  agent context and the served guides name no ticket keys of PDT's own (examples use `ABC-12`), and nothing of PDT's own
  changelog, release workflow, nightlies or repository. Release guidance reaches the PM only through its briefing, for
  a project with an enabled release workflow. PDT's own process lives in AGENTS.md and docs/SDLC.md. pdtd's
  `prompts_and_guides_carry_no_pdt_development_assumptions` checks it (with an allow list).
- **Routes that act as the user need the UI token** (`x-ui-token`, new at each start; pdt-api `untrusted.rs`): admitting
  an external ticket, filing issues, the PM's approvals, approving a run configuration's commands, deciding a ticket
  proposal, Google's sign-in and picker token. This stops accidents (an agent calling the REST API approving its own
  prompt or proposal), not a process that means to: `GET /api/ui/token` hands the token to any request that sends
  `Sec-Fetch-Site: same-origin`, which a local process can (see "Requests" for the trust model). A new route that acts
  as the user still checks the token, and nothing may treat it as proof a person clicked.
- **A workflow lets an external ticket in only on the user's answer.** `ticket.create` in a run outside input started
  makes an external ticket (`untrusted::untrusted_run`), which the store's Todo gate keeps out of To do and `agentic`
  unless it is made as the user's: only with `admit`, when the newest answer of the gates it names in that run has
  `answeredBy: user` (set only by `engine::commands::answer`, never by a choice made ahead). "Hand to a Coder" in the
  outside-PR template is the one use.
- **A part of a held-back external ticket is held back with it** (`untrusted::held_back_by`): its first prompt carries
  the parent's text, though the part itself is the user's. Pickup leaves it out (the watch's `ticket.startable` and
  the candidates step), so it is told and started once the parent is let in rather than failing auto-start, which
  would pass it over until the part itself changed. Only the user's Start starts it, which lets the parent in
  (`Store::part_started`, as `start_attempt` lets in its own ticket); `refuse_secrets` refuses the sessions of a part
  of one not let in (a ticket made a part of it later, a workflow step). Start records the parent's text reaching the
  session (`session.outside_input`, `via: parent`) as it does an external ticket's own.
- **A PM call that may let an external ticket in is held for the user's yes before its request can be seen**
  (`pm::request_opening`, called as the `Request` event comes in, before it is stored): the user's Allow only counts
  for a held request (`Grants::answered`), so holding it later (in `pm::request_opened`, a spawned task) loses a yes
  given at once. `request_opened` lets go of one that turns out not to need the user.
- **A closing PM conversation ends only after its journal request was queued** (`pm::turn_ended`): `close` and
  `reset` set the rotation to `journal` and then queue the request (which reopens a parked conversation). A turn that
  ends in between must not end it, or the request queued after reopens a conversation nothing ends again.
- **A run configuration's commands run only once the user approved them** (pdt-core `command_trust.rs`, pdt-api
  `command_trust.rs`): runs and tests (`runs::create`, `restart`, and `run_manager`'s restarts), the local forge's
  `[ci] command` (it waits, with an Inbox notice) and `[[merge.regenerate]]` rules (read from the base branch's
  committed file, never the worktree's). An approval is the command's fingerprint (setup, command, env), kept in
  `trusted_commands`; only the UI token approves (`POST …/commands/trust`, or overrides saved from the web app).
  Projects from before carry a `legacy` mark that trusts the main checkout's commands once. A new place that runs a
  configured command checks it first, and when nobody in the web app sees the refusal (an agent's call, a restart of
  its own) uses `check_telling`, so the Inbox notice (deduplicated per fingerprint, closed by the approval) carries
  the command for its Approve.
- **Making tickets over the HTTP API records the user only with the UI token** (pdt-api `tickets::creator`, also
  parts): without it the caller is an agent, the session its `x-agent-session` header names (persona, the ticket it
  works on), and the ticket's source is `agent` (`pm`, `external` for a PM or triage session). The web client sends
  the token when it creates tickets and parts; a new route that makes tickets uses `creator` too.
- **Only the user decides a ticket proposal** (pdt-core `ticket_proposal.rs`): a held ticket is `proposed` from the
  transaction that makes it (`tickets.proposed_at`), before its Inbox item exists. The store refuses an agent's move
  of it out of Draft (closing it is allowed) or its `agentic` label; without the UI token, PATCH, bulk actions and
  Start refuse the same (`untrusted::decides_proposal`), and auto-start never starts it; the Inbox answer needs the UI
  token. Any move out of Draft releases it and closes the open `ticket_proposal` item; deleting the ticket removes it.
  Lists hide a ticket only while that item is open, so a held ticket with no item is never out of the user's reach.
- **The PM's `inbox_decide` never decides without the user's Allow** (pdt-api `mcp/tools/inbox.rs`): it is
  `asks_in_inbox` (pdt-core `ToolDecl::inbox_only`), so it is in Claude's `--allowedTools`, has no `ask_target` (no
  project policy answers it) and always asks: in a conversation with a card of PDT's own (`conversations::held`) whose
  `Request` event carries `rows` (the Inbox's approval item has them as `body.rows`), from a terminal with a `confirm`
  item with `body.rows`; the call waits on either. Only the user's Allow (the UI token: `held::answer` refuses an
  agent's yes) applies it, narrowed to the rows they kept (`AnswerRequest.rows` or `InboxAnswer.rows`, checked before
  the request is answered, so a wrong pick leaves it open). It refuses non-PM sessions even when a
  persona lists it. Each row goes through `ticket_proposal::decide` as `By::user_via(<the PM>)`: the user's events,
  with the PM as `proposedBy`.
- **Every keyboard shortcut is in the keymap** (`web/src/keymap/shortcuts.ts`): a new global key is an entry there
  run by `usePrefixKeys`, never a `keydown` listener of its own, and a label shows `shortcutLabel` (or
  `inboxKeyLabel`), never a literal key, so the user's changes in Settings › Keyboard shortcuts reach it. Listeners
  read the keymap on each press (`getKeymap`) and do nothing while Settings records a key (`isRecording`). A
  shortcut's id says how it is pressed (a chord's ends `.chord`, an Inbox key's starts `inbox.`): pdt-core `keymap`
  checks a saved key by it, knowing no shortcuts of its own.
- **The web answers through the guard, and the Inbox's answers wait for Undo** (`web/src/common/answerGuard.ts`,
  `web/src/inbox/held.ts`): a new way to answer an Inbox item or a request goes through `useAnswer`, `answerApproval`
  or `guardedAnswer`, never `api.answerInbox` / `answerRequest` directly, or a double-click answers twice and Undo
  can't stop it. Which answers ask twice comes from the server: an `InboxChoice` that acts outside PDT is `outward`
  (a gate's or a manual step's choice whose port leads to a node whose kind says `NodeKind::outward`, directly or
  through conditions, waits and `state.set` (`Catalog::leads_outward`); Allow on a tool `ToolTable::outward` names:
  `ToolDecl::outward`, public, or open-world and not read-only). An action's node kind is outward as its tool is; any
  other node kind that posts, closes, changes or starts something outside PDT as the user overrides `outward` (the
  catalog tests list them); `needsConfirm` (`inbox/model.ts`) reads the flag, and keeps no list.
  A gate with `recommend` marks one choice `recommended` (and primary, so Enter takes it) and puts
  `body.recommendation` on the item; every other choice of that item asks twice. A gate's `confirm` marks choices
  that ask twice even when recommended, with why (`InboxChoice::confirm`): the outside-PR workflow's Hand to a Coder,
  whose Coder may run the pull request's code here, so it is never one Enter on what outside text steered.
  pdtd holds to it too: both answer routes (`POST /api/inbox/{id}/answer` on a gate, and
  `POST /api/workflow-runs/{id}/steps/{step}/answer`) refuse a choice that asks twice (`InboxChoice::asks_twice`:
  outward or `confirm`) without `confirmed: true` (`inbox::check_confirmed`), and the web client sends it only after
  the second press (`useAnswer`). A run's page in Workflows answers its gate through the Inbox item's own view
  (`workflows/GateChoices.tsx`), never with buttons of its own.
- **An asking tool asks somewhere the user sees** (pdt-api `mcp::tools::confirmable`): Claude's permission prompt
  only while the session isn't in Bypass (`Session::asks_nothing`); otherwise, as for Codex and Devin, unless it is a
  PM session and the project lets the PM act (`pm::acts_without_asking`, which `pm::request_opened` uses too), a conversation gets an approval card of PDT's own (`conversations::held`: a `Request` event
  whose id starts `pdt-ask-`, which the Inbox lists as its approval item) and the tool call waits on it; a terminal gets
  an Inbox `confirm` item and the call waits on that (`workflow::agent::confirm_wait`: `answer_confirm` hands the answer
  to the waiting call, and only runs the call and messages the session itself when no call waits any more; the call
  registers its wait before its item is stored, so an answer can't land in between and run it twice). Both
  waiters give the same `Answered` (with a Deny's reason), and only `mcp::tools::asking::ask_for_call` turns it into
  the call's result: the notifications around the wait, the user's yes recorded for that very call (`Grants::allow`)
  and the words the agent reads. A new asking call uses it rather than a waiter directly. A test calls every core tool
  marked `asks` from a Codex PM and expects a card (`every_core_asking_tool_asks`): a new one goes in its list.
  `answer_request` answers PDT's own requests itself, never the agent's process, and `pm::request_opened` never answers
  them. The PM's `add_ticket_comment` on a ticket with an active attempt asks the same way whatever its agent
  (`mcp::tools::confirm_pm_comment`; Claude's prompt never covers it): "Ticket comments to the agent" sends the PM's
  comments to the attempt's agent, so it is a message to that agent, as `send_to_session` is. Agents get a budget for PDT's tools so the wait outlives their own default (pdt-agents
  `mcp::PDT_TOOL_TIMEOUT_SECS`): Codex as pdt-mcp's `tool_timeout_sec`, Claude as pdt-mcp's `timeout` in its
  `--mcp-config` (`mcp::claude_config`; without it Claude gives up on a call that sends nothing for 5 minutes, its
  idle timeout, whatever `MCP_TOOL_TIMEOUT` says) and as `MCP_TOOL_TIMEOUT` for a Claude without per-server timeouts
  (every Claude process PDT starts, unless pdtd's environment has the user's own). `fake-agent`'s `mcp-idle` says
  the idle timeout Claude would use, and a test holds it above `ask_wait`. ACP agents get none: ACP's `mcpServers`
  has no timeout. The wait itself ends a little sooner (`AppState::ask_wait`) with a "still waiting" result rather
  than the agent's timeout: the Inbox item takes `answer_confirm`'s old way, and a conversation's card is marked
  detached, so a turn's end keeps it, and its answer runs the call and messages the session (`held::answered_late`).
  A `ToolDecl::public` tool (posts on the forge) asks in the Inbox outside an active agent step. A new path that runs an asking or public tool goes through `confirmable` (`AnyAction::call` does for actions).
  An action's `Action::approval` can make one call ask each time instead (`Approval::EachTime`, `confirm_each_time`:
  in a step too, never "always", whatever the policy): the pull request tools do for anyone else's pull request and
  for the PM, `issue_edit` for the PM (and refuses other sessions an issue not linked to their ticket). Who owns a
  pull request is decided by its head branch (`Here::target`), never by the agent's word.
  Before asking, `Action::pin` fills in what the call left to the session (the pull request tools' `number`,
  `forge::pin_number`): the user is asked about, and a late Allow runs, the pull request the branch had then.
- **Claude's prompt for an asking tool can't be switched off by a settings file** (pdt-agents `mcp::claude_permissions`):
  `confirmable` trusts Claude to have asked, so every Claude session not launched in Bypass gets an ask rule for each of
  its asking tools (`mcp__pdt__<tool>`) in the `--settings` file PDT passes (a terminal's hook settings file, a
  conversation's `claude-permissions.json`; Claude reads one `--settings`). Claude weighs ask rules before allow rules
  from every scope and prompts for them in every mode, so an allow rule in the user's, the project's or the worktree's
  `.claude/settings*.json`, or a mode switched in the terminal, doesn't skip the prompt. Leaving a tool out of
  `--allowedTools` alone is not enough. `mcp::server_for` records each launch's rules (`SessionState::claude_ask_rules`),
  and `confirmable` trusts Claude's prompt only for a tool the running process has a rule for: a conversation's mode
  changes without a relaunch, so one launched in Bypass and switched out of it has none, and PDT asks itself. "Always
  allow" isn't offered on Claude's prompt for PDT's tools (an ask rule beats a session allow rule).
- **Tool lists fail closed** (pdt-api `mcp::session_tools`, pdt-core `PersonaSetup::tool_set`): an empty persona tool
  list is no tools, and a persona version that can't be read gives none. Only a session with no persona gets
  `DEFAULT_TOOLS`.
- **An MCP server's "only" lists never widen when what they name is deleted** (pdt-core
  `mcp_servers::prune_access`, run by pdt-store's `delete_project`, `delete_persona` and `Store::open`): deleted ids
  leave `projects`, `offIn` and `personas`, except that an "only" list whose every id is gone keeps them, since an
  empty one means every project or persona. The Access dialog shows such a list as an empty Only, which can't be saved.
- **Fresh Codex launches in one folder stay at least 5 s apart**, or PDT can't tell their conversations apart.

## Tabs, tickets and attempts

- **A session, run, ticket or worktree's changes has at most one tab**, and closing a session's or run's tab stops and
  removes it (unique columns on `workspace_tabs`).
- **One active attempt per ticket** (the `one_active_attempt` index; 409 `ticket_active`).
- **Parent tickets are never started**; their parts are (409 `ticket_has_parts`).
- **PR state, CI, file overlaps and parts progress are computed in memory** and added to ticket responses, never
  stored. A restart forgets them until the next poll.
- **A branch counts as merged only after it had commits of its own** (`own_commits`, sticky), so a branch that only
  fast-forwarded to the base is not merged.
- **An automated merge never merges locally when a PR may exist**, and needs green CI from every provider and the
  policy's approval; a person's merge skips those gates (pdt-api `review::merge_attempt`, pdt-core `policy.rs`).
  Where the forge can't hold a merge (no auto-merge), a person's merge waits for green CI too, and PDT's own merge once
  it passes is that person's request: it skips the policy, as the forge's auto-merge would (`review::merge_held`).
- **Cleaning build output never removes code or work.** A build output path is removed only when git ignores it and
  tracks nothing in it (pdt-git `is_disposable`, checked per path by pdt-api `storage::clean_checkout`), and never
  while a session or run works in the worktree. The automatic cleanup touches only worktrees of closed tickets with no
  active attempt, and removes a worktree only through `remove_worktree` without force or deleting the branch.
- **PDT's git never takes optional locks** (`GIT_OPTIONAL_LOCKS=0` on every git pdt-git runs). A read such as
  `git status` would otherwise refresh the index under `index.lock`, failing a git command the agent runs in the same
  worktree at that moment (the background size measuring reads worktrees agents work in).
- **PDT's git never runs the repository's own programs or reads a value as an option.** Every git pdt-git runs has
  `core.fsmonitor=false` (a repository's `core.fsmonitor` is a command `git status` runs) and `log.showSignature=false`
  (it runs the signing program on a `git log` of a signed commit). Its reads of a working
  tree (`git status`, `git diff`) turn off the clean filters the repository's own config sets up, Git LFS's aside
  (pdt-git `repo_config`), but never a write's, which would store or check out the wrong content. Every `git diff`
  has `--no-ext-diff --no-textconv`, clone, fetch and push set `GIT_SSH_COMMAND` (which outranks `core.sshCommand`)
  to the user's own command, never the repository's `core.sshCommand` (`ssh::core_ssh_command` reads only the global
  and system scopes, with their includes), and `git worktree add` runs the hooks and filters on purpose (a Start).
  `merge-tree` has `merge.renormalize=false`: it writes no working tree, so no filter has a reason to run.
  Fetch, push, `merge`, `merge-tree` and the writes that run hooks or sign (`commit`, `commit-tree`, `update-ref`,
  `branch`, `add`, `rm`, `checkout`, `reset`; pdt-git `repo_commands::GUARDED`) leave out the commands the repository's
  own config names (credential helpers, `core.askPass`, `core.gitProxy`, a remote's `uploadpack` / `receivepack`, merge
  drivers, `protocol.ext.allow` / `protocol.allow`, which let an `ext::` remote URL or `insteadOf` rewrite run its
  command, `core.alternateRefsCommand`, the signing programs `gpg.program`, `gpg.<format>.program` and
  `gpg.ssh.defaultKeyCommand`) and its own hooks (`.git/hooks`, or a `core.hooksPath` its own config sets; listed as
  `hook:<name>`, valued as the folder the config names joined with the name and the hash of the file's contents, not its
  absolute path, so one approval covers a relative `core.hooksPath` in every worktree and a changed script asks again;
  all turned off while any waits), and the receive hooks of a remote on this machine (a path or `file://` push URL;
  git clears PDT's `-c` settings before it starts `receive-pack` there; listed as `receive-hook:<remote>:<name>`, a
  push to it runs `git -c core.hooksPath=… receive-pack` with none of them while any waits) until the user approves them (pdt-git `repo_commands`); a new git
  command PDT runs that can run one goes in `GUARDED`: pdt-api's `command_trust::sync_git_settings` hands pdt-git the approved ones (as
  run-configuration commands are approved; a git setting's fingerprint covers its key and value) when a project is added, on an approval and every five minutes, so a
  setting changed since is left out until then. PDT's git never goes into a submodule, whose own config and hooks
  (`.git/modules/<name>/`) none of this covers: every git has `submodule.recurse=false`,
  `fetch.recurseSubmodules=false` and `push.recurseSubmodules=no`, and fetch and push add `--recurse-submodules=no`,
  `status` and the `diff`s `--ignore-submodules=dirty` (they beat a submodule's own `fetchRecurseSubmodules` or
  `ignore`). `git add` has no such option and runs `git status` in a submodule its pathspec covers, so every `add`
  excludes the submodules the index lists (`:(exclude)<path>`): PDT never stages a submodule's new commit (pdt-git
  `submodules`). `checkout`, `add` and `rm --cached` over a conflicted submodule would go into it too, so
  `take_theirs` resolves one with `update-index` alone (`--cacheinfo` the base's commit, or `--force-remove`). A
  submodule one side made a file is no deletion: git moves the file to `<path>~<side>`, and both stay conflicted. PDT's own commits
  (`PDT_COMMIT_CONFIG`) run no hooks, and a branch, base or commit from a request or a forge goes after
  `--end-of-options`. Bases are checked before they are stored: a project's base names a branch of its repository
  (pdt-api `projects::valid_base`), a Start's base a commit, and a forge's head SHA is used only when it is a full
  commit id (`is_commit_id`).
- **Finish never discards uncommitted changes** unless asked (`discardChanges`), and runs in its own task so it
  completes when the agent that called it is stopped.
- **Workflows hear of a Start only once its session exists** (`announce_start`).
- **Only the user's and the PM's ticket comments go to the agent** (`ticket.commented`'s `author`: `user`, else the
  writing session's persona), never a workflow's (`workflowId`) or the ticket's own agents', so an agent never hears
  back what it wrote; the API refuses `by: "system"`. A comment's attachments' local paths are filled in by pdt-api
  as runs see the event (`trigger_value`), since the store doesn't know the data folder.
- **Hiding a session from the lists never hides it from attention.** The Agents list (the sidebar, the phone drawer
  and `/sessions`, all `AgentsSection` in web `workspaces/Sidebar.tsx`) leaves out every session a workflow step
  started (`startedByStep`, web `sessions/status.ts`), tab or not. Bring here and the palette read
  `useWorkspaces.allInfos`, which leaves out workflow step sessions for a ticket and ended ones with no ticket unless
  a tab holds them (`hiddenStepSession`), so a step's tab can still be found without old steps piling up. The favicon
  and title read `everyInfo`, every session, so a hidden step that needs the user still shows.
- **A project's polled session and run lists stay small, yet hold every tab's item.** The web asks for
  `?ended=RECENT_ENDED` (web `sessions/queries.ts`); the store (`list_recent_sessions`, `list_recent_runs`) always
  adds every running session or active run and every one a workspace tab holds, so a tab never loses its item and
  nothing that can need the user drops out. Only ended ones without a tab are capped (workflow steps leave many).
  The todo list does the same with `?recentDone=` (every open todo, the latest done ones). Each part of these queries
  searches an index (`sessions_recent`, `runs_recent`, `todos_done`), so a poll never sorts the project's history;
  `query_plans.rs` (`the_polled_lists_read_only_their_rows`) checks the plans.
- **A session in the background is never news.** A running agent that is idle with background tasks (`Session.background`,
  the store's `background_tasks` column, kept in step with the conversation's) shows Background (web
  `common/AgentState.tsx` `inBackground`), and its unseen flag is held back (`sessionUnseen`, read by `sessionInfo`),
  so no Done, unseen dot or favicon. Clearing the last task while the agent is idle sets `attention_at`
  (`set_session_background`), so it turns Done (unseen) then, even if the user looked meanwhile.

## Workflows

- **What a loop or the UI's poll runs every few seconds searches an index.** History tables (`events`,
  `ticket_events`, `workflow_runs`, `workflow_steps`, `agent_steps`) grow for 30 days and `sessions` is never
  pruned, so a full scan in a loop costs seconds per pass on a long-used database. A condition on an expression
  (`COALESCE(a.ticket_id, s.ticket_id) = ?`) can't use an index; write it as indexed alternatives joined by `OR`. A partial index is only used when the query repeats its `WHERE` (`status != 'done'`), not
  for a narrower one (`status = 'waiting'` against `status IN (…)`), nor for a bound `?` where it names a literal
  (`needs_you = 1`, written as a literal in `list_notifications`); a column a deleted row's foreign key points from
  needs an index too, or each delete scans that table. pdt-store's `query_plans.rs` checks the loops' queries with
  `EXPLAIN QUERY PLAN`; add a query a loop or poll starts running there.
- **Everything runs at least once, maybe more.** Events are deduplicated by their key, runs by their run key. A new
  node kind with side effects either records its progress or sets `rerun_safe = false` (pdt-api
  `workflow/catalog.rs`), so a step cut short by a crash isn't repeated blindly.
- **A dry run changes nothing.** The engine calls the same `NodeKind::run` with `StepCx::dry_run` set; a kind with
  side effects checks it before doing them and returns `Outcome::would(port, what)`, and the dry run fills in the
  fields later steps read from the kind's output schema.
- **A node kind's config changes incompatibly only with a version bump and a migration.** Stored documents keep each
  node's `version`; the engine and validation bring an older config up to date as they read it (`NodeKind::migrate`
  in pdt-api `workflow/catalog.rs`; e.g. `github.nightly` 1 → 2 in `workflow/nodes/github_nightly.rs`), so a user's
  workflows run unchanged after an update. Never rewrite their documents for it.
- **Never hold `engine_lock` across a slow node body.** Action and agent bodies run outside it; a flow, gate, wait or
  condition kind that does slow work (git, like `attempt.has_changes`) opts out with `NodeKind::in_engine_lock`. A
  result is written only if the step is still `running` with the same attempt.
- **Never hold a global lock across git or the network.** Ticket Start fetches the base before it takes its
  project's start lock (`StartState::ticket_start_locks`), which covers only the checks and the rows: it lets the lock
  go to make the worktree, under the branch's own lock (`StartState::worktree_locks`, taken before the start lock goes,
  so another Start's branch naming sees the name as taken), and runs the checks again once it has the lock back.
  The branch is recorded as its ticket's (`StartState::making`) until the attempt row is written: another Start of
  the same ticket names it the same, waits for that lock, and is refused as already started, never making a second
  worktree. A Start refused after making a worktree removes it (and the branch, when it made that too).
  A run start on a branch without a worktree makes it under that same branch lock, before `run_start_lock`, which
  covers only the limit check, the port and the row.
  The local forge brings a remote attempt's branch here under that branch's own lock, before it takes `step`, the
  lock every local-forge project shares, and lets `step` go before a merge's push to `[push] remote` and a refused
  push's catching up (the fetch, and merging the base in on a remote instance), which run under the branch's lock
  and its project's push lock. Stop and Re-run of a local CI run (`stop_run`, `rerun_run`) take `step` too, so a
  read can't start a queued run they end, or start a second run beside one they queue.
- **`git worktree add` has a deadline.** It runs the repository's `post-checkout` hook and LFS filters, so pdt-git
  runs it with no prompts, kills it with its process group (process tree on Windows) after
  `WORKTREE_ADD_TIMEOUT`, and removes the half-made worktree (and the branch it was making).
- **So do merges, commits, fetches and pushes** (`bounded::wait_bounded`): merges, commits, `commit-tree` and
  fast-forwards of a checkout, and merging the base into a worktree (`update.rs`, aborted on a timeout), run hooks,
  merge drivers and signing (`MERGE_TIMEOUT`; `merge-tree` in previews, `MERGE_PREVIEW_TIMEOUT`), and fetches and pushes run ssh and credential helpers (their caller's timeout, never
  prompting, `GCM_INTERACTIVE=never` and `credential.interactive=never` as a clone). Each runs in its own process group,
  stopped with it at the deadline: SIGTERM first, so git removes its own lock files, and SIGKILL two seconds later
  (Windows: the tree killed at once). Then `remove_left_behind` deletes the `.merge_file_*` temporaries made since
  the command started (git leaves them even on SIGTERM) and, only when git had to be killed, the locks it could have
  held made since then: the top-level `*.lock` files in its own git folder, `packed-refs.lock` and `refs/**/*.lock`.
  A leftover `index.lock` fails every later git in that checkout. It never sweeps the common git folder's top level
  from a linked worktree: the main checkout's `index.lock` and `config.lock` there may belong to a git running now.
  Its output is read on threads into a channel and waited for at most a second once git
  exits: a hook's background process (a dev server) holding the pipes open never holds up the answer.
- **Worktrees of one repository are made and removed at once, not one at a time**, so a slow hook holds up no other
  Start. git processes in one `.git` then overlap: on Windows one reading `.git/config` while another replaces it fails
  at once, and a command that lists the worktrees (`worktree add`, `worktree remove`, `branch -D`) fails on one another
  process is making or removing. pdt-git's runners try a command again on those failures (`retry_race`), a
  `worktree add` only while its folder isn't there (a hook's git can fail that way after the worktree is made) and a
  `worktree remove` only while it is, and `ensure_excluded` rewrites `info/exclude` one at a time. PDT's own removals
  still run their git one at a time per repository (`branch -D` and `prune` share `packed-refs.lock`); only the dirty
  check runs at once.
- **Removing a worktree checks what it would lose then, on the instance that holds it** (`remove_on_disk`), never
  from the measured size the dialog shows (up to 30 minutes old, or none yet): `worktree_dirty` unless `force`, and,
  with `deleteBranch`, `branch_unpushed` while the branch has commits no other branch, remote-tracking branch or tag
  holds (`pdt_git::commits_only_on`) unless `forceBranch`, both before anything is removed. PDT's own removals
  (finishing, Stop, a refused Start) decided for themselves and pass `force_branch`.
- **Secrets are filled in only when a node runs**, only from the node's own config, never from text that arrived as
  data, and never into a node that sends text to an agent or keeps it (`state.set`, `ticket.*`: `vault::keeps_text`);
  the workflow's state is redacted as it is stored. Stored step inputs, outputs and errors are redacted. Errors from
  outbound HTTP go through `send_error`, which drops the URL (it can carry a secret). An integration calls its service's JSON API through pdt-api
  `sdk::http::call_json_with` (a timeout, an answer cap, its auth, the service's error message, 404 as none), not its
  own send-and-check.
- **A request that carries a key uses `http::keyed_client`**, which follows a redirect only to the same origin (or the
  same host moving to https). reqwest drops `Authorization` and `Cookie` on a cross-host redirect but keeps custom
  headers (`X-Api-Key`). The `http.request` node uses it unless its written config is all literal (a connection's secret,
  any header, a secret or any other `{{…}}` reference anywhere in URL, query or body: a step's output can be a
  token), `call_json_with` with auth or headers, and every HTTP MCP server (its
  headers, or a tool call's arguments, can carry a secret); a redirect it refuses is the 3xx answer itself. Neither
  `client` nor `keyed_client` sends a `Referer` (it would carry the first URL, query and all, to the next host).
- **No workflow client follows a redirect into this machine from another host.** `http::client` stops a hop whose
  host is loopback, unspecified, private, link-local, shared (100.64/10) or `localhost` (pdt-core
  `outbound::is_internal_host`) unless the hop that redirects is on that same host (`http::follows_into`, each hop
  judged by the one before it; `keyed_client` stays on one origin anyway): pdtd takes a request from itself with no
  browser headers as its trusted local caller, so an outside service's redirect to `127.0.0.1:<port>/api/…` would have
  it read or change its own API.
- **OAuth token and registration requests use `http::unredirected_client`** (MCP sign-in's code exchange, refresh and
  registration): a 307/308 would post the form (code verifier, client secret, refresh token) again to wherever it
  points, so any 3xx is the answer, and a redirected refresh counts as refused. The forges' `ReqwestTransport` follows
  a 307/308 only on the same origin, for the same reason.
- **Every HTTP client names itself with `brand::user_agent`** (the build's version) and connects within pdt-core
  `outbound::CONNECT_TIMEOUT`; downloads end within `outbound::DOWNLOAD_TIMEOUT`. Discord's bot calls keep the
  User-Agent Discord requires.
- **Outside text never reaches a shell as code.** A `command` step's `script`, `program` and `cwd` refuse `{{…}}`
  references (only a template's `params` may stay). So do its `args` when a shell or interpreter is the program or one
  it starts: all of them after a code flag (`sh -c`, `env bash -euxc`, `cmd /C`, `-Comm`), after `env -S`, or for
  PowerShell without `-File`, and otherwise any flag (`--eval=…`, `-c"…"`). So does its `input` when that interpreter
  reads its code from stdin (no script file or code flag: `sh`, `bash -s`, `python -`, `sh /dev/stdin`,
  `pwsh -Command -`, `ssh host`, `awk -f -`, or `xargs` starting an interpreter). `ssh`, `make`, `watch` and
  `parallel` refuse them in every arg, `awk` unless `-f` names a script. A wrapper (`env`, `timeout`, `nice`,
  `xargs`, `sudo`, `find -exec`, `npx`, and a package runner after its subcommand: `pnpm dlx`, `uv run`, `go run`,
  `runner_starts`) refuses them in the args before the program it starts, and a runner in its subcommand; a runner's flag
  without `=` that isn't known to take no value (`runner_flag_alone`) may take the next arg, so that arg isn't the program. They go through `env`. The
  value of a flag that runs a command, reads settings or picks the folder they come from (`command_value_flags`:
  `git -c`, `git -C`, `--git-dir`, `grep -O`, `send-email --to-cmd`, `wget --use-askpass`, `go -exec`, `rsync -e`,
  `tar --to-command`, `scp -o`, `curl -K`, `sed -e`, separate, joined or ending a cluster) refuses them too, as does
  `sed`'s script arg without `-e`/`-f`; add a program there when one turns up. So does any arg of `git config`,
  `git submodule foreach` or `git bisect run`, or one that picks git's subcommand (`git_command_arg_ref`). In a
  plain program's args a reference is a value, and `run` refuses one (written as an arg, not a flag, before any `--`)
  that came to something starting with `-`. `check` refuses them on save, and
  `NodeKind::check_at_run` (pdt-api `workflow/catalog.rs`, called by the engine before it resolves a step's input)
  stops a workflow saved before the rule. A rule that guards against injection belongs in `check_at_run` too, since
  stored documents aren't revalidated.
- **Event payloads are an API.** Users' workflows read them as `{{trigger.x}}`; renaming a field breaks them silently.
- **A workflow never reacts to its own runs by default.** The events in pdt-core `events::OWN_RUN_EVENTS` (`run.*`,
  `inbox.*`, `session.needs_you`, `session.turn_ended`, `session.exited`, `agent.stalled`, `agent.loop_limit`,
  `agent.timed_out`) carry `workflowId`: the workflow whose run
  caused them (the run, its agent step's session, its Inbox item). `EventTrigger::accepts` skips them for that
  workflow unless the trigger sets `includeOwn`. A new event a run can cause about itself joins the list and carries
  `workflowId`. Runs started by `run.*` events count a `chain`, and one `MAX_RUN_CHAIN` deep logs no `run.*` event,
  so two workflows reporting each other's runs stop.
- **Notifications never wait on a run.** The Notification rules' levels and quiet hours are read from its document as
  each notification is made (`notifications::rules`); only escalation and chat posts run as workflow steps. With the
  workflow off or every workflow off, every kind still notifies at its default level.
- **The Notifier's sync pass reads only the kinds it clears.** `notifications::sync_inner` reads the live rows of
  `NotificationKind::cleared_by_sync` kinds (by `notifications_live_kind`); the rest stay live until pruned. A kind
  that pass makes or clears from state joins `cleared_by_sync`, or it is made again every 2 s and never cleared.
- **A stuck agent step is never left without anyone told.** A step handed to "When an agent is stuck" has no Inbox
  item until the workflow acts; `stuck::sweep` falls back to PDT's own handling when it is off, its run ends without
  acting, or no run starts in time. Code that ends or moves a step on takes its escalation (`take_escalation`).
- **An agent's open question holds its ticket's merge and Done.** An `ask_user` item on a ticket
  (`InboxItem::holds_ticket`: blocking unless `body.blocking` is false) outlives its step, its run, its workflow and
  its session: every bulk close (`close_inbox_items`, `complete_workflow_step`, `close_workflow_inbox_items`,
  `release_gone_sessions`, `reopen_at`) skips `kind = 'question' AND ticket_id IS NOT NULL`; only an answer, a
  dismiss or the ticket closing (`start::end_for_close`) ends it. A node that merges or moves a ticket to Done waits
  first with `workflow::hold::wait_for_answers`, and `review::merge_attempt` refuses an automated merge
  (`question_open`); the user's own merge and move go through. Ending a held question calls `hold::wake`.
- **A snoozed Inbox item only hides; it never ends.** Snoozes (`inbox_snoozes`, keyed by item id, so listed items
  like approvals snooze too) are applied in `inbox::list` alone: the item stays open in the store, its step keeps
  waiting, and holds (`holds_ticket`), sensors and the Notifier see it as before. `GET /api/inbox` moves it to
  `snoozed` (out of `items` and `total`) while `InboxSnooze::hides`; a snooze whose time came, whose ticket closed or
  went, or whose stored item is no longer open is deleted as the list is read; so, on an unfiltered list, is one whose
  item is no longer listed (a listed item's id is fixed, so a kept snooze would hide its next occurrence), and on any
  list one whose item is listed as another occurrence (`InboxItem::occurrence`, stored with the snooze: a waiting
  session's notification id), which catches a new wait no unfiltered list saw the gap before. A snooze on an id
  neither stored nor listed (answered elsewhere a moment before) is refused with 404: it would know no occurrence, so
  nothing would end it before the item's next wait. A snooze
  until a ticket is done is refused on the item's own ticket when that ticket waits on it
  (`InboxItem::ticket_waits_on`: a holding question or an open gate), which would hide it for good.
- **A login failure is never nudged, and never waits without an item for long.** A step goes to `waiting_login`
  (under the agent's `agent_login_locks`) or is held with `wait.login` while its agent's `agent_login` item is open;
  closing that item (`agent_login::resume`) takes every such step up again, and the login watch takes up any left
  waiting with no open item. The agent sweep leaves `waiting_login` steps alone.
- **Only Install updates installs by itself.** The update loop checks and logs `update.available`; it never installs.
  An automatic install goes through `host.install_update` with `automatic`, which keeps to the host's policy and never
  retries a version pdt-host skipped. With the workflow off, nothing installs without the user.
- **Only Clean up storage cleans by itself, and only a pause pauses pickup.** The storage loop measures and logs
  `disk.low` / `disk.recovered`; it never cleans or pauses. Auto-start checks `pickup_pause::paused`, never the disk
  level, so with Clean up storage off a full disk only warns. A pause stays over a restart until a `pickup.resume` or
  the user resumes it.
- **`_pdt.*` state keys are PDT's own.**
- **Every manual start checks the Run now trigger's declared inputs.** Run now, `POST /api/workflows/{id}/run`, the
  PM's `workflow_run`, a `workflow.call` and a manual dry run all go through `ManualConfig::input` (pdt-api
  `workflow/nodes/trigger.rs`, the rules in pdt-core `workflow/inputs.rs`), which fills defaults, drops hidden fields
  and refuses anything undeclared. The web form (`web/src/workflows/runInputs.ts`) mirrors the rules for display
  only; the server's check is the one that counts. Never start a manual run around it.
- **A failed write is not a step's failure.** A write the database can't make (a full disk, an I/O error, a lock held
  too long) is a `StoreError::Write`, whose message starts with `WRITE_FAILED` ("PDT can't save changes"); text that
  carries it (`pdt_store::is_write_failure`) makes `fail_step` wait and retry the step without using up one of its
  retries, an event whose run could not start stay unprocessed, and a step's result that could not be written wait in
  `UnsavedResults` (the body is not run again). Pass the store error to a node's error through `workflow::err`
  (whose text keeps `WRITE_FAILED`, and says when the disk is full), never replace it with your own words. A route
  answers it with 503 `write_failed`, saying `WRITE_FAILED` and whether the disk is full, not SQLite's text
  (`ApiError::write_failed`: from a `StoreError::Write`, a full disk or read-only volume in `ApiError::io`, or
  `ApiError::from_text` given an engine error's text; `ApiError::internal` doesn't look at the text), and the router's `note_write_failures`
  records it, so the Inbox says so whoever wrote; a `BEGIN` that can't start (`Store::write_tx`) is recorded too.
- **An event is marked processed only after it was matched against everything.** `match_events` returns before
  marking any event when it can't read the new events, the enabled workflows (`enabled_with_docs` gives `Err`) or the
  steps waiting for events: an empty list from a failed read would drop the events for good. Never
  `unwrap_or_default()` those reads. A workflow whose document is corrupt is left out with a warning instead, so one
  bad row doesn't hold up every event.
- **A failed read is never "not there".** A database, keychain or file read that fails is logged and answered as a
  failure (`ApiError::io_404` gives 404 only for a missing file; pdt-mcp answers 503 `read_failed`, never the 401
  Bearer challenge that sends a client to sign in; a document provider's `Failed`), and nothing is dropped or resolved
  for good on it: the outbox keeps a message whose step it can't read for the next pass. Never `.ok()?` such a read.
- **Conversation events are never skipped.** `conversations/live.rs` `append` applies an event to the runtime state as
  it comes (a message the agent took leaves `pending`, a turn's leftover streamed text goes), then stores it through
  the conversation's `unstored` queue: one that can't be written waits there with every event after it, is retried
  with a backoff and stored in the order received, and only a stored event goes to viewers. What reads the log (a
  turn's end, the PM's hooks) runs once the event is stored. A Claude conversation's log is checked for gaps against
  Claude's transcript the first time it loads in a pdtd (`repair_gaps`, by item id; only messages, tool calls and
  reasoning, since turn markers of turns the agent starts on its own have other ids live). The check runs in the
  background, claimed per conversation (`Conversations::claim_repair`), and never holds a lock while it reads: a
  load never waits on it, nor on another conversation's. What it inserts, and the rows it moves (new `seq`s), go to
  the conversation's viewers; the web keeps the newest row in each `pos`.
- **An agent's output is read with backpressure.** An adapter sends into an `EventSink` (pdt-agents
  `adapter/sink.rs`) without waiting, and its reader awaits `sink.ready()` before the next frame, so a conversation
  whose store lags pauses reading the agent's pipe (Codex: the whole app-server connection). Read lines with
  `adapter/lines.rs` `CappedLines` (an overlong line is skipped), never `lines()`. The `unstored` queue gives up its
  oldest events past a count and a byte bound; PTY input waiting for a terminal that doesn't read it is bounded too.
- **Every piped agent process starts through `adapter/spawn.rs` `spawn_agent`**, so each leads its own process group
  (no console window on Windows) and `proc::kill_group` ends the MCP servers and tools it started too. A one-shot
  request (Claude's draft) waits with `run_to_end`: one timeout covers writing its input, its exit and its pipes
  closing (something it started can hold stdout open after it exits), and kills the whole group, not just the agent.
- **A step's setup error is never retried.** An error that waiting won't fix (no project, a bad repository) is made
  with `setup_error` (pdt-api `workflow/catalog.rs`; `repo_for_step` in `nodes/repo_of.rs`), and `fail_step` skips the
  node's retries for it. A kind that works on the run's project says so in `NodeKind::needs_project`, so a manual start
  of a workflow without a project is refused and Run now asks for one (`WorkflowDetail::needs_project`).
- **Built-in workflows, templates and personas follow newer versions only while the user hasn't edited them.** Repo
  workflows (`.pdt/workflows/`) are read-only through the API; imported and instantiated workflows start disabled.
- **Enabling a workflow is consent to the version it has then.** A changed repo file of an enabled workflow is a
  proposal (pdt-api `workflow/repo.rs`), never a saved version, so a merge can't swap in new commands that run on the
  next trigger; only a disabled one takes the file's version directly.

## Secrets and GitHub

- **Agents and workflows use secrets by name; values never go in the chat.** Values never go in the database, a
  response, a log or a tool result; `pdt_core::secret::Redactor` replaces them (and their hex, base64 and URL-encoded
  forms) wherever the store, pdt-mcp, conversations and the logs write. It is a safety net, not a wall: a command run
  with a secret can print it some other way, so the docs promise "never pasted into the chat", not "never seen".
- **Every keychain value PDT reads or writes reaches the redactor.** `AppState::secrets` is wrapped in
  `secrets::Redacting` (pdtd's `main.rs`, `AppState::new`); a value kept outside the keychain (Google's access tokens,
  MCP sign-ins' refreshed tokens) is given to the redactor where it is made.
- **The redactor's keys are namespaced, never a user secret's name.** The vault keys a secret by its keychain account
  (`secret:<id>`) with its name as the label, and reads values back only under that key; PDT's own values use their
  account (`update-token`, `mcp-oauth:<id>/…`, `google-access:<id>`), which `Redacting` never writes under `secret:`.
  Keyed by name, a secret called `update-token` would be handed PDT's own token by `run_with_secrets`.
- **A value the redactor knew stays redacted for the daemon's life.** A user secret replaced or deleted is
  `Redactor::retire`d (the vault's `know`/`forget`), never removed: the old value can still be in a file
  `write_secret_file` wrote or a transcript. `Redacting` keeps PDT's own deleted values the same way.
- **Redact before cutting.** Output cut to a size is redacted first and then loses any end that could start a value
  (`Redactor::string_cut`), so a cut never leaves part of one.
- **A bug report bound for GitHub goes through `bug_report::redact` with the user's own names.** pdt-api
  `bug_reports::redactions` gathers the token, the owner's login, the home folder, the machine's names and each
  project's name, key, folder, origin `owner/repo` and worktree branches and folders (not the release repository's
  project), this instance's name, each remote instance's name and host, and each remote project's name, key, owner
  name and owner host, its checkout's folder (when the user picked it), its `owner/repo` and its checkout's worktree
  branches and folders; the log tail and the update error always get it, and an agent's `report_bug` fields do on the GitHub
  route. A new place that logs a user's name for something is covered only if it is one of these.
- **A Codex terminal's secrets stay out of its shell commands**: each name `codex_tui_env` passes a secret in is in
  the `shell_environment_policy.exclude` it gets (pdt-agents `mcp.rs`), after the user's own patterns.
- **The secret tools are no way round the agent's sandbox.** `run_with_secrets` and `write_secret_file` run in pdtd, so
  they ask (unless the session asks before nothing), must name a secret, and stay in the session's folder, out of
  `.git` and off symlinks (pdt-api `vault.rs` `session_path`; `write_in` writes through a cap-std `Dir` on the
  session's folder, never by path, opening each folder on the way without following a link and refusing `.git` by
  name (`open_parent`), or a swapped symlink races the check). Don't mark them non-asking or let the PM act for them.
- **Local documents never follow a symlink.** A documents folder can be a repository, which can commit links.
  `documents::local::path_of` refuses a reference that is a link (`symlink_metadata`, not `is_file`), `write_atomic`
  writes a new randomly named temp file with `create_new` (never `fs::write` to a fixed `<doc>.tmp`), and a doc's
  `.assets` folder and images are read or written only when they aren't links (`plain_dir`, `plain_file`,
  `write_new`); the search skips links. A new read or write of a local document's file goes through these.
- **What a linked owner sends is checked before it names a folder or a command.** On the remote instance a session id
  is a UUID before it becomes `<data>/sessions/<id>` (`exec::remote::session_dir`), a run id is a UUID or a CI run's
  `local-ci-<n>` before it names `<data>/runs/scripts/<id>` and the run's logs (`exec::ci::valid_run_id`), joining refuses a link or project
  id that isn't a UUID (they name `checkouts/<id>` and the link's keychain account), and every route that turns a branch
  into a worktree folder goes through `exec::checkout::worktree_in` (or `worktree_of`, which also needs the folder there):
  the branch passes `valid_branch` (`worktree_path` only replaces `/`), and `pdt_git::check_worktree_path` refuses a
  folder a symlink the clone committed (`.worktrees -> ../..`) sends outside the checkout. A bundle
  request names at most `MAX_HAVE` commits (one `git cat-file` each), a received bundle stops at `MAX_BUNDLE`, and
  pdtd removes the bundle files a previous run left at startup (pdt-api `exec/git_sync.rs`).
- **On the owner, a remote instance's event reaches a session only through the link it runs on.** `exec::owner::route`
  drops an event whose link isn't its route's (while a process isn't known yet, any process's would pass), and one
  for a session with no route attaches only to a session of the link's own project: the instance id is whatever the
  other end said at pairing. Run and CI events check their link the same way (`exec/runs.rs`, `exec/ci.rs`).
- **A forwarded secret lives only in its call on the remote instance.** For a remote session the owner asks first and
  sends its values in `/link/exec/secrets` (pdt-api `exec/secrets.rs`); the remote instance redacts with a `Redactor`
  of the call's own and must never give them to its store's redactor (it would keep them), store them, log the
  request or put them in an error. Its own secrets serve only remote projects their `projects` name, win a name clash,
  and only their names cross the link (the heartbeat, the reply's `local`).
- **A remote instance redacts what it sends its owner with its own redactor.** The owner's knows only the owner's
  values, so `RemoteSide::push` / `push_run` (pdt-api `exec/remote.rs`) run the store's redactor over each session
  event and run report (run output decoded first) before it is buffered; a new way to send output goes through them.
- **Tokens are never returned by the API or logged**, and follow a redirect only to the same host. The forges'
  `get_pages` follows a `Link: next` page only on the API's own host, since `call` sends the token to any whole URL.
- **A forge's list read is cut at `MAX_PAGES` pages, so it never stands in for the whole list.** What must be
  complete reads `get_whole_pages` (None when cut) or `pages` (and its `whole` flag, passed on as `truncated`, as
  `Forge::review_threads` does); a check that something exists looks it up by name or id (`Forge::repo_label`,
  `Forge::has_review_thread`) or searches further with `find_in_pages` (up to `MAX_SEARCH_PAGES`, stopping at the
  item, as GitLab's `reply_review_comment` does), and says the list was cut rather than that the item is missing.
- **An MCP server's sign-in addresses are https (or loopback http) before PDT uses them**: its authorization
  server and every endpoint in that server's metadata pass `pdt_core::mcp_servers::endpoint_ok`, and the metadata's
  `issuer` matches (`AuthServer::check`, in pdt-api `mcp_oauth.rs` `discover`), because the browser opens the sign-in
  address in PDT's own page and PDT sends the token address a client secret. The UI also opens only http(s) addresses.
- **A sign-in callback checks `state` before it shows any of the query's text**: `error` / `error_description`
  appear on the page (capped) only for a sign-in still under way (pdt-api `mcp_oauth.rs` `callback`, pdt-int-google
  `routes.rs` `finish`); any other link gets a generic page, so it can't put its own words on PDT's origin.
- **A dev instance never reads stable's keychain entries**: keys outside the stable data folder are scoped by the data
  folder (pdt-api `secrets.rs`).
- **On Linux the secret backend sticks to its data folder** (keychain or file); it never switches.
- **Agents never attach secrets.** A file an agent attaches by path (`files` on `add_ticket_comment`,
  `create_ticket`, `edit_ticket`) is resolved and must be inside the session's folder (the PM's: the projects'
  checkouts, as its own folder may be the home folder), the temporary folder or the data folder
  (`ticket_attachment::outside_roots`), and passes `ticket_attachment::path_refusal`: no dotfiles, no key,
  credential or tool-login folders (`SECRET_DIRS`), nothing in the data folder but conversation and ticket
  attachments; and `home_dot_refusal`: no hidden folder under the home folder outside those roots. All compare
  without case on macOS and Windows. A session on another instance attaches only `pasted:N` images (its folder is a
  path on that machine, never read here). A session that triages outside input attaches nothing (`ticket_attachments::read_files`). Attachments are
  never downloaded from outside issues or PRs, and a text attachment on an external ticket reaches agents fenced
  (`get_ticket`).
- **The Files view never leaves its checkout or touches `.git`.** Paths are cleaned (`files::clean_path`: no `..`,
  no `.git` in any segment however spelt, `.git.` and `GIT~1` included), checked (`files::contained`: a symlink
  that resolves outside the checkout or into any `.git` folder in it is outside), and then read and written only through a handle
  on the checkout (`files::checkout_dir`, cap-std), never by plain path, so a folder swapped for a symlink after
  the check still can't lead out. The review diff reads the same way, and so does the line an agent's
  `add_review_comment` quotes (`mcp/tools/step.rs` `commented_text`). Downloads (`files_download`) too: a `.zip`
  never holds a `.git` folder's files (nor a link that resolves into one) or follows a linked folder, and both stream (a file through a reader, a zip
  written on the blocking pool into a bounded channel), so neither ever sits whole in memory. Listing a folder for its
  `.zip` stops as soon as it passes `MAX_ZIP_BYTES` or `MAX_ZIP_FILES`, or the request is dropped (`SetOnDrop`), so a
  huge folder or a closed tab never keeps a blocking thread walking it. The UI's `check=1` request keeps its listing
  for a minute (`keep_checked`, a few at most) and the download that follows takes it once (`take_checked`), so a big
  folder is listed once per download, not twice.
- **A worktree never lands outside its repository.** A cloned repository can commit `.worktrees` (or a worktree's
  folder) as a symlink, so `pdt_git::add_worktree` and `add_worktree_for_branch` check the path first and again once
  its folder is made (`check_worktree_path`: no symlink or file on the way, and it resolves inside the repository),
  and pdt-api checks it before adopting a folder already there. A new place that makes or adopts a worktree goes
  through them.
- **Nothing runs `gh` or `glab`.** Forges go through their crates over HTTP (`pdt_forge::transport`); agents use
  pdt-mcp's forge tools.
- **A forge saying no is `ForgeError::Refused`; everything else is worth trying again.** A 4xx answer (but 408 and
  429) maps to `Refused` (`pdt_forge::rest`); a 5xx, a network failure or an unreadable answer is `Failed`. A workflow
  node that has a `refused` port leaves by it only for `Refused`, and returns `Err` for the rest, so its retry and its
  `error` edge apply (`github.pr.update`).

## Requests

- **Anything running as the user on this machine can act as the user in PDT**, by choice: agents, terminals, runs and
  any other local program. The UI token and `from_ui` checks only guard against accidents (above); they are not a
  boundary. The boundaries are the Tailscale owner check for remote requests, the Host and Origin checks against web
  pages (DNS rebinding, CSRF), and fencing of outside input sent to agents ("Talking to agents"). Don't build on the UI
  token as if it kept a local process out, and don't weaken the real boundaries.
- **The Host guard and owner-only checks cover every route** (pdt-api `host_guard.rs`, `identity_guard.rs`): only
  loopback hosts and the allowed hosts; remote requests carry the owner's Tailscale identity. Hooks
  (`/api/hooks/*`) authenticate with their own secret instead; their failure limit (`hooks.rs` `HookFailures`) is
  keyed by caller (the last `X-Forwarded-For`, an IPv6 one by its /64), so one tailnet device can't lock out the
  genuine sender, and a full map drops its least-refused caller rather than everyone's counts. Its higher limit per
  hook name, across callers, only paces that name's checks (one per `PACE_MS`, refusing past `MAX_WAIT_MS`), never
  locks it. Don't add a route outside the guards.
- **A tailnet connection closes when its caller loses access.** The owner check runs once per request, so a
  WebSocket or event stream would outlive a change of owner or remote access turned off. The identity guard ends a
  tailnet caller's `text/event-stream` body itself; a WebSocket handler takes `identity_guard::Revoke` and runs its
  socket's work in `Revoke::guard`; a web run's proxy (`remote_proxy.rs`) runs each upgraded tunnel in it too, and ends
  a response body of no known length (an event stream) on `Revoke::revoked`, from a `Revoke::watch` subscribed before
  its owner check. Settings saves bump `AppState::access_changed`, which makes them check again.
- **A browser can't change anything from another page.** The host guard refuses an `Origin` that isn't an allowed
  host, and a change (not GET, HEAD or OPTIONS) whose `Sec-Fetch-Site` is there but isn't `same-origin` or `none`. A
  route that reads its body as raw bytes and parses JSON from it reads it through `host_guard::optional_json`, which
  wants `application/json` for a non-empty body (as axum's `Json` does), so a form or `text/plain` post, which needs
  no preflight, can't carry it.
- **Nothing is served on the tailnet without the owner check.** `tailscale serve` maps every port (pdtd's HTTPS
  port and each web run's) to pdtd's own fixed port, and pdtd picks the run by Host (pdt-api `remote_proxy.rs`); never
  map a port straight to a run, another process or a port pdtd may stop listening on, since `serve --bg` mappings
  outlive pdtd. pdtd's app is served wrapped in `with_run_routes`.
- **Every response carries the security headers** (pdt-api `security_headers.rs`, the router's outer layers): no
  framing (`X-Frame-Options: DENY`, `frame-ancestors 'none'`), `nosniff`, no referrer, and for the web UI a CSP with
  script and frames only from PDT itself and the exact origins the enabled plugins name (`Integration::web_sources`:
  Google's picker script and its Docs frame), connections only to PDT. Keep the UI free of inline scripts and `eval`;
  a new kind of resource it loads (a worker) needs the policy widened there, and a plugin's page script or frame goes
  in its `web_sources`, never a scheme or wildcard. A response with its own CSP keeps it.
- **An error's message never carries another program's raw text** (an API error's `message`, a step's error, an
  Inbox item): the web shows it as it is, in screenshots and bug reports. A database, git, spawn, keychain or file
  error goes through its `From` into `ApiError` (or `ApiError::io(doing, e)`), which logs the full text and says what
  failed: git's failing line and a keychain's first line by `error::short_text` (absolute paths cut to their last
  part), a database error `DB_UNREADABLE`, the rest `internal`. Workflow nodes, agent tools and plugins use
  `workflow::err` (`sdk::err`), which does the same (`workflow_errors_go_through_err` checks the workflow). A plugin's
  own failure keeps its code and status, never a 502 that blames the service: `ProviderError::local`,
  `issue_links::FindError::Local`. Every code is in `error::codes`, the plugins' too (`codes_come_from_the_one_list`
  scans every `pdt-int-*`). Text that is the user's own input (a path they typed, a workflow's
  bad input) and a forge's or agent's answer meant for them stay as they are.
- **A remote project is invisible to everything of the instance's own.** `Store::list_projects` and
  `Store::get_project` skip kind `remote`, a ticket is never numbered in one, and `AppState::project` refuses one with
  `remote_project`, so the PM (overview, briefing, tools), workflows, pickup, the Inbox and every project route never
  see it. Only `remote_projects.rs` and the link reach it (`list_remote_projects`, `get_remote_project`). Don't look
  projects up another way, and don't give a remote project tickets, sessions or settings of this instance's.
- **A remote instance runs only what its owner asks, and keeps no sessions of its own for it.** The owner's sessions
  it runs are `exec_sessions` rows (link, folder, token), never `sessions` rows; every `/link/exec/*` command is
  checked with `link::from_owner`, and every report or relayed call with `link::from_remote`. A relayed pdt-mcp call
  is the owner's to answer: the remote instance passes on the token only for a session it runs for that link, and
  an ended session's row keeps no token.
- **What the other end of a link sends is checked before it is stored.** An instance's name and version go through
  `pdt_core::instance::valid_name` and `pdt_core::link::valid_version` (pairing; `link::checked_hello` on joining and
  every heartbeat); a joined project's name, base branch
  and key through `pdt_core::link::joined_project` (a key that isn't valid or is taken here is suggested from the
  name). Answers are read with a byte cap (`link::read_capped`), never `Response::text`.
- **A remote run's process isn't the owner's.** Its row on the owner has `instance_id`, no `port` (the port is the
  remote's: the owner's unique active-port index must never see it) and, in `process`, the id of its current start:
  reports carrying another start's id are dropped, and a run the remote no longer lists ends as stopped. Everything
  that treats a run as local (`resume_runs`, `sweep_gone_runs`, the run limit, ports, reset data) skips one with an
  instance; `run_manager::relaunch` and `stop` hand it to `exec`. The remote instance keeps no `runs` row for it.
- **The owner never names a path on a remote instance's disk.** Files and Changes requests name a branch (or none, for
  the remote project's checkout) and paths inside it; the remote instance finds the folder itself
  (`exec::files::place`, through `exec::remote::worktree_of`) and cleans and
  checks every path again with the Files view's own checks. A remote worktree's `path` on the owner is what that
  instance reported, for display: it may name any folder here. Never check, read, clean or run in it here: take a
  folder from `Worktree::local_path` or `AttemptInfo::local_worktree` (None for a remote one), or ask
  `exec::worktree_instance` first and go through the link (a review comment's quoted lines come from its Files route;
  `submitted`'s pushed check is skipped; a command step's `attempt` folder is refused; Storage neither measures
  nor marks missing a remote one).
- **A remote project's checkout stays where it was made.** Every worktree, session row and run of the link is inside
  `exec::checkout_dir`, which is worked out again on each call: `remote_projects` refuses a new folder once
  `has_checkout`, and pairing again carries the replaced link's checkout over (the default folder is keyed by the
  owner's project id, which pairing again keeps). `ensure_checkout` makes it under the link's lock, cloning into a
  staging folder that is renamed into place, so a checkout with a `.git` is always complete.
- **A remote session's process isn't the owner's.** `RemoteLive` is its live process: closing it asks the remote
  instance, and the owner's shutdown leaves it running there (`exec::is_routed`). Events reach a conversation only
  through its route (session and process); an exit removes the route, and events of another process are dropped.
- **A ticket placed on an unavailable instance waits; it never runs elsewhere.** `placement::place` returns
  `Unavailable` for an offline or paused instance (even when the repository's needs pick it), and pickup turns that
  into a `waiting` hold, never the owner or another instance. Pickup counts each pool by the worktree's
  `instance_id`, so an attempt's worktree keeps the instance it was made on.
- **An owner's terminal runs on a remote instance only in that project's folders.** The owner names a branch, never a
  folder: `exec/remote_pty.rs` (`folder`) runs it in that branch's worktree of the remote project's checkout (a valid
  branch name whose worktree is there) or in the checkout itself, whatever the session row says. Its WebSocket opens
  only with a one-time ticket from a signed `/link/exec/pty/attach` for a PTY it runs for that link; shells this
  instance opens for itself are `sessions` rows of its own projects and never reach the owner.
- **An instance has a project either local or remote, never both**: joining refuses a project whose repository
  (`link::same_repo` on `origin`) is one of its own, and adding a project refuses a remote project's repository.
- **A project-link request is acted on only once signed by the link's other end for that project**
  (`link::SignedParts`: the link exists here, the header's project is the link's, the signature verifies with the
  stored public key, the time is within 5 minutes and the nonce is new), on top of the identity guard. A new link
  route checks the same way, with its body read through `host_guard::optional_json`. Private keys stay in the
  keychain and are deleted when the link goes, at either end. A change to what crosses the link that an older build
  can't read bumps `pdt_core::link::PROTOCOL`.
- **A run's link is set under `settings_lock`, together with registering its driver** (`run_manager::relaunch`,
  `runs::create`). Applying remote access holds the same lock while it commits (relinks and restarts the running
  runs), so a run started meanwhile never keeps the other setting's link.
- **No tailscale command runs under `settings_lock`.** Remote access's tailscale work (applying it, mapping and
  unmapping run ports) is serialized by `remote_lock`; applying takes `settings_lock` only to commit, after checking
  the setting did not change while the commands ran (it applies again if it did). The order is always `remote_lock`
  then `settings_lock`: nothing holding `settings_lock` may wait for `remote_lock` (a settings save lets go of it
  before applying).

## Code and data

- **A log a process writes to on its own is opened to append and capped while it runs** (pdt-agents `log_file`:
  `create_append`, `keep_tail`). `keep_tail` shortens the file in place; a writer that doesn't append would carry on
  at its old offset and leave a hole of zeros the size of what was cut. A followed log is cut only by its follower,
  which moves its position with the cut so nothing shows twice; another cutter would make it read the file again
  from the start. Its readers read from the end (`tail_bytes`, `tail_lines`, `RevLines`), never the whole file.
- **Transactions go through sqlx's `Transaction`** (`Store::write_tx`, `pool.begin`), never a hand-written `BEGIN`.
  The pool's `after_release` closes any connection still in a transaction (pdt-store `health.rs`): after a full disk
  SQLite rolls a transaction back itself, sqlx's own ROLLBACK then fails, and the connection would refuse every later
  `BEGIN`.
- **Processes start off the runtime's threads.** Creating a process (and scanning the search path for it) can take a
  second or more on a loaded Windows host, and tokio's `Command::spawn` does it inline in the poll. Async code starts
  every process with pdt-agents `launch::spawn_child` (agents, workflow command and conflict steps, local CI,
  `run_with_secrets`, sign-in), never `Command::spawn` itself; a library that spawns its own child (rmcp's
  `TokioChildProcess` for stdio MCP servers) is spawned inside `spawn_blocking` and handed over. Search-path lookups
  go through `launch::find_launch` or `spawn_blocking`, and so do `PtyManager::spawn`/`remove`/`kill`
  (`AppState::kill_pty`/`remove_pty`). Killing a tree from async code or a `Drop` uses `proc::kill_group` (Windows'
  `taskkill` starts on a thread of its own, holding a handle to the process so Windows can't give its id to a new one
  first, which taskkill would end instead). Code that can wait kills the tree with `proc::kill_group_now` (on the
  blocking pool) before it lets go of the child, as local CI does when a run is stopped: once a `kill_on_drop` child
  is gone, `taskkill /T` no longer finds what it started. The same goes for folders that grow with use: Claude's transcript is
  looked up in its working folder's project first (`launch::claude_transcript`), then where a scan found it before,
  and only scanned for on a miss, on the blocking pool. `PtyManager` holds its map lock only to look
  up, reserve an id or insert, never while a PTY opens, a process starts or one is killed, so attaching, writing and
  resizing other terminals never wait on them. The id reserved while a process starts is released on every way out
  (a `Reservation` drop guard; a panic while starting becomes a spawn error), or that session could not start again
  until pdtd restarts.
- **Never edit an applied migration** (sqlx checksums them); add a new one named by its UTC creation time. Data
  backfills that run when the store opens go in `Store::open`.
- **A changed default in `HostSettings` changes it for every install that never stored the field** (no stored row, or
  one saved by an older version): a stored row reads over the profile's defaults (pdt-store `get_host_settings`).
  When existing installs must keep the old value, a migration stores it for them (tickets' permission mode:
  `*_ticket_permissions_keep_bypass.sql`, which counts an install with a project or stored settings as existing).
- **`.pdt/project.toml` must stay readable by the stable release.** Unknown top-level sections are skipped, but unknown
  keys inside `[[run]]`, `[[test]]` and `[[area]]` are refused, so a new section waits until stable supports it.
- **Names live only in `crates/pdt-core/src/brand.rs`** (plus the Tauri configs, the Windows installer hooks and the
  release scripts): product name, slug, daemon, ports, release repository, keychain service, also in UI text.
- **PDT never special-cases its own repository or development process; PDT's own automation lives in the
  maintainer's workflows.** Outside tests, only updates, bug reports and the release repository setting name the
  release repository (`brand::RELEASE_REPO`; a test in pdt-core `brand.rs` lists where). Nothing is installed or
  offered by what a project's repository is. The built-ins that once automated PDT's development are kept on the
  hosts that had them as their own workflows (pdt-api `workflow/builtins/mod.rs`, `RETIRED`); never ship such a built-in
  again. Cut a release is a template (filled in per project), not a built-in.
- **IronCalc is one version on both sides**: pdt-sheet's `ironcalc` (pinned with `=`) and web's
  `@ironcalc/workbook` exchange IronCalc's bytes and diffs, so they are updated together (pdt-sheet's
  `the_web_ui_runs_the_same_ironcalc` checks).
- **IronCalc never sees input past pdt-sheet's limits** (`limits.rs`): its formula parser and evaluator recurse
  without a depth limit (an overflow aborts pdtd), and its importer trusts the package. Every new way a formula or a
  file reaches IronCalc goes through `check_formula` or `check_xlsx` first, and pdtd's runtime threads keep a stack
  (pdtd `main.rs`, `STACK`) that holds the deepest formula the limits allow. A view's diffs aren't checked (their types
  are IronCalc's own); they rely on the stack.
- **A range op never walks more cells than the sheet uses**: IronCalc walks every cell of an area it is given (only
  whole columns are cheap), so `Workbook`'s sort and filter cut their range to the used cells (`in_use`), and formats,
  borders and conditional formats past `STYLE_CELLS` are cut too (`styled`; up to `WHOLE_LINES` whole columns or rows
  stay whole for a format), and anything still past `MAX_CELLS` is refused. A new range op goes through one of them.
  IronCalc looks up each row it hides or shows in a list of rows, so a filter goes through at most `FILTER_ROWS`, and
  rows are shown (`show_rows`, only those hidden) and hidden in runs, never one call per row over a whole range.
  Reads are cut the same way: a range read (`Workbook::cells`) and a chart's data (`chart_range`, at most
  `CHART_POINTS` categories and `CHART_SERIES` series, refused past them when a chart is added or changed) keep to the
  used cells.
- **A cut read says so**: `Workbook::sheets` reads at most `READ_LIMIT` rows and columns and sets `Sheet::cut` (the
  whole used size) when it cut a sheet; `used_size` reports that size, `sheet_read` sets `truncated` and reads a range
  from the provider (`DocumentProvider::cells`), and a cut `ChartView` has `truncated`.
- **Guides served by pdtd link to each other by API path**, never by repository path (a test checks).
- **The web doesn't test for an integration's id or name**: what a plugin adds to the UI comes from what it declares
  (its connection kinds, project settings schema, label, account sign-in, a document provider's picker, a forge's
  name for a change request), so turning it off removes it. Add a declaration rather than a check on `kind === '…'`;
  `git grep -i -E 'google|gitlab' web/src` finds only generated types, fixtures and tests (and Google's ACP agent, which is an agent, not a plugin).
- **New tools and node kinds change the integrations snapshot** (`crates/pdtd/src/integrations/`): update it on
  purpose.
- **The UI re-renders every 2 s**: effects must be idempotent, and never focus from an inline ref callback.
- **A control that removes itself hands focus on** (web `ui/lib/focusLost.ts`): an Unsnooze, Remove, Unlink, Delete
  or Approve whose row (or button) goes once it lands calls `useKeepFocus()`'s `keep(from, to)` as it acts, so focus
  that fell to the body goes to the next row, else the one before, else the control that stays (the list's add or
  filter button); focus the user moved elsewhere stays there. A menu's item does it too: the menu gives focus back to
  its trigger, which went with the row. A removable `Chip` does it itself (the next chip's ×, else the control beside
  it). An Inbox section
  with Show all is a `CollapsibleListSection` (web `inbox/ListSection.tsx`), which moves focus to the first row it shows.
- **The shell re-renders only when a poll brings something new** (web `shell/AppShell.tsx`): the `useWorkspaces` and
  `useBacklog` results are memoized, the views it passes them to (Sidebar, WorkspaceBar, SessionView, RunView,
  BottomPanel) are `memo`, and its handlers are `useCallback`. Keep new props to those views stable, and read a fast-
  changing query in the shell through a `select` that keeps only what it shows (`usePmSummary`).
- **A query the shell polls has one timer** (web `common/poll.ts` `READS_POLL`): TanStack runs a `refetchInterval`
  per observer and shares a request only while one is in flight. Every project's sessions (`useWorkspaces`), the PM
  (`usePmSummary`) and the Inbox (`useInbox`) are polled only by the always-mounted shell (`{ poll: true }`); any
  other view reads them without a timer of its own (the hooks' default), or each view would add a request every 2 s.
- **What a view shows when it is left comes back** (web `common/viewState.ts`): keep a view's choices (a file, a
  toggle, a scroll, a draft) with `useViewState` / `useRememberedScroll`, not `useState`, under a name that includes
  the ids of what it shows. The shell scopes them by workspace tab (or by view); a closed tab's are dropped.
- **A toast with an action stays at least 10 s** (web `ui/Toaster.tsx`), on its own timer that pauses while the
  pointer is over the toasts, focus is in them or the page is hidden (Sonner's own pauses only on hover): an Undo that
  replaced a confirm has to be reachable from the keyboard. Whether focus is in them is read from
  `document.activeElement` whenever focus moves or a toast comes or goes, never from blur alone: WebKit fires no blur
  when the focused Undo closes its own toast.
- **A failed mutation is reported once.** The app's QueryClient (web `common/queryClient.ts`) toasts a mutation's error
  unless it has its own `onError` or `meta: { errorShown: true }`. Give a `useMutation` that renders its error inline
  (or awaits `mutateAsync` in a save status) that meta, and a hook that returns its mutation's error the same, so the
  error doesn't show twice; leave the rest to the fallback toast.

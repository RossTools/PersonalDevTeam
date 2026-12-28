# The Inbox

The **Inbox** is everything waiting for you in one list: agents' questions and permission requests, work to accept,
stuck steps, and news. When agents and workflows run on their own, it's the one place to check.

Open **Inbox** in the rail (or **Ctrl+Shift+E**, or **Ctrl+]** then **i**). The number on its icon is how many things wait on you.

## Needs you and Updates

- **Needs you**: things waiting for your answer. Nothing moves on until you deal with them.
- **Updates**: news, newest first, unread in bold (an agent finished its turn, CI failed, a pull request merged, a
  workflow failed). **Mark all read** and **Clear all** show while there are updates; **Clear** removes one.

Each row shows the kind's icon, the item's title (up to two lines), how long it has waited, and under the title what
tells it from the others: its ticket and who asks, or the conversation that asks, its agent and the project. Pick one to see
it beside the list, laid out the same for every kind:

- at the top, the kind, the ticket, who asks and when, the title, and links to the **Ticket**, the agent's **session**,
  its **Changes** (with lines added and removed: the [Changes view](review-and-merge.md#the-changes-view)), its pull
  request or CI log, and **Run…**, each opened in the ticket's workspace;
- one line on why it waits on you, then what it's about: the agent's questions, a command, a step's passes, a notice;
- at the bottom, a note box where the item takes one, then the main action, the other choices, and **Dismiss**,
  **Stop** or **Won't do** on the right.

Keys: **j** / **k** down and up, **Enter** the main action, **o** open its ticket, **e** dismiss, **1**–**9** pick a
question's choice, **y** / **n** allow or deny an approval, **u** undo your last answer (Settings › **Keyboard
shortcuts** changes the keys for moving, opening, dismissing and undo). After an answer, a snooze or an undo, the
keyboard focus moves to the title of the item now showing, so **Tab** carries on from there.

## Undo, and answers that ask twice

Answering shows the next item at once. For a moment after, its buttons are off and fade back in, so a double-click
or a click meant for the item you just answered doesn't answer the next one too. The same goes for the approval cards
in a conversation.

A few answers ask for a second press, because they act outside PDT or can't be taken back: **Request changes** and
**Close** on a pull request's review (and any workflow's choice that leads, even after a condition or a wait, to a
step that posts, closes, changes or starts something outside PDT: a Jira comment, a chat message, a release workflow,
an HTTP request that isn't a plain read), **Always allow**, and **Allow** on a call that changes something outside PDT as you (a pull request comment, an
issue, a Jira comment, a chat message). The first press turns the button red and reads
**Confirm …**; press it again within a few seconds to go ahead. Keys work the same way: press the key twice. A screen
reader hears "Press again to confirm", and hears when the few seconds pass without the second press.

**Approve** on a command waiting for your approval asks twice too, naming the command, since it then runs in every
branch of the project. Enter doesn't take it: press the button.

When a workflow's earlier step recommends one of the choices (a pull request's reviewer suggesting **Close**, say),
the item leads with it, as **Reviewer recommends: Close**, and Enter takes it. Any other choice asks for a second
press, saying what was recommended.

Each answer waits five seconds before it goes out, with **Undo** on the notice that pops up (or press **u**). The five
seconds stop while the pointer or the keyboard focus is on the notice, and the notice goes once the answer has gone
out. Undo puts the item back as it was, and nothing it would have done happens: no review is posted, no pull request closed, no ticket made. If
you close or reload PDT within those seconds, the answer goes out at once. When PDT is updated, the page waits for
your answers to go out before it reloads.

## Recently answered

Under **Needs you**, **Recently answered** lists your last answers, newest first: what each was about, what you
chose (and what you wrote), and how you gave it (a click or a key, on a computer or a phone), or that an agent
answered. Answers still waiting out their five seconds are at the top, with **Undo**. Pick a row to open its ticket.

## Snooze

Something you can't act on yet (a pull request waiting for another fix to land, say) needn't sit in **Needs you**.
**Snooze** at the top of any item puts it out of sight, and a notice says until when:

- **Until tomorrow**: back at 9:00 tomorrow morning;
- **For 1 week**;
- **Until a ticket is done…**: back once that ticket is Done or Won't do. The item's own ticket is filled in; type
  another ticket's key to wait for that one. A blocking question or a workflow's gate can't wait for its own ticket,
  which can't be done until you answer it: snooze it until a time, or until another ticket.

A snoozed item isn't counted on the rail. It is listed under **Snoozed**, below **Needs you**, with when it comes
back, and whether its ticket is waiting on it. Pick one to read it (you can't answer it while it's snoozed);
**Unsnooze**, in its row or at the top of the item, brings it back now. It comes back by itself when its time comes or
its ticket closes. One that is answered or goes away meanwhile (its workflow moved on) stays gone, and one answered
elsewhere just before you snooze it isn't snoozed at all. A snooze covers that one occurrence: a session that waits on
you again later shows again, snoozed or not.

## What lands in Needs you

Items are listed in five sections, most urgent first.

### Questions

An agent asked you something. The title is the question in one line; what the agent found and why it asks shows
under it as the agent's message. Each question is a card: each choice has its label and what it means, with its pros
and cons. The choice the agent recommends is marked **Recommended**, says why, and is already picked: nothing is sent
until you press **Send answers**. Pick another choice (or press its number), or pick **Something else…** and write
your own. **Send answers** says how many you've answered. A request for a secret (a
token, a password) has a masked field, and the value goes straight to PDT's secret store, never the agent (see
[Secrets](../your-machine/secrets.md)). A question an agent asks in its conversation is listed here too, titled with
the question, and shows the same cards: answering it here or in the conversation answers both. Where the agent lets you
pick several choices, they are tick boxes, and what you write under **Something else…** is added to them. Every
question is answered the same way: the number keys pick a choice, **Send answers** sends them, and **Dismiss** (**e**)
sets the question aside.

An agent's question about a ticket holds that ticket: workflows don't merge it or move it to **Done** until you answer,
and the item says so. An agent can mark a question as only nice to have; then the item says it doesn't hold the
merge. The question stays in the Inbox even when the step that asked has moved on (it ran out of time, or its session
ended). Answered then, your answer goes on the ticket as a comment and to the next agent step on it. **Dismiss**
releases the hold without answering.

### Approvals

An agent wants to run a command or edit a file, shown as it would run: **Allow** (**y**), **Always allow in this
session**, or **Deny** (**n**, with an optional reason). The buttons have the same words and order here, in the agent's
conversation and on a phone. Answering here or in the agent's conversation answers both. A call to one of PDT's own tools
from an agent that can't ask in its own prompt shows here too, with what it would create or change: in a conversation it is also a card in
the conversation. From a terminal session it is only here. Either way the agent waits for your answer and carries on
once you give it, with your reason if you deny it. If you take a day or more, the agent stops waiting and the approval stays open: your answer then
reaches the agent as a message, with the result of the call you allowed. If the call holds a secret's value, the
approval shows the secret's name in its place and says so; allowed only after the agent stopped waiting from a terminal
session, it runs nothing and the agent is asked to make the call again. When the PM proposes decisions on
your ticket proposals, they wait here and in the PM's conversation as one table: untick the rows you don't want, then
**Allow** the rest (**y**), or **Deny** them all (**n**) (see
[Decide Inbox items](../automation/the-pm.md#decide-inbox-items)).

### Stuck

- **Stalled**: a workflow step's agent stopped without saying it was done, and the nudges and fresh session of
  [When an agent is stuck](../automation/personas-and-approvals.md#when-an-agent-is-stuck) didn't get it going.
  **Nudge** reminds it (optionally in your words); **Take over** finishes the step with the outcome you pick.
- **Loop limit**: a step has gone round as often as it may (a review that keeps sending work back, say). Its passes are
  listed with each one's outcome. Allow one more round, pick the outcome yourself, or stop.
- **Stalled tickets**: nothing moves a ticket on. Its pull request's CI was cancelled and re-running it once didn't
  help (**Re-run CI** runs it again), or the ticket has waited on nothing for a while. The pull request is a link away,
  and the item goes by itself once something happens on the ticket again.
- **Timed out**: a step ran out of time. **Resume** runs it again (with an optional note), **Stop** leaves it.

### To act on

- **Not logged in**: an agent's login expired, so its steps wait instead of failing (see
  [When an agent's login expires](../automation/personas-and-approvals.md#when-an-agents-login-expires)). It says how
  to log in and which steps wait. While it is open, new sessions of the agent (and **Start** on a ticket) are refused
  until its login works. **Check again** checks the login; once the agent is logged in, the steps go on and the item
  closes by itself.
- **Unheard notices**: pull request trouble (CI failed, a conflict, out of the merge queue) with no agent running to
  hear it (see [Pull request and CI status](review-and-merge.md#pull-request-and-ci-status)). **Hand to the Coder**
  (Enter) gives it to the ticket's agent, reopening its conversation or starting one; **Open ticket** to deal with it
  yourself. It clears once the pull request is fixed or merged.
- **Sessions waiting**: a session is waiting on you in its terminal or conversation. **Open session** goes there;
  looking at it clears the item.
- **Connect GitHub** while PDT needs a GitHub login to follow your pull requests, and **Sign in to … again** while an
  MCP server's sign-in no longer works (see [MCP servers](../your-machine/mcp-servers.md#sign-in-with-oauth)).
- **PDT can't save changes**: its disk is full (with how much is free) or its database can't be written. Workflow
  runs, events and what agents say in conversations wait meanwhile (conversations carry on as normal), and what you
  change says "PDT can't save changes" instead of saving. Free up space; PDT saves again on its own within seconds,
  starts what waited, and the item goes.
- **Low disk space**: a disk with PDT's data or a project is running out of space (with how much is free).
  **Open Storage** shows what each worktree takes; **Clean all finished** removes finished tickets' build output, after confirming how many worktrees and about how much
  space. When
  it is almost full, pickup pauses too (auto-start starts no new tickets). The item goes once there is more space (see
  [Disk space](../your-machine/your-data.md#disk-space)).
- **Triaged tickets**: a workflow drafted a ticket from a new issue. **Approve** moves it to **To do**, **Reject** to
  **Won't do** (moving it on the board does the same).
- **Ticket proposals**: an agent filed a ticket while it worked (a follow-up a Coder or QA found). It waits in
  **Draft**, off the board, until you decide. The item shows the ticket's title and description, which agent proposed
  it, the ticket it was working on (with a link) and the agent's reason. Choose:
  - **Accept to To do** or **Accept to backlog** (Ready). Tick **Label it agentic** first if agents may pick it up
    (it's unticked to start with). **Edit** changes the title, description, priority and labels before you accept.
  - **Duplicate of…**: pick the ticket it repeats. It goes to **Won't do**, linked to that ticket.
  - **Reject**: it goes to **Won't do**.

  The optional reason goes to the agent with your decision: in its session if it's still running, otherwise as a
  comment on the ticket it was working on. Tickets you or the PM make, and parts from **Make into parts**, aren't
  proposals. To let agents' tickets go straight to the board, turn off the **Ticket proposals** workflow (see
  [Workflows](../automation/workflows.md#turn-a-workflow-on-or-off)). With many waiting, the PM can propose a
  decision for each and you confirm them together (see [Decide Inbox items](../automation/the-pm.md#decide-inbox-items)).
- **Workflow proposals**: an agent (the PM, say) changed one of your workflows. The item shows their note and what
  changed. **Accept** makes it the current version, **Discard** sets it aside, **Versions** shows the whole change in
  the workflow's **Versions** tab. The item goes once you decide, or when a newer proposal replaces it.

### Ready to accept

- Review and QA passed a ticket's work and it waits for you before merging. The item shows what the work came to:
  the pull request and its CI, each step's latest outcome with its summary (the coding agent's, the reviewer's, QA's),
  and the change's size with **Review changes**. Accepting shows the pull request, its CI and the change's size again
  first; a rejection's note goes back to the coding agent.
- Gates: a workflow wants your decision, or it's your turn to do a step by hand. The full question is shown formatted,
  with its links, and the links row has its pull request (merge request on GitLab). **CI now** shows the pull request's CI as it is
  now, with the failed jobs, **Run** (the CI run) and **Checks** (the pull request's checks). Pick a choice; the optional note
  goes on the ticket as your comment, so a "no" can say what to change.

**Dismiss** closes a question, stalled item or notice you don't need. Answered and dismissed items go; open ones stay
however old they are.

## From your phone

The Inbox is a list with **Needs you** (and **Recently answered** under it) and **Updates**. **Review all** goes through the items one at a time, each with
the same layout as on a computer, and its choices in a bar at the bottom (the main one on the right). Answering shows the
next; swipe sideways to skip; "All clear" means you're done. The bell in the top bar shows the count and opens the
Inbox from anywhere.

To reach PDT from your phone, see [Remote access](../your-machine/remote-access.md).

## Notifications

In **Settings › Notifications**, each kind of notification shows as:

- **Off** or **Dot only** (a marker on the session or ticket);
- **Inbox**: a row in the Inbox;
- **Inbox and toast**: also a pop-up while PDT is open (not for what's already on screen; it closes when you open what
  it's about);
- **Desktop notification**: also a system notification while PDT is in the background.

Each level includes the ones before it. Things that wait on you never go below **Inbox**.

The same page has rules you can turn on:

- **Escalate what waits**: something still unanswered in the Inbox after a while (2 hours unless you change it) comes
  back as a desktop notification, and goes to your chat channel if you set one.
- **Quiet hours**: between two times (22:00 to 07:00 unless you change them), nothing pops up. What would have been a
  toast or a desktop notification waits in the Inbox, and one summary comes when quiet hours end.
- **Chat channel**: questions, approvals and failed workflow runs are posted to a chat channel, such as a Discord
  webhook. You can pick which of the three are posted. It's there while a plugin that posts notifications (Discord) is
  on.

All of this is the **Notification rules** workflow, and the page sets it for you. To go further (different levels for
one project, a rule of your own), use **Customize as a workflow →**. Once you change the workflow beyond these settings,
the page says **Notifications follow your customized workflow** and offers **Open** and **Reset to default**. Turn the
workflow off and every kind shows at PDT's default level, with none of the rules.

Desktop notifications are per device: turn on **Desktop notifications** under **This device** on each one and allow
them when the browser asks. **Test** sends one; clicking a notification opens what it's about.

## The tab's title and icon

PDT's browser tab shows when something is waiting:

- the title starts with the Inbox count: `(3) PDT`;
- the icon gets a dot: **red** when an agent session needs you, **amber** when anything else waits in the Inbox,
  **blue** when an agent or run finished and you haven't looked, or the PM replied. An agent still waiting on
  background tasks hasn't finished yet.

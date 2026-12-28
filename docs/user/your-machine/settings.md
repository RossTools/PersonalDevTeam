# Settings

What each section of Settings changes, for this machine and for each project.

Open **Settings** in the rail (on a phone, in the **☰** menu). The list on the left has three parts:
**This host** (the machine running PDT), a few pages of their own (**Notifications**, **Keyboard shortcuts**, **Plugins**,
**All connections**, **Secrets**, **Remote projects**, **MCP servers**), and each project. **Search settings** at the top finds a section by its name or any
setting on it.

Every setting saves as you change it: a moment of **Saved** beside it says so. Tokens and secrets have their own
**Save** button.

## This host

### Updates

How PDT updates itself. See [Updates](updates.md#updates) for what each choice does.

- **Version**: the version you run, with **Check for updates**, and what the last check found.
- **Install updates**: **Install automatically when idle**, **Notify only** or **Manual (no checks)**.
- **Installing updates**: a time window, whether to wait for agents or install anyway after a while, stable releases
  only, the check after installing and telling you what changed. These set the **Install updates** workflow. See
  [Installing updates by themselves](updates.md#installing-updates-by-themselves).
- **Update channel**: **Stable releases**, or **Nightly builds too**.
- **Remote instances**: the instances working on your projects, which need updating, and **Update** for each. See
  [Updating remote instances](updates.md#updating-remote-instances).
- **Check for updates**: how often PDT looks.
- **Release repository**: where updates come from. Leave it empty.
- **Advanced › GitHub token**: only for a private repository or a fork, or a higher rate limit; PDT reads its
  releases without one. Kept in your keychain.

### Agents

- **Default agent**: the agent a ticket's **Start** picks first, and listed first everywhere else.
- **Default view**: whether a new session opens as a **Conversation** or the agent's own **Terminal**.
- **Ticket permissions** and **Session permissions**: the permission mode tickets and new sessions start with. See
  [Workspaces and sessions](../using-pdt/workspaces-and-sessions.md#models-and-permission-modes).
- **Agents running at once**: the most agents working at the same time before PDT's own work (workflow steps,
  auto-start) waits for a slot. What you send yourself never waits.
- **Triage per author** and **Triage per repository**: the most new issues triaged an hour, from one author or one
  repository (a bot's pull requests count only toward the repository's). See [Outside contributions](../automation/outside-contributions.md).
- **Credentials**: **Subscription (remove API keys)** starts agents without `ANTHROPIC_API_KEY` and `OPENAI_API_KEY`,
  so they use your subscription login; **Pass through** keeps them (for API keys, Bedrock, Vertex or a proxy). A
  project can choose differently.
- **When an agent is stuck**: how many times a stalled agent is nudged, the nudge messages, whether it is restarted
  in a fresh session before you are asked, what happens at a loop limit or a time limit, and after how long a ticket
  that waits on nothing goes to the Inbox as stalled. See
  [When an agent is stuck](../automation/personas-and-approvals.md#when-an-agent-is-stuck).
- **Default models**: the model each agent starts with, unless the session or its persona picks another.
- **Programs**: where each agent's program is, a switch to turn the agent off, and whether PDT found it. Leave a path
  empty to use the one on your `PATH`.
- **ACP agents**: other agents that speak the Agent Client Protocol. See
  [Connect agents and GitHub](../getting-started/connect.md#other-agents-acp).

### PM

- **Daily checkpoint**: when the PM's conversations are brought up to date: at a set time or each hour, on which
  days, and a chat channel to post the update to. These set the **PM daily checkpoint** workflow. See
  [Change when it's brought up to date](../automation/the-pm.md#change-when-its-brought-up-to-date).

### Network

Where PDT listens. Changes apply when PDT restarts: a banner offers **Restart now**, and **Network** shows a
**restart** badge until then. Sessions are interrupted and resume when PDT is back.

- **Port**: PDT's port, 7420 unless you change it (if something else needs 7420, say). After a restart on a new
  port, the page reopens itself there.
- **Allowed hosts**: other names you open PDT by on this machine (an alias in your hosts file, say), with `:port` when
  needed. `localhost` and your tailnet name are always allowed; PDT refuses a page opened by any other name, so that
  websites can't reach it through your browser.

A setting marked **env** is set by an environment variable PDT was started with (`PDT_PORT`, `PDT_ALLOWED_HOSTS`),
which wins over the setting, so you can't change it here. See
[Troubleshooting](../troubleshooting/troubleshooting.md#the-port-is-in-use-or-the-field-is-locked).

### Startup

**Start PDT at login**: whether PDT's background service starts when you log in (on by default). Turning it off
leaves PDT running until you stop it or log out. See [Starting at login](updates.md#starting-at-login).

### Remote access

- **Instance name**: this PDT's name, like `studio` or `win-box`, shown wherever another instance mentions this one.
  Until you pick one it goes by the machine's name, shown greyed in the empty field; **Use host name** goes back to
  it. See [Remote projects](remote-projects.md).
- **Serve on the tailnet**, its **Status** and address, and the **Owner**. See
  [Remote access and your phone](remote-access.md).

### Runs

A run is a command PDT starts from a ticket's branch, such as your app's dev server or its tests. Each project defines
its runs in `.pdt/project.toml` or in the project's settings.

- **Ports**: each run that serves something gets a port from this range, for its link (and its Tailscale link when
  remote access is on).
- **Max concurrent runs**: how many runs may be going at once across all projects; tests don't count. Starting one more
  offers to stop the oldest.

See [Run configuration](../automation/run-configuration.md).

### Storage

Free space on each disk PDT uses, as a bar and in GB, with what of PDT's is on it (its data, your projects): click
or tap the names for their folders. Below, what each project's worktrees take, with their build output apart.

- **Clean** or **Remove…** a worktree, or **Clean all finished** tickets' worktrees at once.
- While pickup is paused, why, with **Resume pickup**.
- **Cleanup** sets the **Clean up storage** workflow:
  - **Low-disk warning**: below this much free space (20 GB unless you change it), the Inbox warns you.
  - **Almost full below**: below this (5 GB), a disk is almost full.
  - **Pause pickup**: while a disk is almost full, auto-start starts no new tickets (on unless you turn it off).
  - **Clean finished worktrees now**: when a disk is almost full, clean every finished ticket's build output at once
    (on unless you turn it off).
  - **Customize as a workflow →** opens the workflow. Once you change it there beyond these settings, this section
    says so, with **Open** and **Reset to default**.

See [Disk space](your-data.md#disk-space).

### Projects folder

Where a repository you add by **Clone a URL** is cloned to (`~/work` unless you change it).

### Documents

The **Default provider** new [documents](../using-pdt/documents.md) go to (the first one PDT has, unless you pick
one), and the **Local documents folder** where documents kept on this machine are saved (PDT's data folder unless you
change it). A project can set its own.

### Appearance

**Theme**: **System**, **Dark** or **Light**. It's kept in this browser, so your phone can differ from your computer.

### Bug reports

**Send reports to**: where **Report a bug…** sends a report about PDT: **Automatic** (a GitHub issue on PDT's
repository, or a local ticket on an instance with PDT's own repository as a project), **GitHub issue**, **Local ticket** (a draft ticket here, nothing sent anywhere) or **Off**. A GitHub issue is
filed as your GitHub login once you've connected GitHub in **Settings › Plugins › GitHub** (or with the update
token, if you've saved one). Without either, **Open on GitHub** opens PDT's bug form on GitHub with your report filled in, and copies the diagnostics for you to paste, so you
send it yourself. The report form shows what it includes before you send it. Its log excerpt is cleaned of secrets,
tokens, your machine's names, the names of your projects, repositories, branches and worktrees, and the names of
this instance, the instances it is linked with and your remote projects (each shown as `[name]`). A report an agent files has the same names taken out of what it wrote.

### Checks

Whether PDT found the programs it runs: git, the agents and Tailscale, with where it found them or what's wrong.
**git identity** says whether git has a name and email to commit merges with in each of your projects (one set for a
single repository or folder counts), naming any project without them. **Run checks again** after installing something.

Above the checks, **Get started** says how many of its steps are done; **Open** brings back the first-run checklist.

### Danger zone

**Remove the GitHub token** deletes the GitHub token from your keychain; updates go on without it. It always asks
first.

## Notifications

How each kind of news reaches you: off, a dot, the Inbox, a toast, or a desktop notification, and **Desktop
notifications** for this device. You can also escalate what waits unanswered, set quiet hours, and post questions,
approvals and failed runs to a chat channel. These set the **Notification rules** workflow. See
[The Inbox](../using-pdt/the-inbox.md#notifications).

## Keyboard shortcuts

Every action, grouped (tabs, going places, panels, the Inbox), with a search box. Each action has one row, with its
keys in columns: **Anywhere**, **After** the prefix, or **In the Inbox**. An action may have two keys in a column.

- Click a key to change it: the next key you press takes its place; **Esc** cancels. A **+** adds a key where the
  action has none on. The new key works at once, in every browser that opens PDT, and is kept over a restart.
- A key another shortcut already has asks first: **Swap** gives that one your old key, **Cancel** keeps both as they
  were. Resetting a shortcut to a default another one has asks the same.
- A key the terminal or an agent needs (**Ctrl+C**, **Ctrl+D**, **Ctrl+K**, **Ctrl+R** and the like), or one the
  browser keeps, warns first: **Use anyway** or **Cancel**. A one-step key needs **Ctrl**, **Alt** or **⌘** with it.
- Your keys apply on every computer you open PDT on, Mac or not, so a key that would clash on the other kind (a Mac's
  **⌘K**) warns too.
- Two shortcuts that share a key (a new default that matches one of yours) are both flagged; only one of them runs
  until you give one another key.
- **⋯** turns one of the row's keys off or resets the row to its defaults; **Reset all…** puts every key back.
- **Prefix** changes **Ctrl+]**, the key the chords start with.

The command palette, the list of shortcuts (**Ctrl+]** then **?**), tooltips and menus show your keys.

## Plugins and All connections

Turn plugins on and off and manage their connections; the GitHub plugin is where you sign in to GitHub. See
[Plugins and connections](../automation/plugins.md) and [GitHub and other forges](github.md).

## Secrets

Keys and tokens that agents and workflows use without seeing them. See [Secrets](secrets.md).

## Remote projects

The projects other instances own that this one joined, with **Pause** and **Open on <owner>**, and **Join a remote
project** to join another with the owner's address and a pairing code. See
[Remote projects](remote-projects.md).

## MCP servers

MCP servers every agent gets, signed in once, with each tool allowed, asked or blocked. See
[MCP servers](mcp-servers.md).

## A project's settings

Each project has its own sections. A personal project (one without a repository) has fewer.

- **General**: its **Name**, its **Key** (the letters in its ticket numbers), the **Base branch** work starts from,
  and its **Repository folder** (copy it with the button beside it; a long path keeps its last folder in view and
  shows the whole path when you point at it).
- **Worktrees**: the checkouts PDT made for its branches, each with its ticket and size. **Review changes** opens
  its changes; its **⋯** menu has **Clean build output** and **Remove…**. The row says **Cleaning…** or
  **Removing…** until that finishes, which can take minutes for a large build. **Clean build output after** and
  **Remove worktree after** set the
  [automatic cleanup](your-data.md#disk-space) of finished tickets' worktrees. **On Won't do** says what happens when a
  ticket goes to **Won't do** or its attempt is abandoned: **Clean up at once** (its worktree, branch and workspace),
  **Keep for some days** or **Keep**. Work not committed or not pushed is always kept.
- **Runs on this host**: what **Run** and **Test** start, from the repository's file plus overrides kept on this
  machine. See [Run configuration](../automation/run-configuration.md).
- **Branch names**: the template a ticket's branch is named from when work starts, with a live preview. See
  [Branch names](../automation/run-configuration.md#branch-names).
- **Agent instructions**: extra instructions for every agent in this project, on top of the repository's own
  `CLAUDE.md` or `AGENTS.md`. Kept on this machine, never written to the repository.
- **Agents**: **Agent credentials** for this project, and the **Agent permission mode for workflow steps**.
- **Review**: **Merge through pull requests**: **Merge…** only turns on auto-merge for the pull request, and never
  merges on your machine.
- **Pipeline and policies**, in three groups. **Merging**: who may merge, approvals, whether **An automated merge
  waits for green CI**, and **When to resolve conflicts** (at merge time or immediately). **Starting work**: how many
  tickets run at once, auto-start, and **Hot areas** (where auto-start runs one ticket at a time). **Without asking**:
  whether the PM acts without asking, whether
  [agents change documents without asking](../using-pdt/documents.md#let-agents-change-documents-without-asking), and
  whether **Triaged tickets** wait in your Inbox for approval. Open a setting's list to see what each choice does. See [Workflows](../automation/workflows.md#pipeline-settings) and
  [Personas and approvals](../automation/personas-and-approvals.md#approvals-and-merging).
- **Plugins**: which Jira project, Buildkite pipeline or other service this project's issues and CI live in.
- **Documents**: the [documents](../using-pdt/documents.md) linked to the project, with **Add**, and its own
  **Default provider** and **Local documents folder** (blank: this host's).
- **Remote instances**: the other instances that work on this project for this one, and **Add instance** to pair one. See
  [Remote projects](remote-projects.md).
- **Danger zone**: **Remove this project**. PDT forgets it and stops its sessions and runs; the files on disk stay.

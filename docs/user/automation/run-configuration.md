# Run configuration

Tell PDT how to run and test your project, and any branch can start on its own port with one click: a dev server for
the ticket an agent just finished, next to the one on `main`, without them getting in each other's way.

A project's run configuration lists its **runs** (dev servers, apps), its **tests**, its **areas** (the parts of the
code that belong together) and, optionally, its **forge** and **CI**. To start a run, see **Runs: dev servers and
tests** in Workspaces and sessions.

## Let an agent write it

Open **Settings**, the project's page, and under **Runs on this host** click **Set up with an agent**. Pick an agent:
it starts a session in the project that looks at how the project is built and run, and writes the configuration for
you.

## Where it lives

The configuration comes from two places, put together:

- **`.pdt/project.toml`** in the checkout being run. Each branch can have its own, so a branch can change how it
  runs. Commit it when everyone working on the repository uses PDT.
- **Host overrides**, in the project's **Settings** under **Runs on this host**: the same format, kept on this machine
  only. Use them for a repository that isn't yours, or for what shouldn't be committed (a local path, a secret).

An override with the same `name` as an entry in the file changes only the fields it sets (`env` tables are combined);
a new name adds an entry. Overrides can also be the whole configuration on their own. **Repository configuration** on
the same page shows what the file says.

A file with a mistake doesn't run at all, and the project's **Settings** say what's wrong. Mistakes are:

- a field PDT doesn't know in an entry or in any section below (`[ci]`, `[push]`, `[storage]`, `[merge]`,
  `[[merge.regenerate]]`, `[branch]`, `[[placement]]`), such as a misspelt name;
- a run or test with no name, a name that can't be a folder name (`.`, `..`, or one with `/ \ : < > | " ? *`), two
  entries with the same name, or an entry with no command;
- an environment variable name that isn't letters, digits and `_`, `web` or `detach` on a test, or an `os` other than
  `windows`, `macos` or `linux`;
- an area with no `paths` or a pattern PDT can't read;
- a `[ci] providers` id that isn't letters, digits, `_` and `-`, or a `[push] remote` that isn't a plain remote
  name (a URL or a path);
- a `[storage]` path outside the checkout, a `[[placement]]` with no `when.labels` or nothing in `needs`, or
  a `[[merge.regenerate]]` with no paths, no `run` or a pattern PDT can't read.

A whole section PDT doesn't know (one added by a newer PDT) is skipped and noted in **Settings**, so the rest still
runs.

## Approving commands

The configuration names shell commands, and anyone who can change the file can change them: the repository you
cloned, a branch, an agent working in a ticket's folder. So PDT runs a command only once you've approved it:

- **Starting a run or test** whose command PDT hasn't run before shows the command first. **Approve and run** starts
  it; PDT doesn't ask again for that command.
- **An agent's run or test, CI and regeneration rules** wait instead, and the Inbox shows the command with
  **Approve** (press it twice; Undo takes it back for a few seconds). Once you approve it, the agent can start it again and CI starts on its own.
- **The project's Settings**, under **Runs on this host** › **Commands**, list every command with what uses it, and
  below them the commands waiting in the project's worktrees, under each one's ticket and branch: an agent's first
  `.pdt/project.toml`, or one it changed. Approve them there before anything runs them.
- **A changed command is a new command.** Editing a run's command, its `setup` or its `env` asks again, wherever the
  change comes from.
- **The repository's own git settings** can name commands too: a credential helper, a merge driver, a proxy, an
  upload pack, an allowed `ext` protocol (an `ext::` remote URL runs a command), an alternate refs command or a signing
  program in its `.git/config`, and its own hooks (in `.git/hooks`, or a hooks folder its config names). A remote that is a repository on your
  machine or a share (a path or a `file://` URL) counts too: its receive hooks run when PDT pushes to it. PDT leaves
  them out when it fetches, pushes, merges or commits until you approve them; they show up in the Inbox and under
  **Commands** as a git setting (a hook as `hook:pre-push`, a remote's as `receive-hook:origin:post-receive`). Until you approve every hook, none of the
  repository's hooks run on PDT's own git commands. An approved hook runs in every worktree as long as its script
  stays the same; when the script changes, it waits for your approval again. Your own git settings (your global config, your own hooks folder)
  always apply.
- **Commands you write in the host overrides** count as approved when you save them.
- **An approval covers the whole project**: a command you approve runs in every branch and worktree.

A project you add starts with nothing approved. You approve commands in PDT's own window, and agents aren't given a way
to approve one for you.

## Runs

```toml
[[run]]
name    = "web"
setup   = "pnpm install"
command = "pnpm dev --port $PORT --host 127.0.0.1"
web     = true
data    = true
env     = { DATABASE_URL = "sqlite://$PDT_RUN_DATA/app.db" }
```

- **`name`** (required): what the run is called in the **+** menu. It is also a folder name, so no `/ \ : < > | " ? *`.
- **`command`** (required): what starts it, in the checkout's folder.
- **`setup`**: a step before every start, such as installing dependencies. It runs each time, so keep it quick when
  nothing changed.
- **`web = true`**: it's a web server. PDT picks a free port (nothing listens on it on `127.0.0.1` or `::1`),
  passes it as `$PORT`, and shows the run's link once something answers on it.
- **`data = true`**: PDT gives the run a folder of its own as `$PDT_RUN_DATA`, kept per branch. **Reset data…** on the
  run empties it.
- **`env`**: environment variables for the run.
- **`detach = true`**: keeps it running when PDT restarts or updates (below).
- **`os`**: the systems it runs on, `"windows"`, `"macos"` or `"linux"`, or a list (`os = ["macos", "linux"]`). It is
  offered, and starts, only where the checkout it would run in is on one of them. Leave it out to run everywhere.

A project can have as many runs as it needs: a web app and its API, say, each with its own port.

### What a run gets

Each step runs in the checkout's folder with your machine's environment (the same tools as your terminal), through
`sh -c` on macOS and Linux and a `.cmd` file on Windows. Its output shows in the run's tab.

| Variable | Value |
| --- | --- |
| `$PORT` | the run's port (web runs only), from this machine's range (8400–8499 unless changed in **Settings** › **This host** › **Runs**) |
| `$PDT_RUN_DATA` | the run's data folder (with `data = true`) |
| `$PDT_RUN_URL` | the run's link |
| `$PDT_RUN_HOST` | the address it's reached at: your machine's name on your tailnet when remote access is on, else `127.0.0.1`. A run (not a test) that uses it or `$PDT_RUN_URL` restarts when remote access is turned on or off |
| `$PDT_RUN_BRANCH` | the branch |
| `$PDT_OWNER_LOGIN` | your Tailscale login, when remote access has one |

PDT fills in these variables (as `$NAME` or `${NAME}`) in `setup`, `command` and `env`; anything else, such as
`$HOME`, is left to the shell. A value is never run as part of the command: on macOS and Linux, one with characters
the shell would act on (a branch named `fix;rm`, a folder with a space) is left for the shell to read from the
environment, so quote it as usual (`"$PDT_RUN_DATA/db"`). On Windows, a run fails to start, saying why, when a value
it uses has `& | < > ^ % ! "` in it; rename the branch, or read the variable in your program instead. A web run is ready once something answers on its port (on `127.0.0.1` or `::1`);
another run as soon as its command starts.

### Runs that outlive PDT

A run normally stops when PDT restarts, which includes its automatic updates. For something you keep open all day (a
desktop app you use from the main checkout, say), set `detach = true`:

- `setup` runs as usual; the command starts as a background process, outside any terminal.
- Its output goes to the run's **Output** tab, read-only (it takes no typing), and is cleared on each start. Its log
  keeps the last 8 to 16 MB, so a run left for weeks doesn't fill the disk.
- The run counts as running while any process it started is, so an app that restarts itself is still tracked.
- After a restart PDT finds it again instead of starting it twice. **Stop**, **Restart**, a deleted branch and
  removing the project end every process it started.

A detached run keeps going through updates until you stop it, so use it only where you need it.

## Tests

```toml
[[test]]
name    = "unit"
command = "pnpm test"
```

A test passes when its command exits with 0. Tests take `setup`, `env`, `os` and `data` like runs, but not `web` or `detach`.
Start one from **+** in the tab bar, or **Run…** on a ticket's Inbox item.

### On another instance

A ticket placed on a remote instance (see **Remote projects** in Your machine) has its runs and tests there, in its
worktree on that instance: the **+** menu offers those for that instance's system, read from the worktree's file there.
They show on this instance like any other, marked **on win-box**, with their output read-only. A web run's link is
the remote instance's own, through its remote access, so **Open** reaches it from here; only you can open it. Its data
folder stays on that instance, and a run there never detaches: it stops if that instance restarts.

## Areas

Areas tell PDT which parts of the code belong together, so it can warn you before two tickets change the same thing.

```toml
[[area]]
name      = "migrations"
paths     = ["db/migrations/**"]
exclusive = true

[[area]]
name  = "web"
paths = ["web/**"]
```

- **`name`**: 1–60 characters, no commas.
- **`paths`** (required): patterns from the repository's root. `*` matches within one folder, `**` across folders.
  An area with no paths, or a pattern PDT can't read, is a mistake that stops the whole file (above).
- **`exclusive = true`**: only one ticket in progress may touch it at a time. Sharing it is a conflict, not just a
  warning.

While a ticket is in progress, another in the same area shows an overlap, and **Start** warns you. PDT also flags
files that two active branches both change. Areas are read from the main checkout (and the host overrides), not from
the branch being worked on.

Tickets get their areas from you, the Refiner or the PM. To keep auto-start from starting tickets that would collide,
pick the project's **Hot areas** in its **Settings**, next to auto-start.

## Forge

The forge is where a project's pull requests, CI, reviews and issues live. Without a `forge` line, PDT goes by where
the repository's `origin` is: GitHub for github.com and each GitHub Enterprise server you've signed in to, GitLab (with
its plugin on) for gitlab.com and each GitLab server you've signed in to, and none otherwise.

```toml
forge = "github"       # or "gitlab", "local" (below), or "none"
```

`forge = "none"` turns off pull requests, CI and issues for the project; merges happen on your machine. The forge is
read from the main checkout (and the host overrides, which win). A forge whose plugin is off or missing leaves the
choice to `origin`.

### Without GitHub: the local forge

PDT can be the forge itself, for a repository with no remote or one on a plain git server:

```toml
forge = "local"

[ci]
command = "cargo test"  # optional
```

- **Change requests:** a started ticket's branch gets one (**Change #1**) once it has commits, shown wherever a pull
  request would be.
- **CI:** on each new commit, PDT runs the `[ci]` command in the ticket's folder (with `CI=true`); exit 0 passes. A
  newer commit stops the run on the older one, and a run longer than two hours fails. Failures and conflicts reach
  the agent as they would on GitHub. Beside the run's **Log**, **Stop** ends a run that hangs (it counts as failed,
  so the change doesn't merge, but the agent isn't asked to fix it) and **Re-run** runs CI on the latest commit
  again, for a flaky test or a tool you installed since; agents can re-run it too. Re-run says why when CI can't
  start: the ticket's folder is gone, or the project no longer has a `[ci]` command.
- **Merging:** **Merge…** merges the branch into its base on your machine once CI passes (a fast-forward when the base
  hasn't moved, else a merge commit). A conflict goes back to the agent. Approval and review rules apply as usual.
- There is no merge queue, issues or forge reviews (PDT's own review still works), and agents are told to commit but
  not push.
- **A ticket on a remote instance:** PDT brings its branch over from there and merges it here, and its CI runs in its
  worktree on that instance. The remote instance gets the repository from this one, so it needs no remote either.

To push each merge to a remote too (any git server, a bare repository on a share):

```toml
[push]
remote   = "origin"
branches = true        # optional: push ticket branches as they move, as a backup
```

- `remote` is the name of one of the repository's remotes (`git remote` lists them), never a URL or a path. PDT
  pushes nothing when no remote has that name.
- PDT merges, pushes the merge to the remote's base, and moves the local base only once the remote has taken it.
- When the remote has moved on, PDT brings its base into the ticket's branch, runs CI again and retries the merge. A
  conflict goes back to the agent.
- What PDT can't fix (the two bases have diverged, uncommitted changes in the worktree, no access) is a notice in the
  Inbox.
- PDT pushes with your own git credentials (ssh keys, a credential helper) and can't answer a password prompt.
  **Runs on this host** shows where merges go.

## CI providers

A project's CI can come from its forge (GitHub Actions, GitLab CI, the local forge's `[ci]` command) and from CI
plugins set up in its settings (Buildkite). PDT reads all of them unless you pick, by id, in order:

```toml
[ci]
providers = ["github_actions", "buildkite"]   # github_actions, gitlab_ci, local, buildkite
```

The pull request's CI badge rolls up every listed provider, each one's failures reach the agent, and an automated
merge waits until each has passed. Agents can retry one failed job on its own with Buildkite and GitHub Actions; with
GitLab CI a retry runs all of a pipeline's failed jobs again, and with the local `[ci]` command a retry runs the
command again on the latest commit. An empty list means no CI; the host overrides' list replaces the file's.

## Storage

Which folders of a checkout are build output, for cleaning worktrees (**Settings › This host › Storage**):

```toml
[storage]
build_output = ["target", "**/node_modules", "web/dist"]
```

Each entry is a path inside the checkout, or `**/<name>` for a folder of that name at any depth. Without the
section PDT detects the usual ones from the files at the checkout's root: `target` for Cargo and Maven,
`node_modules`, `dist`, `.next` and `.turbo` for npm, `.venv` and `__pycache__` for Python (`pyproject.toml` or
`requirements.txt`), `build` and `.gradle` for Gradle, `build` for CMake, and `bin` for Go. Cleaning only removes what git ignores and holds no tracked files, so it never touches your code or your
uncommitted work. The host overrides' list replaces the file's.

## Generated files at merge time

When PDT brings a branch up to date with its base at merge time (see **Conflicts** in Review and merge), a conflict
only in generated files needs no agent if you say how to regenerate them:

```toml
[[merge.regenerate]]
paths = ["src/generated/**"]
run   = "cargo test"

[[merge.regenerate]]
paths = ["Cargo.lock"]
run   = "cargo update -w"

[[merge.regenerate]]
paths = ["pnpm-lock.yaml"]
run   = "pnpm install"
```

- **`paths`**: the files the rule covers, as patterns like an area's.
- **`run`**: the command that regenerates them, run in the ticket's worktree with your login shell's `PATH`.

The rules come from the base branch's committed file (`main`'s), never from the ticket's own folder, so a branch can't
add a rule for itself. A rule runs only once you've approved its command (see [Approving
commands](#approving-commands)).

When every conflicting file matches a rule, PDT takes the base's version of each, runs each matching rule's command,
and commits what changed under its `paths` with the merge. A submodule under a rule's `paths` gets the base's commit
of it (or is removed, where the base removed it) without PDT running anything inside it. Where one side turned the
submodule into a plain file, the agent gets that conflict. If a command fails, or other files conflict too, the agent
gets the conflicts and the commands to run once they're resolved. The host overrides' list replaces the file's.

## Branch names

When work on a ticket starts, PDT names its branch `pdt-<key>-<title>` (`pdt-APP-48-fix-the-login-crash`). To follow
your team's convention instead, give the project a template, in **Branch names** in the project's settings or in the
repository's file, so everyone sharing the repository gets the same names:

```toml
[branch]
template = "{type}/{jira|issue|key}-{slug}"
types    = { bug = "fix", docs = "docs" }   # label = type
```

The file's `[branch]` wins over the setting; Settings then shows its template, read-only. The host overrides can't
name branches: use the setting.

A template is text with parts in braces:

| Part | Gives |
| --- | --- |
| `{key}` | the ticket's key: `APP-48` |
| `{project}` | the project's key: `APP` |
| `{number}` | the ticket's number: `48` |
| `{slug}` | the title, shortened: `fix-the-login-crash` |
| `{type}` | from the ticket's labels through `types`: `fix` for `bug`, `feat` for anything else |
| `{issue}` | the linked GitHub issue's number: `123` |
| `{issue_repo}` | the linked GitHub issue's repository: `owner-repo` |
| `{jira}` | the linked Jira issue's key: `ABC-123` |
| `{parent}` | the parent ticket's key, for a part |

- **Fallbacks**: `{jira|issue|key}` takes the first part that has a value.
- **Empty parts** are dropped with their separator: `{type}/{jira}-{slug}` gives `fix/ABC-123-login-crash`, or
  `fix/login-crash` for a ticket with no Jira link.
- **Text** between parts can be letters, digits, `.`, `_`, `-` and `/`. Some tools handle `/` in branch names badly;
  Settings warns when names will have one.
- **Length**: names are at most 100 characters; the title is shortened first.
- **Taken names**: a name already used by another branch, here or on `origin`, gets `-2`, `-3` and so on.

The name is decided when work starts, from the ticket as it is then: linking an issue later doesn't rename the
branch. The Start dialog shows the name and lets you change it. A template that can't give every ticket a name (only
`{jira}`, say) is refused in Settings; in the file, it is reported above the run configuration and branches get the
default names until it is fixed.

Examples:

- **GitHub issues**: `fix/123-login-crash` from `template = "{type}/{issue|key}-{slug}"`.
- **Jira**: `feature/ABC-123-login-crash` from `template = "feature/{jira|key}-{slug}"`.

## Placement

A project with remote instances (other PDTs that work on it; see **Remote projects** in Your machine)
can say what a kind of ticket needs, by label, without naming an instance:

```toml
[[placement]]
when  = { labels = ["windows"] }
needs = { os = "windows", tools = ["godot"] }
```

A ticket with one of `labels` runs on an instance that has `os` (`windows`, `macos` or `linux`) and every one of
`tools` (as its **Remote instances** row lists them), or on the owner when it has them itself. The project's own label
rules (in its settings) and Start's **Runs on** win over the file. The host overrides' list replaces the file's.

## Pitfalls

- **Use `$PORT`.** A web server on a fixed port never shows as ready, and two branches would clash. Pass the port by
  flag or environment variable, whichever your framework reads.
- **Let the run's address in.** With remote access on, the link is `https://$PDT_RUN_HOST:$PORT/`. Dev servers that
  check the address they're called by (Vite's `server.allowedHosts`, Django's `ALLOWED_HOSTS`, webpack's
  `allowedHosts`) must accept `$PDT_RUN_HOST`, or the page loads on this machine but not on your phone.
- **Unset variables stay as written.** `env = { X = "$SOMETHING" }` passes the text `$SOMETHING` when PDT doesn't set
  it. Leave such a variable out instead.
- **No secrets in the file.** Put them in the host overrides, or have the app read them from your environment.
- **Keep state in `$PDT_RUN_DATA`**, so branches don't share a database and **Reset data…** works.
- **Windows:** `&&` between commands works, but `||`, `;` and `|` don't; `%` is expanded twice; prefer a command on
  your PATH (`cargo run -p app`) over a path to a program.

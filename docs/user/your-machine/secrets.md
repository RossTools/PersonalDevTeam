# Secrets

Give agents and workflows the keys and tokens they need without pasting them into the chat.

An agent sometimes needs an API key, a token or a password: to publish a package, call a service, or log in while it
tests. Pasted into the conversation, it would end up in the transcript, the logs and the model's context. A
**secret** is kept in your machine's keychain instead: agents and workflows use it by name, and PDT fills in the value
only where it's needed.

## Add a secret

1. Open **Settings › Secrets** and click **Add secret**.
2. Give it a **Name** (letters, digits, `_` and `-`, starting with a letter: `NPM_TOKEN`).
3. Write a **Description**: what it's for. Agents see this, never the value.
4. Paste the **Value** (at least 6 characters).
5. Under **Projects** and **Agents**, tick who may use it, or tick none to let every project and every agent use it. "Agents"
   here are personas (the Coder, the Reviewer…); **The PM (personal workflows)** is the PM and your workflows that
   belong to no project.
6. **Save**.

The value is never shown again, to you or anyone. **Edit** changes the description and who may use it, or replaces the
value (leave **Value** empty to keep it). **Delete…** removes the secret and its value from your machine, after you confirm.

## When an agent asks for one

An agent that needs a secret you haven't added asks for it: a question in your Inbox, with what it's for and a masked
field. Type or paste the value and send it. It becomes a secret for that project, and the agent is told it's stored,
never what it is. See [The Inbox](../using-pdt/the-inbox.md).

## How agents use them

Agents never get the value in the chat. PDT gives them three tools instead:

- **list secrets**: the names and descriptions of the secrets they may use;
- **run with secrets**: runs a command with secrets in its environment (say, `NPM_TOKEN` set to the secret's value).
  The command's output comes back with any secret value replaced by `[secret:NAME]`, also when the command printed
  it in hex, base64 or URL-encoded;
- **write a secret file**: writes a file from a template with the secrets filled in (a `.npmrc` or `.env`, say),
  readable only by you. The agent gets back where it wrote it and how big it is, not its content.

Running a command or writing a file this way happens in PDT, outside the agent's own sandbox, so PDT asks you first:
the agent's permission prompt, or an **Allow** / **Deny** item in your Inbox for agents that don't ask themselves. It
doesn't ask a session you started with permissions bypassed. Either way, the command must use a secret, and it runs
and writes only in the session's own folder: never in `.git`, and never through a link to somewhere else.

Agents reading outside input (triaging a new issue, or working on a ticket from outside you haven't let in yet, or on one of its parts) can't
use secrets at all. See [Outside contributions](../automation/outside-contributions.md).

## How workflows use them

In a workflow step, write `{{secret.NAME}}` where the value goes (a header, a URL, a request body). PDT fills it in
only as the step runs; the step's record keeps the reference, not the value. Only references written in the step
itself are filled in: one that arrives in data (an issue's text, say) is passed on as written. Agent steps can't take
secrets this way; the agent uses its tools instead. Nor can steps that keep what they're given in PDT: **Remember**
(the workflow's state) and the ticket steps. See [Workflows](../automation/workflows.md#steps).

An HTTP request that may send a key (a connection's secret, any header, or a secret or any other `{{…}}` reference,
such as an earlier step's output, written anywhere in the step: its URL, query or body) follows a redirect only on the
same address. Only a step written entirely as plain text follows a redirect elsewhere. A redirect to another one fails the step instead, so
the key never goes to a host you didn't name. The same goes for an MCP tool step, whose arguments can carry secrets:
a remote MCP server is followed only on its own address. Requests never send a `Referer` header, so a redirect that
is followed doesn't pass on the address you called.

No request follows a redirect from another host to an address on your computer or its private network (`localhost`,
`127.0.0.1`, `192.168.…` and the like), where it could reach PDT itself or another local service; the redirect is the
step's answer instead. A step that calls such an address directly still works.

## What's kept out

PDT replaces every secret's value with `[secret:NAME]` everywhere it stores or shows text: conversations, ticket
comments, workflow runs, the Inbox, notifications, its own logs, and bug reports' log excerpts. It looks for the value
as it is and in hex, base64 and URL-encoded form. The keys PDT keeps for itself are replaced the same way: a
connection's secret, a plugin's sign-in, your forge logins and the update token. A value you replace or delete stays
replaced until PDT restarts, since it can still be in a file or an agent's transcript.

## What secrets don't protect against

Secrets keep values out of the chat, PDT's records and its logs. They don't stop an agent that sets out to get one:

- **A command can do anything with the value.** One that splits, reverses or re-encodes it some other way prints it
  past the replacement, and one that sends it to a website sends it. You allow each **run with secrets** call (unless
  the session runs with permissions bypassed): read the command before you allow it.
- **A secret file is readable.** The agent can open a file **write a secret file** made with its own tools.
- **Your MCP servers' secrets are in each session's launch settings**: a file in PDT's data folder only you can read,
  for Claude Code; the environment of Codex in a terminal (kept out of the commands Codex runs). An agent that reads
  that file sees them.
- **PDT can't clean what it doesn't hold**: the agent's own transcript files, a terminal session's scrollback, and
  what a command does with the value once it has it. A shell's last output is also kept in PDT's data folder, readable
  only by you, so it can be shown again after PDT restarts; it is deleted with the session.

Agents are told never to print a secret; still, give an agent only the secrets its work needs, and limit each secret
to the projects and agents that use it.

## Who used a secret

Each secret shows when it was last used and by whom. **Uses** lists every use: which session or workflow, and how
(which tool or step), and the instance it was sent to for an agent on a remote instance.

## Agents on another instance

Agents working on your project on a remote instance use your secrets too: PDT sends a value for one command or file
at a time, and the other instance never keeps it. A secret that instance keeps for the project itself is used instead
of yours of the same name, and never leaves it; **On remote instances** lists those by name. See
[Secrets on a remote instance](remote-projects.md#secrets-on-a-remote-instance).

## Where values are kept

- **macOS**: the login keychain.
- **Windows**: Credential Manager.
- **Linux**: the Secret Service (GNOME Keyring or KWallet) when there is one. On a machine without one (a server with
  no desktop session, usually), PDT keeps values in a file in its data folder that only you can read. The top of
  **Settings › Secrets** says which, with the file's path. PDT keeps to the one it chose the first time.

PDT's GitHub login and its update token are kept the same way. None of them is in PDT's database, so a copy of its
data folder holds no secrets (except the Linux file above).

When PDT keeps values in memory only (no keychain is available), **Settings › Secrets** warns that they're lost when
PDT stops.

What else on your machine can read them:

- **macOS** asks before another app reads a keychain item PDT stored.
- **Windows** doesn't ask: any program running as you can read Credential Manager entries.
- **Linux**: any program running as you can read the Secret Service once it's unlocked, and the file in the data
  folder.

Agents run as you, so on Windows and Linux an agent's own shell could read them too. Keep agents in their sandbox
(don't bypass permissions) on machines that hold secrets you care about.

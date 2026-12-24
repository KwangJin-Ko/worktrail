# worktrail

**English** | [한국어](README.ko.md)

A self-hosted notes and work-tracking tool for one person. Run one program on your own server (a PC, a home
server, a VPS) and use it from a browser. Work done with Claude Code is added to the work journal by itself,
and Claude Code can read the documents and the journal and edit documents.

- **Journal**: one page per day. Each Claude Code session becomes an entry automatically.
- **Documents**: a tree of Markdown documents with a live editor, document numbers, `[[wiki links]]`, file attachments, folding, revisions and a trash.
- **Board**: a kanban of documents, journal entries and tasks by state (planning, to do, doing, operating, done, cancelled).
- **Timetable / Gantt**: time blocks, the schedule of what is on the board, dependencies.
- **Search**: substring search that works for Korean (titles, text, tags, file paths, commit subjects).
- **Windows app**: a small window onto the server that fetches its own updates from it.

There is one account. The data is one SQLite file plus a folder of attachments. Nothing depends on an outside service.

> The interface comes in Korean and English (switch at the bottom of the side bar). Text the server writes into the journal, the command-line messages and the plugin's skills are in Korean.

![Gantt](docs/screenshots/sample-gantt-aligned.png)

## Contents

1. [Install the server](#1-install-the-server)
2. [Choose the address: IP or domain](#2-choose-the-address-ip-or-domain)
3. [Register the Claude Code plugin](#3-register-the-claude-code-plugin)
4. [Using the plugin](#4-using-the-plugin)
5. [Windows app](#5-windows-app)
6. [Backup and maintenance commands](#6-backup-and-maintenance-commands)
7. [Development](#7-development)

## 1. Install the server

You need Linux, Rust (cargo) with a C compiler, and Node.js (npm). Running the server on macOS or Windows has not been tried.

```bash
git clone https://github.com/KwangJin-Ko/worktrail.git
cd worktrail
(cd web && npm ci && npm run build)         # web UI: web/dist
cargo build --release -p workspace-server   # server: target/release/worktrail
```

The server binary embeds `web/dist` at build time. After rebuilding the UI, rebuild the server too
(or point `WORKTRAIL_WEB_DIR=web/dist` at the folder).

Set a password and start the server. Always give the data folder as the same absolute path.

```bash
export WORKTRAIL_DATA_DIR=/srv/worktrail
target/release/worktrail set-password              # account name: admin, at least 8 characters
target/release/worktrail serve                     # listens on 0.0.0.0:8787
```

| Variable | Default | Meaning |
| --- | --- | --- |
| `WORKTRAIL_BIND` | `0.0.0.0:8787` | address to listen on |
| `WORKTRAIL_DATA_DIR` | `./data` | data folder (`workspace.db`, `files/`, `app/`) |
| `WORKTRAIL_TZ` | `Asia/Seoul` | time zone that decides the journal day |
| `WORKTRAIL_DAY_BOUNDARY_HOUR` | `4` | hour at which a day starts; work before it belongs to the day before |
| `WORKTRAIL_COOKIE_SECURE` | `false` | set to `true` when served over HTTPS |
| `WORKTRAIL_WEB_DIR` | none | serve the UI from this folder instead of the embedded one |
| `WORKTRAIL_BACKUP_DIR` | `backups/` in the data folder | where backups go; name another disk to survive a disk failure |
| `WORKTRAIL_BACKUP_KEEP` | `14` | daily backups to keep; `0` turns them off |
| `WORKTRAIL_MAX_UPLOAD_MB` | `2048` | largest attachment |
| `WORKTRAIL_SOFFICE` | none | LibreOffice binary for office document previews (not needed when it is on the PATH) |

To keep it running on your own Linux PC, run `scripts/install-service.sh`: it starts with the PC and is restarted if it stops (no sudo needed).

A systemd unit for a server account:

```ini
# /etc/systemd/system/worktrail.service
[Unit]
Description=worktrail
After=network.target

[Service]
User=workspace
Environment=WORKTRAIL_DATA_DIR=/srv/worktrail
Environment=WORKTRAIL_BIND=127.0.0.1:8787
Environment=WORKTRAIL_COOKIE_SECURE=true
ExecStart=/usr/local/bin/worktrail serve
Restart=on-failure

[Install]
WantedBy=multi-user.target
```

To see what the screens look like first, load the sample data: `worktrail seed-demo` (`clear-demo` removes it).

## 2. Choose the address: IP or domain

The browser, the plugin and the Windows app all use **one server address**, written without a trailing `/`.

### By IP address (inside one network)

Start the server with its defaults (`0.0.0.0:8787`) and open the server's IP.

```
http://192.0.2.10:8787
```

- This is plain HTTP. Use it only inside a network you trust, and do not expose the port to the internet as it is.
- If the page does not open, check whether a firewall on the server blocks port 8787.

### By domain (HTTPS)

Let the server listen on `127.0.0.1` only and put a reverse proxy that terminates HTTPS in front of it.

```bash
WORKTRAIL_BIND=127.0.0.1:8787 WORKTRAIL_COOKIE_SECURE=true worktrail serve
```

Caddy (gets the certificate by itself):

```
workspace.example.com {
    reverse_proxy 127.0.0.1:8787
}
```

nginx:

```nginx
server {
    listen 443 ssl;
    server_name workspace.example.com;
    # ssl_certificate, ssl_certificate_key ...
    client_max_body_size 2g;            # attachment size
    location / {
        proxy_pass http://127.0.0.1:8787;
        proxy_set_header Host $host;    # the server compares a request's origin with it
        proxy_request_buffering off;
    }
}
```

The address is then `https://workspace.example.com`.

- The proxy must pass the `Host` header on unchanged (Caddy does by default; nginx with the line above).
- When the server is reachable from the internet, use a long password and make one token per PC.

## 3. Register the Claude Code plugin

The plugin `worktrail-journal` sends a record to the server with `curl` whenever Claude Code runs a hook.
Nothing else has to be installed on the PC you work on. Details (in Korean): [plugin/README.md](plugin/README.md).

**First make a token on the server.** It is printed once, so copy it right away. Make one per PC.

```bash
worktrail token new --name my-laptop
```

### Way A: add this repository as a marketplace (Claude Code in a terminal)

Inside Claude Code:

```
/plugin marketplace add KwangJin-Ko/worktrail
/plugin install worktrail-journal@worktrail
```

The install asks for two values.

- **Server address**: the address from section 2, e.g. `https://workspace.example.com` or `http://192.0.2.10:8787`
- **API token**: the `wt_...` value made above

From a shell:

```bash
claude plugin marketplace add KwangJin-Ko/worktrail
claude plugin install worktrail-journal@worktrail --config server_url=https://workspace.example.com
read -rs WORKTRAIL_TOKEN && printf '{"server_token":"%s"}' "$WORKTRAIL_TOKEN" | claude plugin configure worktrail-journal@worktrail --values-stdin; unset WORKTRAIL_TOKEN
```

### Way B: upload a zip to the Claude app

```bash
scripts/package-app-plugin.sh        # dist/worktrail-journal.zip
```

Upload the zip at **Customize > Plugins > Upload plugin** in the Claude app, then enter the server address and the token in the plugin's settings.

### On a computer you open over SSH (without the plugin)

A session that the Claude app opens on another computer over SSH runs on that computer. The server address and token
entered in the plugin's settings are kept on the computer the app is installed on and are not passed to SSH, WSL or
cloud sessions. In such a session the plugin's `journal` connection therefore reaches the server without a token and is
shown as "needs login" (this server has no login; that button is of no use), and nothing is recorded by itself.

Run this once on that computer and it does the same job without the plugin. Make one token for each computer.

```bash
curl -fsSL https://raw.githubusercontent.com/KwangJin-Ko/worktrail/main/scripts/setup-remote.sh | bash -s -- http://192.0.2.10:8787
```

It asks for the token (what you type is not shown). The script checks the server and the token first, then adds the
worktrail tools (MCP server `worktrail`: writing the journal, reading documents and the journal, editing documents) and the recording hooks to that computer's Claude Code settings. The files it
changes are `~/.claude.json` and `~/.claude/settings.json`; each is copied to `<name>.before-worktrail` first. Sessions
opened afterwards pick it up.

- Where there is no terminal to type on, give the token with `--token-file FILE` or the `WORKTRAIL_TOKEN` variable.
- `--no-hooks`: only the tools, nothing recorded by itself.
- `--remove`: takes everything it set up away again.
- Do not run it on a computer where the plugin itself works (the app or Claude Code in a terminal used on that
  computer directly): the same work would be recorded twice.

### After registering

**Open a new session.** Hooks are read when a session starts, so sessions that were already open are not recorded.
Send any message in the new session and check that an entry appeared in today's journal.

Connection check: on the PC you work on, a first line with `405` means the server was reached.

```bash
curl -I https://workspace.example.com/mcp
```

## 4. Using the plugin

The skills answer to Korean phrases and to their slash commands.

| To do this | Do this |
| --- | --- |
| Record work | Nothing. Prompts, paths of edited files, commands, test results and commits are collected by themselves |
| Write up this session in the journal | Say "진행 내용 정리해서 적어줘" ("write up the progress"), or `/worktrail-journal:wrap` |
| Add a note to today's journal | `/worktrail-journal:note the note` |
| Pause / resume recording for this session | `/worktrail-journal:pause`, `/worktrail-journal:pause resume` |
| Bring in sessions from before the plugin | Say "이전 세션 가져와줘" ("import earlier sessions"), or `/worktrail-journal:import` |
| Read documents, the journal, tasks | Ask: "find the deployment document in worktrail and read it", "read yesterday's journal and let's go on", "show the tasks in progress" |
| Edit a document | Ask: "add a row for 12/21 to the table in the schedule document in worktrail", "append this to the retrospective document", "make a new document from these design notes" |

- The server keeps only the start of each prompt, file paths, commands with exit codes, a test summary and commit subjects, and drops the rest.
  Strings that look like secrets are masked before anything is stored.
- The narrative (summary / what was done / choices and reasons / tests / what is left) is written only when asked for.
- Reading and editing go through tools of the server (search, the document tree, reading a document, the journal by date,
  the task list, replacing part of a document, appending / rewriting / renaming, a new document). The plugin does not
  have to be installed again: after the server runs the new version, sessions **opened from then on** have the tools.
  Claude Code asks for permission the first time a tool is used.
- Claude can change **documents only** (journal entries and tasks are read, nothing is deleted). When it gives a
  document a new title, the `[[links]]` to it in other documents, journal entries and tasks follow, as they do when you
  rename it yourself. Each change is kept in the document's **history** as "Edited by Claude" and can be undone there,
  and a document open in the browser shows the new text within seconds. When Claude changes a document you are typing
  in, you get a conflict notice: neither side is written over silently.
- To **rewrite a whole document** Claude has to have read it from the first line to the last, and the rewrite is refused
  when the document changed in between. A document to change is named by its id, its number or its exact title, so
  text does not land in another document with a similar name.
- Claude Code on a computer that has a token can read every document and journal entry kept in worktrail. Keep no token
  on a computer that should not (`token remove`).
- Every project is recorded by default. Turn a project off on the server:

```bash
worktrail capture list
worktrail capture set project-name off
worktrail capture policy approved_only     # a project seen for the first time is not recorded until turned on
```

- The PC you work on must be able to reach the server address. Claude Code sessions that run in the cloud are recorded only when the server is reachable from the internet.
- What happens while the server cannot be reached is dropped; importing that session later fills most of it in.
  To keep records on the PC and send them later, use [plugin-native/](plugin-native/README.md).

## 5. Windows app

A window (WebView2) that shows the server's pages. Screens and features come from the server, so a change of the
server shows up in the app at once. A new version of the app itself is fetched from the server, checked against
a signature, and swapped in by the app. Details: [docs/windows-app.md](docs/windows-app.md).

```bash
scripts/build-windows-app.sh --publish "what changed"   # cross-builds on Linux, then puts it into <data dir>/app
```

- Once published it can be downloaded from `<server address>/app/worktrail-app.exe`, and a browser on Windows shows an "앱 받기" (get the app) button at the bottom right.
- The first start asks for the server address. Building with `WORKTRAIL_APP_SERVER` set makes that address the default.
- `F11` switches full screen on and off.

### On an iPhone's home screen

Open the server's address in Safari on the iPhone and choose **Share → Add to Home Screen**: it gets its own icon and opens
without the address bar. It does not share Safari's login, so log in once there. Server updates need no reinstall.

## 6. Backup and maintenance commands

- All data is inside `WORKTRAIL_DATA_DIR`: `workspace.db` (documents and records), `files/` (attachments), `app/` (Windows app), `app-signing.key` (key that signs app updates).
- **Daily backup**: the server writes one a day to `backups/<date>/` (`workspace.db`, `files/`, `app-signing.key`) and keeps the last 14. They are on the same disk: to survive a disk failure, name another one with `WORKTRAIL_BACKUP_DIR` or copy this folder elsewhere. One right now: `worktrail backup`.
- **Whole-folder backup**: stop the server and copy the whole data folder. Do it before replacing the binary, too (schema changes are applied at start).
- **Restore**: stop the server, delete `workspace.db-wal` and `workspace.db-shm` in the data folder, put the contents of the backup back in place, start again.
- Without `app-signing.key` installed apps refuse later updates (the app has to be downloaded once more).

| Command | What it does |
| --- | --- |
| `serve` | run the server |
| `backup` | make one backup now (the server may be running) |
| `set-password [--username name]` | set the password (ends every login) |
| `token new --name name` | make an API token |
| `token list`, `token remove --id N` | list the tokens, remove one |
| `capture list / set / policy` | which projects are recorded |
| `seed-demo`, `clear-demo` | load and remove sample data |
| `reindex` | rebuild the search index and the journal (your own text is left alone) |
| `refold` | rebuild journal entries from the stored session records |
| `app key / status / publish` | hand out the Windows app |

## 7. Development

```
crates/core/        shared by the server and the other programs (event model, session folding, secret masking, app release signing)
crates/server/      the server (binary worktrail): HTTP API, SQLite, maintenance commands
crates/hook/        collector program of the optional native plugin
crates/desktop/     Windows app (binary worktrail-app)
web/                web UI (Svelte 5 + Vite)
plugin/             Claude Code plugin: curl hooks, the server's /mcp, skills wrap / note / pause / import
plugin-native/      optional plugin that uses the collector program
scripts/            building, packaging, session import
docs/api-v1.md      server API
```

```bash
cargo test --workspace
(cd web && npm run check && npm test)
```

`npm run check:sync` (in `web/`) checks in a browser that an open document follows Claude's edits without losing
what is typed. It writes test documents: run it only against a scratch server (`worktrail serve` on a throwaway data
directory); the settings it needs are at the top of `web/scripts/doc-sync-check.mjs`.

## Not verified

- Building and running the server on macOS or Windows.
- The upload screen of the Claude app and how it asks for the settings; installing through the GitHub marketplace route (installing from a local folder was tried).
- `curl` hooks on Windows and macOS, and folder paths with Korean letters or spaces.
- The full list is in [plugin/README.md](plugin/README.md).

## License

MIT

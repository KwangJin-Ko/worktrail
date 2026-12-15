#!/usr/bin/env bash
# Connects the Claude Code of THIS computer to a worktrail server, without the plugin.
#
# For a computer that Claude Code sessions run on but the plugin's settings do not reach:
# a machine you open over SSH from the Claude desktop app, a WSL distribution, a server.
# (The plugin's server address and token are kept on the computer the app runs on and are
# not passed to SSH, WSL or cloud sessions.) Where the plugin itself works, use the plugin
# and do not run this as well: the work would be recorded twice.
#
# What it sets up, for the user who runs it:
#   ~/.config/worktrail/remote.env   server address and token (mode 600)
#   ~/.config/worktrail/hook.sh      sends a hook's input to the server with curl
#   ~/.claude.json                   MCP server "worktrail" (writing the journal, reading the
#                                    workspace, editing documents)
#   ~/.claude/settings.json          hooks that record the work (prompts, edits, commands)
# Both files of Claude Code are copied to <name>.before-worktrail first. Sessions opened
# after this pick the settings up; a session that is already open does not.
#
# Usage:
#   setup-remote.sh <server address> [options]
#   curl -fsSL https://raw.githubusercontent.com/KwangJin-Ko/worktrail/main/scripts/setup-remote.sh | bash -s -- <server address>
#
# The token (made on the server with `worktrail token new --name <this computer>`) is read
# from --token-file, else from the WORKTRAIL_TOKEN variable, else asked for on the terminal.
#
# Options:
#   --token-file FILE   read the token from FILE (its first line)
#   --no-hooks          only the MCP server: nothing is recorded by itself
#   --remove            take everything this script set up away again
set -euo pipefail

URL=""
TOKEN_FILE=""
HOOKS=1
REMOVE=0
while [ $# -gt 0 ]; do
  case "$1" in
    --token-file) TOKEN_FILE="${2:?--token-file 뒤에 파일 이름이 필요합니다}"; shift ;;
    --no-hooks) HOOKS=0 ;;
    --remove) REMOVE=1 ;;
    -h|--help) sed -n '2,/^[^#]/{/^#/p}' "${BASH_SOURCE[0]:-$0}" 2>/dev/null || true; exit 0 ;;
    -*) echo "알 수 없는 옵션: $1" >&2; exit 2 ;;
    *) URL="${1%/}" ;;
  esac
  shift
done

DIR="$HOME/.config/worktrail"
HOOK="$DIR/hook.sh"
command -v python3 >/dev/null 2>&1 || { echo "python3 이 필요합니다 (설정 파일을 고치는 데 씁니다)." >&2; exit 1; }

# Edits the two settings files of Claude Code. Arguments: add|remove, hooks 1|0, address, hook path.
# The token comes in the WORKTRAIL_TOKEN variable so that it is not on a command line.
edit_settings() {
  python3 - "$@" <<'PY'
import json, os, shutil, sys, tempfile

mode, hooks_on, url, hook = sys.argv[1], sys.argv[2] == "1", sys.argv[3], sys.argv[4]
token = os.environ.get("WORKTRAIL_TOKEN", "")
home = os.path.expanduser("~")

def load(path):
    if not os.path.exists(path):
        return {}
    with open(path, encoding="utf-8") as f:
        text = f.read()
    return json.loads(text) if text.strip() else {}

def save(path, data):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    if os.path.exists(path):
        backup = path + ".before-worktrail"
        if not os.path.exists(backup):
            shutil.copy2(path, backup)
            os.chmod(backup, 0o600)
    fd, tmp = tempfile.mkstemp(dir=os.path.dirname(path))
    with os.fdopen(fd, "w", encoding="utf-8") as f:
        json.dump(data, f, indent=2, ensure_ascii=False)
        f.write("\n")
    os.chmod(tmp, 0o600)
    os.replace(tmp, path)

# 1. The MCP server.
path = os.path.join(home, ".claude.json")
data = load(path)
servers = data.get("mcpServers") or {}
had = "worktrail" in servers
servers.pop("worktrail", None)
if mode == "add":
    servers["worktrail"] = {"type": "http", "url": url + "/mcp", "headers": {"Authorization": "Bearer " + token}}
if mode == "add" or had:
    if servers:
        data["mcpServers"] = servers
    else:
        data.pop("mcpServers", None)
    save(path, data)

# 2. The hooks. The ones of this script are known by the path of hook.sh in their command.
EVENTS = [
    # event, matcher, connect timeout, whole timeout, timeout of the hook, in the background
    ("SessionStart", None, 2, 4, 6, False),
    ("UserPromptSubmit", None, 2, 10, 15, True),
    # The app's summary tools title the journal days (plugin hooks.json uses the same matcher).
    ("PostToolUse", "Edit|Write|NotebookEdit|MultiEdit|Bash|PowerShell|mcp__.*ccd_turn__update_plan|mcp__.*ccd_turn__wrap_up|mcp__.*ccd_session__mark_chapter", 2, 10, 15, True),
    ("PostToolUseFailure", "Bash|PowerShell", 2, 10, 15, True),
    ("PreCompact", None, 2, 10, 15, True),
    ("Stop", None, 1, 3, 5, False),
    ("SessionEnd", None, 1, 1.4, 2, False),
]
path = os.path.join(home, ".claude", "settings.json")
data = load(path)
hooks = data.get("hooks") or {}
changed = False
for event in list(hooks):
    kept = []
    for group in hooks[event]:
        own = [h for h in group.get("hooks", []) if ".config/worktrail/hook.sh" in str(h.get("command", ""))]
        if own:
            changed = True
            rest = [h for h in group.get("hooks", []) if h not in own]
            if rest:
                kept.append({**group, "hooks": rest})
        else:
            kept.append(group)
    if kept:
        hooks[event] = kept
    else:
        del hooks[event]
if mode == "add" and hooks_on:
    for event, matcher, connect, whole, timeout, background in EVENTS:
        entry = {"type": "command", "command": f'"{hook}" {connect} {whole}', "timeout": timeout}
        if background:
            entry["async"] = True
        group = {"hooks": [entry]}
        if matcher:
            group["matcher"] = matcher
        hooks.setdefault(event, []).append(group)
    changed = True
if changed:
    if hooks:
        data["hooks"] = hooks
    else:
        data.pop("hooks", None)
    save(path, data)
PY
}

if [ "$REMOVE" = 1 ]; then
  WORKTRAIL_TOKEN="" edit_settings remove 0 "" "$HOOK"
  rm -f "$DIR/remote.env" "$HOOK"
  rmdir "$DIR" 2>/dev/null || true
  echo "worktrail 연결과 훅을 지웠습니다. 새로 여는 세션부터 적용됩니다."
  exit 0
fi

[ -n "$URL" ] || { echo "서버 주소가 필요합니다. 예: setup-remote.sh http://192.0.2.10:8787" >&2; exit 2; }
case "$URL" in
  http://*|https://*) ;;
  *) echo "서버 주소는 http:// 또는 https:// 로 시작해야 합니다: $URL" >&2; exit 2 ;;
esac
case "$URL" in
  *[!A-Za-z0-9._:/\[\]-]*) echo "서버 주소에 쓸 수 없는 글자가 있습니다: $URL" >&2; exit 2 ;;
esac
command -v curl >/dev/null 2>&1 || { echo "curl 이 필요합니다." >&2; exit 1; }

TOKEN="${WORKTRAIL_TOKEN:-}"
if [ -n "$TOKEN_FILE" ]; then
  TOKEN="$(head -n 1 "$TOKEN_FILE" | tr -d '[:space:]')"
elif [ -z "$TOKEN" ]; then
  # The script itself may come in on standard input (curl | bash): ask on the terminal.
  if [ -r /dev/tty ] && [ -w /dev/tty ]; then
    printf 'API 토큰 (입력해도 보이지 않습니다): ' > /dev/tty
    IFS= read -rs TOKEN < /dev/tty || true
    printf '\n' > /dev/tty
    TOKEN="$(printf '%s' "$TOKEN" | tr -d '[:space:]')"
  fi
fi
[ -n "$TOKEN" ] || { echo "토큰이 없습니다. --token-file 이나 WORKTRAIL_TOKEN 으로 주세요." >&2; exit 2; }
case "$TOKEN" in
  *[!A-Za-z0-9_-]*) echo "토큰에 쓸 수 없는 글자가 있습니다. 한 줄 전체를 그대로 넣었는지 확인하세요." >&2; exit 2 ;;
esac

# Ask the server for its tools with this token before anything is written.
CODE="$(curl --silent --output /dev/null --write-out '%{http_code}' --noproxy '*' --connect-timeout 5 --max-time 10 \
  --header 'Content-Type: application/json' --data '{}' "$URL/mcp" || true)"
case "$CODE" in
  000|"") echo "서버에 닿지 않습니다: $URL (주소, 방화벽, VPN 을 확인하세요)" >&2; exit 1 ;;
esac
TOOLS="$(curl --silent --noproxy '*' --connect-timeout 5 --max-time 10 \
  --header "Authorization: Bearer $TOKEN" --header 'Content-Type: application/json' \
  --header 'Accept: application/json, text/event-stream' \
  --data '{"jsonrpc":"2.0","id":1,"method":"tools/list"}' "$URL/mcp" || true)"
case "$TOOLS" in
  *journal_note*) ;;
  *) echo "서버는 닿지만 이 토큰을 받아 주지 않습니다. 토큰을 다시 확인하세요." >&2; exit 1 ;;
esac

umask 077
mkdir -p "$DIR"
printf "WORKTRAIL_URL='%s'\nWORKTRAIL_TOKEN='%s'\n" "$URL" "$TOKEN" > "$DIR/remote.env"
cat > "$HOOK" <<'SH'
#!/bin/sh
# worktrail: sends the input of a Claude Code hook to the server as it is. What is recorded
# is decided by the server. Written by scripts/setup-remote.sh; arguments: connect timeout,
# whole timeout (seconds).
. "$HOME/.config/worktrail/remote.env" 2>/dev/null || exit 0
curl --silent --show-error --fail --noproxy '*' --connect-timeout "${1:-2}" --max-time "${2:-10}" \
  --header 'Content-Type: application/json' \
  --header "Authorization: Bearer $WORKTRAIL_TOKEN" \
  --header "X-Worktrail-Project-Dir: ${CLAUDE_PROJECT_DIR:-$PWD}" \
  --data-binary @- "$WORKTRAIL_URL/api/v1/ingest/claude-code/hook"
# A server that is away must not get in the way of the session.
exit 0
SH
chmod 700 "$HOOK"

WORKTRAIL_TOKEN="$TOKEN" edit_settings add "$HOOKS" "$URL" "$HOOK"

echo "worktrail 서버에 연결했습니다: $URL"
echo "  - 도구(업무일지 기록, 문서·일지 읽기, 문서 수정): MCP 서버 'worktrail' (~/.claude.json)"
if [ "$HOOKS" = 1 ]; then
  echo "  - 자동 기록: 훅 (~/.claude/settings.json)"
else
  echo "  - 자동 기록: 넣지 않음 (--no-hooks)"
fi
echo "새로 여는 세션부터 적용됩니다. 지우려면: setup-remote.sh --remove"

#!/usr/bin/env bash
# Import past Claude Code sessions into worktrail (the journal lands on the days the
# work really happened). Uploads the session transcripts Claude Code keeps on this machine
# to POST /api/v1/ingest/claude-code/transcript. Safe to run again: the server stores each
# event once.
#
# Usage:
#   WORKTRAIL_TOKEN=wt_... scripts/import-sessions.sh --server http://192.0.2.10:8787 --all
#   WORKTRAIL_TOKEN=wt_... scripts/import-sessions.sh --server http://192.0.2.10:8787 --project ~/work/shop-api
#   printf '%s\n' "$TOKEN" | scripts/import-sessions.sh --server URL --token-stdin --all
#
# The token is read from the WORKTRAIL_TOKEN environment variable, or from the first line of
# standard input with --token-stdin. It is never taken from the command line.
#
# Options:
#   --server URL        server address (required)
#   --all               every project under the Claude Code config folder
#   --project DIR       one project: its working folder (for example ~/work/shop-api), or
#                       the transcript folder itself (<config>/projects/<name>)
#   --with-subagents    also upload subagent transcripts (adds the files they edited)
#   --force             import even when the project is switched off on the server
#   --dry-run           report what would be imported, store nothing
#   --config-dir DIR    Claude Code config folder (default: $CLAUDE_CONFIG_DIR or ~/.claude)
#   --token-stdin       read the token from standard input
#
# Needs: bash, curl. gzip is used when present (smaller upload).
set -u

SERVER=""; ALL=0; PROJECT=""; SUBAGENTS=0; FORCE=0; DRY=0; TOKEN_STDIN=0; CONFIG_DIR=""
while [ $# -gt 0 ]; do
  case "$1" in
    --server) SERVER="${2:?--server 뒤에 주소가 필요합니다}"; shift ;;
    --all) ALL=1 ;;
    --project) PROJECT="${2:?--project 뒤에 폴더가 필요합니다}"; shift ;;
    --with-subagents) SUBAGENTS=1 ;;
    --force) FORCE=1 ;;
    --dry-run) DRY=1 ;;
    --config-dir) CONFIG_DIR="${2:?--config-dir 뒤에 폴더가 필요합니다}"; shift ;;
    --token-stdin) TOKEN_STDIN=1 ;;
    -h|--help) sed -n '2,27p' "${BASH_SOURCE[0]}"; exit 0 ;;
    --token|--token=*) echo "토큰은 명령줄에 쓰지 않습니다. WORKTRAIL_TOKEN 환경 변수나 --token-stdin 을 쓰세요." >&2; exit 2 ;;
    *) echo "알 수 없는 옵션: $1" >&2; exit 2 ;;
  esac
  shift
done

[ -n "$SERVER" ] || { echo "--server 가 필요합니다. (--help 참고)" >&2; exit 2; }
if [ "$ALL" -eq 1 ] && [ -n "$PROJECT" ]; then echo "--all 과 --project 는 함께 쓸 수 없습니다." >&2; exit 2; fi
if [ "$ALL" -eq 0 ] && [ -z "$PROJECT" ]; then echo "--all 또는 --project DIR 중 하나가 필요합니다." >&2; exit 2; fi
command -v curl >/dev/null 2>&1 || { echo "curl 을 찾을 수 없습니다." >&2; exit 1; }

TOKEN="${WORKTRAIL_TOKEN:-}"
if [ "$TOKEN_STDIN" -eq 1 ]; then IFS= read -r TOKEN || true; fi
TOKEN="$(printf '%s' "$TOKEN" | tr -d '\r\n')"
[ -n "$TOKEN" ] || { echo "토큰이 없습니다. WORKTRAIL_TOKEN 환경 변수에 넣거나 --token-stdin 으로 넘기세요." >&2; exit 2; }
case "$TOKEN" in *'"'*|*'\'*) echo "토큰에 쓸 수 없는 문자가 있습니다." >&2; exit 2 ;; esac

SERVER="${SERVER%/}"
CONFIG_DIR="${CONFIG_DIR:-${CLAUDE_CONFIG_DIR:-$HOME/.claude}}"
PROJECTS="$CONFIG_DIR/projects"
[ -d "$PROJECTS" ] || { echo "Claude Code 세션 기록 폴더가 없습니다: $PROJECTS" >&2; exit 1; }

# The token goes to curl in a private config file, not on its command line (where other
# users of the machine could see it in the process list).
umask 077
CURL_CFG="$(mktemp "${TMPDIR:-/tmp}/worktrail-import.XXXXXX")" || exit 1
trap 'rm -f "$CURL_CFG"' EXIT
printf 'header = "Authorization: Bearer %s"\n' "$TOKEN" > "$CURL_CFG"

QUERY="format=text"
[ "$FORCE" -eq 1 ] && QUERY="$QUERY&force=1"
[ "$DRY" -eq 1 ] && QUERY="$QUERY&dry_run=1"
URL="$SERVER/api/v1/ingest/claude-code/transcript?$QUERY"
HAVE_GZIP=0; command -v gzip >/dev/null 2>&1 && HAVE_GZIP=1

FILES=0; IMPORTED=0; UNCHANGED=0; SKIPPED=0; FAILED=0

upload() {
  local file="$1" out code body
  [ -s "$file" ] || return 0
  FILES=$((FILES + 1))
  if [ "$HAVE_GZIP" -eq 1 ]; then
    out="$(gzip -c "$file" 2>/dev/null | curl --silent --show-error --noproxy '*' --connect-timeout 5 --max-time 600 \
      --config "$CURL_CFG" --header 'Content-Type: application/x-ndjson' --data-binary @- \
      --write-out '\n%{http_code}' "$URL" 2>&1)"
  else
    out="$(curl --silent --show-error --noproxy '*' --connect-timeout 5 --max-time 600 \
      --config "$CURL_CFG" --header 'Content-Type: application/x-ndjson' --data-binary @"$file" \
      --write-out '\n%{http_code}' "$URL" 2>&1)"
  fi
  code="${out##*$'\n'}"
  body="${out%$'\n'*}"
  if [ "$code" != "200" ]; then
    FAILED=$((FAILED + 1))
    printf '실패 (HTTP %s)  %s\n    %s\n' "$code" "$file" "$(printf '%s' "$body" | head -n 2 | tr '\n' ' ')"
    return 0
  fi
  local rows=0 sid state new dup live first last days project
  while IFS=$'\t' read -r sid state new dup live first last days project; do
    case "$sid" in ''|'#'*) continue ;; esac
    rows=$((rows + 1))
    case "$state" in
      imported) IMPORTED=$((IMPORTED + 1)) ;;
      unchanged) UNCHANGED=$((UNCHANGED + 1)) ;;
      *) SKIPPED=$((SKIPPED + 1)) ;;
    esac
    printf '%-14s 새 이벤트 %-5s 중복 %-5s 날짜 %-23s %s  (%s)\n' "$state" "$new" "$((dup + live))" "$days" "$project" "$sid"
  done <<< "$body"
  [ "$rows" -gt 0 ] || { SKIPPED=$((SKIPPED + 1)); printf '%-14s %s\n' "기록 없음" "$file"; }
}

import_folder() {
  local folder="$1" f
  for f in "$folder"/*.jsonl; do
    [ -f "$f" ] && upload "$f"
  done
  if [ "$SUBAGENTS" -eq 1 ]; then
    while IFS= read -r f; do
      [ -n "$f" ] && upload "$f"
    done < <(find "$folder" -mindepth 2 -type f -name 'agent-*.jsonl' -path '*/subagents/*' 2>/dev/null | sort)
  fi
}

# The transcript folder of a project: Claude Code names it after the working folder with
# every character that is not a letter or digit replaced by "-".
resolve_project() {
  local dir="$1" abs encoded
  if ls "$dir"/*.jsonl >/dev/null 2>&1; then printf '%s\n' "$dir"; return 0; fi
  abs="$(cd "$dir" 2>/dev/null && pwd -P)" || abs="$dir"
  encoded="$(printf '%s' "$abs" | LC_ALL=C sed 's/[^A-Za-z0-9]/-/g')"
  if [ -d "$PROJECTS/$encoded" ]; then printf '%s\n' "$PROJECTS/$encoded"; return 0; fi
  # Fall back on what the transcripts say about their working folder.
  local folder
  for folder in "$PROJECTS"/*/; do
    if grep -l -m 1 -F "\"cwd\":\"$abs\"" "$folder"*.jsonl >/dev/null 2>&1; then printf '%s\n' "${folder%/}"; return 0; fi
  done
  return 1
}

if [ "$ALL" -eq 1 ]; then
  for folder in "$PROJECTS"/*/; do
    [ -d "$folder" ] && import_folder "${folder%/}"
  done
else
  FOLDER="$(resolve_project "$PROJECT")" || { echo "이 프로젝트의 세션 기록 폴더를 찾지 못했습니다: $PROJECT (찾은 곳: $PROJECTS)" >&2; exit 1; }
  import_folder "$FOLDER"
fi

echo
[ "$DRY" -eq 1 ] && echo "(--dry-run: 서버에 저장하지 않았습니다)"
echo "파일 $FILES개 · 가져온 세션 $IMPORTED개 · 이미 있던 세션 $UNCHANGED개 · 건너뜀 $SKIPPED개 · 실패 $FAILED개"
[ "$FAILED" -eq 0 ]

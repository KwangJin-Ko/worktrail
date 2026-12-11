#!/usr/bin/env bash
# Package plugin/ (the app plugin: curl hooks, HTTP MCP, skills; no program of its own) into
# zip files under dist/.
#
#   dist/kjko-workspace-journal.zip
#       the plugin alone, for the Claude app (Customize > Plugins > Upload plugin) and for
#       `claude --plugin-dir <zip>`. No top-level bin/ (the app refuses plugins with one).
#   dist/kjko-workspace-journal-marketplace.zip
#       the same plus .claude-plugin/marketplace.json, for the terminal route on a machine
#       without this repository: unzip, then `claude plugin marketplace add <folder>`.
#
# Needs `zip`, or python3 as a fallback. Does not touch your Claude Code configuration.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SRC="$ROOT/plugin"
DIST="$ROOT/dist"
NAME="kjko-workspace-journal"

[ -f "$SRC/.claude-plugin/plugin.json" ] || { echo "플러그인 폴더가 아닙니다: $SRC" >&2; exit 1; }
if [ -e "$SRC/bin" ]; then
  echo "plugin/bin 이 있습니다. 앱 플러그인에는 실행 파일을 넣지 않습니다 (네이티브 플러그인은 plugin-native/)." >&2
  exit 1
fi

STAGE="$(mktemp -d "${TMPDIR:-/tmp}/kjko-plugin.XXXXXX")"
trap 'rm -rf "$STAGE"' EXIT
mkdir -p "$STAGE/plugin" "$DIST"
# Everything except editor and OS leftovers.
(cd "$SRC" && find . -type f ! -name '.DS_Store' ! -name '*.swp' ! -name '*~' ! -name '.gitignore' -print) | while IFS= read -r f; do
  mkdir -p "$STAGE/plugin/$(dirname "$f")"
  cp "$SRC/$f" "$STAGE/plugin/$f"
done

make_zip() { # <output> <folder whose contents go to the archive root>
  local out="$1" dir="$2"
  rm -f "$out"
  if command -v zip >/dev/null 2>&1; then
    (cd "$dir" && zip -q -r -X "$out" .)
  elif command -v python3 >/dev/null 2>&1; then
    python3 - "$out" "$dir" <<'PY'
import os, sys, zipfile
out, root = sys.argv[1], sys.argv[2]
paths = []
for base, dirs, files in os.walk(root):
    dirs.sort()
    for name in sorted(files):
        paths.append(os.path.join(base, name))
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
    for p in paths:
        z.write(p, os.path.relpath(p, root).replace(os.sep, "/"))
PY
  else
    echo "zip 또는 python3 가 필요합니다." >&2
    exit 1
  fi
}

list_zip() {
  if command -v unzip >/dev/null 2>&1; then unzip -Z1 "$1"; else python3 -c 'import sys, zipfile; print("\n".join(zipfile.ZipFile(sys.argv[1]).namelist()))' "$1"; fi
}

make_zip "$DIST/$NAME-marketplace.zip" "$STAGE/plugin"
rm -f "$STAGE/plugin/.claude-plugin/marketplace.json"
make_zip "$DIST/$NAME.zip" "$STAGE/plugin"

# The app refuses a plugin with a top-level bin/ folder; make sure none slipped in, and that
# no secret did.
if list_zip "$DIST/$NAME.zip" | grep -q '^bin/'; then echo "오류: zip 안에 bin/ 이 있습니다." >&2; exit 1; fi
list_zip "$DIST/$NAME.zip" | grep -q '^\.claude-plugin/plugin\.json$' || { echo "오류: zip 에 .claude-plugin/plugin.json 이 없습니다." >&2; exit 1; }
if grep -R -E -q 'kjko_[0-9a-f]{16,}' "$STAGE/plugin"; then echo "오류: 플러그인 파일에 토큰처럼 보이는 값이 있습니다." >&2; exit 1; fi

echo "만들었습니다:"
for z in "$DIST/$NAME.zip" "$DIST/$NAME-marketplace.zip"; do
  printf '  %s (%s bytes)\n' "$z" "$(wc -c < "$z" | tr -d ' ')"
done
echo
echo "$NAME.zip 안의 파일:"
list_zip "$DIST/$NAME.zip" | sed 's/^/  /'
cat <<MSG

다음 단계:
  Claude 앱   : Customize > Plugins > Upload plugin 에서 $DIST/$NAME.zip 을 올리고, 서버 주소와 토큰을 입력한 뒤 새 세션을 엽니다.
  터미널      : plugin/README.md 의 "터미널에서 설치" 를 따릅니다.
MSG

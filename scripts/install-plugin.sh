#!/usr/bin/env bash
# Build the kjko-workspace-hook release binary and copy it into plugin-native/bin/ so the native
# plugin folder is complete and can be loaded by Claude Code.
#
# This is the optional native route (a program on the laptop that keeps events while the
# server is out of reach and reads git itself). The default route needs no program at all:
# see plugin/README.md and scripts/package-app-plugin.sh.
#
# This script does NOT touch your Claude Code configuration. After it finishes, install the
# plugin yourself (see plugin-native/README.md), for example:
#     claude plugin marketplace add /path/to/kjko-workspace/plugin-native
#     claude plugin install kjko-workspace-journal@kjko-workspace-local
#
# Options:
#   --no-https        build without TLS support (smaller binary; plain http:// servers only)
#   --link-bin DIR    also link kjko-workspace-hook into DIR (a folder on your PATH, e.g. ~/.local/bin)
#                     so that `kjko-workspace-hook enable` works in your own terminal
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
FEATURES=()
LINK_DIR=""
while [ $# -gt 0 ]; do
  case "$1" in
    --no-https) FEATURES=(--no-default-features) ;;
    --link-bin) LINK_DIR="${2:?--link-bin 뒤에 폴더가 필요합니다}"; shift ;;
    -h|--help) sed -n '2,19p' "${BASH_SOURCE[0]}"; exit 0 ;;
    *) echo "알 수 없는 옵션: $1" >&2; exit 2 ;;
  esac
  shift
done

# Project-local toolchain (Rust, C compiler) when this checkout provides one.
if [ -f "$ROOT/scripts/dev-env.sh" ]; then
  # shellcheck disable=SC1091
  . "$ROOT/scripts/dev-env.sh"
fi
command -v cargo >/dev/null 2>&1 || { echo "cargo 를 찾을 수 없습니다. Rust 를 먼저 설치하세요." >&2; exit 1; }

cd "$ROOT"
echo "kjko-workspace-hook 릴리스 빌드 중..."
cargo build --release -p workspace-hook "${FEATURES[@]}"

EXE="kjko-workspace-hook"
case "$(uname -s 2>/dev/null || echo unknown)" in
  MINGW*|MSYS*|CYGWIN*) EXE="kjko-workspace-hook.exe" ;;
esac
SRC="$ROOT/target/release/$EXE"
[ -f "$SRC" ] || { echo "빌드 결과가 없습니다: $SRC" >&2; exit 1; }

DEST_DIR="$ROOT/plugin-native/bin"
mkdir -p "$DEST_DIR"
# Copy to a temporary name and rename: replacing a binary that a running Claude Code
# session is executing fails with "text file busy" otherwise.
cp "$SRC" "$DEST_DIR/.$EXE.new"
chmod 755 "$DEST_DIR/.$EXE.new"
mv -f "$DEST_DIR/.$EXE.new" "$DEST_DIR/$EXE"

echo
echo "완료: $DEST_DIR/$EXE ($("$DEST_DIR/$EXE" --version))"

if [ -n "$LINK_DIR" ]; then
  mkdir -p "$LINK_DIR"
  ln -sf "$DEST_DIR/$EXE" "$LINK_DIR/$EXE"
  echo "링크: $LINK_DIR/$EXE -> $DEST_DIR/$EXE"
fi

cat <<MSG

다음 단계 (이 스크립트는 Claude Code 설정을 건드리지 않습니다):
  1) 플러그인 설치 (사용자 범위, 한 번만)
       claude plugin marketplace add "$ROOT/plugin-native"
       claude plugin install kjko-workspace-journal@kjko-workspace-local
     한 세션만 시험하려면:  claude --plugin-dir "$ROOT/plugin-native"
  2) 서버 연결
       "$DEST_DIR/$EXE" login --server http://<서버 주소>:8787 --token <kjko-workspace token new 로 만든 토큰>
  3) 기록할 프로젝트 폴더에서
       "$DEST_DIR/$EXE" enable
  4) 그 프로젝트의 Claude Code 세션에서 일지 서술이 필요할 때
       "진행 내용 정리해서 적어줘" 라고 말하거나 /kjko-workspace-journal:wrap
     (프롬프트, 파일, 명령, 테스트 같은 사실은 말하지 않아도 자동으로 기록됩니다)
자세한 내용: $ROOT/plugin-native/README.md
프로그램 설치 없이 쓰는 기본 플러그인(앱 업로드용)은 $ROOT/plugin/README.md 를 보세요.
MSG

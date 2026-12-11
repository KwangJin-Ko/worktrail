#!/usr/bin/env bash
# Builds the Windows app (worktrail-app.exe) on this PC and, with --publish, puts it into
# the server's app folder so that running apps fetch it.
#
#   scripts/build-windows-app.sh                      build only
#   scripts/build-windows-app.sh --publish ["notes"]  build and hand out (version from crates/desktop/Cargo.toml)
#
# Needs the cross compiler in ~/.local/kjko-toolchain/llvm-mingw and the Rust target
# x86_64-pc-windows-gnullvm (rustup target add x86_64-pc-windows-gnullvm).
set -euo pipefail
cd "$(dirname "$0")/.."
. scripts/dev-env.sh

M="$HOME/.local/kjko-toolchain/llvm-mingw/bin"
[ -x "$M/x86_64-w64-mingw32-clang" ] || { echo "cross compiler not found in $M" >&2; exit 1; }
TARGET=x86_64-pc-windows-gnullvm
export CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER="$M/x86_64-w64-mingw32-clang"
export CC_x86_64_pc_windows_gnullvm="$M/x86_64-w64-mingw32-clang"
export AR_x86_64_pc_windows_gnullvm="$M/llvm-ar"
export WORKTRAIL_WINDRES="$M/x86_64-w64-mingw32-windres"

SERVER_BIN="${WORKTRAIL_SERVER_BIN:-data/bin/worktrail}"
export WORKTRAIL_DATA_DIR="${WORKTRAIL_DATA_DIR:-$PWD/data/db}"
# The app only takes updates signed by this server's key.
WORKTRAIL_APP_PUBKEY="$("$SERVER_BIN" app key)"
export WORKTRAIL_APP_PUBKEY
# Optional: the address the app opens before one was chosen (e.g. https://workspace.example.com).
# Without it the app asks at its first start. scripts/local.env (not in the repository) may set it.
[ -f scripts/local.env ] && . scripts/local.env
if [ -n "${WORKTRAIL_APP_SERVER:-}" ]; then export WORKTRAIL_APP_SERVER; else unset WORKTRAIL_APP_SERVER; fi

cargo build --release -p workspace-desktop --target "$TARGET"
EXE="target/$TARGET/release/worktrail-app.exe"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' crates/desktop/Cargo.toml | head -1)"
echo "built $EXE ($(stat -c %s "$EXE") bytes), version $VERSION, server ${WORKTRAIL_APP_SERVER:-(asked at first start)}"

if [ "${1:-}" = "--publish" ]; then
  "$SERVER_BIN" app publish "$EXE" --version "$VERSION" ${2:+--notes "$2"}
fi

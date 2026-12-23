#!/usr/bin/env bash
# Runs the worktrail server as a systemd service of this user: it starts with the PC (without a
# login) and is started again when it stops. Run it again after changing a setting.
#
#   WORKTRAIL_DATA_DIR=... [WORKTRAIL_BIND=...] [WORKTRAIL_WEB_DIR=...] scripts/install-service.sh [path of the worktrail program]
#
# Settings are the WORKTRAIL_* variables of this shell; the password is never one of them.
set -euo pipefail
cd "$(dirname "$0")/.."

BIN=$(realpath "${1:-target/release/worktrail}")
[ -x "$BIN" ] || { echo "실행 파일이 없습니다: $BIN (먼저 cargo build --release)" >&2; exit 1; }
export WORKTRAIL_DATA_DIR
WORKTRAIL_DATA_DIR=$(realpath -m "${WORKTRAIL_DATA_DIR:-data}")

UNIT="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/worktrail.service"
mkdir -p "$(dirname "$UNIT")"
{
  printf '[Unit]\nDescription=worktrail\nStartLimitIntervalSec=0\n\n[Service]\n'
  env | grep -E '^WORKTRAIL_(BIND|DATA_DIR|COOKIE_SECURE|TZ|DAY_BOUNDARY_HOUR|WEB_DIR|BACKUP_DIR|BACKUP_KEEP|MAX_UPLOAD_MB|SOFFICE)=' | sort |
    sed -e 's/%/%%/g' -e 's/.*/Environment="&"/'
  printf 'ExecStart="%s" serve\nRestart=always\nRestartSec=3\n\n[Install]\nWantedBy=default.target\n' "${BIN//%/%%}"
} > "$UNIT"

systemctl --user daemon-reload
systemctl --user enable worktrail.service
systemctl --user restart worktrail.service
# Without this the service would wait for the first login after a restart of the PC.
loginctl enable-linger "$(id -un)" || echo "PC를 켤 때 바로 시작하게 하려면: sudo loginctl enable-linger $(id -un)" >&2
sleep 1
systemctl --user --no-pager --lines=5 status worktrail.service

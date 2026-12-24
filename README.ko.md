# worktrail

[English](README.md) | **한국어**

혼자 쓰는 노트·업무 관리 도구입니다. 내 서버(PC, 홈 서버, VPS)에 프로그램 하나를 띄워 두고 브라우저로 씁니다.
Claude Code로 한 작업이 업무일지에 자동으로 쌓이고, Claude Code가 문서와 일지를 읽고 문서를 고칠 수 있습니다.

- **업무일지**: 날짜별 일지. Claude Code 세션이 자동으로 한 칸씩 기록됩니다.
- **문서**: 마크다운 문서 트리, 바로 보이는 편집기, 문서 번호, `[[문서 제목]]` 링크, 파일 첨부, 접기, 수정 이력, 휴지통.
- **보드**: 문서·일지·할 일을 상태(기획, 대기, 진행 중, 운영, 완료, 취소)별로 보는 칸반.
- **타임테이블 / 간트**: 시간 블록, 보드에 올린 항목의 일정, 의존 관계.
- **검색**: 한국어 부분 문자열 검색(제목, 본문, 태그, 파일 경로, 커밋 제목).
- **윈도우 앱**: 서버 화면을 여는 작은 창 프로그램. 서버에서 새 버전을 받아 스스로 업데이트합니다.

계정은 하나이고, 데이터는 SQLite 파일 하나와 첨부 파일 폴더에 들어 있습니다. 외부 서비스에 의존하지 않습니다.

> 화면은 한국어와 영어 중에서 고를 수 있습니다(옆 메뉴 아래쪽). 서버가 일지에 쓰는 글, 명령줄 메시지, 플러그인 스킬은 한국어입니다.

![간트](docs/screenshots/sample-gantt-aligned.png)

## 목차

1. [서버 설치](#1-서버-설치)
2. [접속 주소 정하기: IP 또는 도메인](#2-접속-주소-정하기-ip-또는-도메인)
3. [Claude Code 플러그인 등록](#3-claude-code-플러그인-등록)
4. [플러그인 사용법](#4-플러그인-사용법)
5. [윈도우 앱](#5-윈도우-앱)
6. [백업과 관리 명령](#6-백업과-관리-명령)
7. [개발](#7-개발)

## 1. 서버 설치

필요한 것: Linux, Rust(cargo)와 C 컴파일러, Node.js(npm). macOS와 Windows에서 서버를 돌리는 것은 확인하지 못했습니다.

```bash
git clone https://github.com/KwangJin-Ko/worktrail.git
cd worktrail
(cd web && npm ci && npm run build)      # 웹 화면: web/dist
cargo build --release -p workspace-server   # 서버: target/release/worktrail
```

서버 실행 파일은 빌드할 때 `web/dist` 를 통째로 품습니다. 화면을 다시 빌드했으면 서버도 다시 빌드합니다
(또는 `WORKTRAIL_WEB_DIR=web/dist` 로 폴더를 가리킵니다).

비밀번호를 정하고 서버를 켭니다. 데이터 폴더는 항상 같은 절대 경로로 지정합니다.

```bash
export WORKTRAIL_DATA_DIR=/srv/worktrail
target/release/worktrail set-password              # 계정 이름은 admin, 8자 이상
target/release/worktrail serve                     # 0.0.0.0:8787 에서 듣습니다
```

| 환경 변수 | 기본값 | 뜻 |
| --- | --- | --- |
| `WORKTRAIL_BIND` | `0.0.0.0:8787` | 듣는 주소 |
| `WORKTRAIL_DATA_DIR` | `./data` | 데이터 폴더 (`workspace.db`, `files/`, `app/`) |
| `WORKTRAIL_TZ` | `Asia/Seoul` | 일지 날짜를 정하는 시간대 |
| `WORKTRAIL_DAY_BOUNDARY_HOUR` | `4` | 하루가 바뀌는 시각. 그 전의 작업은 전날 일지에 들어갑니다 |
| `WORKTRAIL_COOKIE_SECURE` | `false` | HTTPS로 서비스할 때 `true` |
| `WORKTRAIL_WEB_DIR` | 없음 | 실행 파일에 품은 화면 대신 이 폴더의 화면을 씁니다 |
| `WORKTRAIL_BACKUP_DIR` | 데이터 폴더의 `backups/` | 백업을 둘 곳. 다른 디스크를 지정하면 디스크 고장에도 남습니다 |
| `WORKTRAIL_BACKUP_KEEP` | `14` | 남겨 둘 하루 백업 수. `0` 이면 하지 않습니다 |
| `WORKTRAIL_MAX_UPLOAD_MB` | `2048` | 첨부 파일 하나의 최대 크기 |
| `WORKTRAIL_SOFFICE` | 없음 | 오피스 문서 미리보기에 쓸 LibreOffice 실행 파일 (PATH에 있으면 생략) |

내 리눅스 PC에서 켜 두려면 `scripts/install-service.sh` 를 실행합니다. PC를 켜면 자동으로 시작하고, 멈추면 다시 켜집니다(sudo 불필요).

서버용 계정으로 켜 두는 systemd 예:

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

화면이 어떻게 보이는지 먼저 보려면 샘플 데이터를 넣습니다: `worktrail seed-demo` (지우기는 `clear-demo`).

## 2. 접속 주소 정하기: IP 또는 도메인

브라우저, 플러그인, 윈도우 앱은 모두 **같은 서버 주소 하나**를 씁니다. 끝에 `/` 를 붙이지 않습니다.

### IP 주소로 (같은 네트워크 안에서)

서버를 기본값(`0.0.0.0:8787`)으로 켜고 서버의 IP로 엽니다.

```
http://192.0.2.10:8787
```

- 평문 HTTP입니다. 믿을 수 있는 네트워크 안에서만 쓰고, 이 포트를 인터넷에 그대로 열지 마세요.
- 열리지 않으면 서버 방화벽이 8787 포트를 막고 있는지 확인합니다.

### 도메인으로 (HTTPS)

서버는 `127.0.0.1` 에서만 듣게 하고, 앞에 HTTPS를 처리하는 리버스 프록시를 둡니다.

```bash
WORKTRAIL_BIND=127.0.0.1:8787 WORKTRAIL_COOKIE_SECURE=true worktrail serve
```

Caddy 예 (인증서를 자동으로 받습니다):

```
workspace.example.com {
    reverse_proxy 127.0.0.1:8787
}
```

nginx 예:

```nginx
server {
    listen 443 ssl;
    server_name workspace.example.com;
    # ssl_certificate, ssl_certificate_key ...
    client_max_body_size 2g;            # 첨부 파일 크기
    location / {
        proxy_pass http://127.0.0.1:8787;
        proxy_set_header Host $host;    # 로그인 요청의 출처 검사에 필요합니다
        proxy_request_buffering off;
    }
}
```

그러면 주소는 `https://workspace.example.com` 입니다.

- 프록시는 `Host` 헤더를 그대로 넘겨야 합니다(Caddy는 기본, nginx는 위 설정).
- 인터넷에 여는 경우 긴 비밀번호를 쓰고, 토큰은 PC마다 따로 만듭니다.

## 3. Claude Code 플러그인 등록

플러그인 `worktrail-journal` 은 Claude Code가 훅을 실행할 때마다 `curl` 로 서버에 기록을 보냅니다.
작업하는 PC에 따로 설치할 프로그램은 없습니다. 자세한 설명은 [plugin/README.md](plugin/README.md).

**먼저 서버에서 토큰을 만듭니다.** 한 번만 출력되니 바로 복사합니다. PC마다 하나씩 만듭니다.

```bash
worktrail token new --name 내노트북
```

### 방법 A: 이 저장소를 마켓플레이스로 추가 (터미널의 Claude Code)

Claude Code 안에서:

```
/plugin marketplace add KwangJin-Ko/worktrail
/plugin install worktrail-journal@worktrail
```

설치할 때 두 값을 묻습니다.

- **서버 주소**: 2절에서 정한 주소. 예: `https://workspace.example.com` 또는 `http://192.0.2.10:8787`
- **API 토큰**: 위에서 만든 `wt_...` 값

셸에서 하려면:

```bash
claude plugin marketplace add KwangJin-Ko/worktrail
claude plugin install worktrail-journal@worktrail --config server_url=https://workspace.example.com
read -rs WORKTRAIL_TOKEN && printf '{"server_token":"%s"}' "$WORKTRAIL_TOKEN" | claude plugin configure worktrail-journal@worktrail --values-stdin; unset WORKTRAIL_TOKEN
```

### 방법 B: zip을 Claude 앱에 올리기

```bash
scripts/package-app-plugin.sh        # dist/worktrail-journal.zip
```

Claude 앱의 **Customize > Plugins > Upload plugin** 에 zip을 올리고, 플러그인 설정에 서버 주소와 토큰을 넣습니다.

### SSH로 여는 원격 PC에서 (플러그인 없이)

Claude 앱에서 다른 PC를 SSH로 열어 쓰는 세션은 그 PC에서 실행됩니다. 앱의 플러그인 설정에 넣은 서버 주소와 토큰은
앱이 깔린 컴퓨터에만 저장되고 SSH, WSL, 클라우드 세션에는 전달되지 않습니다. 그래서 그런 세션에서는 플러그인의
`journal` 연결이 토큰 없이 접속해 "로그인 필요"로 표시되고(이 서버에는 로그인이 없으니 그 버튼은 쓰지 않습니다),
자동 기록도 되지 않습니다.

그 PC에서 아래를 한 번 실행하면 플러그인 없이 같은 일을 합니다. 토큰은 PC마다 하나씩 만들어 씁니다.

```bash
curl -fsSL https://raw.githubusercontent.com/KwangJin-Ko/worktrail/main/scripts/setup-remote.sh | bash -s -- http://192.0.2.10:8787
```

토큰을 묻습니다(입력해도 보이지 않습니다). 스크립트는 서버와 토큰을 먼저 확인한 뒤, 그 PC의 Claude Code 설정에
worktrail 도구(MCP 서버 `worktrail`: 업무일지 기록, 문서·일지 읽기, 문서 수정)와 작업을 기록하는 훅을 넣습니다. 고치는 파일은 `~/.claude.json` 과
`~/.claude/settings.json` 이고, 고치기 전의 파일을 `<이름>.before-worktrail` 로 남깁니다. 새로 여는 세션부터 적용됩니다.

- 터미널 입력이 없는 곳에서는 `--token-file 파일` 이나 `WORKTRAIL_TOKEN` 변수로 토큰을 줍니다.
- `--no-hooks`: 도구만 넣고 자동 기록은 하지 않습니다.
- `--remove`: 넣은 것을 모두 지웁니다.
- 플러그인이 제대로 동작하는 PC(앱이나 터미널의 Claude Code를 그 PC에서 직접 쓰는 경우)에서는 실행하지 않습니다.
  같은 작업이 두 번 기록됩니다.

### 등록한 뒤

**새 세션을 엽니다.** 훅은 세션을 시작할 때 읽히므로 이미 열려 있던 세션은 기록되지 않습니다.
새 세션에서 아무 말이나 보낸 뒤 화면의 오늘 일지에 칸이 생겼는지 확인합니다.

연결 확인: 작업하는 PC에서 아래 명령의 첫 줄이 `405` 면 서버에 닿은 것입니다.

```bash
curl -I https://workspace.example.com/mcp
```

## 4. 플러그인 사용법

| 하고 싶은 것 | 방법 |
| --- | --- |
| 작업 기록 | 아무것도 하지 않아도 됩니다. 프롬프트, 수정한 파일 경로, 실행한 명령, 테스트 결과, 커밋이 자동으로 쌓입니다 |
| 이 세션의 작업을 일지에 정리 | "진행 내용 정리해서 적어줘", "업무일지 작성해줘" 또는 `/worktrail-journal:wrap` |
| 오늘 일지에 메모 한 칸 | `/worktrail-journal:note 메모 내용` |
| 이 세션만 기록 중지 / 다시 시작 | `/worktrail-journal:pause`, `/worktrail-journal:pause resume` |
| 플러그인을 쓰기 전의 세션 가져오기 | "이전 세션 가져와줘" 또는 `/worktrail-journal:import` |
| 문서·일지·태스크 읽기 | "worktrail 에서 배포 절차 문서 찾아서 읽어줘", "어제 업무일지 읽고 이어서 하자", "진행 중인 태스크 보여줘" |
| 문서 고치기 | "worktrail 의 '일정' 문서 표에 12/21 경주 한 줄 추가해줘", "이 내용을 '회고' 문서 끝에 덧붙여줘", "설계 메모를 새 문서로 만들어줘" |

- 서버는 프롬프트 앞부분, 파일 경로, 명령과 종료 코드, 테스트 요약, 커밋 제목만 저장하고 나머지는 버립니다.
  저장하기 전에 비밀값처럼 보이는 문자열을 가립니다.
- 서술(요약 / 한 일 / 최종 선택과 이유 / 테스트 / 남은 일)은 요청할 때만 씁니다.
- 읽기와 문서 수정은 서버의 도구로 합니다(검색, 문서 목록, 문서 읽기, 날짜별 일지, 태스크 목록, 문서 일부 바꾸기,
  덧붙이기·전체 새로 쓰기·제목 바꾸기, 새 문서). 플러그인을 다시 설치할 필요는 없고, 서버를 새 버전으로 바꾼 뒤
  **새로 여는 세션**부터 보입니다. 도구를 처음 쓸 때 Claude Code가 허용할지 묻습니다.
- Claude가 고칠 수 있는 것은 **문서뿐**입니다(일지 칸과 태스크는 읽기만, 삭제는 없음). 문서 제목을 바꾸면, 화면에서
  바꿀 때와 같이 그 문서를 가리키던 다른 문서·일지·태스크의 `[[링크]]` 글자가 새 제목을 따라갑니다. 고친 내용은 문서의
  **이력**에 "Claude 가 수정"으로 남아 그 전 상태로 되돌릴 수 있고, 브라우저에 열어 둔 문서는 몇 초 안에 새 내용으로
  바뀝니다. 내가 쓰고 있던 문서를 Claude가 먼저 고치면 충돌 안내가 뜨고, 어느 쪽도 말없이 덮어쓰지 않습니다.
- Claude가 문서 **전체를 새로 쓰려면** 그 문서를 처음부터 끝까지 읽은 뒤여야 하고, 그 사이에 문서가 바뀌었으면 거절됩니다.
  고칠 문서는 id·문서 번호·정확한 제목으로만 지정되므로, 이름이 비슷한 다른 문서에 잘못 쓰이지 않습니다.
- 토큰이 있는 PC의 Claude Code는 worktrail 에 적어 둔 모든 문서와 일지를 읽을 수 있습니다. 읽히면 안 되는 PC에는
  토큰을 두지 않습니다(`token remove`).
- 기본은 모든 프로젝트를 기록합니다. 기록하지 않을 프로젝트는 서버에서 끕니다.

```bash
worktrail capture list
worktrail capture set 프로젝트이름 off
worktrail capture policy approved_only     # 처음 보는 프로젝트는 켜기 전까지 기록하지 않음
```

- 작업하는 PC가 서버 주소에 닿아야 합니다. 클라우드에서 도는 Claude Code 세션은 서버가 인터넷에서 닿는 주소일 때만 기록됩니다.
- 서버에 닿지 않는 동안의 기록은 버려집니다. 나중에 그 세션을 가져오기로 메울 수 있습니다.
  끊긴 동안에도 PC에 보관했다가 보내려면 [plugin-native/](plugin-native/README.md) 를 씁니다.

## 5. 윈도우 앱

서버 화면을 여는 창 프로그램(WebView2)입니다. 화면과 기능은 서버에서 오므로 서버를 고치면 앱에도 바로 반영됩니다.
앱 자체의 새 버전은 서버에서 받아 서명을 확인한 뒤 스스로 교체합니다. 자세한 설명은 [docs/windows-app.md](docs/windows-app.md).

```bash
scripts/build-windows-app.sh --publish "바뀐 점"     # Linux에서 교차 빌드 후 <데이터 폴더>/app 에 올림
```

- 올린 뒤에는 `<서버 주소>/app/worktrail-app.exe` 로 받을 수 있고, 윈도우 브라우저로 접속하면 오른쪽 아래에 "앱 받기" 버튼이 보입니다.
- 처음 실행하면 서버 주소를 묻습니다. `WORKTRAIL_APP_SERVER` 를 주고 빌드하면 그 주소가 기본값이 됩니다.
- `F11` 로 전체 화면을 켜고 끕니다.

### 아이폰 홈 화면에 추가

아이폰 Safari에서 서버 주소를 열고 **공유 → 홈 화면에 추가**를 누르면 전용 아이콘이 생기고, 주소창 없이 앱처럼 열립니다.
Safari와 로그인이 따로라서 처음 한 번은 로그인해야 합니다. 서버를 업데이트하면 다시 추가하지 않아도 새 화면이 나옵니다.

## 6. 백업과 관리 명령

- 모든 데이터는 `WORKTRAIL_DATA_DIR` 안에 있습니다: `workspace.db`(문서와 기록), `files/`(첨부), `app/`(윈도우 앱), `app-signing.key`(앱 업데이트 서명 키).
- **자동 백업**: 서버가 하루에 하나씩 `backups/<날짜>/` 에 `workspace.db`, `files/`, `app-signing.key` 를 담고 최근 14일치를 남깁니다. 같은 디스크에 있으므로 디스크 고장까지 대비하려면 `WORKTRAIL_BACKUP_DIR` 로 다른 디스크를 지정하거나 이 폴더를 따로 복사해 두세요. 그 자리에서 하나 만들기: `worktrail backup`.
- **통째로 백업**: 서버를 끈 뒤 데이터 폴더를 통째로 복사합니다. 새 실행 파일로 바꾸기 전에도 백업해 두세요(데이터베이스 구조 변경은 시작할 때 자동으로 적용됩니다).
- **복구**: 서버를 끄고, 데이터 폴더의 `workspace.db-wal` 과 `workspace.db-shm` 을 지운 다음, 백업에 든 것을 제자리에 되돌리고 다시 켭니다.
- `app-signing.key` 를 잃으면 설치된 앱이 이후 업데이트를 거부합니다(앱을 한 번 다시 받아야 합니다).

| 명령 | 하는 일 |
| --- | --- |
| `serve` | 서버 실행 |
| `backup` | 지금 백업 하나 만들기 (서버가 켜져 있어도 됩니다) |
| `set-password [--username 이름]` | 비밀번호 정하기 (기존 로그인은 모두 풀립니다) |
| `token new --name 이름` | API 토큰 만들기 |
| `token list`, `token remove --id 번호` | 토큰 목록 보기, 토큰 지우기 |
| `capture list / set / policy` | 어떤 프로젝트를 기록할지 |
| `seed-demo`, `clear-demo` | 샘플 데이터 넣기, 지우기 |
| `reindex` | 검색 색인과 일지를 다시 만들기 (직접 쓴 글은 그대로) |
| `refold` | 저장된 세션 기록으로 일지 칸만 다시 만들기 |
| `app key / status / publish` | 윈도우 앱 배포 |

## 7. 개발

```
crates/core/        서버와 다른 프로그램이 함께 쓰는 부분 (이벤트 모델, 세션 접기, 비밀값 가리기, 앱 배포 서명)
crates/server/      서버 (실행 파일 worktrail): HTTP API, SQLite, 관리 명령
crates/hook/        선택 사항인 네이티브 플러그인의 수집 프로그램
crates/desktop/     윈도우 앱 (실행 파일 worktrail-app)
web/                웹 화면 (Svelte 5 + Vite)
plugin/             Claude Code 플러그인: curl 훅, 서버의 /mcp, 스킬 wrap / note / pause / import
plugin-native/      선택 플러그인: 수집 프로그램을 쓰는 방식
scripts/            빌드, 패키징, 세션 가져오기
docs/api-v1.md      서버 API
```

```bash
cargo test --workspace
(cd web && npm run check && npm test)
```

`npm run check:sync`(`web/` 에서)는 열어 둔 문서가 Claude 의 수정을 따라가면서도 쓰던 글을 잃지 않는지 브라우저로
확인합니다. 시험 문서를 쓰므로 시험용 서버(버려도 되는 데이터 폴더로 띄운 `worktrail serve`)에만 돌립니다. 필요한 설정은
`web/scripts/doc-sync-check.mjs` 맨 위에 있습니다.

## 확인하지 못한 것

- 서버를 macOS, Windows에서 빌드하고 실행하기.
- Claude 앱에 zip을 올리는 화면과 설정 값을 묻는 과정, GitHub 마켓플레이스 경로로 설치하기(로컬 폴더 경로로는 확인했습니다).
- Windows와 macOS에서의 `curl` 훅, 한글·공백이 든 폴더 경로.
- 자세한 목록은 [plugin/README.md](plugin/README.md#확인하지-못한-것) 에 있습니다.

## 라이선스

MIT

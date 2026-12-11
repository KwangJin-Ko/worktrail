# kjko-workspace-journal: Claude Code 작업을 kjko's workspace 업무일지로

Claude Code로 한 작업을 kjko's workspace 서버의 그날 업무일지에 남기는 플러그인입니다.

> **이 폴더는 선택 사항인 "네이티브" 경로입니다.** 노트북에 수집 프로그램(`kjko-workspace-hook`)을 빌드해
> 두는 방식으로, 서버에 닿지 않는 동안에도 기록을 PC에 보관했다가 나중에 보내고, git 상태(시작·끝 커밋,
> 변경 파일)를 직접 읽습니다. 프로그램 설치 없이 Claude 앱에 올리기만 하면 되는 기본 플러그인은
> [`../plugin/`](../plugin/README.md) 에 있습니다. 두 플러그인은 이름이 같으므로 한 PC에는 하나만 설치합니다.

- **사실은 자동으로** 기록합니다: 프롬프트, 수정한 파일, 실행한 명령, 테스트 결과, 커밋.
- **서술은 요청할 때** 씁니다: 세션에서 "진행 내용 정리해서 적어줘"라고 말하면 Claude가 그 세션의
  작업 전체를 요약, 한 일, 최종 선택과 이유, 테스트, 남은 일로 정리해 일지에 적습니다.
- **플러그인은 한 번만 설치합니다**(사용자 범위). 설치만으로는 아무것도 기록하지 않습니다.
- **기록은 `kjko-workspace-hook enable` 을 실행한 프로젝트에서만** 합니다. 그 밖의 폴더에서는 훅이 약 1ms 만에
  아무것도 하지 않고 끝납니다.
- 서버가 꺼져 있어도 됩니다. 기록은 이 PC의 보관함에 쌓였다가 서버가 켜지면 전송됩니다.

## 설치

### 1. 수집 프로그램 빌드

```bash
scripts/install-plugin.sh
```

`kjko-workspace-hook` 릴리스 빌드를 만들어 `plugin-native/bin/kjko-workspace-hook` 에 복사합니다. Claude Code 설정은 건드리지
않습니다. 터미널에서 `kjko-workspace-hook` 을 바로 쓰고 싶으면 PATH에 있는 폴더를 함께 알려 줍니다.

```bash
scripts/install-plugin.sh --link-bin ~/.local/bin
```

### 2. Claude Code에 플러그인 설치 (사용자 범위, 한 번)

```bash
claude plugin marketplace add /경로/kjko-workspace/plugin-native
claude plugin install kjko-workspace-journal@kjko-workspace-local
```

설치하지 않고 한 세션만 시험해 보려면:

```bash
claude --plugin-dir /경로/kjko-workspace/plugin-native
```

Claude Code 문서에 따르면 로컬 폴더로 추가한 마켓플레이스의 플러그인은 복사하지 않고 **그 폴더에서
바로** 읽습니다. 그래서 이 `plugin-native/` 폴더를 옮기거나 지우면 안 되고, `plugin-native/bin/kjko-workspace-hook` 을 다시
빌드하면(1번 스크립트) 다음 세션부터 새 실행 파일이 쓰입니다.

### 3. 서버 연결

kjko's workspace 서버에서 토큰을 만듭니다.

```bash
kjko-workspace token new --name 회사노트북
```

작업하는 PC에서 서버 주소와 토큰을 저장합니다. 토큰이 맞는지 서버에 바로 확인합니다.

```bash
kjko-workspace-hook login --server http://집PC주소:8787 --token kjko_...
```

토큰은 설정 폴더의 `config.json` 에 본인만 읽을 수 있게(0600) 저장됩니다. 명령 기록에 토큰을 남기고
싶지 않으면 `--token -` 로 표준입력에서 읽거나 `KJKO_TOKEN` 환경 변수를 씁니다.

### 4. 기록할 프로젝트 켜기

```bash
cd ~/work/shop-api
kjko-workspace-hook enable
```

git 저장소 안이면 저장소 루트가, 아니면 그 폴더가 기록 대상이 됩니다. 하위 폴더에서 시작한 세션도
기록됩니다. 끄려면 `kjko-workspace-hook disable`.

## 쓰는 법

평소처럼 Claude Code를 쓰면 됩니다. 사실(프롬프트, 파일, 명령, 테스트, 커밋)은 훅이 조용히 기록하고,
작업이 끝날 때 Claude에게 따로 무엇을 시키지도, 화면에 안내를 띄우지도 않습니다.

### 일지 서술 남기기

정리된 글이 필요할 때 세션 안에서 말로 요청합니다. 예:

- "진행 내용 정리해서 적어줘"
- "업무일지 작성해줘"
- "오늘 작업 기록해줘"
- "일지 정리"

또는 `/kjko-workspace-journal:wrap` 을 실행합니다. Claude가 `journal_note` 도구를 한 번 호출해 **그 세션에서
지금까지 한 작업 전체**를 다섯 칸(요약 / 한 일 / 최종 선택과 이유 / 테스트 / 남은 일)으로 적습니다.
같은 세션에서 다시 요청하면 요약, 테스트, 남은 일은 새로 쓰이고 한 일과 선택은 기존 것에 더해집니다.
처음 호출할 때 Claude Code가 도구 사용 허용을 물으면 "항상 허용"을 고르면 됩니다.

요청하지 않아도 일지 칸은 만들어집니다. 제목은 첫 프롬프트에서, 본문은 기록된 사실에서 만들어집니다.

Claude가 이런 요청을 알아듣도록 세 군데에 같은 내용을 적어 두었습니다: 기록을 켠 프로젝트에서
세션이 시작될 때 훅이 덧붙이는 몇 줄의 안내(SessionStart `additionalContext`), `journal_note` 도구
설명, `wrap` 스킬 설명. 세션 시작 안내를 끄려면 `config.json` 에서 `narrative.session_hint` 를
`false` 로 둡니다(도구와 스킬 설명은 남습니다).

### 확인

```bash
kjko-workspace-hook status           # 설정, 현재 폴더의 기록 여부, 아직 안 보낸 기록
kjko-workspace-hook render --today   # 오늘 기록을 마크다운으로 (서버 없이 로컬 보관함만으로)
kjko-workspace-hook flush            # 아직 안 보낸 기록을 지금 전송
```

Claude Code 안에서 쓰는 명령:

| 명령 | 하는 일 |
| --- | --- |
| `/kjko-workspace-journal:wrap` | 지금까지의 작업을 일지 서술로 정리 (Claude가 `journal_note` 도구 호출). "일지 정리" 같은 말로 요청해도 같다 |
| `/kjko-workspace-journal:note 내용` | 오늘 일지에 직접 쓴 메모 한 칸 추가 |
| `/kjko-workspace-journal:pause` | 이 세션의 기록 중지. `/kjko-workspace-journal:pause resume` 으로 다시 시작 |

### 서술 방식 바꾸기 (선택)

기본은 `manual`(요청할 때만)입니다. 원하면 작업이 끝날 때 훅이 먼저 움직이게 할 수 있습니다.

```bash
kjko-workspace-hook narrative          # 현재 방식 보기
kjko-workspace-hook narrative manual   # 기본값. 요청할 때만 서술을 쓴다. Stop 훅은 아무것도 출력하지 않는다
kjko-workspace-hook narrative auto     # Claude가 멈출 때 훅이 서술을 요청한다 (턴이 하나 더 생긴다)
kjko-workspace-hook narrative nudge    # Claude가 멈출 때 화면에 한 줄 안내만 보여 준다
```

`auto` 와 `nudge` 는 수정이나 테스트가 있었고 최근 30분(`narrative.interval_minutes`) 안에 요청이나
서술이 없었을 때만 움직입니다. 예전 이름 `off` 는 `manual` 과 같은 뜻으로 계속 받습니다. 어느
방식에서도 사실 기록은 그대로이고, 말로 요청하면 서술을 씁니다.

## 무엇을 기록하고 무엇을 기록하지 않나

기록하는 것:

- 세션 시작과 끝, 프로젝트 이름, git 브랜치와 커밋 ID(앞 10자)
- 내가 입력한 프롬프트(500자까지)
- 수정한 파일의 **경로**(프로젝트 기준 상대 경로)
- 실행한 명령(300자까지)과 설명, 실패한 명령의 종료 코드와 오류 첫 줄
- 테스트 명령(cargo test, pytest, npm test, vitest, jest, go test 등)의 **결과 요약 한 줄**
- Claude가 멈출 때의 마지막 답변(4000자까지), 그 시점에 바뀐 파일 목록과 세션 중 생긴 커밋 제목
- Claude가 `journal_note` 로 남긴 서술

기록하지 않는 것:

- **파일 내용**, 수정 전후 문자열, 명령의 전체 출력
- 대화 기록 파일(transcript)
- `kjko-workspace-hook enable` 을 하지 않은 프로젝트의 모든 것

비밀값은 디스크에 쓰기 전에 가립니다(`[REDACTED]`): API 키, 토큰, 비밀번호 모양의 문자열,
`export KEY=값` 같은 환경 변수 대입, 그리고 명령줄에 흔히 나오는 형태(`curl -u 사용자:비밀번호`,
`mysql -p비밀번호`, `--db-password 값`, `docker login -p 값`, `Cookie:` 헤더, URL의 `?token=값` 등).
`.env`, `.envrc`, `.netrc`, `.npmrc`, `.pgpass` 같은 비밀 파일을 다루는 명령은 명령 전체를 가립니다.
추가로 가릴 패턴은 `config.json` 의 `redact_patterns` 에
정규식으로 넣을 수 있습니다. 그래도 프롬프트에 비밀값을 직접 쓰지 않는 것이 가장 안전합니다.

git이 설치되어 있지 않으면 브랜치와 커밋 ID는 `.git` 폴더의 파일에서 읽고, 바뀐 파일 목록과 커밋
제목은 생략합니다. 오류는 나지 않습니다.

## 파일 위치

| | Linux | macOS | Windows |
| --- | --- | --- | --- |
| 설정 (`config.json`, `projects.json`) | `~/.config/kjko-workspace` | `~/Library/Application Support/kjko-workspace` | `%APPDATA%\kjko-workspace` |
| 상태 (보관함 `outbox/`, `hook.log`) | `~/.local/state/kjko-workspace` | `~/Library/Application Support/kjko-workspace/state` | `%LOCALAPPDATA%\kjko-workspace` |

`KJKO_CONFIG_DIR`, `KJKO_STATE_DIR` 환경 변수로 바꿀 수 있습니다. 전송이 끝난 세션 파일은 30일 뒤
(`retain_days`) 자동으로 지워집니다. 아직 보내지 못한 기록은 지우지 않습니다.

`config.json` 예:

```json
{
  "server": "http://10.0.0.5:8787",
  "token": "kjko_...",
  "narrative": { "mode": "manual", "session_hint": true, "interval_minutes": 30, "mechanism": "context" },
  "redact_patterns": ["사내비밀-[0-9]+"],
  "tz": "Asia/Seoul",
  "day_boundary_hour": 4,
  "retain_days": 30
}
```

`narrative.interval_minutes` 와 `narrative.mechanism` 은 `auto` 방식에서만 쓰입니다. `mechanism` 은
Stop 훅이 Claude에게 서술을 요청하는 방법으로, `"context"`(기본)는 `additionalContext` 를, `"block"`
은 `decision: block` 을 씁니다. `auto` 에서 요청이 동작하지 않으면 `"block"` 으로 바꿔 보세요.
자세한 내용은 [HOOK-CONTRACT.md](HOOK-CONTRACT.md).

홈 폴더를 알 수 없고(`HOME` 없음) 위 환경 변수도 없으면 `kjko-workspace-hook` 은 아무 데도 쓰지 않습니다.
훅은 조용히 끝나고, 터미널 명령은 무엇을 지정해야 하는지 알려 줍니다.

## 문제가 생겼을 때

- **"일지 정리해줘"라고 했는데 Claude가 도구를 부르지 않는다**: `/kjko-workspace-journal:wrap` 을 직접
  실행해 보고, `/mcp` 에서 `journal` 서버가 연결되어 있는지 확인합니다. 이 부분은 실제 세션에서
  아직 확인하지 못했습니다([HOOK-CONTRACT.md](HOOK-CONTRACT.md) 3절).
- **일지에 아무것도 안 생긴다**: 프로젝트 폴더에서 `kjko-workspace-hook status`. "기록하지 않음"이면
  `kjko-workspace-hook enable`, "아직 안 보낸 세션"이 있으면 `kjko-workspace-hook flush` 로 오류 내용을 확인합니다.
- **서버가 꺼져 있었다**: 할 일이 없습니다. 다음 세션 시작이나 Stop 때 자동으로 다시 보냅니다. 같은
  기록을 두 번 보내도 서버가 중복을 걸러냅니다.
- **서버 주소가 다른 곳을 가리킨다**(다른 서비스, 로그인 페이지를 돌려주는 공유기 등): 200 응답이라도
  kjko's workspace 의 응답 모양이 아니면 보낸 것으로 치지 않습니다. `flush` 가 "응답이 아닙니다"라고
  알려 주고 기록은 보관함에 남습니다.
- **오류 기록**: 상태 폴더의 `hook.log`. 훅은 어떤 경우에도 Claude Code 작업을 막지 않도록 항상 조용히
  끝나고, 문제는 이 파일에만 적습니다.
- **https 서버**: 기본 빌드에 TLS가 들어 있습니다. 주소를 `https://...` 로 주면 됩니다.

## 제거

```bash
claude plugin uninstall kjko-workspace-journal@kjko-workspace-local
claude plugin marketplace remove kjko-workspace-local
```

설정 폴더와 상태 폴더는 직접 지웁니다. 서버에 이미 올라간 일지는 그대로 남습니다.

## 구성

```
plugin-native/
  .claude-plugin/plugin.json        플러그인 매니페스트
  .claude-plugin/marketplace.json   이 폴더를 로컬 마켓플레이스로 쓰기 위한 파일
  hooks/hooks.json                  SessionStart, UserPromptSubmit, PostToolUse, PostToolUseFailure,
                                    PreCompact, Stop, SessionEnd → kjko-workspace-hook hook <이벤트>
  .mcp.json                         stdio MCP 서버 (kjko-workspace-hook mcp, 도구 journal_note)
  skills/wrap, note, pause          /kjko-workspace-journal:wrap, :note, :pause
  bin/kjko-workspace-hook                     scripts/install-plugin.sh 가 복사하는 실행 파일
  HOOK-CONTRACT.md                  Claude Code 문서에서 확인한 것과 확인하지 못한 것
```

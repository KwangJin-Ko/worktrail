# worktrail-journal: Claude 에서 한 작업을 worktrail 업무일지로

Claude Code(Claude 앱의 Code 탭, 터미널의 `claude`)로 한 작업을 worktrail 서버의 그날 업무일지에
남기는 플러그인입니다. **노트북에 설치할 프로그램이 없습니다.** 플러그인을 추가하고 서버 주소와 토큰을
넣은 뒤 새 세션을 열면 됩니다.

- **사실은 자동으로** 기록합니다: 프롬프트, 수정한 파일, 실행한 명령, 테스트 결과, 커밋.
- **서술은 요청할 때** 씁니다: 세션에서 "진행 내용 정리해서 적어줘"라고 말하면 Claude 가 그 세션의 작업
  전체를 요약, 한 일, 최종 선택과 이유, 테스트, 남은 일로 정리해 일지에 적습니다.
- 기본값은 **모든 프로젝트를 기록**하는 것입니다. 기록하지 않을 프로젝트는 서버에서 끕니다
  ([기록할 프로젝트 정하기](#기록할-프로젝트-정하기)).
- 플러그인을 쓰기 전에 한 **과거 세션도 한 번에 가져올 수 있습니다** ([과거 세션 가져오기](#과거-세션-가져오기)).

동작 방식: Claude Code 가 훅을 실행할 때마다 `curl` 이 훅 입력(JSON)을 그대로 서버로 보내고, 서버가
필요한 것만 골라 저장합니다. 일지 서술은 서버의 MCP 엔드포인트(`/mcp`)에 있는 `journal_note` 도구로
기록합니다. `curl` 은 Windows 10 이후, macOS, 대부분의 Linux 에 기본으로 들어 있습니다.

## 준비물

1. worktrail 서버가 켜져 있고, 작업하는 PC 가 그 주소(예: `https://workspace.example.com` 또는
   `http://192.0.2.10:8787`)에 닿을 것. 주소를 정하는 방법은 저장소 README 의 2절에 있습니다.
2. API 토큰. 서버가 있는 PC 에서 만듭니다. 한 번만 출력되니 바로 복사해 둡니다.

   ```bash
   worktrail token new --name 회사노트북
   ```

3. Claude 앱에 올려서 쓸 때만: 올릴 파일 `dist/worktrail-journal.zip`. 저장소에서
   `scripts/package-app-plugin.sh` 를 실행하면 만들어집니다.

## 설치 (가) Claude 앱

1. Claude 앱에서 **Customize > Plugins > Upload plugin** 을 열고 `worktrail-journal.zip` 을 올립니다.
2. 플러그인 설정에 두 값을 넣습니다.
   - **서버 주소**: 예 `https://workspace.example.com`. 끝에 `/` 를 붙이지 않습니다.
   - **API 토큰**: 위에서 만든 `wt_...` 값. 토큰은 이 칸에만 넣습니다. 대화에 붙여 넣지 않습니다.
3. **새 세션을 엽니다.** 훅과 도구는 세션을 시작할 때 읽히므로, 이미 열려 있던 세션은 기록되지 않습니다.
4. 확인: 새 세션에서 아무 말이나 한 번 보낸 뒤 worktrail 화면의 오늘 일지에 칸이 생겼는지 봅니다.
   서버가 있는 PC 에서는 `worktrail capture list` 로 프로젝트 이름과 마지막 기록 시각을 볼 수 있습니다.

앱 화면에서 직접 해 보지는 못했습니다. 설정 칸이 뜨는 시점과 위치가 위 설명과 다를 수 있습니다
([확인하지 못한 것](#확인하지-못한-것)).

## 설치 (나) 터미널

GitHub 저장소를 마켓플레이스로 추가합니다(`KwangJin-Ko/worktrail` 는 이 저장소). 저장소를 받아 둔 PC 에서는 그 폴더의
경로를, 저장소 없이 쓰려면 `dist/worktrail-journal-marketplace.zip` 을 푼 폴더의 경로를 대신 적어도 됩니다.

```bash
claude plugin marketplace add KwangJin-Ko/worktrail          # 또는 /경로/저장소, /경로/plugin
claude plugin install worktrail-journal@worktrail --config server_url=https://workspace.example.com
```

Claude Code 안에서는 `/plugin marketplace add KwangJin-Ko/worktrail` 와 `/plugin install worktrail-journal@worktrail` 입니다.

토큰은 명령줄에 쓰지 않고 표준입력으로 넣습니다(명령 기록과 프로세스 목록에 남지 않도록).

macOS · Linux:

```bash
read -rs WORKTRAIL_TOKEN && printf '{"server_token":"%s"}' "$WORKTRAIL_TOKEN" | claude plugin configure worktrail-journal@worktrail --values-stdin; unset WORKTRAIL_TOKEN
```

Windows PowerShell:

```powershell
$t = Read-Host "token"; '{"server_token":"' + $t + '"}' | claude plugin configure worktrail-journal@worktrail --values-stdin; Remove-Variable t
```

`claude plugin configure worktrail-journal@worktrail` 만 실행하면 어떤 값이 비어 있는지 보여 줍니다.
그런 다음 새 세션을 엽니다. 설치하지 않고 한 세션만 시험하려면 `claude --plugin-dir /경로/plugin` 으로 열고
`claude --plugin-dir /경로/plugin plugin configure worktrail-journal@inline --values-stdin` 으로 값을 넣습니다.

## 쓰는 법

| 하고 싶은 것 | 방법 |
| --- | --- |
| 이 세션의 작업을 일지에 정리 | "진행 내용 정리해서 적어줘", "업무일지 작성해줘" 라고 말하거나 `/worktrail-journal:wrap` |
| 오늘 일지에 메모 한 칸 | `/worktrail-journal:note 메모 내용` |
| 이 세션만 기록 중지 / 다시 시작 | `/worktrail-journal:pause`, `/worktrail-journal:pause resume` |
| 과거 세션 가져오기 | "이전 세션 가져와줘" 라고 말하거나 `/worktrail-journal:import` |
| 문서·일지·태스크 읽기 | "worktrail 에서 배포 절차 문서 찾아서 읽어줘", "어제 업무일지 읽어줘", "진행 중인 태스크 보여줘" |
| 문서 고치기 | "worktrail 의 '일정' 문서 표에 한 줄 추가해줘", "이 내용을 '회고' 문서 끝에 덧붙여줘", "새 문서로 만들어줘" |

서술은 요청할 때만 씁니다. 요청하지 않으면 사실만 쌓이고, 일지 칸에는 프롬프트와 수정 파일, 명령, 테스트
결과가 정리되어 보입니다.

읽기와 문서 수정은 스킬이 아니라 서버의 도구입니다(`workspace_search`, `doc_list`, `doc_read`, `journal_read`,
`task_list`, `doc_edit`, `doc_write`, `doc_create`). 도구 목록은 서버가 알려 주므로 플러그인을 다시 설치하지 않아도
서버를 새 버전으로 바꾼 뒤 새로 여는 세션에 나타납니다. Claude 가 고칠 수 있는 것은 문서뿐이고(제목을 바꾸면 그 문서를
가리키던 다른 항목의 `[[링크]]` 글자는 따라 바뀝니다), 고친 내용은 문서의 이력에 "Claude 가 수정"으로 남아 되돌릴 수
있습니다. 문서 전체를 새로 쓰는 것은 그 문서를 끝까지 읽은 뒤에만 되고, 고칠 문서는 id·번호·정확한 제목으로 지정합니다. 도구를 처음 쓸 때 허용할지 묻는데, 읽기 도구만 늘 허용해 두려면
설정의 허용 목록에 도구 이름을 하나씩 넣습니다(예: `mcp__plugin_worktrail-journal_journal__doc_read`).

## 기록할 프로젝트 정하기

프로젝트 이름은 작업 폴더(git 저장소면 그 최상위 폴더)의 이름입니다.

서버가 있는 PC 에서:

```bash
worktrail capture list                    # 정책과 프로젝트별 상태
worktrail capture set 프로젝트이름 off    # 이 프로젝트는 기록하지 않음 (on 으로 다시 켬)
worktrail capture policy approved_only    # 처음 보는 프로젝트는 켜기 전까지 기록하지 않음
worktrail capture policy all              # 기본값: 끈 프로젝트만 빼고 모두 기록
```

- `off` 인 프로젝트와 승인 대기 중인 프로젝트의 훅 입력은 서버가 받는 즉시 버립니다. 저장하지 않으므로 나중에
  켜도 그 사이의 기록은 되살릴 수 없습니다.
- `approved_only` 에서 처음 보는 프로젝트는 "대기" 로 목록에 나타납니다. `capture set 이름 on` 으로 켭니다.
- 같은 일을 화면용 API(`GET /api/v1/capture`, `PUT /api/v1/capture/policy`,
  `PUT /api/v1/capture/projects/{이름}`)로도 할 수 있습니다. 자세한 것은 `docs/api-v1.md`.

## 과거 세션 가져오기

Claude Code 는 세션마다 기록 파일(`<설정 폴더>/projects/<프로젝트>/<세션 ID>.jsonl`)을 PC 에 남깁니다. 이 파일을
서버에 올리면 **실제로 작업한 날짜**의 일지에 들어갑니다. 화면에서는 "가져옴" 으로 구분됩니다.

- 같은 파일을 다시 올려도 늘어나지 않습니다. 플러그인이 이미 실시간으로 기록한 세션을 올려도 중복되지 않습니다.
- 일지 칸의 제목은 **Claude 가 직접 쓴 그날 작업 요약**입니다. Claude 앱에서 작업을 마칠 때마다 보이는 마무리
  요약의 첫 문장(없으면 작업 계획 첫 줄)을 씁니다. 채팅으로 보낸 요청 글은 제목이 되지 않습니다. 서술을 붙였으면
  서술의 요약이 먼저입니다. 그런 요약이 없는 세션(Claude 앱 밖의 세션)은 Claude 앱에 보이는 **세션 제목**,
  그것도 없으면 그날 처음 한 의미 있는 요청이 제목이 됩니다("계속", `/model …`, 첨부만 보낸 것 등은 건너뜁니다).
  이 요약은 플러그인 0.3.0 부터 보냅니다.
- 플러그인 0.4.0 부터 훅은 **모든 도구 호출**을 서버로 보내고, 무엇을 남길지는 서버가 정합니다(파일 읽기·검색처럼
  남길 것이 없는 호출은 서버가 바로 버립니다). 그래서 기록 규칙이 바뀌어도 서버만 바뀌고, 플러그인 업데이트나
  새 세션 없이 실행 중인 세션에도 바로 적용됩니다. 대신 읽은 파일 내용 같은 도구 결과도 서버까지는 전송됩니다.
  **전에 가져온 세션도 가져오기를 다시 실행하면 제목이 반영됩니다(이미 들어간 기록은 늘어나지 않습니다).** 앱에서 세션 이름을 바꾼 뒤
  다시 실행하면 바뀐 이름으로 고쳐집니다. 일지에서 직접 고친 제목은 바뀌지 않습니다.
- 가져오는 것: 세션 시작과 끝 시각, 프롬프트, 파일 수정, 실행한 명령과 결과, 테스트 결과, 커밋(명령 출력에서
  읽을 수 있는 것), 압축(compact) 시점.
- 가져오지 못하는 것: 세션 시작·끝 시점의 git 상태, Claude 를 거치지 않고 고친 파일, 세션이 끝난 이유,
  하위 에이전트가 실행한 명령(하위 에이전트가 고친 파일은 옵션으로 가져옵니다).
- 서버에서 꺼 둔(`off`) 프로젝트의 세션은 가져오지 않습니다. 그래도 넣으려면 `--force` 를 줍니다.
  "승인 대기" 는 가져오기를 막지 않습니다(직접 고른 파일이므로).

방법은 두 가지입니다.

**세션에서 시키기.** 플러그인이 켜진 새 세션에서 "이전 세션 가져와줘" 라고 말합니다. Claude 가 이 PC 의 세션
목록(날짜, 첫 프롬프트, 크기)을 보여 주고, 고른 것만 올린 뒤 날짜별 결과를 알려 줍니다. 토큰을 묻지 않습니다
(15분짜리 업로드 전용 티켓을 서버에서 받아 씁니다).

**스크립트로 한 번에.** 저장소의 `scripts/import-sessions.sh`(macOS · Linux · Git Bash) 또는
`scripts/import-sessions.ps1`(Windows PowerShell). 토큰은 환경 변수나 표준입력으로만 받습니다.

```bash
read -rs WORKTRAIL_TOKEN; export WORKTRAIL_TOKEN
scripts/import-sessions.sh --server https://workspace.example.com --all --dry-run    # 먼저 무엇이 들어갈지 보기
scripts/import-sessions.sh --server https://workspace.example.com --all
scripts/import-sessions.sh --server https://workspace.example.com --project ~/work/shop-api --with-subagents
```

```powershell
$env:WORKTRAIL_TOKEN = Read-Host "token"
.\scripts\import-sessions.ps1 -Server https://workspace.example.com -All -DryRun
.\scripts\import-sessions.ps1 -Server https://workspace.example.com -All
```

### 가져온 세션에 서술 붙이기

가져온 세션에는 사실만 있습니다. 서술(요약, 한 일, 최종 선택과 이유, 테스트, 남은 일)을 붙이는 방법:

1. 예전 세션을 다시 엽니다(`claude --resume`, 앱에서는 그 세션을 엽니다). 그 세션에는 플러그인이 없어도 됩니다.
2. 아래 글을 그대로 붙여 넣습니다.

   ```text
   이 세션에서 지금까지 한 작업 전체를 업무일지용으로 정리해 줘. 도구는 쓰지 말고 글로만 답해.
   아래 다섯 제목을 그대로 쓰고, 확인하지 않은 것은 확인했다고 쓰지 마. 토큰이나 비밀번호는 적지 마.

   ## 요약
   (세션 전체를 한 문장으로)

   ## 한 일
   (의미 있는 결과 하나에 한 줄씩)

   ## 최종 선택과 이유
   (고른 방법과 그 이유. 비교한 다른 안이 있으면 왜 버렸는지)

   ## 테스트
   (어떤 테스트를 돌렸고 결과가 어땠는지. 돌리지 않았으면 돌리지 않았다고)

   ## 남은 일
   (다음에 이어서 할 것. 없으면 "없음")

   마지막 줄에 이 세션의 ID 를 "세션 ID: ..." 형식으로 적어 줘. 모르면 "세션 ID: 모름" 이라고 적어.
   ```

3. 받은 글을 복사해, 플러그인이 켜진 새 세션에서 "이 글을 세션 `<세션 ID>` 의 일지 서술로 붙여줘" 라고 하며
   붙여 넣습니다. 세션 ID 는 기록 파일의 이름이고, "이전 세션 가져와줘" 의 목록에도 나옵니다.
   서술은 오늘이 아니라 그 세션이 진행된 날짜의 일지에 붙습니다.

예전 세션을 다시 열기 어렵다면, 새 세션에서 "가져온 세션 `<세션 ID>` 의 서술을 기록 파일을 보고 써줘" 라고
할 수 있습니다. Claude 가 그 파일에서 프롬프트와 각 턴의 마지막 답변만 읽어 초안을 쓰고, 보여 준 뒤 기록합니다.
긴 세션은 읽는 양이 많으니 먼저 분량을 알려 줍니다.

## 다른 노트북으로 옮겨 갈 때 순서

1. 플러그인을 올리고(앱) 또는 설치하고(터미널), 서버 주소와 토큰을 넣습니다.
2. 그 노트북의 과거 세션을 한 번 가져옵니다(위 두 방법 중 하나). 노트북마다 한 번이면 됩니다.
3. 원하면 중요한 세션에 서술을 붙입니다.
4. **새 세션을 열어** 작업합니다. 이때부터는 자동으로 기록됩니다.

알아 둘 것:

- **플러그인을 넣기 전에 열어 둔 세션은 계속 기록되지 않은 채로 진행됩니다.** 그 세션의 작업은 세션이 끝난 뒤
  2번 방법으로 가져오면 됩니다.
- 실행 중인 세션에서 플러그인을 다시 읽히는 방법(`/reload-plugins` 등)으로 기록이 시작되는지는 시험하지
  못했습니다. 새 세션을 여는 것이 확실합니다.

## 되지 않는 것

- **SSH 나 WSL 로 여는 세션**: 플러그인 설정에 넣은 서버 주소와 토큰이 그 세션에는 전달되지 않습니다. 그 PC 에서
  `scripts/setup-remote.sh` 를 한 번 실행해 연결과 훅을 직접 넣습니다(저장소 README 의 "SSH로 여는 원격 PC에서").

- **클라우드에서 도는 세션(웹의 Claude Code, 원격 세션)과 claude.ai 채팅**: Anthropic 쪽 서버에서 실행되므로
  사설 네트워크 안의 주소에는 닿지 못합니다. 서버가 인터넷에서 닿는 주소가 아니면 이 플러그인은
  **내 PC 에서 실행되는 세션**만 기록합니다.
- **Cowork**: 플러그인 설정 값을 묻지 않는 것으로 문서에 적혀 있어, 서버 주소와 토큰을 넣을 길이 없습니다.
- **서버에 닿지 않는 동안의 기록은 사라집니다.** 네트워크가 끊겼거나 서버가 꺼져 있으면 `curl` 이 2초 안에 포기하고
  그 훅의 내용은 버려집니다(작업은 방해하지 않습니다). 나중에 그 세션의 기록 파일을 가져오면 대부분 메울 수
  있습니다. 끊긴 동안에도 PC 에 보관했다가 보내려면 네이티브 플러그인([`../plugin-native/`](../plugin-native/README.md))을 씁니다.
- git 정보는 명령 출력에서 읽을 수 있는 만큼만 남습니다: Claude 가 실행한 `git commit` 의 커밋과 브랜치.
  세션 시작·끝 커밋, Claude 밖에서 고친 파일은 남지 않습니다(네이티브 플러그인은 남깁니다).

## 서버로 가는 것과 남는 것

- 훅 입력이 **그대로** 서버로 갑니다. 여기에는 Claude 가 쓴 파일 내용(Write 의 본문, Edit 의 바꾼 부분)과 명령
  출력이 들어 있습니다. 서버 주소가 `http://` 이면 평문으로 지나가므로, 믿을 수 있는 네트워크 밖에서는 `https://` 주소를 씁니다.
- 서버는 그중 프롬프트(앞 500자), 파일 경로, 명령과 종료 코드, 테스트 요약 한 줄, 커밋 제목, 마지막 답변의
  앞부분만 저장하고 **나머지는 버립니다.** 저장하기 전에 비밀값처럼 보이는 문자열을 가립니다.
- 토큰은 플러그인 설정에 저장됩니다(민감 값으로 표시해 두어 Claude Code 가 자격 증명 저장소에 둡니다).
  훅이 실행되는 순간에는 `curl` 의 인자로 전달되므로, 같은 PC 의 다른 사용자가 프로세스 목록에서 잠깐 볼 수
  있습니다. 혼자 쓰는 노트북을 전제로 한 선택입니다.
- 토큰이 새었다고 생각되면 서버에서 `worktrail token list` 로 번호를 확인해 `worktrail token remove --id <번호>` 로
  지웁니다. 그 토큰을 쓰던 PC 는 그때부터 기록도, 읽기도 하지 못합니다.

## 문제가 생기면

| 증상 | 볼 것 |
| --- | --- |
| 일지에 아무것도 안 생김 | 새 세션인지. 서버 주소에 닿는지. 서버에서 `worktrail capture list` 에 프로젝트가 "끔"·"대기" 인지 |
| 세션 시작 때 훅 오류가 보임 | 서버 주소와 토큰. 작업하는 PC 에서 `curl -I <서버 주소>/mcp` 의 첫 줄이 `405` 면 서버에는 닿은 것 |
| "정리해서 적어줘" 가 실패 | `/mcp` 에서 `journal` 서버가 연결되었는지. 토큰이 맞는지 |
| 프로젝트 이름이 이상함 | 이름은 작업 폴더 이름입니다. 한글·공백 폴더 이름은 Windows 에서 확인하지 못했습니다 |

터미널에서는 `claude --debug` 로 열면 훅과 MCP 연결 기록을 볼 수 있습니다.

## 확인하지 못한 것

Linux 에서 로그인하지 않은 Claude Code 2.1.335 로 확인한 것: 플러그인 검증 통과, `curl` 훅 실행, 설정 값(주소,
토큰)이 훅과 MCP 설정에 들어가는 것, SessionStart · UserPromptSubmit · SessionEnd 가 서버에 기록되는 것,
세션 시작 안내가 Claude 에게 전달되는 것, MCP 연결.

확인하지 못한 것:

- **Claude 앱의 업로드 화면.** zip 을 올리는 과정, 설정 값을 묻는 화면, 계정으로 동기화된 플러그인이 다른 PC
  에서 설정 값을 어떻게 받는지.
- **Windows 와 macOS.** `curl.exe` 로 훅이 도는지, 한글이나 공백이 든 폴더 경로가 헤더로 제대로 가는지
  (안 가면 서버는 훅 입력의 `cwd` 로 프로젝트 이름을 정합니다), PowerShell 가져오기 스크립트(실행해 보지 못함).
- **로그인한 세션에서의 PostToolUse · PostToolUseFailure · Stop · PreCompact 훅.** 서버 쪽은 문서의 입력
  형식과 실제 세션 기록 파일의 구조로 시험했지만, 실제 세션에서 보내 보지는 못했습니다.
- "진행 내용 정리해서 적어줘" 에 Claude 가 `journal_note` 를 실제로 부르는지, 도구 허용 창이 어떻게 뜨는지.
- Claude Code 2.1.335 가 아닌 버전의 세션 기록 파일(형식이 바뀌면 가져오기가 일부를 놓칠 수 있습니다. 모르는
  줄은 건너뛰고 멈추지 않습니다).
- 실행 중인 세션에서 플러그인을 다시 읽히기.

## 구성

```
plugin/
  .claude-plugin/plugin.json        매니페스트와 설정 항목(server_url, server_token)
  .claude-plugin/marketplace.json   이 폴더를 로컬 마켓플레이스로 쓰기 위한 파일 (앱 업로드용 zip 에는 없음)
  hooks/hooks.json                  일곱 가지 훅 → curl 로 POST /api/v1/ingest/claude-code/hook
  .mcp.json                         HTTP MCP 서버 (<서버 주소>/mcp): journal_note, journal_memo,
                                    journal_pause, create_import_ticket 와 문서·일지 도구
                                    (workspace_search, doc_list, doc_read, doc_edit, doc_write,
                                    doc_create, journal_read, task_list)
  skills/wrap, note, pause, import  /worktrail-journal:wrap, :note, :pause, :import
```

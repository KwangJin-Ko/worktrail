# Claude Code 훅·플러그인 계약 확인 기록

`kjko-workspace-hook` 과 이 플러그인이 기대는 Claude Code 동작을 **공식 문서에서 확인한 것**과
**확인하지 못한 것**으로 나눠 적는다. 확인일: 2026-12-09.

확인 방법: 공식 문서의 마크다운 원본(`https://code.claude.com/docs/en/<page>.md`)을 내려받아
직접 읽었다. 실제 Claude Code 세션에서 돌려 본 것은 **하나도 없다**(이 작업에서는 실제
Claude Code 설정을 건드리거나 세션을 시작하는 것이 금지되어 있었다). 따라서 아래 "문서에서 확인"은
"문서에 그렇게 적혀 있다"는 뜻이지 "설치된 버전에서 그렇게 동작하는 것을 봤다"는 뜻이 아니다.
마지막 절에 실제 세션에서 확인할 항목을 모아 두었다.

읽은 문서:

| 주제 | URL |
| --- | --- |
| 훅 레퍼런스 | https://code.claude.com/docs/en/hooks |
| 플러그인 구성 요소 | https://code.claude.com/docs/en/plugins/components |
| 플러그인 매니페스트 | https://code.claude.com/docs/en/plugins/manifest-reference |
| 플러그인 만들기 | https://code.claude.com/docs/en/plugins/create |
| 플러그인 설치 | https://code.claude.com/docs/en/plugins/install |
| 플러그인 CLI | https://code.claude.com/docs/en/plugins/cli-reference |
| 마켓플레이스 | https://code.claude.com/docs/en/plugins/marketplace-reference , https://code.claude.com/docs/en/plugins/create-marketplace |
| 플러그인 로딩 | https://code.claude.com/docs/en/plugins/loading |
| MCP | https://code.claude.com/docs/en/mcp |
| 스킬 | https://code.claude.com/docs/en/skills |
| 환경 변수 | https://code.claude.com/docs/en/env-vars |

## 1. 문서에서 확인한 것

### 1.1 훅 입력(stdin JSON) 공통 필드

`session_id`, `prompt_id`, `transcript_path`, `cwd`, `scratchpad_dir`, `permission_mode`, `effort`,
`hook_event_name`. 서브에이전트 안에서 실행된 훅에는 `agent_id`, `agent_type` 이 붙는다.

kjko-workspace-hook 이 쓰는 것: `session_id`, `cwd`, `hook_event_name`, `agent_id`(있으면 파일 수정에
`agent: true` 표시). 나머지는 읽지 않는다. `transcript_path` 는 읽지도 저장하지도 않는다.

### 1.2 이벤트별 필드와 kjko's workspace 이벤트 대응

| Claude Code 이벤트 | 문서에 있는 필드 | kjko's workspace 이벤트 `kind` | 담는 내용 |
| --- | --- | --- | --- |
| `SessionStart` | `source` (`startup` `resume` `clear` `compact` `fork`), `model`, `agent_type`, `session_title` | `session_start` | `project`, `git_root_name`, `branch`, `head_sha`, `source`, `model` |
| `UserPromptSubmit` | `prompt`, `session_title` | `prompt` | `text` (가린 뒤 500자) |
| `PostToolUse` (`Edit` `Write`) | `tool_name`, `tool_input.file_path`, `tool_response`, `tool_use_id`, `duration_ms` | `file_edit` | `path`(프로젝트 기준 상대 경로), `tool`, `agent`. **파일 내용은 버린다** |
| `PostToolUse` (`Bash`) | `tool_input.command`, `tool_input.description`, `tool_response.stdout` / `stderr` / `interrupted` / `isImage` | `bash` | `command`(가린 뒤 300자), `description`, 테스트 명령이면 `test: {status, summary}`. **출력은 요약 한 줄만 남긴다** |
| `PostToolUseFailure` (`Bash`) | `tool_name`, `tool_input`, `tool_use_id`, `error`, `is_interrupt`, `duration_ms` | `bash_failed` | `command`, `exit_code`, `error_first_line`(200자), `is_test` |
| `PreCompact` | `trigger` (`manual` `auto`), `custom_instructions` | `compact` | `{}` |
| `Stop` | `stop_hook_active`, `last_assistant_message`, `background_tasks`, `session_crons` | `stop` | `last_assistant_message`(가린 뒤 4000자), `git_status`, `head_sha`, `commits` |
| `SessionEnd` | `reason` (`clear` `resume` `logout` `prompt_input_exit` `other`) | `session_end` | `reason` |

문서에 적힌 세부 사항 중 코드가 기대는 것:

- 실패한 Bash 호출의 `error` 는 첫 줄이 `Exit code N` 이다. 긴 문자열은 가운데가
  `... [N characters truncated] ...` 로 잘린다. → `exit_code` 는 첫 줄에서 뽑고, 테스트 요약 줄은
  잘린 문자열의 앞뒤 어디에 있어도 찾도록 줄 단위로 훑는다.
- "실패한 호출에서는 `tool_response` 가 오류 문자열이다." → `PostToolUse` 로 문자열 응답이 오고
  `Exit code N`(N≠0)으로 시작하면 `bash_failed` 로 기록한다.
- `Stop` 은 사용자가 중단(인터럽트)했을 때는 실행되지 않는다.
- `PreCompact` 의 stdout 은 압축 지시문으로 쓰인다. → 이 훅에서는 **아무것도 출력하지 않는다**.
- `SessionEnd` 는 결정 제어가 없고 기본 제한 시간이 1.5초다(플러그인 훅의 `timeout` 으로 늘어나지
  않는다. `CLAUDE_CODE_SESSIONEND_HOOKS_TIMEOUT_MS` 로만 바뀐다). → 이 훅은 파일에 한 줄 쓰고
  전송은 분리된 프로세스에 맡긴 뒤 바로 끝난다.

### 1.3 훅 실행 방식

- `type: "command"` 훅에 `args` 가 있으면 셸 없이 직접 실행(exec form)하고, 없으면 셸로 실행한다.
  경로 치환(`${CLAUDE_PLUGIN_ROOT}`)과 함께 쓸 때는 exec form 을 권한다. Windows 에서는 exec form 이
  실제 `.exe` 를 요구한다. → `hooks/hooks.json` 은 exec form 을 쓴다.
- 종료 코드 0 = 성공, stdout 이 JSON 이면 적용. 종료 코드 2 = 차단. → kjko-workspace-hook 은 무슨 일이 있어도
  0 으로 끝나고 오류는 `<상태 폴더>/hook.log` 에만 적는다. stdout 에 쓰는 것은 `SessionStart` 의 안내
  (1.4.1)와, `auto` / `nudge` 방식일 때 `Stop` 의 요청(1.4.2)뿐이다.
- "백그라운드 프로세스를 시작하는 훅": 자식의 stdout/stderr 를 돌려놓지 않으면 훅이 최대 10초
  걸린 것으로 처리된다. → 분리 전송 프로세스는 stdin/stdout/stderr 를 모두 null 로 연다.
- 플러그인 훅 파일은 `hooks/hooks.json`, 최상위에 `"hooks"` 키(선택 `description`).
- `${CLAUDE_PLUGIN_ROOT}`, `${CLAUDE_PLUGIN_DATA}`, `${CLAUDE_PROJECT_DIR}` 는 훅 설정에서 치환되고,
  훅 프로세스와 stdio MCP 서버 프로세스에 환경 변수로도 전달된다(Bash 도구 환경에는 없다).
  `CLAUDE_PLUGIN_DATA` 는 플러그인 제거 시 삭제된다. → 보관함은 여기에 두지 않고 OS 상태 폴더에 둔다.

### 1.4 서술을 쓰는 방법: 기본은 요청할 때, Stop 훅은 선택

서술(요약 / 한 일 / 최종 선택과 이유 / 테스트 / 남은 일)은 `narrative.mode` 에 따라 쓰인다.

| `narrative.mode` | 누가 시작하나 | Stop 훅 출력 |
| --- | --- | --- |
| `manual` (기본. 예전 이름 `off` 도 같은 뜻) | 사용자가 세션에서 요청("진행 내용 정리해서 적어줘", "업무일지 작성해줘", "오늘 작업 기록해줘", "일지 정리") 하거나 `/kjko-workspace-journal:wrap` | **없음** |
| `auto` | 위에 더해, 작업이 끝날 때 Stop 훅이 Claude 에게 요청 | 아래 1번 또는 2번 |
| `nudge` | 사용자가 요청. Stop 훅은 사용자에게 안내만 | `{"systemMessage": "..."}` |

기본 방식에서 Stop 훅은 stdout 에 아무것도 쓰지 않으므로 턴이 더 생기지 않고 화면에 안내도 뜨지 않는다.
모르는 값은 `manual` 로 읽는다(턴을 더 쓰는 방식이 실수로 켜지지 않게).

**요청이 도구 호출로 이어지게 하는 세 가지 문구** (같은 예시 문장을 쓴다):

1. `SessionStart` 훅의 `additionalContext` (아래 1.4.1).
2. MCP 서버의 `instructions` 와 `journal_note` 도구의 `description`: "사용자가 일지 작성을 요청했을 때
   한 번 호출한다 ... 요청이 없으면 작업 단위가 끝나도 스스로 호출하지 않는다 ... 세션 전체를 정리한다".
3. `wrap` 스킬의 `description`(Claude 가 스킬을 고를 때 읽는 문구)과 본문.

#### 1.4.1 SessionStart 의 `additionalContext`

훅 레퍼런스 "SessionStart decision control" 에서 확인한 것:

- `{"hookSpecificOutput": {"hookEventName": "SessionStart", "additionalContext": "..."}}` 의
  `additionalContext` 는 "대화가 시작될 때, 첫 프롬프트 앞에서 Claude 의 컨텍스트에 더해지는 문자열"이다.
  (SessionStart 는 그냥 stdout 에 쓴 글도 컨텍스트에 더해지지만, JSON 형식을 쓴다.)
- `SessionStart` 는 `startup`, `resume`, `clear`, `compact`, `fork` 모두에서 실행된다.
- 내용은 시스템 리마인더로 감싸져 전달된다. 10,000자를 넘으면 파일로 빠지고 2,000자 미리보기만 들어간다.
- "명령조의 시스템 지시보다 사실 서술로 쓰라"고 권한다. 여러 훅이 같은 이벤트에 `additionalContext` 를
  돌려주면 Claude 는 그 값을 모두 받는다.

그래서 kjko-workspace-hook 은 **기록을 켠 프로젝트의 세션에서만**, 모든 `SessionStart` 에 약 600자의 한국어
안내를 출력한다. 내용: 이 프로젝트의 세션은 업무일지로 기록된다 / 사실은 훅이 자동으로 남긴다 /
서술은 `mcp__plugin_kjko-workspace-journal_journal__journal_note` 로 쓰고 사용자가 요청할 때만 호출한다(예시
문장 네 개) / 호출할 때는 세션 전체를 다섯 칸으로 정리한다 / `session_id` 값. 압축(`compact`) 뒤에는
앞의 안내가 컨텍스트에서 사라졌을 수 있으므로 시작 종류를 가리지 않고 다시 출력한다. 기록하지 않는
프로젝트, 중지(`pause`)한 세션에서는 출력하지 않는다. `narrative.session_hint: false` 로 끌 수 있다.

#### 1.4.2 Stop 훅으로 요청하는 방법 (`auto` 에서만)

문서에 있는 방법은 두 가지다.

1. `{"decision": "block", "reason": "..."}` — Claude 가 멈추지 않고 `reason` 을 지시로 받아 계속한다.
2. `{"hookSpecificOutput": {"hookEventName": "Stop", "additionalContext": "..."}}` — 문서 표현으로
   "멈추기 전에 Claude 에게 지시를 하나 더 주려면 `additionalContext` 로 돌려준다". 화면에는
   "Stop hook says: ..." 로 보인다. `additionalContext` 는 10,000자 제한이고, 명령조의 시스템 지시보다
   사실 서술로 쓰라고 권한다.

`auto` 의 기본은 2번(`narrative.mechanism = "context"`)이다. 설정 파일에서 `"block"` 으로 바꾸면 1번을 쓴다.

무한 반복 방지: 문서에 따르면 Stop 훅 때문에 이어진 턴의 다음 Stop 입력에는
`stop_hook_active: true` 가 오고, 연속 8회에서 강제로 끊긴다(`CLAUDE_CODE_STOP_HOOK_BLOCK_CAP`).
kjko-workspace-hook 은 `stop_hook_active` 가 참이면 요청하지 않고, 추가로 다음 조건을 모두 만족할 때만 요청한다.

- `narrative.mode` 가 `auto`(또는 안내만 하는 `nudge`)
- 마지막 서술 이후 파일 수정이나 테스트 실행이 한 번 이상 있음
- 마지막 요청과 마지막 서술이 모두 `narrative.interval_minutes`(기본 30분)보다 오래됨.
  단, 세션의 첫 요청은 기다리지 않는다

### 1.5 플러그인 구조

- 매니페스트 `.claude-plugin/plugin.json`, 필수 필드는 `name` 뿐. 모르는 최상위 키는 무시된다.
- 스킬: `skills/<이름>/SKILL.md`, 호출은 `/<플러그인>:<스킬>` → `/kjko-workspace-journal:wrap`, `/kjko-workspace-journal:note`,
  `/kjko-workspace-journal:pause`. frontmatter `description`, `argument-hint`, `allowed-tools`,
  `disable-model-invocation`. 본문 치환 `$ARGUMENTS`, `${CLAUDE_SESSION_ID}`.
- 플러그인 `bin/` 폴더는 Bash 도구의 PATH 에 들어간다. → 스킬에서 `kjko-workspace-hook note`, `kjko-workspace-hook pause` 를
  경로 없이 부른다.
- MCP: 플러그인 루트의 `.mcp.json` (`{"mcpServers": {"<이름>": {"command", "args"}}}`). 서버는
  `plugin:<플러그인>:<서버>` 로 보이고 도구 이름은 `mcp__plugin_<플러그인>_<서버>__<도구>` 다.
  → 이 플러그인의 도구 전체 이름은 `mcp__plugin_kjko-workspace-journal_journal__journal_note`.
- 설치: `claude --plugin-dir <폴더>`(한 세션), 또는 `claude plugin marketplace add <폴더>` 뒤
  `claude plugin install <플러그인>@<마켓플레이스>`(기본이 사용자 범위). 마켓플레이스 파일
  `.claude-plugin/marketplace.json` 은 `name`, `owner`, `plugins[{name, source}]` 가 필요하고 플러그인이
  마켓플레이스 루트에 있으면 `"source": "./"` 를 쓸 수 있다.
- 로컬 경로로 추가한 마켓플레이스의 상대 경로 플러그인은 캐시에 복사되지 않고 원래 폴더에서 바로
  로드된다(plugins/loading "In-place and copied plugins"). `CLAUDE_PLUGIN_ROOT` 도 원래 폴더를
  가리킨다. → `scripts/install-plugin.sh` 로 `bin/kjko-workspace-hook` 을 다시 만들면 다음 세션부터 반영된다.
- `claude plugin validate <폴더>` 가 매니페스트의 공식 검사 도구다. **이 작업에서는 실행하지 않았다.**

### 1.6 세션 ID를 MCP 서버가 아는 방법

`CLAUDE_CODE_SESSION_ID` 환경 변수(env-vars 문서): Bash 도구, 훅, stdio MCP 서버 하위 프로세스에
설정된다. 단 "MCP 서버 프로세스는 시작될 때 받은 ID 를 계속 가진다" — `/clear` 뒤에는 옛 ID 가 되고,
`--continue` / `--resume` 로 시작하면 시작 시점의 ID 일 수 있다.

그래서 `journal_note` 는 세션을 다음 순서로 정한다.

1. 도구 인자 `session_id` (`SessionStart` 안내, Stop 훅 요청문, `wrap` 스킬이 현재 세션 ID 를 알려
   준다). 그 세션이 보관함에 있어야 한다.
2. 환경 변수 `CLAUDE_CODE_SESSION_ID`. 그 세션이 보관함에 있고, 중지되지 않았고, 마지막 이벤트가
   `session_end` 가 아닐 때만(옛 ID 를 거르기 위해).
3. `CLAUDE_PROJECT_DIR` 이 속한 프로젝트에서 가장 최근에 기록된(12시간 이내, 중지되지 않은) 세션.

셋 다 실패하면 오류 결과(`isError: true`)를 돌려주고 아무것도 기록하지 않는다. `session_id` 인자는
계약(설계 7.2)의 서술 필드에 더한 선택 인자이며 서버로는 전송되지 않는다.

MCP 프로토콜: JSON-RPC 2.0, 줄 단위 stdio. 지원 버전 `2025-11-25`, `2025-06-18`, `2025-03-26`,
`2024-11-05`. 모르는 버전을 받으면 `2025-11-25` 로 답한다.

## 2. 문서에 없어서 가정한 것

| 가정 | 대비 |
| --- | --- |
| `NotebookEdit` 의 `tool_input` 필드 이름(훅 문서에 표가 없음) | `file_path`, `notebook_path`, `path` 순으로 찾는다 |
| `MultiEdit`, `PowerShell` 도구가 지금도 있는지 | 매처에 넣어 두었고 있으면 `Edit` / `Bash` 와 같게 처리한다. 없어도 해가 없다 |
| 재개(`resume`)한 세션이 같은 `session_id` 를 쓰는지 | 어느 쪽이든 동작한다. ID 가 바뀌면 새 일지 칸이 된다. 같은 ID 면 끝났던 칸이 다시 "진행 중"이 된다 |
| 입력을 읽지 않고 끝나는 훅을 Claude Code 가 문제 삼는지 | 기록 대상 프로젝트가 하나도 없을 때도 stdin 을 끝까지 읽고(해석은 하지 않는다) 끝난다 |
| `HOME` 이 없는 환경에서 훅이 실행될 때 | 설정/상태 폴더를 정할 수 없으면 아무 데도 쓰지 않고 0 으로 끝난다(현재 폴더로 대신하지 않는다) |
| 세션 중간에 `enable` 한 경우 | `SessionStart` 를 못 봤으므로 첫 이벤트 앞에 `source: "mid_session"` 인 `session_start` 를 만들어 넣는다 |
| 모든 입력 필드 | 전부 선택 사항으로 읽는다. 없거나 형이 다르면 그 부분만 빼고 기록한다. JSON 이 아니면 조용히 끝난다 |
| `hook_event_name` 과 명령 인자가 다를 때 | 입력의 `hook_event_name` 을 따른다. 모르는 이벤트는 무시한다 |
| 구버전이 `args` 를 무시하고 `command` 만 실행할 때 | 인자 없이 실행되고 stdin 이 파이프면 `hook_event_name` 으로 이벤트를 정한다 |

## 3. 실제 Claude Code 세션에서 확인해야 하는 것

아래는 문서만으로는 알 수 없고, 플러그인을 설치한 실제 세션에서 한 번씩 봐야 한다.
확인 방법은 대부분 `kjko-workspace-hook status`, `kjko-workspace-hook render --today`, `<상태 폴더>/hook.log` 를 보는 것이다.

1. **`claude plugin validate plugin-native/`** 이 경고 없이 통과하는지(`displayName`, exec form `args` 포함).
2. 설치된 버전이 훅의 **exec form(`args`)** 을 지원하는지. 지원하지 않으면 `command` 만 실행되어도
   동작하도록 해 두었지만(2절 마지막 줄) 실제로 그런지 보지 못했다.
3. 각 이벤트의 **실제 stdin 모양**이 1.2절과 같은지. 특히 `PostToolUseFailure` 의 `error` 첫 줄,
   Bash `tool_response` 의 `stdout`, `NotebookEdit` 입력.
4. **요청할 때 쓰는 경로(기본 방식)**: 기록을 켠 프로젝트에서 세션을 시작하고 파일을 하나 고친 뒤
   "진행 내용 정리해서 적어줘"라고 했을 때 Claude 가 `journal_note` 를 한 번 부르는지, 인자가 세션
   전체를 다루는지, `session_id` 가 맞는지. 그리고 **요청하지 않았을 때는 부르지 않는지**(여러 번
   멈추는 동안 한 번도 부르지 않아야 한다). `SessionStart` 의 `additionalContext` 가 실제로 컨텍스트에
   들어가는지는 세션에서 "이 프로젝트의 업무일지 안내가 보이느냐"고 물어 확인할 수 있다.
   `/clear` 와 `/compact` 뒤에도 같은지 본다.
5. **`auto` 방식을 켰을 때** Stop 훅의 `additionalContext` 가 설치된 버전에서 실제로 Claude 를 한 턴 더
   움직여 `journal_note` 를 부르게 하는지. 안 되면 설정 파일에서 `narrative.mechanism` 을 `"block"`
   으로 바꾼다. 그 뒤의 Stop 입력에 `stop_hook_active: true` 가 오는지(오지 않아도 30분 간격 제한이
   반복을 막는다).
6. MCP 도구 이름이 정말 `mcp__plugin_kjko-workspace-journal_journal__journal_note` 인지, 권한 확인 창이 뜨는지
   (뜬다면 한 번 "항상 허용"이 필요하다).
7. `${CLAUDE_SESSION_ID}` 가 스킬 본문에서 치환되는지, MCP 서버 프로세스에 `CLAUDE_CODE_SESSION_ID` 와
   `CLAUDE_PROJECT_DIR` 이 실제로 전달되는지.
8. **분리된 전송 프로세스가 Claude Code 종료 뒤에도 살아남는지**, 특히 `SessionEnd`. Linux 에서
   부모 프로세스 그룹을 죽여도 살아남는 것은 확인했지만(새 세션으로 분리), Claude Code 가 훅의
   자식을 다른 방식으로 정리하는지는 모른다. 죽더라도 기록은 보관함에 남고 다음 `SessionStart` 때 전송된다.
9. 스킬의 `allowed-tools: Bash(kjko-workspace-hook note *)` 표기가 권한 확인 없이 통과하는지, 플러그인 `bin/` 이
   실제로 Bash 도구 PATH 에 있는지.
10. **Windows / macOS**: 이 PC(Linux)에서만 빌드하고 실행했다. Windows 용 코드(`cfg(windows)`:
    분리 실행 플래그, `%APPDATA%` 경로)는 컴파일해 보지 못했다. Windows 에서는 `kjko-workspace-hook.exe` 를
    `plugin-native/bin/` 에 두어야 하고, exec form 이 확장자 없는 `bin/kjko-workspace-hook` 을 `.exe` 로 찾아 주는지도
    확인이 필요하다.

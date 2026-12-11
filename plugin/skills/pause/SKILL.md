---
description: 이 Claude Code 세션의 kjko's workspace 업무일지 기록을 중지하거나 다시 시작합니다.
argument-hint: "[resume]"
disable-model-invocation: true
---

이 세션의 kjko's workspace 업무일지 기록을 켜고 끕니다. 인자: $ARGUMENTS

`mcp__plugin_kjko-workspace-journal_journal__journal_pause` 도구를 한 번 호출합니다.

- 인자가 없으면 기록을 **중지**합니다: `session_id` 에 `${CLAUDE_SESSION_ID}` 를 넣습니다.
- 인자가 `resume` 이면 기록을 **다시 시작**합니다: `session_id` 에 `${CLAUDE_SESSION_ID}`, `resume` 에 `true` 를 넣습니다.

도구가 답한 결과를 한 줄로 알려 주세요.

중지는 이 세션에만 적용되고, 이미 기록된 내용은 지워지지 않습니다. 중지한 동안에도 훅은 서버로 전송되지만 서버가 받아서 버립니다. 프로젝트 전체의 기록을 끄려면 서버에서 `kjko-workspace capture set <프로젝트 이름> off` 를 실행합니다.

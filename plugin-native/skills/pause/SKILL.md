---
description: 이 Claude Code 세션의 kjko's workspace 업무일지 기록을 중지하거나 다시 시작합니다.
argument-hint: "[resume]"
disable-model-invocation: true
allowed-tools: Bash(kjko-workspace-hook pause *) Bash(kjko-workspace-hook resume *)
---

이 세션의 kjko's workspace 업무일지 기록을 켜고 끕니다. 인자: $ARGUMENTS

- 인자가 없으면 기록을 **중지**합니다. Bash 도구로 실행하세요.

```bash
kjko-workspace-hook pause --session "${CLAUDE_SESSION_ID}"
```

- 인자가 `resume` 이면 기록을 **다시 시작**합니다.

```bash
kjko-workspace-hook resume --session "${CLAUDE_SESSION_ID}"
```

실행 결과를 한 줄로 알려 주세요. 중지는 이 세션에만 적용되고, 이미 기록된 내용은 지워지지 않습니다. 프로젝트 전체의 기록을 끄려면 터미널에서 `kjko-workspace-hook disable` 을 실행합니다.

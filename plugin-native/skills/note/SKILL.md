---
description: 오늘 kjko's workspace 업무일지에 직접 쓴 메모 한 칸을 추가합니다. 사용자가 "일지에 메모해 줘", "이거 오늘 일지에 적어 둬"라고 할 때 사용합니다.
argument-hint: "메모 내용"
allowed-tools: Bash(kjko-workspace-hook note *)
---

사용자의 메모를 오늘 kjko's workspace 업무일지에 추가합니다.

메모 내용: $ARGUMENTS

1. 메모 내용이 비어 있으면 무엇을 적을지 사용자에게 물어봅니다.
2. Bash 도구로 아래처럼 실행합니다. 따옴표나 특수문자가 깨지지 않도록 내용은 표준입력(heredoc)으로 넘깁니다. 첫 줄이 제목이 됩니다.

```bash
kjko-workspace-hook note - <<'KJKO_NOTE'
(메모 내용을 그대로)
KJKO_NOTE
```

3. 출력된 결과를 한 줄로 알려 줍니다. 서버에 연결하지 못하면 메모는 로컬에 보관되고 다음 전송 때 일지에 추가됩니다.

메모는 사용자가 한 말을 그대로 적습니다. 내용을 바꾸거나 덧붙이지 않습니다. 토큰이나 비밀번호가 들어 있으면 적지 말고 사용자에게 알려 주세요.

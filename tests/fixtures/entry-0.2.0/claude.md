---
description: Run a super-code job - agree the work, then build it, check it, clean it up and commit it
argument-hint: <what you want done>
allowed-tools: Bash(super-code start:*), Bash(super-code orchestrators:*), Bash(super-code packets:*), Bash(super-code sessions:*), Bash(super-code inbox:*), Bash(super-code message:*)
---

```!
super-code start --vendor claude <<'SUPER_CODE_REQUEST'
$ARGUMENTS
SUPER_CODE_REQUEST
```

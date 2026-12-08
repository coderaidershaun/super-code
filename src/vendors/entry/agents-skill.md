---
name: super-code
description: Run a super-code job from the person's request - agree the work, then build it, check it, clean it up and commit it. Use when the person types /super-code or $super-code with a request.
---

First run `super-code start` with the person's request on stdin, exactly as they wrote it after the command name:

```
super-code start <<'SUPER_CODE_REQUEST'
<the request>
SUPER_CODE_REQUEST
```

It calls other agents, so if your sandbox blocks it, ask to run it outside the sandbox.

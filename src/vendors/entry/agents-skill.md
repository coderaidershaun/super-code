---
name: super-code
description: Lead a new coding job or resume a saved job with resume N when a person types /super-code or $super-code with a request. Plan, delegate, verify and ask how to deliver the result. Agents already inside a Super Code job follow their assigned task instead.
---

First run `super-code start --from-skill` with the person's request on stdin, exactly as they wrote it after the command name:

```
super-code start --from-skill <<'SUPER_CODE_REQUEST'
<the request>
SUPER_CODE_REQUEST
```

It calls other agents, so if your sandbox blocks it, ask to run it outside the sandbox.

---
description: 'MANDATORY: execute same-group tasks as parallel Task() calls. delegate()
  is DEPRECATED. Sequential execution of independent tasks is a VIOLATION.'
label: parallel-subagent-rule
limit: 5000
project: opencode
read_only: false
scope: project
---

## Parallel Subagent Execution Rule (MANDATORY — User Directive 2026-03-18)

> `delegate()` is **DEPRECATED** — NEVER use it. ALL agents are invoked exclusively via `Task()`.

**RULE**: 같은 실행 그룹([G1], [G2] 등) 내의 독립적인 태스크는 하나의 Task()에 묶지 말고, **여러 개의 Task()를 동시에 병렬 호출**해야 한다. Running independent tasks sequentially is a **VIOLATION**. You **MUST** launch simultaneous `Task()` calls for independent work.

### Violation vs Correct Patterns

```
❌ VIOLATION: Task(A) → wait → Task(B)  (when A and B are independent)
✅ CORRECT:  Task(A) + Task(B) simultaneously

❌ VIOLATION: Single Task() with "do A and B"
✅ CORRECT:  Task(A) + Task(B) in parallel

❌ VIOLATION: delegate() for any agent
✅ CORRECT:  Task() for ALL agents
```

###  VIOLATION (하나의 subagent에 모든 G2 태스크를 넘김):
```
Task(subagent_type="dev", prompt="Execute all G2 tasks: T1, T2, T3, T4, T5")
```

###  CORRECT (같은 그룹의 독립 태스크를 별도 subagent로 동시 실행):
```
Task(subagent_type="dev", prompt="T1: app.js event listener cleanup")
Task(subagent_type="dev", prompt="T2: tree-viewer destroy()")
Task(subagent_type="dev", prompt="T3: WebSocket callback removal")
// 모두 동시에 호출 — 같은 파일을 건드리지 않는 한
```

### 의존성 규칙 (Dependency Rules)

- 같은 파일을 수정하는 태스크 → Sequential (하나의 Task에 묶거나 순차 실행)
- 다른 파일을 수정하는 독립 태스크 → **MUST be Parallel** (별도 Task() 동시 호출 — sequential은 **VIOLATION**)
- B가 A의 결과에 의존 → Sequential (A 완료 후 B — 의존성이 **PROVEN**일 때만 허용)
- `delegate()` 사용 → **NEVER** (DEPRECATED — `Task()` ONLY)

### 적용 시점
모든 향후 G1/G2/G3 실행 그룹에 **MANDATORY** 적용. 예외 없음.
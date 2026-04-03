---
description: Workflow rules for PDCA, plans, reports, and changelog
label: workflow-rules
limit: 5000
project: opencode
read_only: false
scope: project
---

## 작업 전후 필수 프로세스

### 작업 시작 전
1. `docs/plans/YYMMDDHHmm-<task-name>.md` 에 플랜 작성
2. PDCA 루프 실행: Plan → Do (delegate @dev) → Check (@qa) → Act (iterate max 3)

### PDCA 완료 후
3. PR 리뷰: `requesting-code-review` 스킬 사용

### 작업 완료 후
4. `docs/reports/YYMMDDHHmm-<task-name>.md` 에 lessons + 결과 정리
5. `CHANGELOG.md` 업데이트 (새 버전 섹션 상단 삽입)
6. `git commit -m "docs: ..."` 으로 문서 커밋

### 커밋 순서
- 구현 커밋 → 문서 커밋 (분리)
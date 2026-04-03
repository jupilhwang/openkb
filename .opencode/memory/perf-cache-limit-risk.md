---
description: PCA/SVM cache 20-item limit risk — may need adjustment for multi-user
  scenarios
label: perf-cache-limit-risk
limit: 5000
read_only: false
scope: project
---

## PERF-2 LRU Cache Limit — Future Risk

**Date**: 2026-03-21
**Context**: Tech Debt Phase 1에서 PCA/SVM 무제한 인메모리 캐시에 `_MAX_CACHE=20` FIFO 한도를 추가함.

### 현재 구현
- `pca.py`: `_MAX_PCA_CACHE = 20` — `_pca_results` + `_pca_projectors` 딕셔너리
- `svm.py`: `_MAX_SVM_CACHE = 20` — `_svm_models` + `_svm_learners` 딕셔너리
- `test_and_score.py`: `_MAX_EVAL_CACHE = 20` — 동일 패턴
- 삭제 방식: FIFO (`next(iter(dict))` 로 가장 오래된 항목 삭제)

### 잠재적 문제
- 20개 한도가 동시 사용자가 많은 환경에서 부족할 수 있음
- FIFO는 LRU가 아님 — 자주 사용하는 항목이 삭제될 수 있음 (진짜 LRU는 `OrderedDict.move_to_end()` 필요)
- 대규모 데이터셋의 PCA/SVM 결과는 메모리를 많이 차지하므로, 캐시 항목 크기 제한도 고려 필요

### 수정 시 체크리스트
1. `_MAX_*_CACHE` 값을 환경변수로 설정 가능하게 변경 (예: `PCA_CACHE_SIZE` env)
2. FIFO → 진짜 LRU (`collections.OrderedDict` + access시 `move_to_end`)
3. 메모리 기반 제한 추가 (항목 수 대신 총 메모리 바이트)
4. 관련 파일: `backend/app/widgets/pca.py`, `backend/app/widgets/svm.py`, `backend/app/widgets/test_and_score.py`
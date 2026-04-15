# remem 상태 확인 가이드

> remem의 메모리 블록, 문서 인덱스, 온보딩 상태를 확인하는 방법과
> 각 데이터 레이어의 아키텍처 차이를 정리한 실무 참조 문서.

---

## 1. 개요

remem은 두 가지 데이터 레이어를 운영한다:

- **메모리 블록** — 에러패턴, 선호도, 세션스냅샷, reflexion 등 에이전트가 명시적으로 저장한 구조화된 지식 단위. SQLite `memory.sqlite`에 저장.
- **문서 인덱스** — 프로젝트 코드/문서 파일의 FTS5 + BM25 + Semantic 인덱스. `index.sqlite` + `embeddings.sqlite`에 저장.

각각의 상태를 확인하는 명령어가 다르며, 혼동하기 쉬우므로 아래에 정리한다.

---

## 2. 상태 확인 명령어 총정리

| 궁금한 것 | 명령어 | 설명 |
|---|---|---|
| 메모리 블록 전체 통계 | `remem memory stats` | 블록 수, 용량, 평균 중요도, retention 건강도, 퍼지 대상 등 |
| 메모리 블록 목록 | `remem memory list [--limit N] [--scope project] [--tags '["tag"]']` | 저장된 블록 전체 또는 필터링 |
| 특정 블록 조회 | `remem memory get --label "블록명"` | 특정 메모리 블록 내용 확인 |
| 메모리 내용 검색 | `remem memory search --query "키워드"` 또는 `remem search --query "키워드" --collection memory` | 키워드 기반 메모리 검색 |
| 문서 인덱스 검색 | `remem search --query "키워드" --collection documents` | 인덱싱된 코드/문서 파일 검색 (MCP 서버 모드 필요) |
| 전체 검색 | `remem search --query "키워드" --collection all` | 메모리 + 문서 동시 검색 |
| 프로젝트 온보딩 상태 | `remem system check_onboarding` (MCP) 또는 `remem system check-onboarding` (CLI) | 온보딩 완료 여부 |
| 시스템 상태 | `remem system status` | Maintenance 스케줄, 프로젝트명 |
| 건강 점검 + 정리 | `remem memory consolidate` → `remem memory stats` | 중복 제거/decay 적용 후 상태 확인 |

---

## 3. Onboarding vs Document Indexing — 핵심 구분

remem의 세 가지 백그라운드 프로세스는 **대상, 트리거, 저장 위치**가 모두 다르다. 이 구분을 정확히 이해해야 상태 확인 시 혼동이 없다.

### Document Indexing (문서 인덱싱) — ✅ 자동

MCP 서버 시작 시 `_background_index()`가 FTS5 + BM25 + Semantic 인덱스를 빌드한다.

이후 `watcher.py`가 `watchdog` 라이브러리로 파일 시스템을 실시간 감시:

- `on_created` → 새 파일 자동 인덱싱
- `on_modified` → 변경된 파일 재인덱싱
- `on_deleted` → 삭제된 파일 인덱스에서 제거

**대상 파일**: `INDEXED_EXTENSIONS`에 해당하는 확장자만 (.py, .ts, .md 등)

**제외 디렉토리**: `EXCLUDED_DIRS` — `node_modules`, `.git`, `__pycache__`, `.venv`, `dist`

이 데이터는 `remem search --collection documents`로 검색 가능.

### Onboarding (프로젝트 온보딩) — ❌ 수동, 1회성

`remem system onboarding` 명령으로 수동 실행한다.

프로젝트 루트를 스캔해서 메타데이터 요약본을 생성:

- 프로젝트 타입 감지 (python / nodejs / go / rust / java)
- 주요 디렉토리 (src, tests, docs 등)
- 파일 확장자별 분포
- README 요약
- 빌드/테스트 명령어 (`pyproject.toml`, `package.json`, `Makefile`에서 추출)
- 설정 파일 목록

**결과물**: 2개의 메모리 블록

- `project-overview` — 프로젝트 타입, 구조, 파일 분포
- `project-conventions` — 빌드 명령어, 설정 파일

**현재 한계**: 자동 갱신 안 됨. 프로젝트 구조가 크게 바뀌면 수동 재실행 필요.

### Maintenance (유지보수) — ✅ 자동 (30분 간격)

`MaintenanceScheduler`가 30분마다 자동 실행:

- 메모리 블록의 decay 적용
- 중복 제거
- 용량 관리

수동 트리거: `remem system maintenance`

### 비교 테이블

| 구분 | 문서 인덱싱 | 온보딩 | 메인터넌스 |
|---|---|---|---|
| **대상** | 코드/문서 파일 내용 | 프로젝트 구조 메타데이터 | 메모리 블록 |
| **자동 여부** | ✅ 자동 (watchdog) | ❌ 수동 | ✅ 자동 (30분) |
| **트리거** | 서버 시작 + 파일 변경 | 사용자 명령 | 타이머 |
| **저장 위치** | FTS5/임베딩 DB | 메모리 블록 2개 | 메모리 블록 |
| **검색 방법** | `search --collection documents` | `memory get --label project-overview` | `memory stats` |

---

## 4. 알려진 개선점 (Known Gaps)

- **온보딩 자동화 미구현**: 서버 최초 시작 시 `project-overview` 블록이 없으면 자동 실행하는 로직 필요
- **프로젝트 구조 변경 감지 후 자동 re-onboarding 미구현**: watchdog은 파일 내용 변경만 감시하며, 디렉토리 구조 변경에 따른 온보딩 재실행은 지원하지 않음
- **`remem system status`에 문서 인덱스 통계 미표시**: 인덱싱된 파일 수, 임베딩 수 등이 status 출력에 포함되지 않음

---

## 5. 빠른 참조 (Quick Reference)

```bash
# 전체 상태 한눈에 보기
remem memory stats
remem system status

# 프로젝트 첫 셋업 (1회)
remem system onboarding

# 정기 건강 점검
remem memory consolidate
remem memory stats

# 특정 내용 찾기
remem memory search --query "KIS API"
remem memory list --tags '["error-pattern"]'
```

# openkb 메모리 아키텍처 (구현 현황)

브랜치 `feat/memory-graph-dedup-reasoning` 기준. 이 문서는 **구현된 것**만 다룬다. 설계 배경과 외부 글(u/pauliusztin의 지식 그래프 메모리)과의 비교는 [`memory-pipeline.md`](memory-pipeline.md)에 있다.

다이어그램은 Mermaid로 작성했다. GitHub과 대부분의 마크다운 뷰어에서 바로 렌더링된다.

## 1. 한눈에 보기

메모리 블록은 하나의 SQLite DB에 저장된다. 이번 변경은 네 가지를 더했다.

| 영역 | 내용 | 코드 |
|---|---|---|
| 쓰기 시점 dedup | 새 블록을 저장하기 전에 이름 해석(alias)과 내용 중복 판정을 거쳐 `새 블록` / `검토 대기` / `병합`으로 나눈다 | `memory_blocks/dedup.rs` |
| 그래프 계층 | `related_to` JSON과 시스템 엣지를 하나의 뷰(`memory_links`)로 묶어 backlink, 다단계 탐색, supersede를 제공한다 | `memory_blocks/graph.rs` |
| 추론 trace | 에이전트가 무엇을 시도했고 성공했는지 구조화해 남기고 `before_task`/`on_failure` recall에 넣는다 | `memory_blocks/trace.rs` |
| 임베딩 캐시 | 블록별 임베딩을 저장해 쓰기마다 다시 계산하지 않는다 | `memory_blocks/embedding_cache.rs` |

## 2. 전체 구조

```mermaid
flowchart LR
    subgraph Clients["호출자"]
        MCP["MCP 도구<br/>memory / openkb_memory"]
        CLI["CLI<br/>openkb memory set"]
        HOOK["훅 / 세션 종료<br/>consolidate"]
    end

    subgraph Server["openkb 서버 (프로세스 1개)"]
        H["handlers/memory.rs<br/>set · distill · supersede<br/>review · dismiss · recall"]
        WB["write_block()<br/>dedup_lock 로 직렬화"]
        DS["dedup_scores()<br/>캐시 → 임베딩 → 문자 유사도"]
    end

    subgraph Store["MemoryBlockStore (memory_blocks/)"]
        DD["dedup.rs<br/>해석 + 3단계 판정"]
        GR["graph.rs<br/>링크 · 탐색 · supersede"]
        TR["trace.rs<br/>추론 trace 검증"]
        CO["consolidation.rs<br/>정리 6단계"]
        RC["recall.rs<br/>트리거별 recall"]
    end

    DB[("SQLite<br/>memory_blocks<br/>memory_edges<br/>memory_embeddings<br/>memory_links (view)")]
    EMB["임베딩 서버<br/>(OpenAI 호환)"]
    CFG["config/defaults.toml<br/>[memory.dedup]"]

    MCP --> H
    HOOK --> CO
    H --> WB --> DS
    DS -. "미스만 요청<br/>예산 5초" .-> EMB
    WB --> DD
    CLI --> DD
    H --> GR
    H --> RC
    H --> CO
    DD --> DB
    GR --> DB
    TR --> DB
    CO --> DB
    RC --> DB
    DS --> DB
    CFG -. "시작 시 1회 로드" .-> Server
    CFG -. "실행 시 로드" .-> CLI
```

핵심 규칙:

- **쓰기 경로는 하나다.** MCP `set`과 `distill`은 `write_block`을 거치고, CLI `memory set`은 `write_with_lexical_dedup`을 거친다. 둘 다 같은 `write_deduped` 판정 로직을 쓴다.
- **저장소는 동기, 임베딩은 비동기다.** 판정에 필요한 점수는 호출자가 계산해서 넘기므로 저장소 코드는 네트워크를 모른다.
- **store 락은 임베딩 호출 중에 잡지 않는다.** 대신 별도의 `dedup_lock`이 쓰기만 직렬화한다.

## 3. 쓰기 파이프라인

새 label을 쓸 때의 순서다. 비교할 후보가 없는 쓰기(기존 label 덮어쓰기, 그 타입의 첫 블록, dedup 대상이 아닌 타입)는 아래 락 없이 한 번의 store 락 안에서 바로 저장한다. 후보가 있는 쓰기만 `dedup_lock` 뒤에서 한 번에 하나씩 처리한다.

```mermaid
sequenceDiagram
    autonumber
    participant C as 호출자
    participant H as write_block
    participant S as MemoryBlockStore
    participant E as 임베딩 서버

    C->>H: set / distill (새 label)
    H->>S: dedup_candidates(block)
    Note over H,S: 후보가 없으면 여기서 바로 저장하고 끝 (락 없음)
    H->>H: dedup_lock 획득 (후보가 있을 때만)
    H->>S: dedup_candidates(block) 다시 읽기
    S-->>H: 같은 타입·프로젝트의 활성 블록 (최대 200)
    H->>S: cached_embeddings(model, 후보)
    S-->>H: 캐시 적중분
    H->>E: 새 블록 + 캐시 미스 후보 (예산 안에서)
    E-->>H: 임베딩 (실패·시간 초과면 backoff 시작)
    H->>S: cache_embeddings(도착분)
    Note over H: 코사인 점수. 임베딩이 없는 후보는 문자 유사도 (별도 스레드)
    H->>S: write_deduped(block, scores, thresholds)
    alt 점수 ≥ merge, 보호 대상 아님, 한도 안
        S-->>H: Merged (기존 블록에 새 줄·링크·태그를 합침)
    else 점수 ≥ review, 또는 같은 이름(alias)
        S-->>H: Review (저장 + possible_duplicate 엣지)
    else
        S-->>H: Created
    end
    H-->>C: Saved / Merged / 중복 의심 안내
    H->>H: dedup_lock 해제
```

### 3.1 판정 규칙

두 단계를 분리했다. 순서는 이름 해석, 내용 판정이다.

```mermaid
flowchart TD
    A["새 블록 + 후보별 점수"] --> B{"후보가 아직 존재하는가?"}
    B -- "아니오" --> X["무시 (끊긴 엣지를 남기지 않음)"]
    B -- "예" --> C{"1단계 해석:<br/>canonical_key(label)가 같은가?<br/>소문자·영숫자만 비교"}
    C -- "같은 이름 (alias)" --> D{"점수 ≥ review ?"}
    C -- "다른 이름" --> E{"점수 ≥ merge ?"}
    D -- "예" --> F
    D -- "아니오" --> R["Review<br/>같은 이름이지만 내용이 다름"]
    E -- "예" --> F{"병합해도 안전한가?"}
    E -- "아니오" --> G{"점수 ≥ review ?"}
    G -- "예" --> R2["Review<br/>possible_duplicate 엣지"]
    G -- "아니오" --> N["Created"]
    F -- "예" --> M["Merged<br/>새 블록은 만들지 않음"]
    F -- "아니오" --> R2
```

병합이 안전하지 않은 경우(→ Review로 내려감):

- 들어오는 블록이 보호 대상이다 (`read_only`, `durable`, 태그 `pinned`/`protected`/`user-preference`)
- `prediction`, `verify_by`, `outcome`이 있다
- 병합하면 기존 블록의 `limit`을 넘는다 (새 내용이 잘리기 때문)
- 기존 블록이 `read_only`다

병합할 때 기존 블록으로 옮겨지는 것: 새 줄, `related_to`, `tags`, 비어 있으면 `description`, 그리고 `merged_from` 엣지.

dedup 대상 타입은 `general`, `error-pattern`, `user-preference`, `reflexion`, `analysis`다. snapshot, handoff, event-log, reasoning-trace는 사건 기록이라 대상이 아니고, `Wiki/*`도 제외한다.

### 3.2 점수 계산과 폴백

| 상황 | 점수 |
|---|---|
| 후보의 임베딩이 캐시에 있음 | 코사인 유사도 |
| 캐시에 없고 예산 안에 임베딩을 받음 | 코사인 유사도, 그리고 캐시에 저장 |
| 후보가 예산 안에 임베딩되지 못함 | 문자 유사도 (Damerau-Levenshtein, review 하한 미만은 조기 종료) |
| 새 블록 자체를 임베딩하지 못함 (서버 다운, 시간 초과) | 모든 후보를 문자 유사도로 |
| backoff 중 (임베딩 실패·시간 초과 후 30초) | 임베딩 서버를 부르지 않고 모든 후보를 문자 유사도로 |
| CLI | 항상 문자 유사도 (임베딩 서버를 호출하지 않음) |

문자 유사도는 O(n·m)이라 서버에서는 `spawn_blocking`으로 async 워커 밖에서 계산한다.

## 4. 데이터 모델

```mermaid
erDiagram
    memory_blocks ||--o{ memory_edges : "src / dst"
    memory_blocks ||--o| memory_embeddings : "label"
    memory_blocks ||--o{ memory_links : "related_to JSON"
    memory_edges ||--o{ memory_links : "UNION"

    memory_blocks {
        text label PK
        text content
        text memory_type "general, reasoning-trace, ..."
        text durability "transient, candidate, durable"
        real importance
        int frequency
        int archived
        text related_to "JSON 배열"
        text prediction
        text verify_by
        text outcome
    }
    memory_edges {
        text src PK
        text dst PK
        text relation PK "possible_duplicate, superseded_by, mentions, not_duplicate"
        text created_at
    }
    memory_embeddings {
        text label PK
        text model
        text content_hash "내용이 바뀌면 무효"
        blob embedding
    }
    memory_links {
        text src "view"
        text dst
        text relation
    }
```

`memory_links`는 테이블이 아니라 **뷰**다. `related_to` JSON(위키 링크, `merged_from`, 사용자 지정)과 `memory_edges`(시스템이 만든 엣지)를 합친다. 따로 동기화할 필요가 없다. JSON이 깨졌거나 배열 항목이 객체가 아니면 그 항목만 무시한다.

시스템 엣지 관계:

| relation | 의미 | 만드는 곳 |
|---|---|---|
| `possible_duplicate` | 사람 검토 대기 (`src`가 더 새 것) | 쓰기 판정, consolidate의 alias 검사 |
| `superseded_by` | `src`가 `dst`로 대체되어 archive됨 | `supersede` 액션 |
| `mentions` | `src`의 내용이 `dst`의 label을 언급함 | consolidate 5단계 |
| `not_duplicate` | 사람이 중복이 아니라고 판단함. 다시 표시하지 않는다 | `dismiss` 액션 |

블록을 삭제하거나 purge하면 그 label의 시스템 엣지와 캐시된 임베딩도 함께 지운다.

## 5. 블록 수명주기

```mermaid
stateDiagram-v2
    [*] --> transient: 쓰기
    [*] --> candidate: distill (analysis)
    transient --> archived: retention < 0.1 또는 용량 초과
    candidate --> durable: 2/3 충족 (중요도 ≥ 0.8, 접근 ≥ 3, 7일 경과)
    candidate --> archived: retention < 0.1 또는 용량 초과
    durable --> durable: 자동 archive·purge 면제
    archived --> transient: unarchive
    archived --> archived: supersede (대체 표시)
    archived --> [*]: 30일 후 purge (엣지와 임베딩도 삭제)
```

## 6. consolidate (정리) 6단계

`consolidate`는 쓰기 시점 dedup의 안전망이다. `handoff`나 대량 가져오기처럼 쓰기 경로를 거치지 않은 블록, 그리고 시간이 지나며 쌓인 것을 정리한다.

```mermaid
flowchart LR
    P1["1. 감쇠 archive<br/>retention < 임계값"] --> P2["2. 유사도 dedup<br/>label 접두사 그룹 안<br/>reasoning-trace 제외"]
    P2 --> P3["3. 용량 제한<br/>2000개 / 10 MiB"]
    P3 --> P4["4. 만료 purge<br/>archive 후 30일"]
    P4 --> P5["5. mentions 링크<br/>최근 7일, 최대 200개"]
    P5 --> P6["6. alias 플래그<br/>같은 이름 쌍을 review로"]
```

- 2단계는 trace를 건너뛴다. 실패 trace가 성공 trace에 병합되면 JSON이 깨지고 실패 기록이 사라지기 때문이다.
- 5단계는 **토큰 단위, 대소문자 무시**로 매칭한다.
  - `Deployment_Runbook`은 `Deployment_Runbook_v2`만 언급한 글에 걸리지 않는다. `release_notes_v1`은 `release_notes_v1.2`에 걸리지 않지만, 문장 끝의 `release_notes_v1.`에는 걸린다.
  - 경계 판정은 ASCII 영숫자와 `_ - /`만 label 문자로 본다. 그래서 `deployment_runbook_v2를 따라`처럼 한글 조사가 붙어도 매칭된다.
  - 대상은 "무게" 12 이상인 label이다. ASCII는 1, 그 외 문자는 2로 세므로 한글 6음절이 영문 12자와 같다.
  - 내용이 더 이상 언급하지 않는 `mentions` 엣지는 지운다. 단, 대상 블록이 archive된 상태면 엣지를 그대로 둔다 (unarchive하면 다시 유효하다).
- 6단계는 archive하지 않고 검토 엣지만 만든다. 이미 큐에 있거나 `dismiss`한 쌍은 다시 만들지 않는다.

## 7. 추론 trace

`memory_type = reasoning-trace` 블록의 내용은 아래 JSON이어야 한다. `set_block`이 검증하고, 형식이 틀리면 저장을 거부한다.

```json
{
  "task_signature": "빌드 실패 수정",
  "strategy": "락 파일 삭제 후 재시도",
  "tools": ["bash"],
  "success": true,
  "cost_ms": 1200,
  "notes": "선택 사항"
}
```

- 실패도 기록한다. 같은 전략을 반복하지 않게 하는 것이 목적이다.
- recall에서는 `[ok]` 또는 `[FAILED]`로 시작하는 한 줄 요약으로 보인다. 긴 JSON에서 결과가 잘리지 않는다.
- 가지치기는 기존 규칙(감쇠, 용량, 보호)을 그대로 쓴다. 별도 정책은 없다.

recall 트리거별 구성:

| 트리거 | 섹션 |
|---|---|
| `session_start` | snapshots, error_patterns, preferences, reflexions, analyses, wiki_pages |
| `before_task` | error_patterns, analyses, preferences, **reasoning_traces** |
| `before_delegate` | snapshots, error_patterns, preferences, handoffs, analyses |
| `on_failure` | error_patterns, reflexions, snapshots, analyses, **reasoning_traces** |

trace는 최신순이다. 작업 유사도로 고르지는 않는다. 비슷한 작업의 trace를 찾으려면 `search`를 쓴다.

## 8. 사용자 인터페이스

### MCP `memory` / `openkb_memory` 액션

| 액션 | 인자 | 동작 |
|---|---|---|
| `set` (`remember`) | label, content, ... | 해석 + dedup 후 저장 |
| `distill` | label, content | 같은 경로로 `analysis` 블록 저장 |
| `supersede` | `label`=이전 블록, `related_to=[{label: 새 블록}]` | 대체 엣지를 만들고 이전 블록을 archive. `read_only`는 거부 |
| `review` | 없음 | 검토 대기 쌍 목록 |
| `dismiss` | `label`, `related_to=[{label: 상대}]` | 중복이 아니라고 표시. 다시 표시되지 않음 |
| `related` | label | `related_to`와 시스템 엣지를 모두 표시 (양방향) |
| `get` | label | archive된 블록이면 "Superseded by"를 표시 |
| `consolidate` | 없음 | 6단계 실행. 링크 추가 수와 검토 플래그 수를 보고 |

### 설정 (`config/defaults.toml`, 사용자 파일로 덮어쓰기)

```toml
[memory.dedup]
merge_threshold = 0.95     # 이상이면 병합
review_threshold = 0.75    # 이상이면 검토 대기
embed_timeout_secs = 5     # 한 번의 쓰기가 임베딩에 쓸 수 있는 총 시간
embed_backoff_secs = 30    # 실패·시간 초과 후 임베딩 서버를 건너뛰는 시간
```

- 시작 시 한 번 읽고 검증한다. 시간 값은 최대 3600초로 제한한다. 임계값 범위는 0~1로 제한하고, `review`가 `merge`보다 크면 `merge`로 낮춘다 (그대로 두면 검토 구간이 사라진다).
- 기준값은 `embeddinggemma-300m-bf16`(omlx) 실측으로 보정했다 (아래 §11 참고). 다른 모델을 쓰면 다시 측정해야 한다.

## 9. 실패 시 동작

| 상황 | 동작 |
|---|---|
| 임베딩 서버가 응답하지 않음 | 문자 유사도로 판정. 쓰기는 막히지 않는다 |
| 일부 후보만 임베딩되지 않음 | 그 쓰기는 모든 후보를 문자 유사도로 판정한다. 한 쓰기 안에서 두 척도를 섞지 않는다 |
| 임베딩이 예산(5초)을 넘김 | 도착한 것만 캐시에 저장하고 나머지는 문자 유사도. 30초 동안 임베딩 서버를 건너뛴다 (backoff). 이후 쓰기에서 캐시가 채워진다 |
| 임베딩 서버가 멈춰 있음 | 첫 쓰기가 5초 예산을 쓰고, 이후 30초 동안은 임베딩 없이 바로 판정한다. 쓰기마다 5초씩 쌓이지 않는다 |
| 후보가 판정 중에 삭제됨 | 무시. 끊긴 엣지를 남기지 않는다 |
| 서버 안에서 비슷한 두 쓰기가 동시에 들어옴 | 직렬화되어 두 번째가 첫 번째를 보고 병합된다 |
| CLI와 서버가 동시에 쓰기 | 두 경로 모두 후보 재조회와 저장을 `BEGIN IMMEDIATE` 트랜잭션 안에서 한다. 임베딩 중에 다른 프로세스가 넣은 블록은 그 시점에 문자 유사도로 다시 점수를 매긴다. 그래서 두 프로세스가 동시에 쓰면 두 번째 쓰기가 첫 번째를 보고 병합되거나 검토로 간다 |
| 두 프로세스가 동시에 시작 | 뷰 생성이 멱등이라 충돌하지 않는다. 오래된 정의의 뷰는 교체된다 |
| `related_to`에 객체가 아닌 항목이 있음 | 그 항목만 무시. backlink와 탐색은 정상 |
| consolidate 도중 실패 | 전체를 한 트랜잭션으로 묶었으므로 아무것도 archive되지 않은 상태로 돌아간다 |

## 10. 파일 지도

| 파일 | 역할 |
|---|---|
| `src/memory_blocks/dedup.rs` | `write_deduped`, `dedup_candidates`, `DedupConfig`, alias 검사, CLI용 `write_with_lexical_dedup` |
| `src/memory_blocks/graph.rs` | `memory_links` 뷰, `backlink_count`, `traverse`, `supersede`, `review_queue`, `dismiss_duplicate`, `link_mentions` |
| `src/memory_blocks/trace.rs` | `ReasoningTrace` 검증과 요약 |
| `src/memory_blocks/embedding_cache.rs` | `memory_embeddings` 읽기/쓰기 |
| `src/memory_blocks/consolidation.rs` | 정리 6단계, 병합(`merge_into_survivor`), purge |
| `src/memory_blocks/recall.rs` | 트리거별 recall, trace 섹션 |
| `src/server/handlers/memory.rs` | 액션 처리, `write_block`, `dedup_scores` |
| `src/server/state.rs` | `dedup_lock`, 검증된 `dedup` 설정 |
| `config/defaults.toml` | `[memory.dedup]` 기본값 |

## 11. 알려진 한계

- **동시 쓰기:** 같은 프로세스 안의 쓰기는 `dedup_lock`으로 직렬화된다. 다른 프로세스(CLI, 훅)와의 쓰기는 트랜잭션으로 후보를 다시 읽어 판정하므로, 임베딩 대기 중에 끼어든 블록만 문자 유사도로 재점수된다. 완전한 직렬화는 아니다.
- **자동 승격은 수동이다.** `auto_promote`는 MCP `auto-promote` 액션과 CLI에서만 실행된다. consolidate나 훅은 호출하지 않는다. 자동화하려면 정책을 정해야 한다 (승격 기준이 예측 없이 바뀔 수 있다).
- **병합은 줄 단위 합집합이다.** 서로 모순되는 사실이 점수가 높아 병합되면 두 줄이 모두 남는다. 값을 대체하는 의미론은 없다 (명시적 `supersede`만 있다).
- **점수 척도는 쓰기 단위로 하나다.** 모든 후보가 벡터를 가질 때만 코사인을 쓰고, 하나라도 빠지면 그 쓰기 전체를 문자 유사도로 판정한다. 같은 쌍이라도 캐시와 예산 여부에 따라 결과가 달라질 수 있다 (결정성은 보장되지 않는다).
- **임계값은 실측으로 보정했다 (`embeddinggemma-300m-bf16`, 표본 적음).** 

  | 쌍 | 코사인 |
  |---|---|
  | 동일 문장 | 1.000 |
  | 어미만 다름 (합니다/한다) | 0.991 |
  | 구두점·공백 차이 | 0.977 |
  | 한 글자 오타 (짧은 블록) | 0.959 |
  | 영어 의역 | 0.861 |
  | 한국어 의역 | 0.780 |
  | 같은 주제, 다른 사실 | 0.629 |
  | 같은 주제, 모순 | 0.363 |
  | 무관한 문장 | 0.083 ~ 0.152 |

  병합 0.95는 거의 같은 글만 잡는다. 검토 0.75는 의역을 검토 큐로 보내고, 다른 사실은 새 블록으로 남긴다. 표본이 작아 다른 문서에서 다시 확인해야 한다.
- **mentions는 휴리스틱이다.** label 무게가 12 이상이고 토큰이 정확히 일치할 때만 연결한다. 별칭이나 어형 변화는 잡지 못한다. 한글은 조사 때문에 경계를 느슨하게 보므로, 긴 한글 label이 더 긴 한글 단어 안에 들어 있으면 연결될 수 있다.
- **mentions 검사 비용:** 최근 7일, 최대 200개 블록이 모든 label을 찾아 본다. 블록 수 상한(2000)에서는 괜찮지만 더 커지면 Aho-Corasick 한 번 훑기로 바꿔야 한다. consolidate가 store 락을 잡고 도는 동안 걸리는 시간이다.
- **후보 유무와 관계없이 새 블록 벡터를 캐시한다.** 임베딩 서버가 실패하면 backoff 동안 캐시를 건너뛰고 다음 쓰기에서 다시 시도한다.
- **trace는 최신순 recall이다.** 작업 유사도로 고르지 않고, 검증된 `outcome`이 importance에 반영되지도 않는다.
- **캐시 콜드 스타트:** 후보가 많은 상태에서 캐시가 비어 있으면 처음 몇 번의 쓰기는 5초 예산을 넘겨 일부 후보가 문자 유사도로 계산된다.

## 12. 검증

- `cargo test`: 전체 테스트 통과. 이 변경으로 추가된 테스트는 `graph`(백링크, 탐색, 깨진 `related_to`, supersede, mentions), `dedup`(3단계, alias, 병합 보호, 설정 검증, dismiss), `trace`, `embedding_cache`, 서버 핸들러(병합, review, 동시 쓰기, distill, get, recall, dismiss)와 CLI에 걸쳐 있다.
- `dedup_lock`을 제거하면 동시 쓰기 테스트와 "후보가 있는 쓰기는 락을 기다린다" 테스트가 모두 실패하는 것을 확인했다. 락이 있을 때만 통과한다.
- 락 없이 끝나는 경로(후보 없음)와 backoff 시작(연결할 수 없는 임베딩 주소)도 핸들러 테스트로 확인한다.
- 코사인 경로는 테스트용 가짜 임베딩 서버(OpenAI 호환 HTTP, 같은 프로세스)로 확인한다. 단어가 전혀 달라도 벡터가 같으면 병합되는지, 새 블록 벡터가 저장되는지를 본다.
- 테스트는 실제 임베딩 서버에 의존하지 않는다. 서버 테스트 설정은 연결 불가 주소(`127.0.0.1:1`)를 쓴다.
- 실서버 확인: `OPENKB_LIVE_EMBED=http://127.0.0.1:8000/v1 cargo test live_embedding -- --ignored`. omlx의 `embeddinggemma-300m-bf16`으로 서버 경로를 돌려, 동일 문장 병합, 영어 의역 검토 대기, 무관한 문장 저장을 확인한다. 기본 `cargo test`에서는 건너뛴다.

## 13. 벡터 검색 구현과 `sqlite-vec` 비교 (향후 개선 여지)

현재 openkb는 별도 vector DB나 SQLite 확장 없이 SQLite BLOB + 순수 Rust 코사인 계산을 사용한다. 향후 규모/기능 요구가 커지면 `sqlite-vec` 또는 ANN 전용 저장소로 전환할 수 있으므로 차이와 전환 기준을 기록한다.

### 현재 구현
- 저장: `vec_embeddings(doc_id, model, content_hash, embedding BLOB)`에 little-endian `f32` 벡터 저장 (`src/vector_store.rs`)
- 메모리 dedup용 캐시: `memory_embeddings(label, model, content_hash, embedding)` (`src/memory_blocks/embedding_cache.rs`)
- 검색: `WHERE model = ?`로 해당 모델 임베딩을 모두 읽어 Rust에서 코사인 유사도를 계산하고 top-k 정렬 (선형 스캔, ANN 인덱스 없음)
- DB 커넥션을 잡은 상태에서 스캔하므로 검색 중 쓰기가 대기할 수 있음
- 블록 상한이 2000개이고 768차원 `f32` 기준 약 6MB 수준이라 로컬 단일 사용자 환경에서는 충분함
- 장점: `rusqlite` 외 native extension이 없어 빌드/배포/CI가 단순하고, dedup의 코사인 로직과 함수를 공유하며, in-memory SQLite 테스트가 쉽다

### `sqlite-vec` 사용 시 차이
| 항목 | 현재 구현 (Rust) | `sqlite-vec` |
|---|---|---|
| 저장 | 일반 테이블의 `f32` BLOB | `vec0` 가상 테이블 |
| 검색 | 전체 행을 Rust로 읽어 코사인 계산 | SQL `MATCH ... k = ?` KNN 쿼리 |
| 인덱스 | 선형 스캔 | 기본은 완전 탐색 KNN (ANN 인덱스는 아님; 버전별 기능 확인 필요) |
| 필터 | SQL로 doc_id를 거른 뒤 Rust에서 재계산 | metadata column + SQL WHERE와 KNN 조합 |
| 벡터 타입 | `f32`만 | `float32`/`int8`/`bit` 등 |
| 거리 함수 | 코사인만 | 메트릭 확장 가능 |
| 의존성 | 순수 Rust, 추가 extension 없음 | loadable extension 또는 static link 필요 |
| 배포 | 아키텍처별 추가 바이너리 불필요 | macOS/Linux/컨테이너별 extension 배포·로드 경로 관리 필요 |
| 성능 | BLOB deserialize + Vec 할당 + Rust 루프 | C/SIMD 내부 루프, SQLite 호출 한 번으로 처리 |
| 메모리/락 | 검색 중 전체 임베딩을 Rust로 로드, DB 커넥션 유지 | SQLite 내부 스캔으로 Rust 복사 감소 |
| 유연성 | dedup 등 커스텀 점수 로직 재사용 쉬움 | SQL 가상 테이블 API에 맞춰야 함 |

### 실질적 판단
- 둘 다 정확 KNN(완전 탐색)이므로 수십만 벡터 이상에서 ANN이 필요하면 `sqlite-vec`보다 FAISS/USearch/LanceDB/Qdrant 같은 ANN 인덱스가 필요하다.
- 현재 규모(수천 블록 이하, 로컬)에서는 Rust 구현 유지가 의존성/배포 측면에서 유리하다.
- `sqlite-vec`의 이득이 커지는 조건: 블록 수만 개 이상 + 검색 지연 민감 + metadata 필터 조합 + int8/bit 양자화 또는 다양한 거리 함수 필요.
- 전환 시 작업: `vec_embeddings`/`memory_embeddings` 스키마 마이그레이션과 재임베딩(backfill), extension 배포 경로(또는 static link), CI/플랫폼 빌드 검증, 검색 결과 랭킹 회귀 테스트.
- 전환 전까지는 현재 `VectorStore::search`의 선형 스캔 비용을 측정(벡터 수·latency)해 전환 트리거를 정하고, 필요하면 DB 락 밖으로 임베딩 로드를 옮기는 최적화를 먼저 검토한다.

## 14. 문서와 메모리 양쪽 벡터 + 그래프 저장 (구현, 2026-12-29)

문서(resource/document)와 메모리 블록 모두 검색용 벡터와 통합 그래프 노드/엣지를 갖는다.

### 문서 그래프 (`src/memory_blocks/doc_graph.rs`)
- 테이블: `doc_nodes(doc_id, path, title, content_type, updated_at)`, `doc_edges(src, dst, relation, created_at)`
- `memory_links` 뷰가 `related_to` JSON + `memory_edges` + `doc_edges`를 UNION하므로 문서와 메모리가 하나의 그래프로 연결됨
- 자동 엣지 추출:
  - Markdown 링크(`](target)`) → 문서→문서 `links_to` (상대 경로/절대 경로/basename 해석)
  - Wiki 링크(`[[Page]]`) → 대상이 메모리 label이면 문서→메모리 `references`, 문서 title이면 문서→문서 `references`
  - 해석되지 않는 로컬 Markdown/Wiki 링크는 `pending_reference` 엣지로 기록되어 vault lint에서 triage 대상이 됨
  - 문서 내용이 mention 규칙(whole-token, label weight ≥ 12)에 맞는 메모리 label/title을 언급하면 `mentions`
  - 메모리 내용이 문서 title/path를 언급하면 메모리→문서 `mentions`
- 문서 id도 `get_related`, `backlink_count`, `traverse`에서 메모리 label과 동일하게 동작
- 동기화 지점: `boot_index_core`(leader만, 전체 prune), `sync_vfs_index`, `system_index`; `reload_vfs_docs`는 `sync_vfs_index`가 갱신한 그래프를 다시 쓰지 않는다

### 메모리 벡터 검색 (`src/server/handlers/search.rs`, `src/memory_search.rs`)
- `memory_embeddings`를 dedup 캐시뿐 아니라 검색용 벡터로도 사용
- 메모리 쓰기(`write_block`)는 후보 유무와 관계없이 새/병합/수정 블록의 임베딩을 캐시함
- 메모리 검색의 `semantic`/`hybrid` 모드:
  - 쿼리 임베딩 + 누락 블록 벡터를 `embed_timeout_secs` 예산 안에서 lazy backfill
  - `semantic`은 벡터 순위, `hybrid`는 기존 BM25/substring 순위와 벡터 순위를 RRF(k=60)로 합침
  - 임베딩 서버 실패/backoff 시 기존 lexical 검색으로 폴백
- 회귀 테스트: `doc_graph` 단위 테스트, `memory_search` 랭킹 테스트, fake embedding 서버를 쓰는 `memory_semantic_search_uses_embeddings_even_without_keyword_overlap` 포함 `cargo test` 731개 통과.

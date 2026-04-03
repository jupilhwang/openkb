---
description: Airgap 환경 지원을 위한 백엔드 수정 TODO
label: airgap-backend
limit: 5000
project: orange3web
read_only: false
scope: project
---

## Airgap 환경 지원 필요 작업 (2026-03-13)

### 분석 완료
- Python 패키지 로컬 설치 + Offline 모드 지원 필요

### TODO:
1. **pip wheel 스크립트 생성** (`scripts/packages-download.sh`)
   - `pip wheel -r requirements.txt -w ./wheels` 로컬 의존성 다운로드
   
2. **datasets.py 수정** (OFFLINE_MODE 지원)
   - 환경 변수 `OFFLINE_MODE=true` 설정 시:
     - 서버 접근 대신 `datasets_list_cache.json` 캐시 파일 우선 사용
     - 네트워크 에러 시 graceful degradation (fallback datasets)
   
3. **테스트**
   - Airgap 환경에서 백엔드 기동 확인

### 참고 자료:
- 캐시 파일 위치: `backend/datasets_cache/datasets_list_cache.json`
- datasets.py: `/app/widgets/datasets.py` (DATASETS_INDEX_URL 사용 중)
- lifespan.py: mDNS도 확인 필요 (설정으로 비활성화 가능)
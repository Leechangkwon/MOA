# data-atlas-rag — 데이터 지도 · 멀티 커넥터 & RAG 병합 보고 (`/atlas/`)

- 상태: Phase 1 + Phase 2 서버 검증 완료 · `cloud/data-atlas-rag` 커밋 대기/완료 (실제 운영 외부 자격증명 왕복·실물 모바일 검증은 미검증)
- 작업 브랜치: `cloud/data-atlas-rag`
- 기준 main 커밋: `9ad66b51` (`cloud/sql-workbench` 위에서 분기)
- Phase 1 커밋: `ebf80362`
- 담당 환경: 클라우드 + 서버 (WSL2 `Ubuntu-24.04` `/srv/moa`)

## 목적과 범위

`E:\moa-mini` POC의 데이터 지도·수집 자산을 본서버 `E:\MOA` (순수 Rust `Axum` + `Tokio` + `SQLx` + PostgreSQL 16 `tbox_re`)로 재작성·이관하고 `/atlas/`(`데이터 지도`) 앱을 구축한다.

### Phase 1 변경 및 신규 파일
- 정식 문서: `docs/PRD-DATA-ATLAS-RAG.md`, `docs/ARCHITECTURE-DATA-ATLAS-RAG.md`, `docs/work-items/data-atlas-rag.md`
- DB 마이그레이션: `db/migrations/2026-12-28_data_atlas_phase1.sql` (`atlas_departments`, `atlas_connections`, `atlas_oauth_states`, `atlas_assets`, `atlas_columns`, `atlas_blocks`, `atlas_lineage_edges`)
- Rust `moa-core`: `rust/crates/moa-core/src/{lib.rs,atlas_crypto.rs,atlas_profiler.rs,atlas_connectors.rs}`
- Rust `moa-db`: `rust/crates/moa-db/src/{lib.rs,atlas.rs}` (`owner_only` + `include_reference` SQL 격리 필터 강제)
- Rust `moa-web` · 앱 등록: `config/apps.json`, `rust/crates/moa-web/src/{shell.rs,p3_pages.rs}`
- Rust `moa-server` · 이관 CLI: `rust/crates/moa-server/src/{main.rs,router.rs,atlas_handlers.rs}`, `rust/crates/moa-server/src/cli/{mod.rs,migrate_moa_mini.rs}`, `rust/crates/moa-server/src/bin/moa_cli.rs`, `scripts/export_moa_mini_ndjson.py`
- 프론트엔드 & 테스트: `public/assets/{atlas.css,atlas.js,sql.js}`, `tests/atlas/test_atlas_ui.mjs`

### Phase 2 변경 및 신규 파일
- DB 마이그레이션: `db/migrations/2026-12-28_data_atlas_phase2.sql` (`atlas_connections_provider_check`에 `'gemini'` 추가, `atlas_block_embeddings`, `atlas_rag_runs`)
- Rust `moa-core`:
  - `rust/crates/moa-core/src/atlas_rag.rs`: Dual Mode(`gemini_hybrid` / `deterministic`) RAG, `gemini-embedding-001` 768d + FTS/ILIKE RRF, 이종 시트(세로형 `만원`)·BigQuery(가로형 `원`) 결정론적 병합 집계(`합계`/`소계` 이중 합산 방지, 누락 월 감지), 민감정보 마스킹(`redact_sensitive_for_llm`)
  - `rust/crates/moa-core/src/atlas_deliverables.rs`: 카카오톡 3줄 보고, 순수 Rust 3탭 `.xlsx` 생성(수식 인젝션 방어 `'=` 이스케이프), `/review/` 호환 `<script>` 없는 4슬라이드 HTML 보고서 생성
  - `rust/crates/moa-core/src/lib.rs`: `atlas_rag`, `atlas_deliverables` 모듈 공개
- Rust `moa-db`: `rust/crates/moa-db/src/atlas.rs` (`atlas_block_embeddings`, `atlas_rag_runs`, `ILIKE ANY($9)` 다중 키워드 검색 및 `owner_only` + `include_reference` 이력 격리)
- Rust `moa-web`: `rust/crates/moa-web/src/shell.rs` (`#nav-atlas-rag` 사이드바 링크 추가)
- Rust `moa-server`: `rust/crates/moa-server/src/{atlas_handlers.rs,router.rs}` (`gemini` 커넥터 및 `/atlas/api/rag/{status,embed-sync,query,dept-briefing,runs/*}` 8개 라우트)
- 프론트엔드 & 테스트: `public/assets/{atlas.css,atlas.js}` (`[🔑 Gemini API 키 등록]` 1클릭 바로가기, 모바일 44px 터치 타깃·16px 입력 폰트·가로 스크롤 탭 보강), `rust/crates/moa-core/src/atlas_deliverables.rs` (4슬라이드 HTML 모바일 viewport·반응형 CSS 추가), `tests/atlas/{test_atlas_ui.mjs,test_atlas_mobile_browser.py}`

## 검사

1. **JS 구문 · UI · 회귀 테스트**:
   - `node --check E:\MOA\public\assets\atlas.js`: 통과 (exit 0)
   - `node E:\MOA\tests\atlas\test_atlas_ui.mjs`: **ATLAS_UI_TESTS: ALL PASSED (0 XSS, 0 inline styles, IME & a11y verified)**
2. **보안 린트 (`bash /srv/moa/scripts/security_lint.sh`)**:
   - `/mnt/e/MOA` 및 `/srv/moa` 모두 **결과: 통과 (금지 패턴 0건)**
3. **Rust 단위 테스트 (`cargo test`)**:
   - `moa-core`: **59 passed; 0 failed** (`atlas_rag` 노션 마크다운 파이프 표 파서·3모드 적응형 `schedule_briefing`·`atlas_deliverables` 포함)
   - `moa-db`: 컴파일 통과 (**0 failed**)
   - `moa-web`: **21 passed; 0 failed**
   - `moa-server`: **53 passed; 0 failed; 2 ignored** / `moa_cli`: **1 passed; 0 failed**
4. **Phase 2 실서버 라이브 HTTP/HTTPS · 격리 E2E 검증 (`http://127.0.0.1:8080`, `https://moa.qaredi.com`)**:
   - 로컬 및 HTTPS `/atlas/` (`200`, `#nav-atlas-rag` 렌더링 확인), `GET /atlas/api/rag/status` (`200`)
   - 이종 시트(2025-03 `1,250만원`, 2025-04 `1,500만원`, `합계` 행 포함) + BQ 마트(2026-01 `18,000,000원`, 2026-02 `19,500,000원`, `합계` 행 포함) 대상 `"25~26년 기공료 집계해서 보고해 줘"` 실행 → `grand_total_krw == 65,000,000` (`2025 == 27,500,000`, `2026 == 37,500,000`, `합계` 이중 합산 0건, 공백 `missing_months == 20`, 카톡 요약 내 `[1]`/`[2]` 인용 포함)
   - `GET /export.xlsx`: `200`, 유효 ZIP(`PK`) + 3개 시트(`xl/worksheets/sheet{1,2,3}.xml`) + `65000000` 확인
   - `GET /report.html`: `200`, `<section class="slide"` 4개, `<script` 0개 → `POST /review/api/docs` 업로드 `201` (`page_count == 4`) 및 `PATCH /review-link` `200` 확인
   - `POST /atlas/api/rag/dept-briefing` (`strategy`): `200` 확인
   - `owner_only` RAG 이력 격리: `include_reference: true`로 금고 자산(`ZXQ991`) 인용 실행 시 `used_reference_archive=true`, `visibility='owner_only'` 저장 → `include_reference=0` 조회 `404`, `pkdkak1` `acting=Employee` `404`, 타 `Admin` `404`, `Guest` `403`, `pkdkak1` `include_reference=1`만 `200`
   - 테스트 자산·세션·리뷰 문서 정리 후 기준 건수 보존 확인: `users=11`, `files=156`, `sql_assets=1`, `review_documents=3`, `atlas_notion=163`, `atlas_vault=798`
5. **브라우저 모바일 에뮬레이션 검증 (`tests/atlas/test_atlas_mobile_browser.py`, Headless Chrome + Playwright)**:
   - Galaxy S23 (`360x800` Light/Dark), iPhone SE (`375x667`), iPhone 14 (`390x844`), iPad Mini (`768x1024`), Desktop (`1440x900`) 전 5개 탭 및 HTTPS (`https://moa.qaredi.com/atlas/` `390x844`)에서 `scrollWidth <= innerWidth` (가로 넘침 0px) 확인
   - `#atlas-open-gemini-dialog` 탭 → `gemini` 프리셋 모달 뷰포트 내 정상 렌더링, `'25~'26년 기공료` RAG 실행(`65,000,000원`) 및 4슬라이드 HTML 보고서 모바일 반응형 확인
   - `360x800`·`390x844` 전 인터랙티브 요소 `44x44px` 이상, 입력 컨트롤 `16px` 이상 검증 (초기 검증에서 발견된 `.atlas-asset-item` 세로 수축 `26px` 현상은 `flex-shrink: 0; min-height: 44px;`로 즉시 수정 후 재검증 통과)
6. **실제 운영 노션 163건 기반 RAG · Gemini 실연동 점검 (`2026-12-28`)**:
   - 최초 등록(`id=2`, `provider=gemini`) 시 실행 `#15~#17`에서 실제 `gemini-3.6-flash` 호출(`gemini_hybrid`) 성공 확인. 다만 이후 `id=3`이 `provider=notion`으로 잘못 등록되어(`HTTP 401`) 사용자에게 `gemini` 재등록 안내 필요
   - 점검 중 발견한 4가지 병목(노션 메타데이터 240자 절단, 노션 마크다운 파이프 표 미파싱, `"단가"` 키워드 오분류, `gemini-3.6-flash` 모델 순서) 즉시 수정 후 실서버 반영
   - 수정 후 실데이터 163건 대상 라이브 검증: `"25~26년 기공료 집계해서 보고해 줘"` → `2025년 2,649,854,318원` + `2026년 434,216,616원` = `3,084,070,934원` (`46행`) 정확 합산, `"마케팅 광고비 및 DB 단가 정리"` → `마케팅 · DB` 정상 분류 확인
7. **3모드 적응형 RAG(`metric_aggregation` / `schedule_briefing` / `document_synthesis`) & `AIza...` 키 자동 복구 검증 (`2026-12-28`)**:
   - `"전략기획실 1월 4일 출근 이후 예정된 전략 기획실 업무 일정 및 내용 요약해 줘"` 라이브 실행: `report_mode = "schedule_briefing"`, `upcoming_tasks = 35건`, `first_week_count = 19건`, `pending_decisions = 12건`, `handover_docs = 7건`, 4슬라이드 HTML(`0원` 0건) 및 일정/인수인계 `.xlsx` 생성 통과
   - `test_atlas_mobile_browser.py`: `360x800`·`375x667`·`390x844`·`768x1024`·`1440x900` 및 HTTPS(`390x844`) 재검증 통과 (`BASELINE_COUNTS: 11,156,1,3,163,798`)
8. **AI 큐레이션 3단 인터랙티브 대시보드 · 선행(`~1/3`)/후속(`1/4~`) 일정 연계 · 모바일 카드 UI (`2026-12-28`)**:
   - `atlas_rag.rs` / `atlas_deliverables.rs` / `atlas_handlers.rs` / `moa-web/src/shell.rs`: `extract_embedded_gemini_key` 추가, `GEMINI_SYNTH_MODELS` 최신화(`gemini-helium`, `gemini-4-carbon`, `gemini-3.8-flash`, `gemini-3.6-flash`, `gemini-3.5-flash`, `maxOutputTokens: 16384`), `gemini_synthesize_dashboard_json` 구조화 큐레이션 및 `task_curations` 적용, `shell.rs` `is_allowed_page_css`에 `atlas-dashboard.css` 허용, `?format=slides`도 인터랙티브 대시보드로 통합(`/review/` 정적 업로드만 `?format=review_static`)
   - `public/assets/atlas-dashboard.{css,js}` + `atlas.js`: 인라인(`/atlas/#rag`)·전체화면(`report.html`) 공용 마운트(`window.MoaAtlasDashboard.mount`), 4컷 전환(`전체` / `1컷 KPI·브리핑` / `2컷 상황별 차트 4종` / `3컷 선후연계·체크리스트` / `4컷 부서·원천근거`), 3열 생키 흐름도(Sankey)·히트맵(Heatmap)·슬로프(Slope)·스택 비교 막대(Stacked Bar)·워터폴(Waterfall) 차트 SVG 클릭 연동 필터링, 상단 필터 `position: static` 전환·`<=1024px` 1줄 가로 스크롤·`상세 필터 접기/펼치기` 토글 추가
   - 검증 결과: `node --check`(2종), `node tests/atlas/test_atlas_ui.mjs` 통과, `security_lint.sh` 금지 패턴 0건, `cargo test -p moa-core`(60 passed), `cargo test -p moa-web atlas`(1 passed), `cargo test -p moa-server atlas`(2 passed), `python tests/atlas/test_atlas_mobile_browser.py` 전 뷰포트(`360x800` Light/Dark, `375x667`, `390x844`, `768x1024`, `1440x900`, `https://moa.qaredi.com/atlas/` `390x844`, 기존 실행 `#43` `?format=slides` 1440px) 및 인라인·전체화면 44px 터치 타깃·배지 줄바꿈 0건 통과 (`BASELINE_COUNTS: 11,156,1,4,163,798`)
9. **우선순위 그래프 · 속도×정확성 4분면 · 날짜별 프로젝트/상세 분리·연결 타임라인 · 보고서 내 AI 추가 질의 (`2026-12-28`)**:
   - `moa-core/src/{atlas_rag.rs,atlas_deliverables.rs}`: `ScheduleTaskItem`에 `functional_dept`, `speed_score`, `accuracy_score`, `importance_score`, `quadrant`, `matrix_rationale` 추가, `WorkstreamChain`에 프로젝트 전체 기간(`span_start`, `span_end`, `avg_importance`) 추가, `ReportFollowupEntry` 및 `AtlasRagReportPayload.followups` 추가
   - `moa-db/src/atlas.rs` + `moa-server/src/{router.rs,atlas_handlers.rs}`: `update_atlas_rag_run_result_json` (`owner_only`·`include_reference` SQL 격리 적용) 및 `POST /atlas/api/rag/runs/{id}/followup` (세션+CSRF, 추가 하이브리드 RAG 검색, Gemini JSON 요약, 결과 DB 영구 저장, 감사 로그 `atlas.rag.followup`) 구현
   - `public/assets/atlas-dashboard.{css,js}` + `atlas.js`: 중요도 TOP 10 우선순위 막대 그래프, 속도×정확성 4분면 상관관계표(각 점 클릭 시 `#adash-task-inspector` 상세 패널 + 체크리스트 + `[💬 이 업무 AI 추가 질의]`), 날짜별 프로젝트 좌측·우측 날짜 축 타임라인(부서별 필터 + `연결 보기` / `프로젝트 전체 기간만` / `상세 업무만 분리 보기` + 부모 전체기간 고스트 바 + `★ 1/4 기준선`), 보고서 내 실시간 추가 질의 UI (`#adash-followup-section`) 구현
   - 검증 결과: `node --check`, `test_atlas_ui.mjs`, `security_lint.sh` 금지 패턴 0건, `cargo test -p moa-core`(60 passed), `cargo test -p moa-server atlas`(2 passed), `test_atlas_mobile_browser.py` 전 뷰포트(`360x800` Light/Dark, `375x667`, `390x844`, `768x1024`, `1440x900`, HTTPS `390x844`) + 4분면 점 클릭 상세 패널 + 타임라인 3모드 전환 + 라이브 `POST /followup` 저장 및 새로고침 영속성 확인 통과 (`BASELINE_COUNTS: 11,156,1,4,175,798`)
10. **Phase 3 · 2-트랙 분리(고정 업무 보드 `0원` 조회 + 가변 블록 RAG) 및 실데이터(구글 기공료 통합 시트 · 노션 AI PoC/2611) 연동 (`2026-12-29`)**:
    - DB 마이그레이션: `db/migrations/2026-12-29_data_atlas_workboard_blocks.sql` (`atlas_workboard_snapshots`, `atlas_workboard_checks`, 멱등 적용 및 `tbox_app`/`tbox_backup` 권한 부여)
    - 실데이터 동기화 (`tbox_re`, `is_reference_archive = false`, `reference_vault` 798건 무손실 유지):
      - 구글 `기공료 통합 시트`(`1h0_tycMrY1H5dj-4TtsC4aM-ijjZ9WnkB-0tw8kfF2k`, `월별` 2501~2611 · `요약` · `상계` · `확인필요` 4블록) 적재 및 `2611` 노션 문서와 계보 2건 연결 (`전체 기공료 정리 시트` `1JJlcwAZ...`는 403 권한 미허용으로 미수집 명시)
      - 노션 `GRP-SEO | 제로네이트 AI 학습 POC`, `[계약이행 1~7]`, `[계약이행 5/6/7]`, `AI PoC 스캔·CAD 데이터 흐름`, `1-2 킥오프`, `2611 지급 준비(1월 5일)`, `본기공소-제로랩 운영 구조 재논의(private)`, `1월 4일 16시 AI PoC 대면 보고` 등 12건 적재 (`163` → `175`건)
    - Rust 백엔드 (`atlas_rag.rs`, `atlas_deliverables.rs`, `moa-db/src/atlas.rs`, `atlas_handlers.rs`, `router.rs`, `shell.rs`):
      - **Track A (`GET /atlas/api/workboard`, `POST /atlas/api/workboard/refresh`, `POST /atlas/api/workboard/checks`)**: `GET` 시 AI 호출 0원(DB 스냅샷 즉시 조회), 동기화/갱신 시 `compute_company_assets_fingerprint`로 변경 문서가 있을 때만 Flash(`gemini-3.8-flash`) 1회 정리 후 저장(미변경 시 `ai_skipped_unchanged: true`, 0원), 사용자별 체크박스 DB 영구 저장
      - **Track B (가변 블록 RAG & 토큰 절감)**: 기본 합성 모델 체인에서 고비용 `gemini-4-carbon` 제거·`maxOutputTokens: 4096` 상한·안티슬롭/비슬래시 날짜 프롬프트 적용, `AdaptiveRagBlocks`(상황별 3블록 자동 조합 + 0원 `+ 블록 추가·빼기`), 미임베딩 정본 구글 시트 RRF 우선순위 보정 및 월별 정본 우선 중복 제거(`google_sheets` > `notion_page`)
    - 프론트엔드 (`atlas.js`, `atlas-dashboard.{js,css}`, `shell.rs`): `/atlas/` 기본 진입 탭을 `1. 업무 보드 (0원)`으로 전환(우선순위 TOP 3 · 핵심 브리핑 3종 · 4분면 매트릭스 · 프로젝트별 체크리스트), `2. 질의 · 보고서 (RAG)`에 가변 블록 캔버스 및 `+ 블록 추가 · 빼기(0원)` 도크 + `4컷 상세 뷰` 전환 제공
    - 검증 결과:
      - `cargo test -p moa-core atlas_` (17 passed), `cargo test -p moa-web atlas` (1 passed), `cargo test -p moa-server atlas_` (2 passed)
      - `node --check` (2종) & `node tests/atlas/test_atlas_ui.mjs`: **ALL PASSED (0 XSS, 0 inline styles, IME & a11y verified)**
      - `bash /srv/moa/scripts/security_lint.sh`: **통과 (금지 패턴 0건)**
      - 라이브 API 증분·정산 검증: `POST /workboard/refresh` 1회차 `gemini_hybrid (gemini-3.8-flash, assets=175)` → 2회차 `ai_skipped_unchanged=True` (0원); `"25~26년 기공료 집계해서 보고해 줘"` → **`4,333,307,341원`** (`2025` 12개월 `2,564,057,085원` + `2026` 1~11월 `1,769,250,256원`, 공백 `2026-12` 1개월, 노션 23개월 중복 자동 제외) — 구글 시트 `요약` 탭과 1원 오차 없이 일치
      - `python tests/atlas/test_atlas_mobile_browser.py`: `360x800` Light/Dark, `375x667`, `390x844`, `768x1024`, `1440x900`, `https://moa.qaredi.com/atlas/` (`390x844`) 전 뷰포트 통과 (`BASELINE_COUNTS: 11,156,1,4,175,798`)

### 미검증 항목
- 실물 휴대폰(물리 iOS Safari / Android 기기) 직접 터치·키보드 검증 (Headless Chrome 모바일 에뮬레이션으로 대체 검증함)
- `tests/wiki_check.sh`: 순수 Rust WSL 환경에 `php` 미설치로 미실행 (rc 127)
- 구글 `전체 기공료 정리 시트`(`1JJlcwAZfQEoFkgwkgXKMyIpf0r8TJEeXgHpMnSzUkog`): `pkdkak@tugether.ai` 계정 `403 Forbidden` 권한 미허용으로 미수집 (권한 부여 후 추가 연동 가능)
- 회사 실제 BigQuery 자격증명 연동 왕복 테스트 (Google Sheets `기공료 통합 시트`, Notion 실문서, Gemini API `gemini-3.8-flash` 라이브 연동은 검증 완료)

## 서버 적용 (Phase 2)

- **사전 백업**: `/var/backups/moa-atlas-phase2-pre-20261228/moa-server.bin` 및 `/var/backups/moa-atlas-phase2-pre-20261228/tbox_re_pre_phase2.dump` (`pg_restore --list` 검증 완료)
- **DB 변경**: `db/migrations/2026-12-28_data_atlas_phase2.sql` 2회 멱등 적용 완료 (`tbox_owner` 소유, `tbox_app`/`tbox_backup` 권한 부여)
- **서비스 상태**: `postgresql`, `moa-rust`, `rea-erp`, `cloudflared` 모두 `active`
- **실패 시 대응**: `/var/backups/moa-atlas-phase2-pre-20261228/moa-server.bin`으로 바이너리 즉시 복귀 가능하며 기존 테이블은 무손실 유지된다.

## 배포 결과 (서버에서만 작성)

- WSL2 `Ubuntu-24.04` (`/srv/moa`, `https://moa.qaredi.com`) Phase 1 + Phase 2 반영 및 E2E 검증 완료 (`2026-12-28`, `deploy/production-state.json` 미수정 유지).

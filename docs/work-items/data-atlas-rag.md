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
   - `atlas_rag.rs` / `atlas_deliverables.rs` / `atlas_handlers.rs`: `extract_embedded_gemini_key` 추가, `GEMINI_SYNTH_MODELS` 최신화(`gemini-3.6-flash`, `gemini-helium`, `gemini-4-neon`, `gemini-3.5-flash-lite`), `gemini_synthesize_dashboard_json`(`responseMimeType: "application/json"`) 구조화 큐레이션 및 `diagnose_atlas_gemini_status`(`gemini_hint` 안내) 추가, `extract_schedule_briefing` 선행 완료/진행(`prior_tasks`) ↔ 후속(`upcoming_tasks`) `predecessor_links` · `WorkstreamChain` · `DeptDomainCard` 생성, `"기본 입력 항목"` 등 빈약한 목차 불릿 건너뛰기 및 `최종 의사결정 마감일(입력)` 파싱 지원
   - `public/assets/atlas-dashboard.{css,js}` + `atlas.{css,js}`: 단일 브랜드 키 컬러(`#0f6a5c`), 3단 구성(1단 KPI+SVG 진행바·부서/도메인 카드 → 2단 선행→후속 연계 흐름도 SVG·시기×갈래 히트맵 SVG·긴급 비중 비교 막대 SVG → 3단 갈래/시기/검색 필터·요약/상세 토글·다크모드·체크리스트 진척률·PDF 인쇄), `/atlas/#rag` 모바일 카드형 UI(`atlas-pill-nowrap` 세로 쪼개짐 제거) 및 `?format=slides` `/review/` 4슬라이드 호환 유지
   - 검증 결과: `node --check`(2종), `node tests/atlas/test_atlas_ui.mjs` 통과, `security_lint.sh`(`/mnt/e/MOA`, `/srv/moa`) 금지 패턴 0건, `cargo test -p moa-core` **60 passed; 0 failed**, `cargo test -p moa-server atlas` **2 passed; 0 failed**, `python tests/atlas/test_atlas_mobile_browser.py` 전 뷰포트(`360x800` Light/Dark, `375x667`, `390x844`, `768x1024`, `1440x900`, `https://moa.qaredi.com/atlas/` `390x844`) 및 대시보드 필터·체크리스트·다크모드·배지 줄바꿈 0건 통과 (`BASELINE_COUNTS: 11,156,1,4,163,798`)

### 미검증 항목
- `Moaapi`(`atlas_connections id=4`, `google_sa` 69바이트)가 실제 `AIza...` Gemini API 키가 아니므로, 사용자가 `[🔑 Gemini API 키 등록]`으로 유효한 `AIza...` 키를 등록한 뒤 `gemini_hybrid` 라이브 JSON 큐레이션 및 `embed-sync` 전체 색인 왕복 테스트 필요
- 실물 휴대폰(물리 iOS Safari / Android 기기) 직접 터치·키보드 검증 (위 5·8번은 Headless Chrome 모바일 에뮬레이션으로 대체 검증함)

## 서버 적용 (Phase 2)

- **사전 백업**: `/var/backups/moa-atlas-phase2-pre-20261228/moa-server.bin` 및 `/var/backups/moa-atlas-phase2-pre-20261228/tbox_re_pre_phase2.dump` (`pg_restore --list` 검증 완료)
- **DB 변경**: `db/migrations/2026-12-28_data_atlas_phase2.sql` 2회 멱등 적용 완료 (`tbox_owner` 소유, `tbox_app`/`tbox_backup` 권한 부여)
- **서비스 상태**: `postgresql`, `moa-rust`, `rea-erp`, `cloudflared` 모두 `active`
- **실패 시 대응**: `/var/backups/moa-atlas-phase2-pre-20261228/moa-server.bin`으로 바이너리 즉시 복귀 가능하며 기존 테이블은 무손실 유지된다.

## 배포 결과 (서버에서만 작성)

- WSL2 `Ubuntu-24.04` (`/srv/moa`, `https://moa.qaredi.com`) Phase 1 + Phase 2 반영 및 E2E 검증 완료 (`2026-12-28`, `deploy/production-state.json` 미수정 유지).

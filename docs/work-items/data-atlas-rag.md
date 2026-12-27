# data-atlas-rag — 데이터 지도 · 멀티 커넥터 & RAG 기반 (`/atlas/`)

- 상태: 서버 검증 완료·main 병합 대기 (Phase 1 완료, Phase 2 후속 진행)
- 작업 브랜치: `cloud/data-atlas-rag`
- 기준 main 커밋: `9ad66b51` (`cloud/sql-workbench` 위에서 분기)
- 후보 커밋: (본 커밋)
- 담당 환경: 클라우드 + 서버 (WSL2 `Ubuntu-24.04` `/srv/moa`)

## 목적과 범위

`E:\moa-mini` POC의 데이터 지도·수집 자산을 본서버 `E:\MOA` (순수 Rust `Axum` + `Tokio` + `SQLx` + PostgreSQL 16 `tbox_re`)로 완전 재작성·이관하고 `/atlas/`(`데이터 지도`) 앱을 구축한다.

### 변경 및 신규 파일
- 정식 문서: `docs/PRD-DATA-ATLAS-RAG.md`, `docs/ARCHITECTURE-DATA-ATLAS-RAG.md`, `docs/work-items/data-atlas-rag.md`
- DB 마이그레이션: `db/migrations/2026-12-28_data_atlas_phase1.sql` (`atlas_departments`, `atlas_connections`, `atlas_oauth_states`, `atlas_assets`, `atlas_columns`, `atlas_blocks`, `atlas_lineage_edges`)
- Rust `moa-core`: `rust/crates/moa-core/src/{lib.rs,atlas_crypto.rs,atlas_profiler.rs,atlas_connectors.rs}` (HKDF-SHA256 + AES-256-GCM, 100% Safe Pure-Rust `RS256` JWT, 병합 헤더·`YYYY-MM`·주제·계보 프로파일러, Notion v1 / Google OAuth2·SA / Drive·Sheets·Slides·Docs / BigQuery 가공본 `dryRun` / 무료 Looker Studio PDF·CSV 스냅샷 커넥터)
- Rust `moa-db`: `rust/crates/moa-db/src/{lib.rs,atlas.rs}` (`owner_only` + `include_reference` SQL 격리 필터 강제)
- Rust `moa-web` · 앱 등록: `config/apps.json`, `rust/crates/moa-web/src/{shell.rs,p3_pages.rs}` (`ShellModule::Atlas`, `데이터 지도` 홈 카드·바로가기)
- Rust `moa-server` · 이관 CLI: `rust/crates/moa-server/src/{main.rs,router.rs,atlas_handlers.rs}`, `rust/crates/moa-server/src/cli/{mod.rs,migrate_moa_mini.rs}`, `rust/crates/moa-server/src/bin/moa_cli.rs`, `scripts/export_moa_mini_ndjson.py`
- 프론트엔드 & 테스트: `public/assets/{atlas.css,atlas.js,sql.js}`, `tests/atlas/test_atlas_ui.mjs`

### 범위 밖 후속 작업 (Phase 2)
- `gemini-embedding-001` 768차원 벡터 임베딩 + RRF 하이브리드 검색 + 이종 시트/BQ 결정론적 병합 집계(`'25~'26년 기공료` 등) + 카톡/`.xlsx`/4슬라이드 보고서 패키저

## 검사

1. **JS 구문 · UI · 회귀 테스트**:
   - `node --check public/assets/atlas.js` & `public/assets/sql.js`: 통과 (exit 0)
   - `node tests/atlas/test_atlas_ui.mjs`: **ALL PASSED (0 XSS, 0 inline styles, IME & a11y verified)**
   - `node tests/sql/run_sql_regression.mjs`: **SQL_REGRESSION_SUITE: ALL PASSED** (20 suites + `test_review_ui.mjs` + `bench_sql_50k.mjs`)
2. **보안 린트 (`bash /srv/moa/scripts/security_lint.sh`)**:
   - `/mnt/e/MOA` 및 `/srv/moa` 모두 **결과: 통과 (금지 패턴 0건)**
3. **Rust 단위 테스트 (`cargo test`)**:
   - `moa-core`: **53 passed; 0 failed** (`atlas_crypto`, `atlas_profiler`, `atlas_connectors` 포함)
   - `moa-db`: 컴파일 통과 (**0 failed**)
   - `moa-web`: **21 passed; 0 failed** (`atlas_shell_renders_canonical_layout_and_sidebar` 포함)
   - `moa-server`: **53 passed; 0 failed; 2 ignored** (`atlas_handlers::tests::*` 포함) / `moa_cli`: **1 passed; 0 failed**
4. **실서버 이관 및 라이브 HTTP/HTTPS · 격리 E2E 검증 (`http://127.0.0.1:8080`, `https://moa.qaredi.com`)**:
   - `moa_cli migrate-moa-mini` 결과: `atlas_departments=9`, `atlas_notion=163`, `atlas_vault=798`, `atlas_blocks=13,667` (`13,504` 금고 + `163` 노션), `atlas_columns=83,813` 적재 완료 (`/tmp/moa_mini_export.ndjson` 즉시 삭제)
   - 비인증(`http://127.0.0.1:8080` & `https://moa.qaredi.com`): `/tbox/api/health` `200`, `/atlas` `302 /atlas/`, `/atlas/` `302 /tbox/login?to=/atlas/`, `/atlas/api/bootstrap` `401`, `/tbox/assets/atlas.{css,js}` `200`
   - 소유자 격리(`owner_only` + `include_reference`):
     - `pkdkak1` (`id=1`): 스위치 OFF `163`건(금고 `0`건, 금고 UUID 조회 `404`) → 스위치 ON `961`건(`163+798`, 상세 `200`, CSV 내보내기 `200`)
     - `pkdkak1` 역할로 보기(`acting=Employee`): 스위치 미노출, 금고 `0`건, 직접 UUID `404`
     - 타 `Admin`(`synth_atlas_adm`) · `Employee` · `Guest`: 스위치 미노출, `?include_reference=1` 강제 호출 및 직접 UUID 조회에도 `0`건 / `404` 차단 (`Guest`는 `403` 차단)
     - 무료 Looker Studio 등록 + CSV 스냅샷 첨부(`covered_months=["2025-06"]`, `topic_tags=["lab_fee"]`) 후 테스트 자산 정리 완료

### 미검증 항목
- 실제 회사 운영 Notion Integration Token · Google Workspace OAuth/Service Account · GCP BigQuery 실프로젝트 자격증명 연동 왕복 테스트 (자격증명 등록 전이므로 미검증)
- 실물 휴대폰(iOS Safari / Android) 브라우저 화면 검증

## 서버 적용

- **사전 백업**: `/var/backups/moa-atlas-pre-20261228/moa-server.bin` 및 `/var/backups/moa-atlas-pre-20261228/tbox_re_pre_atlas.dump` (`pg_restore --list` TOC `1,851`개 확인)
- **DB 변경**: `db/migrations/2026-12-28_data_atlas_phase1.sql` 2회 멱등 적용 완료 (`tbox_owner` 소유, `tbox_app`/`tbox_backup` 권한 부여)
- **기존 데이터 보존**: 적용 전/후 모두 `users=11`, `files=156`, `sql_assets=1`, `review_documents=3` 동일 유지, `postgresql`·`moa-rust`·`rea-erp`·`cloudflared` 모두 `active`
- **실패 시 대응**: `/var/backups/moa-atlas-pre-20261228/moa-server.bin`으로 즉시 복귀 가능하며 `atlas_*` 신규 테이블은 보존한다.

## 배포 결과 (서버에서만 작성)

- WSL2 `Ubuntu-24.04` (`/srv/moa`, `https://moa.qaredi.com`) Phase 1 반영 및 E2E 격리 검증 완료 (`2026-12-28`, `deploy/production-state.json` 미수정 유지).

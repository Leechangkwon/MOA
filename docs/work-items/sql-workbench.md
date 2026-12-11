# sql-workbench — 형식 무관 SQL 워크벤치 · 병원 데이터 오케스트레이션 앱 (`/sql/`)

- 상태: 클라우드 검증 완료·서버 검증 대기
- 작업 브랜치: `cloud/sql-workbench`
- 기준 브랜치·커밋: `cloud/document-review` `f59c4395` (`origin/main` `64cc21c3`)
- 담당 환경: 클라우드 (WSL2 격리 사본에서 Rust/보안린트 검증, 라이브 `/srv/moa` 미변경)

## 목적과 범위

병원 데이터 분석·오케스트레이션(GCP BigQuery · Google Sheets · Looker) 실무와 준비를 위해 MOA 내부에 정식 앱 `/sql/`을 구축한다. 실제 환자·병원 데이터(CSV · TSV · XLSX · JSON · Parquet · Google Sheets 붙여넣기)는 MOA 서버로 업로드하지 않고 브라우저 내 셀프호스팅 **DuckDB-Wasm**에서만 실행하며, MOA PostgreSQL에는 SQL/LookML/시트 수식 자산·버전 이력·병원 KPI 사전·4계층 DAG 메타만 저장한다.

### 변경 및 신규 파일
- DB 마이그레이션: `db/migrations/2026-12-12_sql_workbench.sql` (`sql_assets`, `sql_asset_versions`, `sql_glossaries`, `sql_pipelines` 4개 테이블 및 `tbox_owner`/`tbox_app`/`tbox_backup` 권한)
- Rust 백엔드: `rust/crates/moa-db/src/lib.rs`, `rust/crates/moa-db/src/sql.rs`, `rust/crates/moa-server/src/main.rs`, `rust/crates/moa-server/src/router.rs`, `rust/crates/moa-server/src/middleware.rs`, `rust/crates/moa-server/src/sql_handlers.rs`
- 공통 셸·앱 등록: `rust/crates/moa-web/src/shell.rs`, `config/apps.json`
- 프론트엔드 & 가상 병원 팩: `public/assets/sql.css`, `public/assets/sql-engine.js`, `public/assets/sql-hospital-pack.js`, `public/assets/sql.js`
- 셀프호스팅 벤더 번들: `tools/sql-vendor/{package.json,package-lock.json,.gitignore,entry-duckdb.mjs,entry-xlsx.mjs,build.mjs}`, `scripts/vendor_sql_engine.sh`, `public/assets/sql/vendor/{duckdb-bundle.js,duckdb-mvp.wasm,duckdb-browser-mvp.worker.js,xlsx.bundle.js,MANIFEST.json,LICENSES.txt}`
- 테스트·문서: `tests/sql/test_sql_workbench.mjs`, `docs/MOA-ROADMAP-2026.md`, `docs/work-items/sql-workbench.md`

### 보안 및 격리 설계
- **로컬 데이터 격리**: `/sql/` 응답 CSP는 `default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self' blob:; style-src 'self'; connect-src 'self' blob: data:; object-src 'none'; frame-ancestors 'none'`로 고정하며, `/tbox/assets/sql/vendor/` 워커 응답에도 동일한 스코프 CSP를 적용해 외부 도메인 전송을 브라우저 수준에서 원천 차단한다.
- **PHI 자동 감지 · 마스킹 게이트**: 적재 전 환자명·주민번호(체크섬)·휴대전화·이메일·카드번호(Luhn)·차트번호를 자동 스캔해 마스킹·결정적 솔트 해시(JOIN 키 유지)·컬럼 제외·로컬 원본 유지(경고 배지)를 선택한다.
- **권한·감사**: `Guest` 역할 페이지/API 전면 차단(`403`), `private`/`team`/`company` 스코프 및 CSRF/Forced Gate/Consent Gate 강제, `/sql/api/tbox-files/{id}/raw`는 `can_read_file_effective` + `scan_status == 'clean'` + `!exec_content` + SHA-256 검증 + 허용 확장자만 전달한다.
- **DOM 안전**: `createElement` + `textContent` 전용 (`innerHTML`/`outerHTML`/`document.write`/`eval`/인라인 `.style.` 0건).

### 범위 밖 후속 작업 (Phase 2)
- 실제 GCP(BigQuery REST API · Google Sheets API) 브라우저 OAuth 직접 연동 및 실행 전 `dryRun` 스캔 바이트·예상 비용 확인

## 검사

모두 Windows 호스트 Node 및 WSL2 격리 사본(`/tmp/moa-sql-test`, 라이브 `/srv/moa` 및 운영 DB 미변경)에서 실행 후 임시 디렉터리를 정리했다.

1. 벤더 번들 재현성 검증 (`node tools/sql-vendor/build.mjs --verify`):
   - 통과 (`sql-vendor verify OK (all files byte-identical)`, `@duckdb/duckdb-wasm@1.32.0`, `fflate@0.8.4`)
2. JS 구문 · 단위 · XSS/PHI/방언변환/DAG 테스트:
   - `node --check public/assets/{sql-engine.js,sql-hospital-pack.js,sql.js}`: 각 종료 0
   - `node tests/sql/test_sql_workbench.mjs`: **ALL PASSED (6 suites, 0 XSS, 0 inline styles)**
3. 순수 Rust 보안 린트 (`bash scripts/security_lint.sh /tmp/moa-sql-test`):
   - **결과: 통과 (금지 패턴 0건)**
4. Rust 단위 테스트 (`CARGO_TARGET_DIR=/tmp/moa-sql-target`):
   - `cargo test -p moa-core`: **45 passed; 0 failed**
   - `cargo test -p moa-db --lib`: 컴파일 통과 (**0 failed**)
   - `cargo test -p moa-web`: **19 passed; 0 failed** (`sql_shell_renders_canonical_layout_and_sidebar` 포함)
   - `cargo test -p moa-server`: **44 passed; 0 failed; 2 ignored** (`sql_handlers::tests::*` 3건 포함) / `moa_cli` **1 passed; 0 failed**

### 미검증 항목 (서버 통합·실브라우저 단계 필수)
- 실 PostgreSQL(`tbox_re`) 대상 `db/migrations/2026-12-12_sql_workbench.sql` 적용 및 `/sql/api/*` 실 HTTPS 엔드투엔드 확인
- 실물 PC/모바일 브라우저에서 DuckDB-Wasm 초기화, 가상 병원 5종 데이터 적재, PHI 마스킹 모달, 4계층 DAG 순차 실행 및 XLSX/CSV/HTML 내보내기 체감 확인

## 서버 적용

- DB 변경: `db/migrations/2026-12-12_sql_workbench.sql` (100% 신규 테이블 4개 추가, 기존 테이블 변경·삭제 없음, 멱등 실행 가능)
- 패키지/설정/cron/서비스: 추가 OS 패키지·`.env`·systemd 변경 없음 (`public/assets/sql/vendor/` 정적 자산 동기화만 필요)
- 기존 데이터 보존과 충돌 판정: 기존 자료실·커뮤니티·ERP·FP&A·문서 리뷰 테이블 및 경로와 무충돌
- 모의 적용과 실제 HTTPS 확인: 배포 지시 시 사전 DB·바이너리 백업 → 마이그레이션 적용 → `/srv/moa` 동기화 및 릴리스 빌드 → `moa-rust` 원자적 교체 → 실 HTTPS `/sql/` 및 합성 계정 API 검증 순으로 진행 (`deploy/production-state.json`은 서버 검증 후 갱신)
- 실패 시 대응: 이전 `/usr/local/bin/moa-server` 바이너리로 즉시 복귀 가능하며 신규 `sql_*` 테이블과 데이터는 보존한다.

## 배포 결과 (서버에서만 작성)

- 서버 검증 및 배포 대기 중 (`deploy/production-state.json` 미수정).

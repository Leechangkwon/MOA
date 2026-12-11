# sql-workbench — 형식 무관 SQL 워크벤치 · 병원 데이터 오케스트레이션 앱 (`/sql/`)

- 상태: 배포 완료 (WSL2 서버 반영 · main 병합 대기)
- 작업 브랜치: `cloud/sql-workbench`
- 기준 브랜치·커밋: `cloud/document-review` `f59c4395` (`origin/main` `64cc21c3`)
- 후보 커밋: `2d155deb` (구현/격리 검증)
- 담당 환경: 클라우드 + 서버 (WSL2 `Ubuntu-24.04` `/srv/moa` 반영 완료)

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
   - `node tests/sql/test_sql_workbench.mjs`: **ALL PASSED (11 suites, 0 XSS, 0 inline styles)** (DOT 보존·18시트 고유 명명·추천 SQL 레시피·클릭 집계 빌더·XLSX 제목행/상단 합계행 건너뛰기·2줄 병합 헤더·합계행 제거·숫자 정제·병합셀 아래채움·다중 시트 통합 포함)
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

- **반영 대상 · 시각**: WSL2 `Ubuntu-24.04` (`/srv/moa`, `https://moa.qaredi.com`), `2026-12-12T01:09~01:14+09:00`
- **적용 커밋 · 바이너리**: `cloud/sql-workbench` `2d155deb`의 20개 런타임/벤더/마이그레이션/문서 파일 반영 (`/srv/moa` LF 정규화 동기화 + `duckdb-mvp.wasm` 포함 벤더 6파일 `MANIFEST.json` SHA-256 검증), `/usr/local/bin/moa-server` 릴리스 빌드 (`45,180,232` 바이트) 원자적 교체 후 `moa-rust`, `postgresql`, `rea-erp`, `cloudflared` 모두 `active`
- **사전 백업 검증**:
  - 바이너리 · 수정 소스 백업: `/var/backups/moa-sql-pre-20261212/` (`moa-server.bin` `44,410,616` 바이트 및 기존 6개 수정 파일 보존)
  - DB 백업: `/var/backups/moa-sql-pre-20261212/tbox_re_pre_sql.dump` (`8,034,548` 바이트, `pg_restore --list` TOC `1,780`개 검증 통과)
- **DB 마이그레이션 · 린트**:
  - `db/migrations/2026-12-12_sql_workbench.sql` 2회 멱등 적용 통과, `tbox_app`의 `sql_assets`, `sql_asset_versions`, `sql_glossaries`, `sql_pipelines` `SELECT,INSERT,UPDATE,DELETE` 권한 확인
  - `bash /srv/moa/scripts/security_lint.sh /srv/moa`: 통과 (금지 패턴 0건)
- **실 HTTPS 엔드투엔드 검증 (`https://moa.qaredi.com`)**:
  - 비인증: `GET /tbox/api/health` → `200`, `GET /sql` → `302 /sql/`, `GET /sql/` → `302 /tbox/login?to=/sql/`, `GET /sql/api/bootstrap` → `401`, 정적/벤더 자산 7종 `GET` → 모두 `200` (`duckdb-browser-mvp.worker.js` CSP `'wasm-unsafe-eval'` 포함), `HEAD /tbox/assets/sql/vendor/duckdb-mvp.wasm` → `200` (`39,362,651` 바이트)
  - 합성 인증 계정(`synth_sql_e2e`, 종료 시 완전 삭제): `GET /sql/` → `200` (`id="sql-workbench-app"`, `data-service="sql"`, `data-duckdb-ready="1"`, `data-xlsx-ready="1"`, `script-src 'self' 'wasm-unsafe-eval'`, `worker-src 'self' blob:`), `GET /sql/api/bootstrap` → `200` (`vendor_ready={"duckdb":true,"xlsx":true}`), `POST /sql/api/assets` → `201`, `PATCH /sql/api/assets/{id}` → `200` (`current_version=2`), `GET /sql/api/assets/{id}/versions` → `200` (`2`건), `POST /sql/api/pipelines` → `201`, `POST /sql/api/glossaries` → `201`
- **데이터 보존 확인**: 배포 전/후 모두 `public.users=11`, `public.files=156`, `sql_assets=0`, `sql_pipelines=0`, `sql_glossaries=0`, `synth_users=0` (`deploy/production-state.json` 미수정 유지)
- **롤백 경로**: `/var/backups/moa-sql-pre-20261212/moa-server.bin` → `/usr/local/bin/moa-server` 및 `/var/backups/moa-sql-pre-20261212/src/*` 원복 후 `systemctl restart moa-rust.service`
- **잔여 항목**:
  - 실물 브라우저에서 DuckDB-Wasm 초기화, 가상 병원 5종 데이터 적재, PHI 마스킹 모달 및 4계층 DAG 실행 화면 직접 확인
  - `main` 병합 후 필요 시 `deploy/production-state.json` 갱신 및 원격 `push`
- **후속 UX·멀티시트·테마 보정 (`2026-12-12T01:30+09:00`)**:
  - `sql.css`: `[data-service="sql"]` MOA 테마 변수(`--moa-sql`, `--moa-sql-tint`) 및 `.btn--quiet`/폴백 버튼 색 추가 (라이트 모드 흰 글자 가림 해소)
  - `entry-xlsx.mjs` → `xlsx.bundle.js` (`20,539` 바이트, `MANIFEST.json` SHA-256 일치): 한국어 엑셀 상단 제목행(`A1`) 건너뛰기·실제 헤더행(`1..9`행) 자동 감지 추가
  - `sql-engine.js` · `sql.js`: 파일명 점(`.1_시트`) 절단으로 18시트가 1개로 덮어써지던 버그 수정(`dedupeTableNames`), 적재 즉시 첫 시트 자동 미리보기, 시트 전환 칩·원클릭 추천 SQL 5종·클릭 집계 빌더(`buildSmartRecipes`, `buildGuidedGroupQuery`) 추가 및 `?v=20261212b` 워커/XLSX 캐시 무효화
  - 실 HTTPS 캐시버스트 검증 통과: `sql.css` (`13,670` 바이트), `sql-engine.js` (`47,381` 바이트), `sql.js` (`78,057` 바이트), `xlsx.bundle.js?v=20261212b` (`20,539` 바이트) 모두 `200`, `security_lint.sh` 0건 통과
- **데이터 정리 · 헤더 가공 스튜디오 추가 (`2026-12-12T01:36+09:00`)**:
  - `entry-xlsx.mjs` → `xlsx.bundle.js` (`21,267` 바이트, `MANIFEST.json` SHA-256 일치): `summary_상세` 상단 `합계/0/true` 행을 건너뛰는 25행 스캔 헤더 감지기 및 원본 `rawMatrix`/`headerRowIndex` 보존
  - `sql-engine.js`: `extractHeadersFromMatrix`(2줄 병합 헤더 수평 전개), `applyPrepRecipeToMatrix`(헤더 행 지정·컬럼명 변경·빈 열 제외·합계/소계 행 제거·숫자 콤마/원/괄호 정제·날짜 정규화·병합셀 아래채움), `mergePreparedDatasets`(동일 양식 다중 시트 `시트명` 포함 일괄 통합) 구현
  - `sql.css` · `sql.js`: **「🛠 헤더 · 데이터 정리 (시트 통합)」** 스튜디오 모달(1~12행 원시 행 선택 · 컬럼 일괄 정제 · 같은 열 개수 시트 자동 체크 합치기 · 5행 미리보기 · 덮어쓰기/`stg_*` 새 테이블 생성) 추가
  - 실 HTTPS 캐시버스트 검증 통과: `sql.css` (`15,250` 바이트), `sql-engine.js` (`54,767` 바이트), `sql.js` (`101,522` 바이트), `xlsx.bundle.js?v=20261212c` (`21,267` 바이트) 모두 `200`, `security_lint.sh` 0건 통과

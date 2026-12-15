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
- **병원·MSO 대표 보고서 오케스트레이션 MVP 추가 (`2026-12-12T16:30+09:00`, 로컬 검증 완료 · 서버 반영 대기)**:
  - `public/assets/sql-engine.js`: 가로형 월 컬럼 자동 감지·계층형 Unpivot (`detectMonthColumns`, `unpivotWideMatrix`), 파이프라인 DQ 규칙 확장 (`formula_sanity` 항등식 검증 · `threshold_alert` 경고/중단), `/review/` 2슬라이드 호환 Executive HTML/SVG 보고서 생성기 (`buildExecutiveReportModel`, `generateExecutiveReportHtml`, A4 가로 `@media print` 포함) 구현
  - `public/assets/sql-hospital-pack.js`: 100% 합성 기반 **병원·MSO(Maestro 표준) 4개 테이블 팩** (`buildSyntheticMaestroMsoDatasets`), 대표 보고/분리 손익 SQL 템플릿 2종, **4계층 Maestro 대표 보고 DAG** (`pipe_maestro_hospital_mso_exec`), 병원·MSO KPI 용어 6종 추가
  - `public/assets/sql.js` · `public/assets/sql.css`: Data Prep 모달 내 가로형 월 Unpivot 옵션, 배너/좌측 패널 `병원·MSO(Maestro) 팩 적재`, 파이프라인 파라미터 입력 바, 순수 DOM/SVG (`createElementNS`) 대표 보고서 미리보기 모달 및 **원클릭 `/review/` 상신(`POST /review/api/docs`)** 연결
  - 검증: `node --check public/assets/{sql-engine.js,sql-hospital-pack.js,sql.js}` 통과, `node tests/sql/test_sql_workbench.mjs` **ALL PASSED (14 suites, 0 XSS, 0 inline styles)**, JS/Rust 금지 패턴 스캔 0건 (`deploy/production-state.json` 미수정, DB 마이그레이션 없음)
  - 미검증: 실물 브라우저 내 DuckDB-Wasm Maestro DAG 실행 및 `/review/` 실서버 HTML 슬라이드 업로드·Excalidraw 피드백 E2E (서버 반영 후 확인 예정)
- **대표 보고서 4슬라이드 의사결정 고도화 (IBCS · Minto · Balanced Scorecard 적용, `2026-12-12T17:35+09:00`)**:
  - `public/assets/sql-hospital-pack.js`: 5번째 합성 데이터셋 `raw_maestro_cash_ar`(가용현금·MSO 미수·30일 연체·익월 예약 선행지표) + `+3개월` 미래 BP(`2026-05..2026-07`) 추가, `pipe_maestro_hospital_mso_exec` DAG를 `rep_ceo_growth_bridge`(기존점 vs 신규점 분해·퍼널)·`rep_ceo_branch_alerts`(이상 지점 자동 경보)·`rep_ceo_cash_ar`·`rep_ceo_rolling_forecast`(6개월 실적+예측 vs BP) 포함 14노드로 확장
  - `public/assets/sql-engine.js`: `renderIbcsVarianceSvgString`(성장 Bridge 폭포수)·`renderRollingForecastSvgString`(IBCS 빗금 예측 + Bull/Bear 범위 + BP 마커) 및 Slide 3·4 HTML/Decision Ask 카드 생성, `review-board.js` `postMessage('moa-review-goto')` 4슬라이드 범용 전환 지원
  - `public/assets/sql.js` · `public/assets/sql.css`: `/sql/` 4슬라이드 미리보기 탭(1~4·전체) 및 순수 DOM SVG 렌더러(`renderIbcsVarianceSvgDom`, `renderRollingForecastSvgDom`)·다크모드 대응 의사결정 카드 스타일 추가
  - `tests/sql/test_sql_workbench.mjs`: 5개 데이터셋·미래 BP·4슬라이드/4 SVG/XSS 방어 검증 추가 (`deploy/production-state.json` 미수정, DB 마이그레이션 없음)
- **보안 진단 조치 & 모의 해킹 방어 검증 (`2026-12-13T01:15+09:00`)**:
  - **프론트/SQL 워크벤치 (`public/assets/sql-engine.js`, `sql.js`)**: `FNV-1a`를 동기 FIPS 180-4 `SHA-256` + CSPRNG 세션 솔트(`crypto.getRandomValues`)로 교체, `scanPhi`를 전수/계층 샘플링(2000행 전체, 초과 시 2000행 스트라이드) 및 생년월일/사업자번호/진단명 추가, `rowsToCsv` 수식 인젝션 방어(`'=`, `'+`, `'-`, `'@`), `bindParams` 날짜/연월/제어문자 정규화, 미마스킹 PHI 적재 시 `/review/` 상신 강제 차단(`hardBlock: true`), 생성 HTML `message` 리스너 `ev.source !== window.parent` 검증 추가
  - **SQL API · ERP · 미들웨어 · 라우터 (`sql_handlers.rs`, `erp_proxy.rs`, `middleware.rs`, `router.rs`)**: `patch_sql_glossary`·`patch_sql_pipeline` 입력 길이 검증 및 4개 PATCH/DELETE 감사 로그 추가, `/erp/` `ROLE_GUEST` 차단 및 비-GET `Origin`/`Sec-Fetch-Site` 검사, `extract_client_ip` XFF 최우측 비신뢰 홉 채택, `/sql/api/*`·`/review/api/*comments*` 2 MiB JSON 본문 한도 적용
  - **문서 리뷰 (`review_engine.rs`, `review_handlers.rs`, `review-board.js`)**: 업로드 HTML 서버 정화(`sanitize_uploaded_html`: `script`/`iframe`/`object`/`embed`/`base`/`foreignobject`, `on*`, `srcdoc`, 위험 URI 제거), 서버 측 슬라이드 슬라이싱(`render_single_html_slide`, `raw-html?page=N`), `RAW_HTML_SANDBOX_CSP`에서 `allow-scripts`·`script-src` 완전 제거(`sandbox; ... script-src 'none'`), `download` HTML 정화, `REVIEW_BOARD_CSP` WebSocket 오리진 제한(`ws: wss:` 제거), PPTX 매크로(`vbaProject.bin`)·Zip Bomb(150 MiB)·위험 외부 `.rels` 차단, `delete_review_comment` `can_edit_doc` + 감사 로그 추가
  - **검증**: `security_lint.sh` 0건, `node tests/sql/test_sql_workbench.mjs` 15개 스위트 통과, `node tests/review/test_review_ui.mjs` 통과, `cargo test -p moa-server` 48 passed / 0 failed (1 in `moa_cli`), WSL2 `/usr/local/bin/moa-server` 재빌드·기동 후 라이브 방어 점검(`A1`~`A6`: Guest 403, ERP 교차출처 403, SQL PATCH 400+감사로그, 2MiB JSON 413, HTML `raw-html?page=2` scriptless CSP·무해화·매크로 PPTX 400, 강등 후 코멘트 삭제 403) 전수 통과 및 합성 테스트 행 완전 정리 (`BASELINE == POST_CLEANUP`)
  - **Computer Use 브라우저 확인 및 미검증**: `https://moa.qaredi.com/sql/`·`/tbox/login?to=//evil.com`·`http://127.0.0.1:8080/tbox/login` 오픈 리다이렉트 차단 및 `script-src 'self'` CSP 동작 확인(Cloudflare Web Analytics 삽입 스크립트 차단 포함). 브라우저 창은 미로그인 상태로 로그인 페이지에 정지(`AUTH_REQUIRED`)되어 로그인 후 브라우저 GUI 내 `/sql/`·`/review/` 상호작용은 추가 로그인 시 확인 가능 (`deploy/production-state.json` 미수정)
- **로그인 후 Computer Use 실서버 E2E 검증 · 라이브 버그 3건 수정 및 재검증 (`2026-12-13T01:34+09:00`)**:
  - **수정 1 (`public/assets/sql.js` `openPhiDialog`)**: `model.failedNodes` 잔존 블록으로 발생하던 `ReferenceError` 제거 (`가상 병원 5종 적재` 및 CSV/XLSX PHI 게이트 정상 복구)
  - **수정 2 (`public/assets/sql.js` `submitExecutiveReportToReview`)**: `state.user.team_id`가 `null`일 때 `visibility: 'team'` 고정 전송으로 발생하던 `POST /review/api/docs` HTTP `400` 해소 (`team_id` 미소속 시 `'private'` 폴백, 팀 소속 시 `team_id` 명시 전송)
  - **수정 3 (`public/assets/sql-engine.js` `queryRaw` · `public/assets/sql-hospital-pack.js`)**: DuckDB-Wasm Arrow 128비트 `HUGEINT`/`Int64` TypedArray(`16B`/`8B`)를 부호 있는 `BigInt`→안전 정수로 복호화하고 `rep_ceo_growth_bridge`(`db_count`)·`rep_ceo_cash_ar`(`next_month_bookings`)에 `ROUND(..., 0)`를 적용해 Slide 4 `익월예약(건)` `NaN` 표시 결함 해결
  - **로컬·린트·라이브 브라우저 재검증 완료**:
    - `node --check` 3종·`node tests/sql/test_sql_workbench.mjs` (**ALL PASSED (15 suites, 0 XSS, 0 inline styles)**)·`verify_maestro_pipeline_sql.py` (**ALL OK**)·`/srv/moa/scripts/security_lint.sh /srv/moa` (**금지 패턴 0건**) 통과
    - 실서버 `https://moa.qaredi.com/sql/` 인증 브라우저 E2E: (1) `가상 병원 5종 적재` PHI 모달 무오류 오픈 → `환자명` 원본 유지 선택 시 경고 배지 및 `/review/` 상신 클라이언트 보안 차단(`POST /review/api/docs` 0건) 확인, (2) 클린 `병원·MSO(Maestro) 팩` 14노드 DAG/20 DQ PASS + Slide 3 `DB수`(합계 `74,902`)·Slide 4 `익월예약(건)`(합계 `21,358`, `NaN` 0건) 정상 출력, (3) 직접 `/review/` 상신 `201 Created` 및 `/review/` 보드 `<iframe sandbox="">` + `raw-html?page=1..4` 전환·스크립트 차단 확인 후 임시 문서 `DELETE 200 OK` 정리 완료 (`0`건 잔존, `deploy/production-state.json` 미수정)
- **Block 2 · 실데이터 Maestro 표준 매핑 스튜디오 & T-box 자료실 빠른 적재 (`2026-12-13T08:40+09:00`)**:
  - `public/assets/sql-engine.js`: `decodeArrowCellValue` 분리·내보내기, 5개 `MAESTRO_SCHEMA_CONTRACTS`(`raw_maestro_hospital_monthly`, `bp_targets`, `mso_pl`, `cash_ar`, `entity_map`), 연월 정규화(`normalizeReportMonthValue`), 한글·영문 별칭 자동 매핑(`suggestMaestroColumnMapping`), 단위 스케일 변환(`applyMaestroContractMapping`), 적재 전 계약/중복키/단위이상 검증(`validateMaestroContract`) 추가
  - `rust/crates/moa-server/src/sql_handlers.rs` · `router.rs`: `GET /sql/api/tbox-files` 엔드포인트 추가 (`ROLE_GUEST` 403, `scan_status == "clean"` · `!exec_content` · 허용 확장자 · 50MB 이하 · ACL 읽기 권한 필터링) 및 `validates_tbox_file_sql_eligibility` 단위 테스트
  - `public/assets/sql.js` · `sql.css`: `📁 자료실 불러오기`(`openTboxPickerDialog`) 및 `🧭 Maestro 표준 매핑` 스튜디오(`openMaestroMappingDialog`: 프리셋 저장/재사용, 단위 변환, 실시간 계약 검증, 5행 미리보기, 로컬 적재) 추가 및 `openVersionsDialog` 내 잔존 `model.failedNodes` 참조 정리
  - 검증: `node --check` 4종·`node tests/sql/test_sql_workbench.mjs` (**ALL PASSED (17 suites, 0 XSS, 0 inline styles)**)·`verify_maestro_pipeline_sql.py` (**ALL OK**)·`/srv/moa/scripts/security_lint.sh /srv/moa` (**금지 패턴 0건**)·`cargo test -p moa-server` (49 passed / 2 ignored, `moa_cli` 1 passed), WSL2 릴리스 재빌드 후 `wsl_8080:200`·`public_health:200`·비인증 `GET /sql/api/tbox-files` `401` 확인 (`deploy/production-state.json` 미수정)
- **Block 3 · 대표 보고서 v2 · What-If · 드릴다운 · 스냅샷 비교 (`2026-12-13T08:48+09:00`)**:
  - `public/assets/sql-engine.js`: `computeSlide4CashSummary`·`simulateExecutiveWhatIf`(마케팅비율 ±%p · 신규점 램프업 % · 30일 연체 회수율 기반 예측·MSO 영업이익·Runway 실시간 재계산, 원본 불변)·`buildExecutiveSnapshotSummary`·`diffExecutiveSnapshots`·`buildExecutiveAlertMarkdown` 구현, `generateExecutiveReportHtml` 내 리니지(`DQ X/Y`)·What-If 배너·반응형(`720px`)·A4 가로 `@page` 정밀 보정 추가
  - `public/assets/sql.js` · `sql.css`: 미리보기 모달 내 Slide 1 리니지·`localStorage` 스냅샷 저장/변동 비교 바, Slide 3 이상 지점 6개월 추이 로컬 DuckDB 드릴다운, Slide 4 3축 What-If 슬라이더·Decision Ask 인라인 편집기·`📋 경보·안건 요약 복사` 추가
- **Block 4 · 월말 마감 5단계 체크리스트 · 실행 감사 이력 DB/API (`2026-12-13T08:48+09:00`)**:
  - `db/migrations/2026-12-13_sql_pipeline_runs.sql`: `public.sql_pipeline_runs` 신규 테이블·인덱스·`tbox_app`/`tbox_backup` 권한 추가(100% additive·멱등, 원시/PHI 행 미저장)
  - `rust/crates/moa-db/src/sql.rs` · `moa-server/src/{sql_handlers,router}.rs`: `GET/POST /sql/api/pipeline-runs` (Guest 403, CSRF/팀 스코프 검증, JSON 크기/상태 체크, `sql.pipeline.run` 감사 로그) 및 `validates_pipeline_run_statuses` 단위 테스트 추가
  - `public/assets/sql.js` · `sql.css`: `월말 마감 5단계 체크리스트` UI 및 DAG 실행·`/review/` 상신 시 실행 감사 이력 자동 기록/표시
  - 검증: `node --check`·`node tests/sql/test_sql_workbench.mjs` (**ALL PASSED (18 suites, 0 XSS, 0 inline styles)**)·`verify_maestro_pipeline_sql.py` (**ALL OK**), WSL2 사전 백업(`/var/backups/moa-sql-runs-pre-20261213.dump`, TOC 1,836)·마이그레이션 2회 멱등 적용·`security_lint.sh` 0건·`cargo check -p moa-db`·`cargo test -p moa-server` (50 passed / 2 ignored, `moa_cli` 1 passed), 릴리스 재빌드 후 `wsl_8080:200`·`wsl_runs_unauth:401` 확인 (`deploy/production-state.json` 미수정)
- **Block 5 · 5만 행 성능 벤치마크 · 통합 회귀 스위트 · 라이브 API 보안/격리 검증 (`2026-12-13T08:55+09:00`)**:
  - `tests/sql/bench_sql_50k.mjs`: 50,000행(1,389개 지점×36개월 합성 원 단위 데이터) 기준 `scanPhi=2.1ms`, `mapValidate=192~210ms`, `rowsToCsv=61~63ms`, `reportHtml(What-If+4슬라이드)=3ms`, `heap=46.4MB` (`BENCH_50K: ALL OK`)
  - `tests/sql/run_sql_regression.mjs`: `node --check` 4종 + `tests/sql/test_sql_workbench.mjs`(18 스위트, 0 XSS, 0 인라인 스타일) + `tests/review/test_review_ui.mjs` + `tests/sql/bench_sql_50k.mjs` 순차 실행(`SQL_REGRESSION_SUITE: ALL PASSED`)
  - 라이브 API 보안·격리 검증(`http://127.0.0.1:8080`, 합성 계정 3종 종료 시 완전 정리): Guest `403` (`/sql/api/tbox-files`, `GET/POST /sql/api/pipeline-runs`), Member `GET /sql/api/tbox-files` `200` (`Cache-Control: no-store`), CSRF 누락 `403`, 잘못된 `status` `400`, `private` 실행 이력 `201 Created` 및 타 사용자 격리 확인, `BASELINE == POST_CLEANUP` (`users=11, files=156, sql_assets=1, sql_pipelines=0, sql_pipeline_runs=0, review_documents=2`)
  - 린트·헬스: `/srv/moa/scripts/security_lint.sh /srv/moa` (**금지 패턴 0건**), `https://moa.qaredi.com/tbox/api/health` (`200`), `cloud/sql-workbench` 브랜치 정리 완료 (`a1dde86e`, `8110e428`, `7724faa6`, `df74e98b`, `08c30b17`, `fd650919` — `deploy/production-state.json` 미수정 유지)
  - **Chrome DevTools 실브라우저 Desktop(`1440×900`) · Mobile(`390×844`) E2E 검증 및 라이브 UI 수정 2건 (`2026-12-13T22:42+09:00`)**:
    - **수정 1 (`public/assets/sql.js` `openMaestroMappingDialog`)**: `localEngine.tables` 메타에 존재하지 않는 `sourceInfo.rows` 참조(`0행` 표시)를 `localEngine.queryRaw('SELECT * FROM ...')` 비동기 조회로 교체해 CSV·XLSX·Sheets·Parquet·Data Prep 전 테이블 실데이터 매핑 복구
    - **수정 2 (`public/assets/sql.css` `.sql-dialog__foot`)**: `flex-wrap: wrap;` 추가로 `390×844` 모바일 모달 하단 버튼 넘침 해소
    - **재검증 결과 (`https://moa.qaredi.com/sql/`, `pkdkak1` 인증, MOA JS 오류 `0`건)**:
      1. `📁 자료실 불러오기`: `GET /sql/api/tbox-files` `200`, `29건 (clean 데이터 파일)` 모달 정상 렌더링
      2. `🧭 Maestro 표준 매핑`: 5종 팩 적재 후 **`사전 계약 검증: 표준 계약 검증 통과`**(`400행 · 키 400개 · 월 28종`), 5행 미리보기 및 적재 버튼 활성화 확인
      3. `월말 마감 5단계 체크리스트` · 실행 이력: 전체 DAG(DQ `20/20` PASS) → `POST /sql/api/pipeline-runs` **`201`**, 1~4단계 `.is-done`, 감사 이력 즉시 표시 확인
      4. `📊 대표 보고서 미리보기`: Slide 1 리니지(`DQ 20/20`)·스냅샷 저장 비교 바, Slide 3 `강남본점` CRITICAL 최근 6개월 드릴다운, Slide 4 30일 연체 회수 `50%` What-If(현금 `172.9→176.0억`, 연체 `6.2→3.1억`)·Decision Ask 인라인 편집·초기화 확인
      5. 모바일 뷰포트(`390×844`): Slide 4 미리보기(`.sql-dialog__foot` 버튼 줄바꿈 포함) 및 월말 마감 5단계 체크리스트 정상 스택 확인 (`run_sql_regression.mjs` 18 스위트 + 50k 벤치 + `security_lint.sh` 0건 통과)
    - **미검증 항목**: 실물 휴대폰(iOS Safari / Android) 및 스크린리더 검증은 미실시 (`deploy/production-state.json` 미수정)
- **Phase 2 · 브라우저 전용 GCP BigQuery DryRun & Google Sheets OAuth 커넥터 (`2026-12-15T08:48+09:00`)**:
  - `public/assets/sql-engine.js`: `parseBigQueryProjectId`, `estimateBigQueryCost`(`$6.25/TiB`), `parseBigQueryDryRunResponse`(읽기 전용 `SELECT` 강제 및 `maxScanGb` 초과 차단), `parseBigQueryQueryResults`, `parseGoogleSheetsUrl`, `parseGoogleSheetsValuesToDataset`, `buildGoogleOAuthUrl`(읽기 전용 스코프 `bigquery.readonly`, `spreadsheets.readonly`만 허용) 추가
  - `rust/crates/moa-server/src/sql_handlers.rs` · `router.rs` · `public/assets/sql-gcp-callback.js`: opt-in 환경변수(`MOA_SQL_GCP_ENABLED=1` 또는 `MOA_GCP_OAUTH_CLIENT_ID`) 설정 시에만 `SQL_WORKBENCH_CSP_GCP` 적용(미설정 기본값은 기존 `connect-src 'self' blob: data:` 유지), `/sql/gcp-callback` 인증 라우트·정적 콜백 스크립트(`SQL_GCP_CALLBACK_CSP`, 동일 출처 `postMessage`) 및 `GET /sql/api/bootstrap` 내 `gcp` 설정 반환 추가
  - `public/assets/sql.js` · `sql.css`: `GCP · Looker 출력` 탭에 OAuth 연결/해제(토큰은 JS 메모리 전용, 스토리지·MOA 서버 미전송)·BigQuery DryRun 비용 사전 검증 및 `ingestParsedDatasets`(PHI 게이트)·Google Sheets URL 직접 불러오기 UI 추가
  - **검증**: `tests/sql/run_sql_regression.mjs` (**19 suites + review UI + 50k bench ALL PASSED, 0 XSS, 0 inline styles**), `/srv/moa/scripts/security_lint.sh /srv/moa` (**금지 패턴 0건**), `cargo test -p moa-server` (**51 passed; 0 failed; 2 ignored**, `moa_cli` 1 passed), WSL2 릴리스 빌드·기동 후 `wsl_8080:200` · `public_health:200` · 비인증 `/sql/gcp-callback` `302` · `/tbox/assets/sql-gcp-callback.js` `200` · 기본 `/sql/` CSP(`connect-src 'self' blob: data:;`) 유지 확인 (`deploy/production-state.json` 미수정)
  - **활성화 방법 및 미검증 항목**: 운영/스테이징 서버 `.env`에 `MOA_SQL_GCP_ENABLED=1` 및 `MOA_GCP_OAUTH_CLIENT_ID=<id>.apps.googleusercontent.com`을 추가하고 Google Cloud Console 승인된 리디렉션 URI에 `<origin>/sql/gcp-callback`을 등록하면 즉시 활성화됩니다. 실제 Google Cloud 계정의 라이브 OAuth 왕복 및 BigQuery/Sheets 실호출은 유효한 Client ID 설정 전이므로 미검증으로 남깁니다.
- **2안(Maestro KPI 보강) · 1안(단일 치과병원 4슬라이드 · GCP 표준 계약 5종) · 일일 마감 2슬라이드(`Daily Flash`) 구축 (`2026-12-15T09:15+09:00`)**:
  - **2안 · MSO/Maestro KPI·코멘터리 보강 (`public/assets/sql-hospital-pack.js`, `public/assets/sql-engine.js`)**: `STARTER_GLOSSARY`에 `kpi_maestro_sssg`(기존점 동일기간 성장률), `kpi_maestro_cash_runway`(현금 Runway 개월수), `kpi_maestro_ar_overdue_30d`(30일+ 연체 MSO 미수금), `kpi_maestro_forecast_bp_gap`(3개월 예측 vs BP 편차) 4종 추가 및 `kpi_bp_attainment` 산식·대표 보고서 Slide 1/4 코멘터리 정밀화
  - **1안 · 단일 치과병원 월간 4슬라이드 + GCP 표준 계약 5종 (`public/assets/sql-dental-pack.js`, `sql-engine.js`, `sql.js`, `sql_handlers.rs`)**:
    - 5종 치과 원천 계약(`raw_dental_billing`, `raw_dental_consult`, `raw_dental_appointments`, `raw_dental_costs`, `raw_dental_targets`) 및 날짜 정규화(`normalizeDateValue`)·KRW 단위 검증 추가(향후 실제 치과 GCP BigQuery 테이블 직접 매핑 대응)
    - 합성 일별(6개월, 월~토)·향후 3M BP 데이터셋 및 `pipe_dental_monthly_exec`(14노드 4슬라이드 · 비급여/급여 믹스·상담실장/원장별 성과·기공/재료비·노쇼·리콜 경보·치료계획 파이프라인·3M 예측), 치과 KPI 사전 10종, BigQuery/DuckDB 스타터 템플릿 3종 탑재
  - **일일 경영 마감 2슬라이드 (`Daily Flash` · `pipe_dental_daily_flash`)**:
    - `sql-dental-pack.js` · `sql-engine.js`(`buildDailyFlashReportModel`, `generateDailyFlashReportHtml`) · `sql.js`(`openDailyFlashPreviewDialog`) 추가 — Slide 1(당일 실수납·비급여·환불·MTD 누적 진척률·잔여 영업일 필요 일매출·진료항목별 당일 vs 일평균 SVG 차트) / Slide 2(원장·상담실장 당일 동의율·고액환불/노쇼/동의율 경보·익일 D+1 확정 예약 및 미동의 F/U), `/review/` 상신 호환
  - **검증**:
    - `node tests/sql/run_sql_regression.mjs`: **ALL PASSED (20 suites, 0 XSS, 0 inline styles)** + `test_review_ui.mjs` + `bench_sql_50k.mjs`
    - `@duckdb/duckdb-wasm@1.32.0`(`duckdb-node-blocking.cjs`) 실쿼리 DAG 검증: `pipe_dental_daily_flash` (`2026-04-30`, **9노드 전체 OK · DQ 9/9 PASS**, 당일 `982.7만원`, MTD `31,125.2만원`, 달성률 `94.3%`) 및 `pipe_dental_monthly_exec` (`2026-04`, **14노드 전체 OK · DQ 15/15 PASS**, 월 매출 `311.3백만원`, 달성률 `94.3%`), 0 `NaN`/SQL 오류
    - `/srv/moa/scripts/security_lint.sh /srv/moa`: **통과 (금지 패턴 0건)**
    - `cargo test -p moa-server`: **51 passed; 0 failed; 2 ignored**, `moa_cli` **1 passed**
    - WSL2 릴리스 빌드·기동(`postgresql`, `moa-rust`, `rea-erp`, `cloudflared` 모두 `active`): `http://127.0.0.1:8080/tbox/api/health` (`200`), `http://127.0.0.1:8080/tbox/assets/sql-dental-pack.js` (`200`), `https://moa.qaredi.com/tbox/api/health` (`200`), `https://moa.qaredi.com/tbox/assets/sql-dental-pack.js` (`200`) (`deploy/production-state.json` 미수정)
  - **미검증 항목**: 실물 모바일(iOS/Android) UI, 인증된 실브라우저 클릭 E2E(이번 패치), 실제 치과병원 GCP BigQuery 테이블 실데이터 연동은 미검증으로 기록합니다.
- **모바일 다크모드 `/review/` 카드 클릭 및 버튼 시인성 수정 (`2026-12-15T09:38+09:00`)**:
  - `public/assets/moa.css`: `data-service="review"|"sql"|"fpa"|"ops"` 및 `[data-service]` 기본 `--service-color`/`--service-tint` 폴백 추가(`data-design="moa"` 다크모드에서 `.btn--primary` 배경색 누락·어두운 글자 문제 해소)
  - `public/assets/review.css`: 미정의 `--ink` 참조 5곳을 `var(--fg, #172126)`으로 교체해 다크모드 필터 탭·뱃지·텍스트 가독성 확보, `.review-tab.is-active` 토큰 정렬 및 `.review-card__title-link` · 카드 `cursor: pointer` 스타일 추가
  - `public/assets/review.js`: 문서 카드 제목(`<a class="review-card__title-link">`) 및 카드 영역 클릭 시(`/review/{public_id}`) 바로 열리도록 개선(버튼·링크·드래그 선택 제외)
  - 검증: `node tests/sql/run_sql_regression.mjs` (**ALL PASSED**, `test_review_ui.mjs: ALL PASSED`, `test_sql_workbench.mjs` 20 suites), `/srv/moa/scripts/security_lint.sh /srv/moa` (**금지 패턴 0건**), WSL2 동기화·`moa-rust` 재기동 후 `https://moa.qaredi.com/tbox/assets/{review.js,review.css,moa.css}` 모두 `200` 및 반영 확인 (`deploy/production-state.json` 미수정)
- **문서 리뷰 보드(`/review/{id}`) 모바일·폴드 자동 화면맞춤 · 전체화면 개선 (`2026-12-15T09:46+09:00`)**:
  - `public/assets/review-board.js`: `fitStageToPage`에 `width`/`contain`/`auto` 모드 도입(960px 미만 컴팩트/모바일/폴드 뷰포트에서는 툴바 여백만 제외하고 **가로 폭에 꽉 차게 자동 확대** + 상단/하단 툴바 겹침 방지), `ResizeObserver` 및 페이지 로드 비동기 재정렬(`requestAnimationFrame` + `180ms`)로 폴더블 접힘·펼침 시 자동 재맞춤, 상단 바 및 캔버스 플로팅 바(`.review-stage-fab` — `−`, 배율%, `+`, `가로 맞춤`, `전체 페이지`, `⛶ 크게 보기`)·`Esc` 전체화면 토글 추가(기존 `1360×765` Excalidraw 판서 좌표계 유지)
  - `public/assets/review.css`: `.review-board.is-fullscreen` 전체화면 고정 레이아웃, `.review-stage-fab` 플로팅 조절 바, 모바일/태블릿(`<=1120px`) `.review-stage-wrap` 최소 높이 `68vh` 확대 및 하단 바 충돌(`.review-mode-hint`) 정리
  - 검증: `node --check public/assets/review-board.js` · `node tests/sql/run_sql_regression.mjs` (**ALL PASSED**, 20 suites + `test_review_ui` + 50k bench), `/srv/moa/scripts/security_lint.sh /srv/moa` (**금지 패턴 0건**), WSL2 동기화·`moa-rust` 재기동 후 `http://127.0.0.1:8080/tbox/assets/review.css` 및 캐시버스트 `https://moa.qaredi.com/tbox/assets/{review-board.js,review.css}?v=...`에서 `review-stage-fab`(7)·`is-fullscreen`(5) 확인 (`deploy/production-state.json` 미수정)
- **문서 리뷰 보드(`/review/{id}`) 모바일 UI/UX 아이콘 중심 컴팩트 리디자인 (`2026-12-15T09:57+09:00`)**:
  - `public/assets/review-board.js`: `1120px` 이하에서 5줄 이상으로 접히던 상단 툴바와 페이지 목록·우측 패널을 기본 접힘(`thumbsHidden`/`inspectorHidden`) + 단일 ~44px 아이콘 툴바(`[←] [‹ 1/4 ▾ ›] … [●] [시연] [⛶] [패널] [⋯]`)로 재구성, 부가 기능(문서 제목·동기화 상태·버전 선택·맞춤 단축·리포트 내보내기·다운로드)은 `⋯` 팝오버(`.review-more-menu`)로 이동, 하단 플로팅 바(`.review-stage-fab`)도 4개 요소(`−` / `배율%` / `+` / `⛶`)로 축소하고 컴팩트 화면 상단 정렬 맞춤 적용
  - `public/assets/review.css`: `.review-icon-btn` · `.review-pager` · `.review-conn-dot` · `.review-more-menu` · `.is-thumbs-hidden` 스타일 및 모바일 Flex 캔버스 확장(`height: calc(100dvh - 60px)`) 적용
  - 검증: `node --check public/assets/review-board.js` · `node tests/sql/run_sql_regression.mjs` (**ALL PASSED**, 20 suites + `test_review_ui` + 50k bench), `/srv/moa/scripts/security_lint.sh /srv/moa` (**금지 패턴 0건**), WSL2 동기화·`moa-rust` 재기동 후 `https://moa.qaredi.com/tbox/assets/{review-board.js,review.css}?v=20261215d` (`200`) 확인 (`deploy/production-state.json` 미수정)
- **전 서비스 통합 내비게이션 점검 및 보완 (워치독·경영통계·문서 리뷰·SQL 워크벤치·홈 `2026-12-15T10:15+09:00`)**:
  - `rust/crates/moa-web/src/shell.rs`: 모든 `ShellModule` 사이드바(`≡`) 하단에 접이식 **`모아 서비스`(`#nav-moa-apps-group`)** 섹션 추가(모아 홈 + 역할별 허용 앱 전체 + Admin 전용 `관리자 페이지`/`서버 · 워치독`), 앱 전환기(`#app-grid`)에 `서버 · 워치독`(`#menu-admin-servers`) 추가 및 `can_admin` 초기 표시 보완, 계정 메뉴(`#account-menu`)에 `모아 홈` 및 `앱 전환`(`data-open-app-grid`) 타일 추가, 단위 테스트 2종(`admin_servers_shell_renders_canonical_layout_and_sidebar_link` 확장 · `non_admin_sidebar_switcher_shows_apps_without_admin_links`) 추가
  - `rust/crates/moa-web/src/p3_pages.rs`: 모아 홈(`/`) 상단 바로가기 및 서비스 카드(`moa-services`)에 `문서 리뷰`, `SQL 워크벤치`, Admin 전용 `서버 · 워치독` 추가
  - `public/assets/app.js` · `app.css`: `#menu-admin-servers` 토글 · `[data-open-app-grid]` 전환 동작, 상단 앱 전환 단추(`button.appbar__brand`) 테두리·배경 시인성 및 `.sidebar-apps` 스타일 추가
  - 검증: `node --check public/assets/app.js` · `node tests/sql/run_sql_regression.mjs` (**ALL PASSED**, 20 suites), `/srv/moa/scripts/security_lint.sh /srv/moa` (**금지 패턴 0건**), `cargo test -p moa-web` (**20 passed; 0 failed**), `cargo test -p moa-server` (**51 passed; 0 failed; 2 ignored**, `moa_cli` 1 passed), WSL2 릴리스 빌드·재기동(`postgresql`, `moa-rust`, `rea-erp`, `cloudflared` 모두 `active`) 후 `https://moa.qaredi.com/tbox/api/health` · `app.js` · `app.css` (`200`) 확인 (`deploy/production-state.json` 미수정)

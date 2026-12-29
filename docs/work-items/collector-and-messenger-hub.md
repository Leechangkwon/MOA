# collector-and-messenger-hub — 부서별 무중복 수집기 (`/atlas/#collector`) 및 통합 메신저 허브 (`/hub/`)

- 상태: 서버 검증 완료 · `cloud/data-atlas-rag` 커밋 완료 (실물 휴대폰 직접 터치·텔레그램 실토큰 라이브 송수신은 미검증)
- 작업 브랜치: `cloud/data-atlas-rag`
- 기준 main 커밋: `9ad66b51` (`cloud/data-atlas-rag` 이전 커밋 `b67c1d73` 위)
- 담당 환경: 클라우드 + 서버 (WSL2 `Ubuntu-24.04` `/srv/moa`)

## 목적과 범위

`E:\moa-mini` POC에 남아 있던 두 핵심 모듈인 **부서별 무중복 데이터 수집기**와 **4-Zone 통합 메신저 허브(카카오톡 Redroid+Iris · 텔레그램 공식 Bot API)**를 본서버 `E:\MOA`(순수 Rust `Axum` + `Tokio` + `SQLx` + PostgreSQL 16 `tbox_re`)로 재작성·이관한다. 기존 MOA 사내 구성원 간 플로팅 메신저(`/tbox/messages`, `/tbox/api/messages/*`)는 100% 그대로 유지한다.

### 변경 및 신규 파일
- DB 마이그레이션 (멱등 · 추가형):
  - `db/migrations/2026-12-29_atlas_collector_and_messenger_hub.sql` (`atlas_assets_source_system_check` 확장, `atlas_departments` 1루트-1부서 부분 유니크 인덱스·`exclude_keywords`, `atlas_collector_registry`, `atlas_collector_runs`, `mhub_platforms`, `mhub_rooms`, `mhub_messages`, `mhub_packet_logs`, `tbox_app`/`tbox_backup` 권한 부여)
- Rust `moa-core`:
  - `rust/crates/moa-core/Cargo.toml`, `rust/crates/moa-core/src/lib.rs`
  - `rust/crates/moa-core/src/atlas_collector.rs`: 노션 32자리 Hex ID 정규화, Export 접미사 분리, 기본+부서 보안 키워드 제외(`TU 계정`, `계정`, `비밀번호`, `api_key` 등), 안전 ZIP 해제(경로 탈출 `..`/심볼릭 링크/매크로 `.xlsm`·`vbaProject.bin`/50MB·500파일 차단, 중첩 노션 ZIP 지원), 카카오톡 `.txt` 내보내기 파서(PC·모바일 형식, 화자 SHA-256 가명화 `SPK_*`, 결정 라인 추출), 텔레그램 Desktop Export `result.json` 파서, CSV 프로파일링
  - `rust/crates/moa-core/src/mhub.rs`: Iris SSRF 가드(루프백/도커/RFC1918 전용, `169.254.x.x`·공인 IP·리다이렉트 차단), 카카오 CDN 프록시 가드(`*.kakaocdn.net`/`*.kakao.com`), 텔레그램 봇 토큰 검증·마스킹(`bot***REDACTED***`), 외부 발송 PHI 차단(구/신 주민등록번호·카드번호), `LiveIrisClient`(`/config`, `/query`, `/decrypt`, `/chat/{id}/messages`, `/reply`), `TelegramBotClient`(`getMe`, `getUpdates`, `sendMessage`, `getFile`)
- Rust `moa-db`:
  - `rust/crates/moa-db/src/lib.rs`, `rust/crates/moa-db/src/atlas.rs` (수집기 부서 규칙·레지스트리·실행 이력 CRUD), `rust/crates/moa-db/src/mhub.rs` (플랫폼·대화방·메시지·패킷 로그 파라미터화 SQL)
- Rust `moa-web` · 앱 등록:
  - `config/apps.json` (`hub` / `통합 메신저` / `min_role: "Admin"` 등록), `rust/crates/moa-web/src/shell.rs` (`ShellModule::Hub`, `mhub.css` 허용, `/atlas/` 사이드바에 `데이터 수집기`·`통합 메신저` 연계 링크 추가)
- Rust `moa-server`:
  - `rust/crates/moa-server/src/{main.rs,router.rs,atlas_handlers.rs}`
  - `rust/crates/moa-server/src/collector_handlers.rs`: `/atlas/api/collector/{status,departments,upload,manual,notion-sync,telegram-sync}` (수집 완료 시 `refresh_company_workboard_internal(force_ai=false)` 자동 증분 호출)
  - `rust/crates/moa-server/src/mhub_handlers.rs`: 관리자 본인 전용(`/hub/`, `/hub/api/{bootstrap,poll,messages,media,rooms/sync,rooms/favorite,rooms/note,messages/pin,send,mock/incoming,config,platforms/config,atlas-search,save-to-atlas}`) + 로컬 루프백/도커 전용 웹훅(`/api/webhooks/iris`, `/api/iris/webhook`, 외부 프록시 헤더 `X-Forwarded-For`/`CF-Connecting-IP` 차단), `✦ 자료 찾기` 시 사내 공유(`visibility='company'` · `is_reference_archive=false`) 문서만 노출
- 프론트엔드 & 테스트:
  - `public/assets/{atlas.css,atlas.js}` (`6. 데이터 수집기` 탭 추가)
  - `public/assets/{mhub.css,mhub.js}` (엄격 CSP · `innerHTML`/`.style.` 0건 · 한글 IME 가드 · `visibilitychange` 폴링 일시중지 · 4-Zone UI + 2분할 보기 + 모바일 `360px` 단일 창 전환)
  - `tests/mhub/test_mhub_ui.mjs`, `tests/atlas/test_atlas_mobile_browser.py` (7탭 반영)

## 검사

1. **JS 구문 · 엄격 CSP · UI 계약 테스트**:
   - `node --check /srv/moa/public/assets/{atlas.js,mhub.js}`: 통과 (exit 0)
   - `node /srv/moa/tests/atlas/test_atlas_ui.mjs`: **ALL PASSED**
   - `node /srv/moa/tests/mhub/test_mhub_ui.mjs`: **MHUB_AND_COLLECTOR_UI_TESTS: ALL PASSED**
2. **보안 린트 (`bash /srv/moa/scripts/security_lint.sh /srv/moa`)**:
   - **결과: 통과 (금지 패턴 0건)** — `innerHTML`/`.write`/`unsafe`/`Command::new("sh"|"bash")`/`format!` SQL/`perm_pool`/자동 리다이렉트 전부 0건
3. **Rust 단위 테스트 (`cargo test -p moa-core -p moa-web -p moa-server`)**:
   - `moa-core`: **72 passed; 0 failed** (신규 `atlas_collector` 5건 + `mhub` 5건 포함)
   - `moa-web`: **22 passed; 0 failed** (신규 `hub_shell_renders_canonical_layout_and_sidebar` 포함)
   - `moa-server`: **53 passed; 0 failed; 2 ignored** / `moa_cli`: **1 passed; 0 failed**
4. **라이브 서버 E2E 검증 (`http://127.0.0.1:8080`, WSL2 `moa-redroid` Iris `:3000`)**:
   - `/atlas/` · `/hub/` `200 OK` (엄격 CSP 헤더 확인)
   - 비관리자 계정 `/hub/`(`302`) · `/hub/api/bootstrap`(`401`) 접근 차단, `X-Forwarded-For` 위조 `/api/webhooks/iris` `403` 차단
   - 수집기 1루트-1부서 중복 배정 `409 Conflict` 확인, 합성 ZIP(노션 `.md` + 보안제외 `TU 계정` + 카톡 `.txt`) 업로드 → `inserted=2, skipped_security=1`, 동일 ZIP 재업로드 → `inserted=0, skipped_unchanged=2`, 타부서 재업로드 → `skipped_cross_dept=1, skipped_duplicate_content=1`, zip-slip `../escape.md` → `400 Bad Request`
   - 통합 메신저 Live Iris(`127.0.0.1:3000`) 읽기 전용 동기화 → `iris_live_ok=True`, 실제 카카오톡 채팅방 **150개** 동기화 및 `제티 AI POC (7)` 실제 대화 조회 확인 (실제 외부 대화방으로의 임의 발송 테스트는 수행하지 않음)
   - 시뮬레이터 안전 테스트: 모의 수신(이미지) → `/hub/api/media` PNG `200` + `nosniff`, 주민등록번호 외부 발송 및 메모 저장 `422` 차단, 모의 발송·핀·메모 저장 `200`, `✦ 자료 찾기` 사내 문서 14건 조회(`reference_vault`·`private` 0건 노출)
   - 테스트 데이터 정리 후 기준 건수 보존 확인: `users=11 | files=156 | sql=1 | review=4 | atlas_co=175 | atlas_ref=798 | mhub_rooms=150`
5. **Playwright 브라우저 데스크톱 · 모바일 · 실제 HTTPS 검증 (Headless Chrome)**:
   - Desktop `1440px` (`/atlas/#collector`, `/hub/`, 2분할 보기), Tablet `768px`, Mobile `360px` Light/Dark (`/atlas/#collector`, `/hub/` 목록·채팅방 전환), 실제 HTTPS `https://moa.qaredi.com` `390px` (`/hub/`, `/atlas/#collector`) 전 구간 **가로 넘침 `0px`**, 콘솔/페이지 에러 `0건`, 모바일 최소 버튼 높이 `44.0px`, 입력 폰트 `16.0px` 확인

### 미검증 항목
- 실물 휴대폰(물리 iOS Safari / Android 기기) 직접 터치·키보드 검증 (Headless Chrome 모바일 에뮬레이션으로 대체 검증)
- 실제 외부 텔레그램 BotFather 토큰 Live 송수신 왕복 (Mock 시뮬레이터 및 단위 테스트로 검증)
- 실제 카카오톡 대화방으로의 Live 발신 테스트 (실제 타인에게 메시지가 전송되는 것을 방지하기 위해 읽기 전용 동기화 + Mock 시뮬레이터로 검증)
- `tests/wiki_check.sh` (WSL 환경 `php` 미설치로 미실행)

## 서버 적용

- **DB 변경**: `db/migrations/2026-12-29_atlas_collector_and_messenger_hub.sql` 2회 멱등 적용 확인 (`tbox_app`/`tbox_backup` 권한 부여 완료, 기존 데이터 무손실)
- **서비스**: `/usr/local/bin/moa-server` 릴리스 빌드 교체 및 `moa-rust.service` 재기동 → `active`, `GET /api/health` `{"status":"ok","db":"ok"}`
- **실패 시 대응**: 신규 테이블(`atlas_collector_*`, `mhub_*`)과 추가 컬럼은 기존 기능과 완전히 분리되어 있어 이전 바이너리로 즉시 복귀 가능하며 기존 데이터에 영향이 없다.

## 배포 결과 (서버에서만 작성)

- WSL2 `Ubuntu-24.04` (`/srv/moa`, `https://moa.qaredi.com`) 반영 및 라이브/브라우저 검증 완료 (`2026-12-29`, `deploy/production-state.json` 미수정 유지).

---

## 추가 이관 (2026-12-29): Notion OAuth 2.0 · 접근 가능 페이지 수집 · 진단 UI

- **목적**: `moa-mini`에서 사용하던 Notion OAuth 2.0 공개 통합(`[POC]오케스트레이션_노션`) 로그인 흐름과 `POST /v1/search` 기반 접근 가능 페이지 전체 수집을 MOA 본서버에 이관하고, 루트 권한 미연결(`404`)을 `502` 대신 `422` + 실시간 접근 가능 페이지 진단 UI로 개선한다.
- **변경 파일**:
  - `db/migrations/2026-12-29_atlas_notion_oauth_app.sql` (`atlas_oauth_apps` 추가형 멱등 마이그레이션, `tbox_app`/`tbox_backup` 권한 부여)
  - `rust/crates/moa-db/src/atlas.rs` (`AtlasOAuthAppRow`, `get/upsert/delete_atlas_oauth_app`)
  - `rust/crates/moa-core/src/atlas_connectors.rs` (`validate_oauth_redirect_uri`, `build_notion_oauth_authorize_url`, `exchange_notion_oauth_code`, `discover_notion_accessible_items`, `sync_notion_subtree` DB 루트 폴백·중첩 컬럼/토글 블록 탐색·`NOTION_ROOT_ACCESS_DENIED` 분류)
  - `rust/crates/moa-server/src/{atlas_handlers.rs,collector_handlers.rs,router.rs}` (`GET/POST /atlas/api/oauth/notion/app`, `POST /atlas/api/oauth/notion/start`, `GET /atlas/oauth/notion/callback`, `GET /atlas/api/collector/notion-discover`, `POST /atlas/api/collector/notion-sync` `sync_mode=accessible|auto` 및 루트 404 → `422` 응답)
  - `public/assets/{atlas.js,atlas.css}`, `tests/atlas/test_atlas_ui.mjs`
- **실행한 검사**:
  - DB 마이그레이션 2회 멱등 적용 확인, 기준 데이터 건수 보존(`company=175`, `ref=798`, `registry=175`, `runs=0`)
  - `node --check`, `tests/atlas/test_atlas_ui.mjs`, `tests/mhub/test_mhub_ui.mjs`, `scripts/security_lint.sh`: 통과 (금지 패턴 0건)
  - `cargo test -p moa-core atlas_` (23 passed), `cargo test -p moa-server atlas_` (2 passed), `cargo build --release -p moa-server`: 통과
  - 라이브 API E2E: OAuth 앱 암호화 저장/미노출, 잘못된 redirect URI `400`, `/start` authorize URL 생성, 위조 state `400`, 비관리자 `403`, `/notion-discover` `200`, 루트 404 → `422` 확인
  - Playwright 데스크톱(`1440px`), 모바일(`360px`), 실제 HTTPS(`https://moa.qaredi.com`, `390px`): 가로 넘침 `0px`, 앱 콘솔/페이지 에러 `0건`, 모달 redirect URI 정상 표시 확인
- **미검증 항목**: 실제 노션 개발자 포털에 `https://moa.qaredi.com/atlas/oauth/notion/callback` 등록 후 실계정 OAuth 팝업 승인 왕복 (사용자 노션 계정 승인 필요)

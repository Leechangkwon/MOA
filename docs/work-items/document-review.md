# document-review — 정식 문서 리뷰 · 피드백 앱 (`/review/`)

- 상태: 배포 완료
- 작업 브랜치: `cloud/document-review`
- 기준 main 커밋: `a58225c9` (`cloud/server-ops-watchdog`)
- 후보 커밋: `a661646b` (구현/검증)
- 담당 환경: 클라우드 + 서버(WSL2 `/srv/moa`)

## 목적과 범위

HTML 교육자료·PDF·PPT/PPTX·이미지를 MOA 안에 올리거나 자료실(`/tbox/`)·업무 문서(`/community/`) 첨부에서 바로 열어, 페이지별 Excalidraw 공동 주석 · 댓글 스레드 · 상태/태그 분류 · HTML 문구 직접 수정(v+1 저장 / 즉시 반영) · Markdown/HTML 리포트 내보내기를 수행하는 정식 앱 `/review/`를 구축한다.

변경/신규 파일:
- `db/migrations/2026-12-09_document_review.sql`
- `rust/crates/moa-db/src/lib.rs`, `rust/crates/moa-db/src/review.rs`
- `rust/crates/moa-community/src/attachments.rs`
- `rust/crates/moa-server/src/review_engine.rs`, `rust/crates/moa-server/src/review_handlers.rs`, `rust/crates/moa-server/src/main.rs`, `rust/crates/moa-server/src/router.rs`
- `rust/crates/moa-web/src/shell.rs`
- `config/apps.json`
- `public/assets/review.css`, `public/assets/review.js`, `public/assets/review-board.js`, `public/assets/files-page.js`, `public/assets/community/page.js`
- `tests/review/test_review_ui.mjs`, `docs/MOA-ROADMAP-2026.md`, `docs/work-items/document-review.md`

범위 밖 후속 작업:
- 운영 WSL2 서버에 `poppler-utils`(`pdftoppm`) / `libreoffice` 설치 시 PDF/PPTX 페이지별 PNG 렌더링 자동 활성화 (미설치 환경에서는 브라우저 PDF 뷰어 및 PPTX 추출 텍스트 카드 모드로 동작)

## 보안 및 격리 설계

- 업로드 검증: 50MB 제한, 이중/실행 확장자 차단, 매직바이트·PPTX ZIP 경로 순회 검사, PDF 능동 스크립트 marker 거부.
- HTML 샌드박스: `/review/api/docs/{id}/versions/{ver}/raw-html` 응답은 `sandbox allow-scripts; default-src 'none'; connect-src 'none'; frame-ancestors 'self'` CSP와 `X-Frame-Options: SAMEORIGIN`, `nosniff`를 강제하고 보드 페이지에서는 `allow-same-origin` 없이 iframe으로 렌더링해 MOA 세션·쿠키·DOM 접근을 원천 차단.
- JS/DOM 안전: 모든 UI는 `createElement` + `textContent`만 사용 (`innerHTML`/`outerHTML`/`document.write` 0건).
- 권한·감사: 모든 API에서 세션/CSRF/Forced Gate/Consent Gate 및 문서 가시성(`private`·소속 `team`·`company`, `Guest` 쓰기/열람 제한)을 재검증하고 `audit_logs`에 기록.
- 실시간 공동 작업: 페이지별 `review_pages.public_id`(UUID)를 room ID로 하여 HMAC-SHA256 서명 `WhiteboardTicket`을 발급하고 기존 `/community/whiteboard-relay` WebSocket 허브 재사용 (`WHITEBOARD_RELAY_SECRET` 미설정 시 폴링 자동 전환).

## 검사

WSL 격리 사본(`/tmp/moa-review-test`, `CARGO_TARGET_DIR=/tmp/moa-review-target`)에서 아래 검사를 모두 실행하고 사후 디렉터리를 정리했다.

- JS 문법 검사 (`node --check`):
  - `public/assets/review.js`, `public/assets/review-board.js`, `public/assets/files-page.js`, `public/assets/community/page.js` — 모두 exit 0 통과
- UI 단위·보안 테스트 (`node tests/review/test_review_ui.mjs`):
  - pure DOM 렌더링(XSS 페이로드 `<img ...>`, `<script>` 이스케이프), scope/search 필터, `?import=tbox` 자동 가져오기 시 `X-CSRF-Token` 첨부 — `test_review_ui.mjs: ALL PASSED`
- 순수 Rust 보안 린트 (`bash scripts/security_lint.sh /tmp/moa-review-test`):
  - `innerHTML`/`outerHTML`/`document.write`, `unsafe`, 셸 실행(`sh`/`bash`), `format!` SQL, `perm_pool` 격리, `redirect::Policy::none`, PHP 잔재 — 통과 (금지 패턴 0건)
- Rust 빌드 및 단위 테스트:
  - `cargo test -p moa-core`: `45 passed; 0 failed`
  - `cargo test -p moa-db --lib`: 컴파일 통과 (`0 passed; 0 failed`, PostgreSQL 실 DB 통합 테스트는 서버 배포 시 검증)
  - `cargo test -p moa-web`: `18 passed; 0 failed` (`shell::tests::review_shell_renders_canonical_layout_and_sidebar_link` 포함)
  - `cargo test -p moa-server`: `41 passed; 0 failed; 2 ignored` (기존 FPA 덤프 헬퍼 2건 ignored · `review_engine::tests` 4건 포함) 및 `moa_cli` `1 passed; 0 failed`
- 미검증(브라우저 UI/실물 기기):
  - 실물 Windows/모바일 브라우저 화면에서 Excalidraw 드로잉 인터랙션 및 WebSocket 다중 접속 커서 동기화 체감 확인 (HTTP API·WS 티켓 발급 및 CSP 헤더는 실 HTTPS에서 검증 완료)

## 서버 적용

- DB 변경: `db/migrations/2026-12-09_document_review.sql` (`review_documents`, `review_versions`, `review_pages`, `review_page_elements`, `review_comments`, `review_edit_logs` 6개 테이블 추가 및 `tbox_owner`/`tbox_app`/`tbox_backup` 권한 부여). 기존 테이블 변경/삭제 없음.
- 패키지/설정/cron/서비스: 기존 `.env` 및 systemd 서비스 변경 없음 (`STORAGE_DIR/review` 하위 자동 생성). 선택 사항으로 `pdftoppm`/`libreoffice` 설치 가능.
- 기존 데이터 보존과 충돌 판정: 100% 신규 테이블·신규 경로(`/review/`)로 기존 자료실/커뮤니티/FPA/ERP 데이터와 무충돌.
- 모의 적용과 실제 HTTPS 확인: 클라우드 단계에서는 Git 커밋·push 및 격리 테스트까지만 수행하며, 운영 DB·서비스 반영은 서버 배포 지시 시 진행.
- 실패 시 대응: `archived_at` soft-delete 및 버전별 디렉터리 보존; 이전 바이너리(`/usr/local/bin/moa-server.bak-pre-review`) 즉시 복귀 가능(추가 스키마·새 데이터 무해).

## 배포 결과 (서버에서만 작성)

- **반영 일시**: 2026-12-09 19:50~19:55 KST
- **배포 커밋 / 서비스**: `cloud/document-review` `a661646b` → `/srv/moa` 18개 파일 동기화 + `cargo build --release --bin moa-server` + `moa-rust.service` 무중단 원자적 교체 (`active`)
- **사전 백업 검증**:
  - DB 백업: `/var/backups/tbox_re_pre_review_20261209_193828.dump` (`7.7M`, `pg_restore --list` 1,699 TOC 항목 검증 통과)
  - 바이너리 백업: `/usr/local/bin/moa-server.bak-pre-review` (`42M`)
- **패키지 · DB 적용**:
  - WSL2 패키지 설치: `poppler-utils` (`pdftoppm 24.02.0`), `libreoffice-impress-nogui` (`LibreOffice 24.2.7.2`), `fonts-nanum`
  - DB 마이그레이션: `db/migrations/2026-12-09_document_review.sql` 적용 및 멱등 재실행 확인, `tbox_app` 역할 6개 테이블 `SELECT` 권한 확인
  - 저장소 디렉터리: `/var/lib/tbox-v2/storage/review` (`tbox-php:tbox-php`, `0750`)
- **실 HTTPS 엔드투엔드 검증 (`https://moa.qaredi.com`)**:
  - 비인증: `GET /tbox/api/health` → `200`, `GET /review` → `302 /review/`, `GET /review/` → `302 /tbox/login?to=/review/`, `GET /review/api/docs` → `401`, 정적 자산(`review.js`, `review-board.js`, `review.css`, `community/vendor/excalidraw/editor.css`) → 모두 `200`
  - 합성 인증 계정(`synth_review_e2e`, 종료 시 완전 삭제) 9단계 검증 전부 통과:
    - `/review/` HTML 셸 (`200`), 2슬라이드 HTML 업로드 (`201`), 보드 CSP (`frame-src 'self'`, `manifest-src 'self'`), `raw-html` 샌드박스 (`sandbox allow-scripts`, `connect-src 'none'`, `X-Frame-Options: SAMEORIGIN`)
    - HTML 문구 블록 편집 후 `v2` 생성 (`200`), Excalidraw 요소 저장(`last_seq=1`), `/community/whiteboard-relay` 서명 티켓 발급(`available=true`), 댓글 작성/해결/Markdown 리포트(`201/200/200`)
    - PDF → `pdftoppm` PNG 변환 (`200`, `9,731` bytes) 및 PPTX → `LibreOffice` → `pdftoppm` PNG 변환 (`200`, `13,679` bytes) 모두 systemd 하드닝 환경에서 정상 동작 확인
  - **데이터 보존 확인**: 테스트 종료 후 `public.users = 11`, `public.files = 156`, `public.review_documents = 0`, `synth_users = 0` (초기 기준선과 동일)

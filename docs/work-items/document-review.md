# document-review — 정식 문서 리뷰 · 피드백 앱 (`/review/`)

- 상태: 클라우드 검증 완료·서버 검증 대기
- 작업 브랜치: `cloud/document-review`
- 기준 main 커밋: `a58225c9` (`cloud/server-ops-watchdog`)
- 후보 커밋: (자기 커밋 해시를 본문에 넣으려고 반복 커밋하지 말고 인계 시 기록)
- 담당 환경: 클라우드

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
- 미검증(서버 통합/운영 단계에서 실행 필요):
  - 실 PostgreSQL(`tbox_re`) 대상 `db/migrations/2026-12-09_document_review.sql` 적용 및 API 왕복
  - 실 HTTPS 브라우저에서 Excalidraw 드로잉 + `/community/whiteboard-relay` WebSocket 다중 접속 커서 동기화·HTML 샌드박스 iframe 클릭 시연
  - 실물 Windows / 모바일 브라우저 검증 및 `pdftoppm`/`libreoffice` 유무별 렌더링 확인

## 서버 적용

- DB 변경: `db/migrations/2026-12-09_document_review.sql` (`review_documents`, `review_versions`, `review_pages`, `review_page_elements`, `review_comments`, `review_edit_logs` 6개 테이블 추가 및 `tbox_owner`/`tbox_app`/`tbox_backup` 권한 부여). 기존 테이블 변경/삭제 없음.
- 패키지/설정/cron/서비스: 기존 `.env` 및 systemd 서비스 변경 없음 (`STORAGE_DIR/review` 하위 자동 생성). 선택 사항으로 `pdftoppm`/`libreoffice` 설치 가능.
- 기존 데이터 보존과 충돌 판정: 100% 신규 테이블·신규 경로(`/review/`)로 기존 자료실/커뮤니티/FPA/ERP 데이터와 무충돌.
- 모의 적용과 실제 HTTPS 확인: 클라우드 단계에서는 Git 커밋·push 및 격리 테스트까지만 수행하며, 운영 DB·서비스 반영은 서버 배포 지시 시 진행.
- 실패 시 대응: `archived_at` soft-delete 및 버전별 디렉터리 보존; 필요 시 바이너리 롤백 가능(추가 스키마는 무해).

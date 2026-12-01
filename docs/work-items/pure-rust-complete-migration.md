# MOA 순수 Rust 완전 전환 및 PHP·Nginx·Node 릴레이 제거 (`P1`–`P8`)

- 상태: 클라우드 검증 완료·서버 검증 대기
- 작업 브랜치: `cloud/rust-moa`
- 기준 main 커밋: `64cc21c`
- 후보 커밋: P1(`446b81e`), P2(`202dc7b`), P3(`d0e9f06`), P4(`4b6737a`), P5(`f2a4d18`), P6(`43579ed`), P7(`0dd4879`), P8(이 문서와 함께 커밋)
- 담당 환경: 클라우드 (WSL2 Ubuntu 24.04 로컬 서비스·DB 기준선 및 Cloudflare Tunnel HTTPS 포함)

## 목적과 범위

기존 PHP 8.3(`php8.3-fpm`·`nginx`) 및 Node 화이트보드 중계기(`relay/whiteboard-relay.mjs`) 기반 MOA 시스템을 100% 순수 Rust 워크스페이스(`moa-core`, `moa-db`, `moa-web`, `moa-community`, `moa-mcp`, `moa-server`) 및 통합 배치 바이너리(`moa_cli`)로 전환하고, HTTP 프록시·레거시 소스·런타임 패키지를 완전히 제거했다. `public/assets/**`, `sql/migrations/**`, `deploy/production-state.json`은 원본 그대로 보존했다.

### 마일스톤별 요약 및 변경 파일

- **P1 (`446b81e`)**: 인증·세션·TOTP·패스키(WebAuthn)·법적 동의·위키 뷰어·WebPush·모아 홈.
- **P2 (`202dc7b`)**: 자료실 파일 스트리밍/청크 업로드, 폴더·즐겨찾기·접근 권한·공유 링크·ZIP 내보내기·통제된 URL 가져오기(`Fetch`)·검색.
- **P3 (`d0e9f06`)**: 런처·제품 공간(`product_spaces`)·온보딩·초대/요청·웰컴 가이드·사내 메신저·AI 대화.
- **P4 (`4b6737a`)**: 커뮤니티 코어(`moa-community`), 문서 엔진(`doc*`), 작업 문서, 게시판, 댓글·알림, 즐겨찾기·모음, 버전·휴지통, 커뮤니티 검색·모더레이션.
- **P5 (`f2a4d18`)**: 데이터베이스·속성·폼, 포트폴리오·템플릿·반복 자동화, 외부 웹 게시(`pub/*`), 화이트보드 SSR/스냅샷/WebSocket 릴레이(`whiteboard_relay.rs`), 메신저 웹훅·커넥터.
- **P6 (`43579ed`)**: 우리 공간(`/community/cafe`, `/community/api/briefing`), 여행 계획(`/community/api/travel-plans/**`), 이야기·추억(`/community/memories/**`), 커뮤니티 AI(`/community/ai`, `/community/api/ai/**`), 신규 크레이트 `rust/crates/moa-mcp/`(OAuth 2.1 + PKCE S256 + Streamable HTTP `/mcp` JSON-RPC 2.0 + 15개 도구), PC 비서(`/api/assistant/**`)·진단(`/api/client/diagnostics`)·배포 프로그램(`/tbox/programs`). `UPSTREAM_URL=none` 및 `nginx`/`php8.3-fpm` 중지 상태 단독 응답 검증 완료.
- **P7 (`0dd4879`)**: `rust/crates/moa-server/src/bin/moa_cli.rs` 및 `src/cli/{mod,audit_consistency,purge_workers,alerts_ops}.rs`로 24개 PHP CLI 스크립트 + `release-changelog` 이식(`tbox-push` 계정의 `.env` 비접근 격리 유지), `scripts/{backup_db,backup_files,verify_backup,restore,release,api_token_rotate,vendor_prosemirror}.sh` 및 `deploy/cron.d/tbox-v2` 내 PHP 호출 전면 제거.
- **P8 (현재 커밋)**:
  - `rust/crates/moa-server/src/upstream_proxy.rs` 삭제 및 `main.rs`, `router.rs`, `moa-core/src/config.rs`, `rust/.env.example`에서 `upstream_url`/`UPSTREAM_URL` 프록시 경로 제거.
  - `git rm`: `src/**`, `public/index.php`, `scripts/*.php`, `scripts/lib/**`, `relay/**`, `deploy/{php-fpm-pool.conf,php/**,sites/**,whiteboard-*}`, `tests/**` 및 `tools/whiteboard/build.mjs` 내 추적 `*.php`/`*.phtml`/`*.mjs` 전량 제거(`git ls-files '*.php' '*.phtml' '*.mjs'` 결과 0줄, `public/assets/**` 무변경).
  - `scripts/security_lint.sh`, `scripts/check_baseline.sh`, `scripts/work_status.py`를 순수 Rust 기준으로 갱신.
- **P8 후속 (원본 `64cc21c` 공통 셸·Nginx 패리티 복원 및 `privacy-purge` 수정)**:
  - **모바일 UI 깨짐 및 `"불러오는 중..."` 정지 원인 해결**: `moa-community` HTML 핸들러들이 `public/assets/app.css`에서 제거되었거나 존재하지 않는 임의 셸 클래스(`.skip-link`, `.app-rail`, `.topbar`, `.mobile-app-switcher`, `#comm-sidebar`)와 비모듈 스크립트/임의 DOM ID를 사용하고 있었음 → `rust/crates/moa-web/src/{pages,shell}.rs`의 통합 `render_module_shell`(`64cc21c:src/views/shell_top.php` + `shell_bottom.php` 1:1 대조, `peach|lilac|mint|sand` 프로젝트 색상, `<template id="tpl-icon-*">`, 도움말, 하단 메신저·휴지통·사용안내 조각)과 `rust/crates/moa-community/src/{context,lib,shared_sql,shell_views,boards_handlers,travel_cafe_handlers,moderation_handlers,forms_handlers,portfolios_templates,automations_handlers,integrations_handlers,ai_handlers,memories_handlers}.rs`의 원본 HTML 골격·`editor.js` ES 모듈 로딩으로 전면 복원. `/community/procedures`, `/community/automations`도 `64cc21c`와 같이 `home_page` 골격으로 통합하고 `board_view`·`page_view`의 무누출 `200 OK` 뼈대 및 `palette_version_from_db`(12자리 16진수) 연동 복원.
  - **Nginx 제거 후 누락된 정적·보안 규칙 복원**: `rust/crates/moa-server/src/{router,middleware}.rs`에 `/assets*` → `308 /tbox/assets*`, 숨김 경로(`/.` 및 `/%2e`, `/.well-known/oauth-*` 3개 제외) `404`, `totp-generator.html`/`.webmanifest` 전용 CSP·`application/manifest+json`·`max-age=3600`, `/tbox/messages` 로컬 브리지 CSP(`http://127.0.0.1:43821`), `?v=` 버전 자산 1년(`max-age=31536000`) / 비버전 7일(`max-age=604800`) 캐시 헤더, 공유 토큰 경로(`/community/pub/*`, `/community/memories/s/*`) 로그 마스킹, `qaredi_sidebar == "collapsed"` 정확 일치 검사 이식 및 `router.rs` `to_page_user` `id` 연결.
  - **`moa_cli privacy-purge` 버그 수정**: `rust/crates/moa-server/src/cli/purge_workers.rs`에서 `public.privacy_purge_expired`·`public.privacy_purge_accounts`의 테이블 반환(`item, n, ref`) 전체 행 수집 및 트랜잭션 커밋 전 디스크 파일 선삭제·실패 시 롤백(`64cc21c:scripts/privacy_purge.php` 계약)을 복원하고, 04:40 정기 실행에서 DB 행 삭제 후 남아 있던 고아 미디어 파일 1건(`453ede6c-a3b8-4015-a5e0-eeeb04cd1b70`)을 백업 무결성 검증 후 정리.

## 검사

- **Rust 전체 워크스페이스 단위·통합 테스트 (`P8` 후속 포함)**:
  - `cd /srv/moa/rust && RUSTFLAGS="-D warnings" cargo test --workspace`: 경고 0건, **108개** 단위 테스트 전원 통과(`moa-community` 45, `moa-core` 38, `moa-db` 0, `moa-mcp` 9, `moa-server` 4 + `moa_cli` 1, `moa-web` 11 — 셸 통합·Nginx 패리티·`privacy-purge` 행 분류 테스트 포함).
- **PHP 대비 live E2E 패리티 (`P1`–`P6`, `:8080` vs `:8082` 오라클)**:
  - 각 마일스톤 종료 시 `:8080`과 `:8082` 동시 대조 및 합성 데이터 정리 검증 통과(P6: 카페/브리핑, 이야기 업로드·좋아요·댓글·팔로우·공유 링크, 여행 계획·`X-API-Token`, 커뮤니티 AI, 원격 MCP OAuth 2.1 + PKCE + `/mcp`, PC 비서/진단/프로그램).
- **운영 CLI 및 백업·정합성 (`P7`–`P8` 후속)**:
  - `/usr/local/bin/moa_cli wiki-check --root /srv/moa` → 통과(3권 71편, 구조 문제·빠진 글 0건).
  - `/usr/local/bin/moa_cli asset-version --check --root /srv/moa` → 통과(파일 47개, 상대 import 93개).
  - `/usr/local/bin/moa_cli consistency-check --strict` → 통과(DB 행 179개 / 저장소 파일 131개 / 검사 265건, 불일치 0건; 04:00 `purge-trash` 45건 및 04:40 `privacy-purge` 만료 삭제 반영 후).
  - `/usr/local/bin/moa_cli privacy-purge` (dry-run) → 종료 코드 0(`파일=0`, 탈퇴 계정 대상 없음).
  - `runuser -u tbox-php -- /usr/local/bin/moa_cli scan-pending`, `community-automations`, `assistant-worker --drain`, `runuser -u tbox-push -- /usr/local/bin/moa_cli alert-push`, `/usr/local/bin/moa_cli alerts` → 종료 코드 0.
  - `bash /srv/moa/scripts/backup_db.sh` · `backup_files.sh` · `verify_backup.sh` → 통과(검증 2건, 문제 0건).
- **보안·기준선·탈PHP/탈Nginx 검증 (`P8` 후속 포함)**:
  - `bash /srv/moa/scripts/security_lint.sh /srv/moa` → 통과(금지 패턴 0건: `unsafe`, `innerHTML`, `format!` SQL 결합, `perm_pool` 격리, `redirect::Policy::none` 확인).
  - `bash /srv/moa/scripts/check_baseline.sh` → OK 17 · 주의 1(`clamscan` 미설치 — WSL2 로컬 환경) · 미적용 0 · 확인불가 1(`sshd` 없음 — WSL2 로컬 환경).
  - `command -v php`, `command -v nginx`, `pgrep -fa 'php|nginx'`, `dpkg -l | grep -E '^ii\s+(php|nginx)'`, `git ls-files '*.php' '*.phtml' '*.mjs'` → 모두 0건.
- **실제 HTTP/HTTPS 스모크 · 공통 셸 · ES 모듈 · 하이드레이션 API & DB 기준선 (`P8` 후속)**:
  - 로컬(`http://127.0.0.1:8080`) Nginx 패리티 규칙(`/assets/app.css` → `308`, `/.env`·`/tbox/.git/config` → `404`, `/.well-known/oauth-authorization-server` → `200`, `totp-generator.html`/`.webmanifest` CSP·MIME·`max-age=3600`, `?v=` 1년 vs 7일 캐시, `/tbox/messages` `connect-src http://127.0.0.1:43821`) 통과 및 인증 15개 HTML 경로·23개 참조 자산 모두 `200 OK`(중복 `id` 0건, 레거시 셸 마커 `.app-rail`/`.skip-link`/`.topbar`/`.mobile-app-switcher`/`#comm-sidebar` 0건).
  - 실 HTTPS(`https://moa.qaredi.com`) 인증 확인: `/`, `/tbox/`, `/community/`, `/community/my-tasks`, `/community/workspace`, `/community/cafe`, `/community/b/1`, `/community/memories` 모두 `200 OK` · 중복 `id` 0건, `/community/palette.css` `200 OK`, `editor.js` 기준 24개 ES 모듈 재귀 import 그래프 전원 `200 OK`, 초기 하이드레이션 JSON API(`/tbox/api/me`, `/community/api/{my-tasks,briefing,spaces,boards,cafe,memories}`) 전원 `200 OK`.
  - PostgreSQL `tbox_re` 핵심 테이블 행 수 기준선: `11|111|45|18|106|9|23|7|12` (04:40 정기 `privacy-purge`의 30일 경과 삭제 사진 1건 파기 반영; 임시 테스트 세션은 즉시 정리).
- **미검증 항목 (실제 서버 통합 및 실물 기기 검증 시 수행 필요)**:
  - 브라우저 뷰포트(`390x844`) 시각 렌더링 모의 시험(호스트 `chrome_devtools` MCP `'ECTRON_RUN_AS_NODE'` 실행 오류 및 WSL2 내 Chromium 미설치로 미실행) 및 실물 휴대폰(Android/iOS) 화면·WebAuthn(Passkey) 로그인·VAPID WebPush 수신 확인.
  - 운영 서버의 `clamav` (`clamscan`) 바이러스 검사 및 `sshd`/`ufw` 원격 서버 기준선.
  - 실제 Gemini / OpenAI API 키가 설정된 환경에서의 외부 AI 응답.

## 서버 적용

- **DB 변경**: 스키마/마이그레이션 변경 없음(기존 `tbox_re` DB 스키마·권한 롤 `tbox_app`/`tbox_perm`/`tbox_backup`/`tbox_owner`/`tbox_push` 그대로 호환).
- **패키지/설정/cron/서비스**:
  - 바이너리 설치: `/usr/local/bin/moa-server`, `/usr/local/bin/moa_cli`, `/usr/local/bin/moa_admin`.
  - 서비스: `systemd` `moa-rust.service` (`127.0.0.1:8080`, `cloudflared` 터널 직결).
  - 환경설정: `/srv/moa/rust/.env` 단일화(`0640 root:tbox-php`, `UPSTREAM_URL` 제거, `/srv/moa/.env` 제거).
  - 크론: `deploy/cron.d/tbox-v2` -> `/etc/cron.d/tbox-v2` (`0644 root:root`, 모든 PHP 배치를 `/usr/local/bin/moa_cli` 및 셸 스크립트로 교체).
  - 패키지 제거: `nginx`, `nginx-common`, `php-common`, `php8.3-*` 전량 `apt-get purge` 및 `/etc/nginx`, `/etc/php`, `/etc/cron.d/php` 정리 (`postgresql*`, `cloudflared`, `gpg`, `rsync` 보존).
- **기존 데이터 보존과 충돌 판정**: `tbox_re` DB 기준선(`11|111|45|18|106|9|23|7|12`) 및 `/var/lib/tbox-v2/storage` 131개 파일·3개 격리 파일 SHA-256 100% 보존 확인(04:00 `purge-trash` 45건 · 04:40 `privacy-purge` 만료 삭제 1건 반영).
- **실패 시 대응**: 암호화된 DB 백업(`/var/backups/tbox-v2/db/db-20261202-0300.dump.gpg`) 및 파일 백업(`/var/backups/tbox-v2/files/files-20261202.tar.gz.gpg`) 무결성·복호화 검증 완료. 코드 문제 시 이전 커밋(`43579ed` 또는 `64cc21c`)으로 체크아웃 후 재빌드 가능.

## 배포 결과 (서버에서만 작성)

- 서버 통합·실운영 검증 완료 후 기록하며, `deploy/production-state.json`은 서버 최종 검증 뒤에만 갱신한다.

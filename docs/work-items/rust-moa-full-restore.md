# MOA 전체 복원 및 시스템 정상화 (Rust + PHP-FPM/Nginx 업스트림 통합)

- 상태: 클라우드·로컬 WSL2 복원 및 검증 완료 (외부 운영 서버 별도 통합 대기)
- 작업 브랜치: `cloud/rust-moa`
- 기준 main 커밋: `64cc21c3c1d1` (브랜치 기준 커밋 `92437beea78f`)
- 담당 환경: 클라우드(로컬 Windows/WSL2 `Ubuntu-24.04` 통합 복원)

## 목적과 범위

외부 오프사이트 백업(`2026-11-06` 최신 DB + `2026-10-26-predelete` 저장소·메모리·메신저·공간 데이터)을 기반으로 `tbox_re` PostgreSQL 16 데이터베이스와 `/var/lib/tbox-v2/storage` 저장소를 무손실 통합 복원하고, Rust `moa-server` 앞단과 PHP-FPM/Nginx 루프백 업스트림(`127.0.0.1:8082`) 및 내장 화이트보드 WebSocket 릴레이(`/community/whiteboard-relay`)를 연결하여 MOA 전체 기능을 원본 동일성(`docs/UI-UX-GUIDELINES.md` 0장, `src/**`·`public/**`·`deploy/production-state.json` 무변경) 원칙으로 정상화했다.

### 변경된 추적 파일 (`rust/**` 및 작업 기록)

- [rust/Cargo.toml](file:///c:/Users/이창권/OneDrive%20-%20주식회사%20플란랩스/바탕%20화면/MOA/MOA/rust/Cargo.toml), [rust/crates/moa-server/Cargo.toml](file:///c:/Users/이창권/OneDrive%20-%20주식회사%20플란랩스/바탕%20화면/MOA/MOA/rust/crates/moa-server/Cargo.toml): `axum` `"ws"`, `tokio` `["sync","time"]`, `hmac`, `reqwest` (`stream`) 의존성 활성화
- [rust/.env.example](file:///c:/Users/이창권/OneDrive%20-%20주식회사%20플란랩스/바탕%20화면/MOA/MOA/rust/.env.example), [rust/crates/moa-core/src/config.rs](file:///c:/Users/이창권/OneDrive%20-%20주식회사%20플란랩스/바탕%20화면/MOA/MOA/rust/crates/moa-core/src/config.rs): `REPO_ROOT`, `WHITEBOARD_RELAY_SECRET`(Debug 마스킹), `UPSTREAM_URL`(`none` 지원) 설정 추가
- [rust/crates/moa-core/src/authz.rs](file:///c:/Users/이창권/OneDrive%20-%20주식회사%20플란랩스/바탕%20화면/MOA/MOA/rust/crates/moa-core/src/authz.rs): `LEVEL_ORDER`, `TOKEN_SCOPE_ATOMS`, `can_fetch`, `uploadable_levels`, `token_scopes_for`, `normalize_scope`, `scope_atoms`, `scope_has_session_open`, `token_scope_allows` 구현 및 단위 테스트
- [rust/crates/moa-db/src/auth.rs](file:///c:/Users/이창권/OneDrive%20-%20주식회사%20플란랩스/바탕%20화면/MOA/MOA/rust/crates/moa-db/src/auth.rs), [rust/crates/moa-db/src/files.rs](file:///c:/Users/이창권/OneDrive%20-%20주식회사%20플란랩스/바탕%20화면/MOA/MOA/rust/crates/moa-db/src/files.rs), [rust/crates/moa-db/src/tokens.rs](file:///c:/Users/이창권/OneDrive%20-%20주식회사%20플란랩스/바탕%20화면/MOA/MOA/rust/crates/moa-db/src/tokens.rs), [rust/crates/moa-db/src/lib.rs](file:///c:/Users/이창권/OneDrive%20-%20주식회사%20플란랩스/바탕%20화면/MOA/MOA/rust/crates/moa-db/src/lib.rs): `SessionUser` 역할 대행(`act_*`)·토큰 세션(`origin='token'`, 10분 유휴, `bound_ip`)·`X-Qaredi-Background` 유휴 갱신 억제, 전역 `?q=` 폴더 무관 검색(`folder_filter`), `api_tokens` 조회·발급·회수 쿼리 구현
- [rust/crates/moa-server/src/middleware.rs](file:///c:/Users/이창권/OneDrive%20-%20주식회사%20플란랩스/바탕%20화면/MOA/MOA/rust/crates/moa-server/src/middleware.rs), [rust/crates/moa-server/src/auth_handlers.rs](file:///c:/Users/이창권/OneDrive - 주식회사 플란랩스/바탕 화면/MOA/MOA/rust/crates/moa-server/src/auth_handlers.rs): `/tbox/api/me` 전체 원본 계약 필드 확장, `resolve_session_with_ip` 적용
- [rust/crates/moa-server/src/legal_handlers.rs](file:///c:/Users/이창권/OneDrive - 주식회사 플란랩스/바탕 화면/MOA/MOA/rust/crates/moa-server/src/legal_handlers.rs), [rust/crates/moa-server/src/token_handlers.rs](file:///c:/Users/이창권/OneDrive - 주식회사 플란랩스/바탕 화면/MOA/MOA/rust/crates/moa-server/src/token_handlers.rs), [rust/crates/moa-server/src/files_handlers.rs](file:///c:/Users/이창권/OneDrive - 주식회사 플란랩스/바탕 화면/MOA/MOA/rust/crates/moa-server/src/files_handlers.rs): `/tbox/privacy`·`/tbox/terms`(+`/privacy`·`/terms` 308), `/app.webmanifest`, `/tbox/api/whoami`, `/tbox/api/me/api-tokens*`, `/tbox/api/users/{id}/api-tokens*`, `X-API-Token` 파일 목록/다운로드, 1글자 검색 `X-Search-Status: short` 구현
- [rust/crates/moa-server/src/whiteboard_relay.rs](file:///c:/Users/이창권/OneDrive - 주식회사 플란랩스/바탕 화면/MOA/MOA/rust/crates/moa-server/src/whiteboard_relay.rs): `relay/whiteboard-relay.mjs` 와이어 프로토콜(`auth.ticket` HMAC-SHA256, `Origin` 검증, `nonce` 재생 방지, `ready`·`pointer`·`preview`·`committed` 룸 팬아웃, 10초 하트비트) 내장 WebSocket 릴레이 구현
- [rust/crates/moa-server/src/upstream_proxy.rs](file:///c:/Users/이창권/OneDrive - 주식회사 플란랩스/바탕 화면/MOA/MOA/rust/crates/moa-server/src/upstream_proxy.rs), [rust/crates/moa-server/src/main.rs](file:///c:/Users/이창권/OneDrive - 주식회사 플란랩스/바탕 화면/MOA/MOA/rust/crates/moa-server/src/main.rs), [rust/crates/moa-server/src/router.rs](file:///c:/Users/이창권/OneDrive - 주식회사 플란랩스/바탕 화면/MOA/MOA/rust/crates/moa-server/src/router.rs), [rust/crates/moa-web/src/pages.rs](file:///c:/Users/이창권/OneDrive - 주식회사 플란랩스/바탕 화면/MOA/MOA/rust/crates/moa-web/src/pages.rs): 루프백 업스트림 스트리밍 프록시(`GET /`·`/community/*`·`/tbox/spaces`·`/tbox/messages`·`/tbox/wiki`·`/mcp`·`/.well-known/*` 및 `/tbox/api/files/{fetch,favorites,recent,zip}` 정적 경로 405 방지), 다중 `Set-Cookie` 보존, 상단 주 메뉴(`모아 홈`, `업무`, `자료실`, `우리 공간`, `이야기`, `메신저`, `내 활동`, `관리자`) 정렬

## 검사

- **외부 백업 검증 및 격리 리허설 (R1~R2)**:
  - `F:\qaredi-offsite\offsite-backups-20261106` (`SHA256SUMS` `OK=4, BAD=0`), `F:\qaredi-backups\offsite-backups-20261026-predelete` (`SHA256SUMS` `OK=19, BAD=0`), 10-26 저장소 해시 대조(`miss=0, bad=0`).
  - 통합 복원 DB `tbox_re` 실측 행 수: `users=11`(원본 11계정만 유지), `files_alive=111`, `files_trash=45`, `folders=18`, `comm_pages_alive=105`, `memory_posts_alive=9`, `memory_media=24`, `product_spaces=7`, `member_messages=12`, `audit_logs=52333`.
- **Rust 워크스페이스 테스트 & 릴리스 빌드 (`RUSTFLAGS="-D warnings"`)**:
  - `cargo test --workspace`: `moa-core` 24 passed, `moa-server` 2 passed, `moa-web` 9 passed (총 35 passed, 0 failed).
  - `cargo build --release`: 경고·오류 0건(20.94s).
- **PHP/보안/위키/자산/정합성/백업 스크립트 (WSL2 `/srv/moa`)**:
  - `php scripts/wiki_check.php`: 통과 (책 3권, 글 71편, 구조·빠진 글 0건).
  - `bash scripts/security_lint.sh`: 통과 (금지 패턴 0건).
  - `php scripts/community_asset_version.php --check`: 통과 (`a9fddd18fefd` / `5823578fa61a`, 파일 47개).
  - `php scripts/consistency_check.php --strict`: DB 180행 / 저장소 비격리 파일 179개 / 정상 격리 3건 검사 중 파일·해시 누락·변조 0건. 단, `STORAGE_DIR` 루트의 `community-automations.cursor.json` 및 `community-automations.lock` 2건이 `[orphan]`으로 보고되어 exit 1 (런타임 상태 파일이며 원본 PHP 스크립트 보존을 위해 삭제·수정하지 않음).
  - `bash scripts/backup_db.sh` (`6,664,760` B), `bash scripts/backup_files.sh` (`122,322,980` B, 179 파일), `bash scripts/verify_backup.sh`: 통과 (`검증 2건, 문제 0건`, 종료 0).
  - 배치 단발 검증: `alerts.php`, `community_automations.php` (`tbox-php`), `alert_push.php` (`tbox-push`) 모두 종료 0.
- **통합 E2E HTTP·OAuth·API 토큰·WebSocket 릴레이 검증 (`127.0.0.1:8080`, `Host: moa.qaredi.com`)**:
  - 임시 테스트 세션/동의/토큰 행은 검사 후 `finally`에서 즉시 삭제 및 시퀀스 원복 완료.
  - 미로그인 `/`, `/privacy`->308 `/tbox/privacy`, `/terms`->308 `/tbox/terms`, `/app.webmanifest`, `/.well-known/oauth-authorization-server` (200), `/tbox/api/whoami` (토큰 없음 401, 임시 `X-API-Token` 200), 미동의 상태 `/tbox/consent` (200) & `/tbox/api/files/favorites` (403 `consent_required`), 동의 후 `/`, `/tbox/`, `/tbox/api/me`, `/tbox/api/files` (`files_total=20`), `?q=a` (`X-Search-Status: short`), `?q=테스트` (`scope: "all"`), `/tbox/api/files/{favorites,recent}`, `/tbox/api/folders/favorites`, `/tbox/api/me/{api-tokens,activity,shares}`, `/community/`, `/community/cafe`, `/community/memories`, `/tbox/spaces` (302->`/community/cafe`), `/tbox/spaces?space=<uuid>`, `/tbox/messages`, `/tbox/admin`, `/tbox/wiki` 전 경로 기대 상태 및 단일 `Content-Security-Policy` 헤더(`len == 1`) 확인.
  - `ws://127.0.0.1:8080/community/whiteboard-relay`: 타 출처 403 거부, 2클라이언트 HMAC 티켓 인증 `ready` 수신 및 `pointer` 팬아웃 중계 통과.
- **미검증 항목**:
  - `https://moa.qaredi.com` 외부 도메인은 Cloudflare Zero Trust Access OTP 정책으로 보호되어 CLI 요청은 엣지 `403`을 받음(`cloudflared.service`는 `active`). 실제 브라우저에서의 OTP 통과 후 전체 화면·모바일 실물 기기 Passkey/WebPush 동작은 사용자 실측 확인 대상.
  - `clamscan`(`SCAN_ENABLED=""`) 및 라이브 `OPENAI_API_KEY` 연동은 미설정/미검증.
- **원본 동일성 및 diff 검증**:
  - `python scripts/work_status.py`: `운영 앱 파일 차이: 0` (`src/**`, `public/**`, `VERSION`, `CHANGELOG.*`, `deploy/production-state.json` 무변경).

## 서버 적용

- DB 변경: `tbox_re`에 통합 데이터 복원, `db/migrations/2026-11-18_community_whiteboards.sql` 적용, `tbox_backup`에 `legacy_community`·`community` 읽기 권한(`USAGE`, `SELECT`) 부여, `tbox_perm`·`tbox_push` 비밀번호 설정.
- 패키지/설정/cron/서비스: WSL2에 `php8.3-fpm`, `php8.3-cli`, `php8.3-pgsql`, `php8.3-curl`, `php8.3-gd`, `php8.3-zip`, `php8.3-mbstring`, `nginx`, `zstd`, `acl` 설치; `/srv/moa/.env` & `/srv/moa/rust/.env` (`0640 root:tbox-php`), `/etc/php/8.3/fpm/pool.d/tbox.conf`, `/etc/nginx/sites-available/moa-upstream`(`127.0.0.1:8082`), `/usr/local/bin/{moa-server,moa_admin}`, `/etc/cron.d/tbox-v2`, `/etc/logrotate.d/tbox-v2` 구성; `postgresql`, `php8.3-fpm`, `nginx`, `moa-rust`, `cloudflared`, `cron` 모두 `active`.
- 기존 데이터 보존과 충돌 판정: 11개 원본 계정(`users`) 비밀번호/MFA/행 무변경, 10-26 파일·폴더·메모·메신저·공간 데이터와 11-06 업무·감사 로그를 외래 키 충돌 없이 병합. 복원 직전 시드 DB는 `/var/backups/tbox-v2/pre-restore-m3-live.dump.gpg`로 보존.
- 실패 시 대응: 바이너리·환경 설정만 롤백할 경우 `/etc/nginx/sites-enabled/moa-upstream` 제거 및 `moa-rust` 이전 커밋 바이너리로 재기동 가능; DB 삭제/초기화 명령은 실행하지 않음.

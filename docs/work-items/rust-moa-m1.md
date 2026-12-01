# MOA Rust 재구축 Milestone 1 (원래 MOA 디자인 + 인증 · 세션 · TOTP · 감사 · 권한)

- 상태: 로컬 WSL2 검증 완료 · 운영 서버 반영 대기
- 작업 브랜치: `cloud/rust-moa`
- 기준 main 커밋: `64cc21c` (직전 M0 검증 커밋: `efbab08`)
- 후보 커밋: `3425434` (M1 핵심 구현), `8757b81` (`moa_admin` 초기 관리자 시드 바이너리), `47fde38` (2단계 인증 SVG QR 코드 생성)
- 담당 환경: 로컬 Windows 호스트 + WSL2 `Ubuntu-24.04` (`/srv/moa`) + Cloudflare Tunnel (`https://moa.qaredi.com`)

## 목적과 범위

M0에서 구성한 WSL2 Rust 백엔드·PostgreSQL 16·Cloudflare Tunnel 기반 위에, 기존 Qaredi/MOA 시각 디자인(`public/assets/{app,design,moa}.css`, `moa-favicon.svg`, `moa/*.jpg`)을 그대로 살리면서 M1 인증·세션·TOTP 2FA·CSRF·RBAC·감사 로그 기능을 Rust(`moa-rs`)로 구현하고 `https://moa.qaredi.com` 실접속을 검증한다. 기존 PHP 런타임 파일(`src/`, `public/`, `VERSION`, `CHANGELOG.*`, `deploy/production-state.json`)은 수정하지 않았다.

### 변경 및 추가 파일

- 워크스페이스·설정
  - `rust/Cargo.toml` (`sha1`, `rand` 추가)
  - `rust/.env.example` (`PUBLIC_ASSETS_DIR`, `SESSION_IDLE_MIN`, `SESSION_MAX_HOURS` 추가)
- `rust/crates/moa-core`
  - `Cargo.toml`, `src/lib.rs`, `src/error.rs` (`AppError::Locked` 423 추가), `src/config.rs`, `src/security.rs` (Argon2id 해시/검증, 더미 해시 타이밍 균등화, 비밀번호·아이디 정책, 랜덤 토큰), `src/totp.rs` (RFC 4648 base32 + RFC 6238 TOTP 생성·검증·`otpauth://` URI), `src/authz.rs` (역할 상수·권한 헬퍼)
- `rust/crates/moa-db`
  - `Cargo.toml`, `src/lib.rs`, `src/auth.rs` (사용자·세션 조회/생성/만료/폐기, 실패 횟수·잠금, 비밀번호·MFA·고대비 설정 갱신, 권한 매트릭스 조회, `ensure_admin_user`), `src/audit.rs` (`audit_logs` DB append + `AUDIT_LOG_FILE` JSONL 동시 기록, 내 활동 조회)
- `rust/crates/moa-web`
  - `src/html.rs` (원래 MOA 워드마크 `모아.`, 푸터, `/tbox/assets/{app,design,moa}.css` + `/tbox/assets/rust/moa-modern.{css,js}?v=m1-1` 문서 셸)
  - `src/pages.rs` (비로그인 랜딩 `/`, 로그인 후 MOA 홈, 2분할 로그인 `/tbox/login`, 계정 설정 `/tbox/settings`, 내 활동 `/tbox/activity`, 자료실 안내 `/tbox/`, 404 페이지)
- `rust/crates/moa-server`
  - `src/main.rs`, `src/middleware.rs` (엄격 CSP 헤더, 프록시 신뢰 IP 기반 클라이언트 IP 추출, 쿠키 파싱, 세션 검증, CSRF double-submit + Origin 확인, `__Host-tbox_session` 쿠키 설정/삭제)
  - `src/auth_handlers.rs` (`POST /tbox/api/login`, `POST /tbox/api/logout`, `GET /tbox/api/me`, `POST /tbox/api/me/password`, `POST /tbox/api/me/mfa/{enroll,confirm,disable}`, `PATCH /tbox/api/me/settings`, `GET /tbox/api/activity`)
  - `src/router.rs` (페이지·API 라우트 및 `/tbox/assets`, `/tbox/assets/rust` 정적 파일 서빙)
  - `src/bin/moa_admin.rs` (초기 `Admin` 계정 Argon2id 해시 생성 및 `0600` 자격 파일 기록 CLI)
- 정적 프론트 자산
  - `rust/assets/moa-modern.css`, `rust/assets/moa-modern.js` (인라인 스크립트/스타일·`innerHTML` 없이 M1 폼/TOTP/활동 조회/IME 조합 방어 처리)

### 범위 밖 후속 작업 (M2~M4)

- 자료실 파일 목록·업로드·다운로드·공유 링크·폴더 트리 API (M2)
- 관리자 계정/팀/초대/권한 매트릭스·감사 전체 조회 및 패스키(WebAuthn) (M3)
- 메신저·우리 공간(Spaces)·실시간 기능·외부 `F:` 백업 복원 및 운영 서버 통합 (M4)

## 검사

### 1. Rust 단위 테스트 (WSL2 `Ubuntu-24.04`)

- 명령: `wsl -d Ubuntu-24.04 -u root -- /root/.cargo/bin/cargo test --manifest-path /srv/moa/rust/Cargo.toml`
- 결과: **종료 코드 0**, 경고 0건
  - `moa-core`: 12 passed, 0 failed (`authz`, `config`, `security` Argon2id/HMAC-CSRF/SHA-256/타이밍 유틸, `totp` Base32 & RFC 6238 SHA-1 벡터)
  - `moa-web`: 5 passed, 0 failed (`html` MOA CSS/인라인 스크립트·스타일 0건/이스케이프/쿠키 allowlist, `pages` 랜딩·분할 로그인 폼)

### 2. 저장소 정합성 확인 (Windows 호스트)

- 명령: `python scripts/work_status.py`
- 결과: **종료 코드 0**, `운영 앱 파일 차이: 0` (`src/`, `public/`, `VERSION`, `CHANGELOG.*`, `deploy/production-state.json` 무변경 확인)

### 3. 실제 HTTPS 엔드투엔드 검증 (`https://moa.qaredi.com`)

- WSL2 내부 `curl` 검증 + Windows `curl.exe -sSI https://moa.qaredi.com/` 모두 **종료 코드 0**:
  - `GET /tbox/api/health` -> HTTP `200`, `{"status":"ok","db":"ok"}`
  - `GET /` (비로그인) -> HTTP `200`, 엄격 CSP 헤더(`default-src 'self'; script-src 'self'; style-src 'self'`), `/tbox/assets/moa.css`, `모아.` 워드마크 포함, 원본 서버(`http://127.0.0.1:8080/`) HTML 내 인라인 `<script>` 및 `style=` 속성 0건 (참고: Cloudflare 엣지 프록시는 자체 Bot Fight JS 스니펫을 HTML 끝에 추가함)
  - `GET /tbox/login` -> HTTP `200`, `login__brand`, `autocomplete="username webauthn"`, `autocomplete="current-password"`, `id="otp-field"` 포함
  - 정적 자산 7종 (`/tbox/assets/{moa.css,app.css,design.css,moa-favicon.svg,moa/lake.jpg}`, `/tbox/assets/rust/moa-modern.{css,js}`) -> 모두 HTTP `200`
  - `GET /tbox/api/me` (미인증) -> HTTP `401`; `POST /tbox/api/login` 오답 비밀번호 -> HTTP `401`
  - `POST /tbox/api/login` (`admin01`) -> HTTP `200`, `__Host-tbox_session` 쿠키 및 64자 CSRF 토큰 발급
  - 인증 후 `GET /tbox/api/me` -> HTTP `200` (`username=admin01`, `role=Admin`, `permissions=5`)
  - 인증 후 `GET /`, `/tbox/settings`, `/tbox/activity`, `/tbox/api/activity` -> 모두 HTTP `200`
  - `PATCH /tbox/api/me/settings`: CSRF 헤더 없음 -> HTTP `403`, CSRF 포함(`true` -> `false`) -> 모두 HTTP `200`
  - `POST /tbox/api/logout`: CSRF 헤더 없음 -> HTTP `403`, CSRF 포함 -> HTTP `200`, 이후 `GET /tbox/api/me` -> HTTP `401`
  - PostgreSQL `audit_logs` (`auth.login` 2건, `auth.logout` 1건) 및 `/var/log/tbox-v2/audit.log` JSONL 3줄 기록 확인
  - QR 2FA 추가 검증 (`47fde38`): `cargo test` 19 passed (`moa-core` 13, `moa-web` 6), `GET /tbox/settings` -> HTTP `200`(`id="mfa-qr-img"`, `v=m1-2`), `POST /tbox/api/me/mfa/enroll` -> HTTP `200` (`data:image/svg+xml;base64,...` 22,232B SVG QR 검증 후 `admin01` 임시 비밀키 초기화)

### 미검증 항목

- 실제 데스크톱·실물 모바일 브라우저에서 로그인 → 2단계 인증(TOTP) 등록/검증 → 비밀번호 변경 → 로그아웃 UI 흐름 시각/입력 검수 (Cloudflare 브라우저 화면 확인은 사용자 브라우저에서 진행 권장)
- `F:` 드라이브 연결 후 운영 GPG 백업 복원 및 기존 실제 사용자 계정/데이터와의 병행 검증
- `POST /tbox/api/me/password`, `POST /tbox/api/me/mfa/{enroll,confirm,disable}`, 5회 로그인 실패 계정 잠금(`423`)의 라이브 API 통합 호출(단위 테스트로 핵심 로직만 검증)
- 원격 GitHub(`origin`) push: 현재 로컬 Git 자격(`changkwonlee-star`)의 `Leechangkwon/MOA.git` push 권한 403으로 로컬 커밋 + `/srv/moa` 번들 동기화까지만 완료

## 서버 적용

- DB 변경: WSL2 로컬 PostgreSQL `tbox_re`에 `db/schema.sql`, `db/seed.sql` (`permissions` 20행, `teams` 2행), `db/grants.sql` 적용 완료. 필요 역할(`tbox_owner`, `tbox_backup`, `tbox_perm`, `tbox_push`) 생성 후 `/usr/local/bin/moa_admin`으로 `admin01` 초기 계정 생성(자격 증명은 WSL2 `/etc/tbox-v2/local-m1-seed.txt` `0600 root`에만 저장, Git 미포함).
- 패키지/설정/서비스:
  - `/usr/local/bin/moa-server`, `/usr/local/bin/moa_admin` 릴리스 바이너리 설치
  - `/srv/moa/rust/.env`에 `PUBLIC_ASSETS_DIR=/srv/moa/public/assets`, `SESSION_IDLE_MIN=30`, `SESSION_MAX_HOURS=8` 추가(Git 미포함)
  - `/var/log/tbox-v2/audit.log` (`tbox-php:tbox-php`, `0640`) 생성
  - `moa-rust.service`, `cloudflared.service` 모두 `active` 확인
- 기존 데이터 보존과 충돌 판정:
  - `tbox_re`는 비어 있는 로컬 개발 DB였으며, `F:` 드라이브 미연결 상태이므로 기존 운영 데이터를 덮어쓰지 않음. 추후 `F:` 복원 시에도 `tbox_re_restore` 별도 DB에서 먼저 검증 후 전환해야 함.
- 실패 시 대응:
  - 코드 롤백: `git checkout efbab08` 커밋으로 M0 바이너리 재설치·`systemctl restart moa-rust.service` 가능. DB 테이블은 기존 PHP 운영 스키마(`db/schema.sql`)와 100% 동일하므로 스키마 충돌 없음.

## 배포 결과 (서버에서만 작성)

- 로컬 WSL2 개발 서버(`moa.qaredi.com` Cloudflare Tunnel 연결) 검증 완료. 운영 서버 배포 및 `deploy/production-state.json` 갱신은 서버 통합 단계에서 수행한다.

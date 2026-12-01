# 작업명: Rust 기반 MOA (`moa-rs`) Milestone 0 구축

- 상태: M0 로컬 서버 기동 · `https://moa.qaredi.com` 실제 HTTPS 검증 완료 (백업 DB 복원·M1 인증 대기)
- 작업 브랜치: `cloud/rust-moa`
- 기준 main 커밋: `64cc21c3c1d1984ede3fa8df61169210233fc28a`
- 후보 커밋: 로컬 검증 커밋 진행 중
- 담당 환경: 클라우드 / 로컬 Windows + WSL2 (`Ubuntu-24.04`)

## 목적과 범위

Qaredi 교육 서버 종료 후 `moa.qaredi.com` 도메인(Cloudflare Tunnel) 및 현재 PC의 WSL2 `Ubuntu-24.04` 환경에서 Rust 기반으로 MOA를 재구축하기 위한 **Milestone 0(M0)** 기반을 생성하고, 릴리스 빌드 · `systemd` 상시 서비스(`moa-rust.service`, `cloudflared.service`) · 실제 `https://moa.qaredi.com` HTTPS 응답까지 검증한다. 기존 PHP 런타임(`src/`, `public/`, `VERSION`, `CHANGELOG.*`, `deploy/production-state.json`)은 수정하지 않고 `rust/` 아래에 독립 Cargo Workspace로 분리한다.

생성·수정 파일:
- `rust/.gitignore`, `rust/Cargo.toml`, `rust/.env.example`
- `rust/crates/moa-core/` (`Cargo.toml`, `src/lib.rs`, `src/config.rs`, `src/security.rs`, `src/error.rs`)
- `rust/crates/moa-db/` (`Cargo.toml`, `src/lib.rs`, `src/models.rs`)
- `rust/crates/moa-web/` (`Cargo.toml`, `src/lib.rs`, `src/html.rs`, `src/pages.rs`)
- `rust/crates/moa-server/` (`Cargo.toml`, `src/main.rs`, `src/router.rs`, `src/middleware.rs`)
- `rust/assets/moa-modern.css`, `rust/assets/moa-modern.js`
- `deploy/systemd/moa-rust.service`, `deploy/wsl-rust-setup.sh`
- `docs/rust-moa-architecture.md`, `docs/work-items/rust-moa-m0.md`

범위 밖 후속 작업: M1(세션·Argon2id 로그인·TOTP·Passkey·RBAC·감사 로그), M2(자료실), M3(업무·문서·이야기), M4(회의 그림판 Rust WS), M5(메신저·MCP·웹 푸시·관리자).

## 검사

실행한 검사:
- `python scripts/work_status.py` — 종료 0, `운영 앱 파일 차이: 0` 확인
- 정적 무결성/보안 스캔(Python):
  - `rust/` 내 `changkwon.mso.so` 0건, `unsafe` 블록 0건, `innerHTML` 0건 확인
  - `deploy/wsl-rust-setup.sh`, `deploy/systemd/moa-rust.service` LF 줄바꿈(CRLF 0건) 확인
- WSL2 Ubuntu 환경 구축 및 실측 (`Ubuntu-24.04` / `Ubuntu 24.04.5 LTS`, `systemd` running):
  - `rustc 1.100.1`, `cargo 1.100.1`, `psql (PostgreSQL) 16.15`, `gpg (GnuPG) 2.4.4`, `cloudflared 2026.11.2` 설치 및 `bash /srv/moa/deploy/wsl-rust-setup.sh --check` 통과
  - `cargo test --manifest-path /srv/moa/rust/Cargo.toml` — 종료 0, **10 passed / 0 failed** (`moa-core` 7건, `moa-web` 3건)
  - `cargo build --release -p moa-server` → `/usr/local/bin/moa-server` 설치, `moa-rust.service` `active`, `http://127.0.0.1:8080/tbox/api/health` → `200 {"status":"ok","db":"ok",...}` 확인
- Cloudflare Tunnel (`moa-qaredi`, `cloudflared.service` `active`) 및 실제 `https://moa.qaredi.com` HTTPS 검증 (`curl`):
  - `GET https://moa.qaredi.com/` → `HTTP/2 200`, strict CSP(`script-src 'self'; style-src 'self'`), `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, `Cross-Origin-Opener-Policy: same-origin`, `Cache-Control: no-store`
  - `GET https://moa.qaredi.com/tbox/login` → `HTTP/2 200`
  - `GET https://moa.qaredi.com/tbox/api/health` → `HTTP/2 200`, `{"status":"ok","db":"ok",...}`
  - `GET https://moa.qaredi.com/tbox/assets/moa-modern.css` → `HTTP/2 200`
  - `GET https://moa.qaredi.com/tbox/assets/moa-modern.js` → `HTTP/2 200`
  - *(참고: 기본 `Python-urllib` User-Agent 요청은 Cloudflare Edge 봇 방어에서 403 반환)*

미검증 항목:
- `F:` 드라이브 재연결 후 GPG 백업(`2026-10-26` 또는 `2026-11-06`) 복호화 및 리허설 DB(`tbox_re_restore`) / `tbox_re` 복원
- M1~M5 애플리케이션 기능(실제 로그인, 자료실, 업무/문서/이야기, 회의 그림판, MCP)
- GitHub 원격 `origin/cloud/rust-moa` push (이 PC 자격증명 계정 `changkwonlee-star` → `Leechangkwon` 권한 전환 필요)

## 서버 적용

- DB 변경: WSL2 로컬 `PostgreSQL 16.15`에 초기 빈 `tbox_re` DB 및 `tbox_app` 역할 생성 완료 (추후 `F:` 드라이브 백업 복원 시 리허설 DB 검증 후 교체 예정).
- 패키지/설정/cron/서비스: WSL2 `Ubuntu-24.04` 내 `build-essential`, `pkg-config`, `libssl-dev`, `postgresql`, `postgresql-client`, `gnupg`, `curl`, `ca-certificates`, `git`, `rsync`, `rustup`(`1.100.1`), `cloudflared`(`2026.11.2`) 설치 완료. `moa-rust.service` 및 `cloudflared.service` 상시 기동(`active`).
- 기존 데이터 보존과 충돌 판정: 기존 PHP 코드·배포 기록·운영 파일 변경 0. `F:` 드라이브 GPG 백업은 읽기 전용 체크섬 확인 및 별도 리허설 DB(`tbox_re_restore`)에서 먼저 복원 테스트 후 적용해야 함.
- 모의 적용과 실제 HTTPS 확인: 로컬 HTTP 스모크 6/6 및 실제 `https://moa.qaredi.com` HTTPS 검증 통과.
- 실패 시 대응: `rust/` 및 신규 배포/문서 파일만 추가되었으므로 기존 PHP 코드·저장소 이력에 영향이 없음. 롤백이 필요하면 `systemctl disable --now cloudflared moa-rust` 실행 및 브랜치 `cloud/rust-moa` 폐기.

## 배포 결과 (로컬 호스트 검증)

- 2026-12-01 KST: WSL2 `Ubuntu-24.04`에서 `moa-rust.service` + `cloudflared.service` 기동 및 `https://moa.qaredi.com` M0 실접속 확인 완료 (`deploy/production-state.json`은 기존 지침에 따라 미수정).

# 작업명: Rust 기반 MOA (`moa-rs`) Milestone 0 구축

- 상태: 개발 중 (M0 WSL2 로컬 빌드·단위 테스트·HTTP 스모크 통과, 백업 DB 복원·실제 HTTPS 대기)
- 작업 브랜치: `cloud/rust-moa`
- 기준 main 커밋: `64cc21c3c1d1984ede3fa8df61169210233fc28a`
- 후보 커밋: 로컬 검증 커밋 진행 중
- 담당 환경: 클라우드 / 로컬 Windows + WSL2 (`Ubuntu-24.04`)

## 목적과 범위

Qaredi 교육 서버 종료 후 `qaredi.com` 도메인(Cloudflare) 및 현재 PC의 WSL2 Ubuntu 환경에서 Rust 기반으로 MOA를 재구축하기 위한 **Milestone 0(M0)** 기반을 생성하고 실제 WSL2 환경에서 빌드·단위 테스트·HTTP 스모크를 검증한다. 기존 PHP 런타임(`src/`, `public/`, `VERSION`, `CHANGELOG.*`, `deploy/production-state.json`)은 수정하지 않고 `rust/` 아래에 독립 Cargo Workspace로 분리한다.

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
  - `/root/.cargo/bin/cargo test --manifest-path /srv/moa/rust/Cargo.toml` — 종료 0, **10 passed / 0 failed** (`moa-core` 7건, `moa-web` 3건)
  - `moa-server` 로컬 HTTP 스모크 (임시 설정 `/tmp/moa-m0-smoke.env`, `127.0.0.1:18080`, 실행 후 임시 파일 삭제) — **6/6 통과**:
    1. `GET /` → `200`, strict CSP(`script-src 'self'`), `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`, `Cache-Control: no-store`, `https://qaredi.com` 확인
    2. `GET /tbox/login` → `200`, `autocomplete="username"` / `current-password` SSR 폼 확인
    3. `GET /tbox/api/time` → `200` JSON (`unix`, `step: 30`)
    4. `GET /tbox/api/health` → `503` 고정 분류 JSON `{"status":"fail","db":"connect_failed"}` (더미 비밀번호·내부 정보 미노출 확인)
    5. `GET /tbox/assets/moa-modern.css` → `200` (`@layer reset`)
    6. `GET /api/nonexistent` → `404` JSON `{"error":"찾을 수 없습니다"}`

미검증 항목:
- `F:` 드라이브 재연결 후 GPG 백업(`2026-10-26` 또는 `2026-11-06`) 복호화 및 리허설 DB(`tbox_re_restore`) / `tbox_re` 복원
- `cloudflared tunnel login` 및 `https://qaredi.com` 실제 HTTPS 브라우저 접속·원격 검증
- GitHub 원격 `origin/cloud/rust-moa` push (이 PC 자격증명 계정 `changkwonlee-star` → `Leechangkwon` 권한 전환 필요)

## 서버 적용

- DB 변경: 없음 (기존 `db/schema.sql` 및 `tbox_re` 스키마 모델 정의만 M0에 반영, 마이그레이션 실행 없음)
- 패키지/설정/cron/서비스: WSL2 `Ubuntu-24.04` 내 `build-essential`, `pkg-config`, `libssl-dev`, `postgresql`, `postgresql-client`, `gnupg`, `curl`, `ca-certificates`, `git`, `rsync`, `rustup`(`1.100.1`), `cloudflared`(`2026.11.2`) 설치 완료. `deploy/systemd/moa-rust.service` 및 `deploy/wsl-rust-setup.sh` 추가.
- 기존 데이터 보존과 충돌 판정: 기존 PHP 코드·배포 기록·운영 파일 변경 0. `F:` 드라이브 GPG 백업은 읽기 전용 체크섬 확인 및 별도 리허설 DB(`tbox_re_restore`)에서 먼저 복원 테스트 후 적용해야 함.
- 모의 적용과 실제 HTTPS 확인: 로컬 HTTP 스모크 6/6 통과; 실제 HTTPS(`https://qaredi.com`) 및 `tbox_re` DB 실연결은 미실행.
- 실패 시 대응: `rust/` 및 신규 배포/문서 파일만 추가되었으므로 기존 PHP 코드·DB에 영향이 없음. 롤백이 필요하면 브랜치 `cloud/rust-moa`를 폐기하면 됨.

## 배포 결과 (서버에서만 작성)

미배포 — GPG 백업 복원 검증, `cloudflared tunnel` 연결 및 `https://qaredi.com` 실제 HTTPS 검증 후 별도 기록한다.

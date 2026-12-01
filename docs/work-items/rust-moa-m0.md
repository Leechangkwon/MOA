# Rust 기반 MOA (`moa-rs`) Milestone 0 구축

- 상태: 개발 중 (로컬 컴파일·WSL2 검증 대기)
- 작업 브랜치: `cloud/rust-moa`
- 기준 main 커밋: `64cc21c3c1d1984ede3fa8df61169210233fc28a`
- 후보 커밋: 로컬 커밋 후 기록 (또는 미커밋 시 작업본 상태)
- 담당 환경: 클라우드 / 로컬 Windows(WSL2 미설치 상태)

## 목적과 범위

Qaredi 교육 서버 종료 후 `qaredi.com` 도메인(Cloudflare) 및 현재 PC의 WSL2 Ubuntu 환경에서 Rust 기반으로 MOA를 재구축하기 위한 **Milestone 0(M0)** 기반을 생성한다. 기존 PHP 런타임(`src/`, `public/`, `VERSION`, `CHANGELOG.*`, `deploy/production-state.json`)은 수정하지 않고 `rust/` 아래에 독립 Cargo Workspace로 분리한다.

생성 파일:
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
  - `.env`·비밀키·DB 덤프 미포함 및 기존 PHP 파일 변경 0건 확인

미검증 항목 (현재 Windows PC에 `rustc`/`cargo` 및 WSL2 Ubuntu 미설치):
- `cargo check`, `cargo test` (단위 테스트 및 의존성 해결·컴파일)
- WSL2 Ubuntu에서 PostgreSQL 14/16 기동 및 F: 드라이브 GPG 백업 복호화·복원(`tbox_re_restore` 리허설)
- `moa-server` 실제 실행 및 Cloudflare Tunnel을 통한 `https://qaredi.com` 실접속·헤더·쿠키·브라우저 검증

## 서버 적용

- DB 변경: 없음 (기존 `db/schema.sql` 및 `tbox_re` 스키마 모델 정의만 M0에 반영, 마이그레이션 실행 없음)
- 패키지/설정/cron/서비스: WSL2 Ubuntu 측에서 `build-essential`, `pkg-config`, `libssl-dev`, `postgresql`, `gnupg`, `rustup`, `cloudflared` 설치 필요. `deploy/systemd/moa-rust.service` 및 `deploy/wsl-rust-setup.sh` 추가.
- 기존 데이터 보존과 충돌 판정: 기존 PHP 코드·배포 기록·운영 파일 변경 0. F: 드라이브 GPG 백업은 읽기 전용 체크섬 확인 및 별도 리허설 DB(`tbox_re_restore`)에서 먼저 복원 테스트 후 적용해야 함.
- 모의 적용과 실제 HTTPS 확인: 미실행 (WSL2 및 Rust 툴체인 설치 후 수행)
- 실패 시 대응: `rust/` 및 신규 배포/문서 파일만 추가되었으므로 기존 PHP 코드·DB에 영향이 없음. 롤백이 필요하면 브랜치 `cloud/rust-moa`를 폐기하면 됨.

## 배포 결과 (서버에서만 작성)

미배포 — WSL2 Ubuntu 구축, GPG 백업 복원 검증, `cargo test` 통과 및 `https://qaredi.com` 실제 HTTPS 검증 후 별도 기록한다.

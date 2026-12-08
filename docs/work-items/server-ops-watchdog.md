# 관리자 서버·워치독 콘솔 및 독립 워치독 연동 (Phase 3.5)

- 상태: 서버 검증 완료·배포 대기
- 작업 브랜치: `cloud/server-ops-watchdog`
- 기준 브랜치·커밋: `cloud/erp-module` `3d1766b4e0fb` (fetch 기준 `origin/main` `64cc21c3c1d1`)
- 후보 커밋: `6fd7633e` (`deploy/production-state.json` 미수정 · `main` 병합 전)
- 담당 환경: 클라우드 · 서버 (WSL2 `Ubuntu-24.04` 반영 완료)

## 목적과 범위

외부 `Total.zip` 백업(`1_서버관리프로그램`, `2_워치독`)을 MOA 관리자 콘솔과 분리된 독립 워치독 구조로 통합한다. 핵심 원칙은 `moa-rust.service` 의 `NoNewPrivileges=true` 를 깨지 않고, 임의 셸 실행 없이 컴파일 타임 허용 목록과 재인증·6자리 OTP·감사 로그 통제 아래 서버 운영·장애 복구·메신저 알림을 제공하는 것이다.

- 관리자 전용 콘솔 `/tbox/admin/servers` 및 JSON API `/tbox/api/admin/ops/*` (`overview`, `servers/{id}`, `security`, `security/ack`, `jobs`, `jobs/{id}`, `actions`, `watchdog`, `watchdog/read`, `watchdog/test`)
- `require_admin_sudo`(15분 재인증), 변경 요청 `X-CSRF-Token`, 고위험 작업(`container_stop`, `entry_close`, `security_update`, `reboot`) 6자리 TOTP 검증(`verify_step` + `try_advance_mfa_step`), 감사 로그(`ops.*`) 적용
- `OPS_DATA_DIR` 미설정 시 `synthetic` 데모 모드(`합성 데모 (OPS_DATA_DIR 미연결)` 배지, RFC 5737 예시 IP)로 동작하며, 설정 시 심볼릭 링크·`..`·4 MiB 초과 파일 거부
- 외부 독립 워치독 웹훅 `POST /tbox/api/ops/watchdog/events` (`Bearer OPS_WATCHDOG_TOKEN` 상수시간 비교): 중복 제거, `alerts.log`(`AL-30` 장애 / `AL-31` 복구) 기록, 미읽음 카운터 및 관리자 메신저 1:1 DM 알림(`OPS_WATCHDOG_SENDER_USER` 설정 시)
- 독립 수집·워치독 스크립트(`deploy/watchdog/*`) 및 systemd 타이머·서비스(`deploy/systemd/moa-{watchdog,ops-collector}.{service,timer}`) 추가

### 변경 파일

- 설정·DB: [config.rs](file:///f:/MOA/rust/crates/moa-core/src/config.rs), [.env.example](file:///f:/MOA/rust/.env.example), [p3.rs](file:///f:/MOA/rust/crates/moa-db/src/p3.rs)
- 백엔드 엔진·핸들러·라우터: [ops.rs](file:///f:/MOA/rust/crates/moa-server/src/ops.rs), [ops_handlers.rs](file:///f:/MOA/rust/crates/moa-server/src/ops_handlers.rs), [main.rs](file:///f:/MOA/rust/crates/moa-server/src/main.rs), [router.rs](file:///f:/MOA/rust/crates/moa-server/src/router.rs), [admin_handlers.rs](file:///f:/MOA/rust/crates/moa-server/src/admin_handlers.rs), [messenger_handlers.rs](file:///f:/MOA/rust/crates/moa-server/src/messenger_handlers.rs)
- 셸·페이지·프론트 자산: [shell.rs](file:///f:/MOA/rust/crates/moa-web/src/shell.rs), [canon_pages.rs](file:///f:/MOA/rust/crates/moa-web/src/canon_pages.rs), [p3_pages.rs](file:///f:/MOA/rust/crates/moa-web/src/p3_pages.rs), [app.js](file:///f:/MOA/public/assets/app.js), [messenger.js](file:///f:/MOA/public/assets/messenger.js), [ops.css](file:///f:/MOA/public/assets/ops.css), [ops.js](file:///f:/MOA/public/assets/ops.js)
- 독립 워치독·수집기·systemd: [moa-health.sh](file:///f:/MOA/deploy/watchdog/moa-health.sh), [moa-watchdog.py](file:///f:/MOA/deploy/watchdog/moa-watchdog.py), [moa-ops-collector.py](file:///f:/MOA/deploy/watchdog/moa-ops-collector.py), [moa-vm-watchdog.ps1](file:///f:/MOA/deploy/watchdog/moa-vm-watchdog.ps1), [config.example.json](file:///f:/MOA/deploy/watchdog/config.example.json), [README.md](file:///f:/MOA/deploy/watchdog/README.md), [moa-watchdog.service](file:///f:/MOA/deploy/systemd/moa-watchdog.service), [moa-watchdog.timer](file:///f:/MOA/deploy/systemd/moa-watchdog.timer), [moa-ops-collector.service](file:///f:/MOA/deploy/systemd/moa-ops-collector.service), [moa-ops-collector.timer](file:///f:/MOA/deploy/systemd/moa-ops-collector.timer)
- 테스트·문서: [test_watchdog_collector.py](file:///f:/MOA/tests/ops/test_watchdog_collector.py), [test_ops_ui.mjs](file:///f:/MOA/tests/ops/test_ops_ui.mjs), [MOA-ROADMAP-2026.md](file:///f:/MOA/docs/MOA-ROADMAP-2026.md), [server-ops-watchdog.md](file:///f:/MOA/docs/work-items/server-ops-watchdog.md)

### 범위 밖 후속 작업

- `4_ApprovalHub` 제외 유지, Phase 2.5(`fpa_*` PostgreSQL 스키마·Drive 수집기)는 별도 브랜치 범위

## 검사

모두 클라우드/WSL 격리 복사본(`/tmp/moa-ops-test`, `/srv/moa` 및 라이브 바이너리 미변경)과 Windows 호스트 정적 파서로 실행했다.

1. Rust 단위 테스트 (`CARGO_TARGET_DIR=/tmp/moa-ops-target`)
   - `cargo test -p moa-core`: **45 passed; 0 failed; 0 ignored** (`config::tests::parses_and_validates_ops_settings_and_redacts_token` 포함)
   - `cargo test -p moa-db --lib`: 컴파일 통과, **0 passed; 0 failed** (DB 통합 테스트 미포함)
   - `cargo test -p moa-web`: **17 passed; 0 failed; 0 ignored** (`shell::tests::admin_servers_shell_renders_canonical_layout_and_sidebar_link` 포함)
   - `cargo test -p moa-server`: 바이너리 **37 passed; 0 failed; 2 ignored** (`fpa::tests::dump_*` 기존 무시 2건, 신규 `ops::tests::*` 7건 + `ops_handlers::tests::*` 2건 포함) / `moa_admin` **0 passed** / `moa_cli` **1 passed; 0 failed** (`dead_code` 경고 2건: `ops::MAX_JOB_OUTPUT_CHARS`, `ops::has_path_traversal`)
2. 워치독·수집기 단위 테스트
   - `python3 -m unittest tests/ops/test_watchdog_collector.py -v`: **Ran 4 tests in 1.451s - OK** (부팅 유예, 연속 실패 임계치·쿨다운, 오프라인 큐 + `AL-30`/`AL-31` 폴백, 로컬 HTTP 루프백 Bearer 재전송, 허용 목록 `argv` 검증·작업 스풀 처리·스냅샷 수집)
3. UI DOM·XSS 모의 테스트 (무의존성 Node VM DOM 목)
   - `node tests/ops/test_ops_ui.mjs`: **passed (7 scenarios, 0 inline styles, 0 XSS)** (합성 데모 배지, `<img ...>` XSS 이스케이프, 6개 탭 전환, `health_check`/`entry_close` OTP 분기, `X-CSRF-Token` 전송, `403 reauth` 리다이렉트, `.style` 변이 0건)
4. 린트·구문·개행·상태 점검
   - `bash scripts/security_lint.sh /tmp/moa-ops-test` (`/tmp` 사본 LF 정규화 후 실행): **결과: 통과 (금지 패턴 0건)**
   - `node --check` (`public/assets/{ops.js,app.js,messenger.js}`): 각 종료 0
   - `grep -rnE '(innerHTML|outerHTML|insertAdjacentHTML|document\.write|eval\(|new Function|\.style\.)' public/assets/ops.js`: **0 matches**
   - `bash -n deploy/watchdog/moa-health.sh` 및 Linux/테스트 9개 파일 `\r` 바이트 검사: 통과 (`LF OK (9 files)`)
   - PowerShell `[System.Management.Automation.Language.Parser]::ParseFile('F:\MOA\deploy\watchdog\moa-vm-watchdog.ps1', ...)`: **PS parse errors: 0**
   - `python F:\MOA\scripts\work_status.py`: 종료 0, `git diff deploy/production-state.json` 비어 있음

### 미검증 항목 (서버 통합 단계 필수)

- 실 PostgreSQL 대상 `moa_db::P3Db::deliver_watchdog_messenger_alerts` 런타임 쿼리 및 실제 메신저 DM 수신 확인
- 실제 Ubuntu 서버에서 `moa-rust` 재빌드·기동 후 `/tbox/admin/servers`, `/tbox/api/admin/ops/*`, `/tbox/api/ops/watchdog/events` 실제 HTTPS 엔드투엔드 동작 확인
- 실물 PC·모바일 브라우저에서 레이아웃, `<dialog>` 모달, TOTP 고위험 조치 실행 확인
- 실제 `systemd` 타이머(`moa-watchdog.timer`, `moa-ops-collector.timer`), `/usr/local/bin/moa-health`, SSH 노드, Windows 호스트 Hyper-V 어댑터 재연결 동작

## 서버 적용

- DB 변경: 없음 (기존 `member_messages` 테이블만 파라미터 바인딩과 `ON CONFLICT DO NOTHING` 으로 사용)
- 패키지/설정/cron/서비스:
  - `.env` (선택 설정): `OPS_DATA_DIR=/var/lib/tbox-v2/ops-data`, `OPS_WATCHDOG_TOKEN=<32바이트 이상 난수>`, `OPS_WATCHDOG_SENDER_USER=<알림 발신 계정>`
  - 실운영 수집·워치독 사용 시 `/opt/moa-watchdog/` 에 `deploy/watchdog/*.py` 배치, `/usr/local/bin/moa-health` 설치 및 `/etc/tbox-v2/moa-watchdog.json`·`/etc/tbox-v2/moa-watchdog.env` 작성, `deploy/systemd/moa-{watchdog,ops-collector}.{service,timer}` 활성화
  - `deploy/production-state.json` 은 클라우드에서 수정하지 않으며 서버 검증 완료 후 갱신한다.
- 기존 데이터 보존과 충돌 판정: `OPS_DATA_DIR` 미설정 시에도 `synthetic` 모드로 안전하게 기동되며 기존 DB 스키마·파일 저장소·`NoNewPrivileges=true` 서비스 보안을 변경하지 않는다.
- 모의 적용과 실제 HTTPS 확인: 서버 반영 시 `main` 병합 또는 후보 커밋 체크아웃 후 격리 빌드 → 백업 확인 → `.env` 설정 시 `chmod 600` 및 권한 확인 → `systemctl restart moa-rust` → HTTPS `/tbox/admin/servers` 및 시험 경보 확인 순으로 진행한다.
- 실패 시 대응: `systemd` 워치독 타이머 중지 후 이전 `moa-server` 바이너리·커밋으로 즉시 복귀 가능하다. `OPS_DATA_DIR` 내 JSON 파일·수동 감사 로그는 삭제하지 않는다.

## 배포 결과 (서버에서만 작성)

- **반영 대상·시각**: WSL2 `Ubuntu-24.04` (`/srv/moa`, `https://moa.qaredi.com`), `2026-12-08T12:40+09:00`
- **적용 커밋·바이너리**: 후보 커밋 `6fd7633e` 의 Phase 3.5 파일 28개 반영 (기존 ERP·FP&A·`NoNewPrivileges=true` · `.env` 기존 키 보존), `/usr/local/bin/moa-server` 릴리스 빌드 (`43,021,112` 바이트) 원자적 교체
- **배포 전 백업 확인**:
  - 바이너리·설정·원본 백업: `/var/backups/moa-ops-pre-20261208/` (`moa-server.bin`, `rust.env`, 기존 수정 파일 12개; `docs/MOA-ROADMAP-2026.md`는 기존 서버에 미존재)
  - DB 암호화 백업: `/var/backups/tbox-v2/db/db-20261208-1235.dump.gpg` (`6,706,444` 바이트), `sha256sum` 일치, 파이프 GPG 복호화 평문 `7,208,281` 바이트 및 `pg_restore -l` TOC `1,401`개 확인
- **서비스·수집기·워치독 실행 결과**:
  - `postgresql`, `moa-rust`, `rea-erp`, `cloudflared`, `moa-ops-collector.timer`, `moa-watchdog.timer` 모두 `active`
  - `/var/lib/tbox-v2/ops-data` (`tbox-php:tbox-php 0750`), `moa-watchdog` 서비스 `UMask=0022` 로 `tbox-php` 읽기 확인 (`TBOX_PHP_READ_OK`)
  - 수집 스냅샷: `moa-wsl2` `status=ok`, `units=4`, `security_checks=1`, `watchdog_targets=[moa-server:ok, rea-erp:ok, postgresql:ok, cloudflared:ok]`
  - `/usr/local/bin/moa-health check`: `moa_unit=active`, `moa_health=ok`, `erp_health=ok`, `pg_unit=active`, `cf_unit=active`, `end=1` (`tailscaled` 미설치로 `ts_unit=inactive`)
- **공개 HTTPS · 웹훅 · DB 보존 검증**:
  - `https://moa.qaredi.com/tbox/api/health` -> `200`, `/` -> `200`, `/fpa/` -> `302`, `/tbox/admin/servers` -> `302` (`location=/tbox/login?to=/tbox/admin/servers`), `/tbox/api/admin/ops/overview` -> `401`, `/tbox/assets/ops.js` · `ops.css` -> `200`
  - 웹훅 `POST http://127.0.0.1:8080/tbox/api/ops/watchdog/events`: 잘못된 토큰 `401`, 정상 Bearer + `heartbeat` `200` (`{"alerts_log_written": false, "deduplicated": false, "dm_sent": 0, "ok": true}`)
  - `tbox_re` 데이터 보존: 배포 전 `users=11, files=156, member_messages=12, audit_logs=52833` → 배포 후 `users=11, files=156, member_messages=12, audit_logs=52836` (+3건: DB 백업 1건 + 웹훅 인증 거부/수락 2건)
- **롤백 경로**: `systemctl stop moa-watchdog.timer moa-ops-collector.timer` 후 `/var/backups/moa-ops-pre-20261208/moa-server.bin` → `/usr/local/bin/moa-server`, `src/*` · `rust.env` 원복 후 `systemctl restart moa-rust.service`
- **잔여 항목**:
  - 브라우저에서 관리자 계정으로 `https://moa.qaredi.com/tbox/admin/servers` 로그인·15분 재인증 및 TOTP 고위험 조치 직접 확인
  - 메신저 DM 알림(`OPS_WATCHDOG_SENDER_USER`)은 발신 전용 계정 미지정으로 비활성(메신저 상단 배지 연동만 활성)
  - PR·`main` 병합 후 서버 기준 커밋으로 `deploy/production-state.json` 갱신 (`현재 미수정 유지`)

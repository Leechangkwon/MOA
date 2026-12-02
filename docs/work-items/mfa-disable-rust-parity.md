# 2단계 인증 끄기 · QR 캔버스 · 강제 등록 게이트 Rust 계약 복구 (`mfa-disable-rust-parity`)

- 상태: 서버 검증 완료·배포 대기 (`moa-rust.service` WSL 로컬 운영 바이너리 반영 및 격리 E2E 완료 · 원격 GitHub push 및 사용자 실계정 동작 확인 대기)
- 작업 브랜치: `cloud/asana-work-ux`
- 기준 커밋: `a78a64c`
- 담당 환경: 클라우드 / WSL 로컬 서버

## 목적과 범위

사용자(`pkdkak1`, `Admin`)가 `https://moa.qaredi.com/tbox/settings`의 `#mfa-disable-dialog`에서 2단계 인증(OTP) 해제를 시도할 때 `"요청을 처리할 수 없습니다. 잠시 후 다시 시도하세요"` 오류가 발생하던 문제를 해결한다.

원인과 수정 사항:
1. **JSON 요청 필드 불일치 (`422 Unprocessable Entity`)**: `public/assets/app.js`가 `{ current_password, otp }`, `{ otp }`, `{ current, new }`를 전송하는 반면 Rust 핸들러는 `{ password, code }`, `{ code }`, `{ current_password, new_password }`만 받아 `422`를 반환하고 있었다. `serde(alias = ...)`로 양쪽 키를 모두 허용하도록 수정했다.
2. **관리자 OTP 기기 변경 차단 (`403`) 및 패스키 오삭제**: 기존 정책(관리자는 OTP 필수)을 유지하되, 인증 앱 기기 변경/재등록을 위해 `Admin`도 2단계 인증을 끈 뒤 즉시 강제 재등록 게이트를 거쳐 새 OTP를 등록할 수 있도록 `post_mfa_disable`의 `Admin` 403 차단을 제거하고, `disable_mfa`가 활성 패스키(`passkeys`)를 해지하지 않도록 수정했다(`mfa_setup_required = true`, `mfa_secret = NULL`, `mfa_last_step = NULL`). 또한 오류 응답을 `400 "잘못된 요청입니다"` + 실패 카운트/감사 로그로 통일했다.
3. **강제 게이트 리다이렉트 및 `real_role` 기준 판정**: `check_forced_gate`의 HTML 리다이렉트를 `#forced-gate`가 없는 `/tbox/settings`에서 `#forced-mfa-slot`이 있는 `/tbox/`로 변경하고, `router.rs::settings_page`에도 `check_forced_gate`를 연결했다. `me_json`, `check_forced_gate`, `files_page`는 `acting` 중에도 `&sess.real_role`을 기준으로 강제 단계를 계산하도록 맞췄다.
4. **QR 캔버스 DOM·응답 스키마 정합화**: `canon_pages.rs::render_mfa_enroll_fragment()`에서 뒤집혀 있던 `#mfa-off` / `#mfa-setup` 중첩을 바로잡고 `<img id="mfa-qr">`를 `<canvas id="mfa-qr" class="mfa-qr" ...>`로 교체했으며, `post_mfa_enroll`이 `drawMfaQr()` 계약에 맞는 `{ secret, otpauth, digits, period, qr: { size, rows } }`를 반환하도록 `totp::qr_matrix`를 추가했다.
5. **비밀번호 변경 시 프로그램 토큰 회수 정합화**: `update_password`가 `api_tokens`도 함께 회수하고 `tokens_revoked`, `passkeys_revoked`를 반환하도록 보강했다.

변경 파일:
- `rust/crates/moa-core/src/totp.rs`
- `rust/crates/moa-db/src/auth.rs`
- `rust/crates/moa-web/src/canon_pages.rs`
- `rust/crates/moa-server/src/auth_handlers.rs`
- `rust/crates/moa-server/src/middleware.rs`
- `rust/crates/moa-server/src/router.rs`
- `docs/work-items/mfa-disable-rust-parity.md`

## 검사

- Rust 단위·워크스페이스 테스트 (`RUSTFLAGS="-D warnings" cargo test --workspace`, WSL): 통과 — 종료 코드 0 (`moa-community` 48, `moa-core` 39, `moa-mcp` 9, `moa-server` 5, `moa_cli` 1, `moa-web` 12 = 총 114건 통과, 실패 0). 신규 단위 테스트 `qr_matrix_matches_canvas_contract`, `app_js_mfa_and_password_payloads_deserialize`, `settings_and_forced_gate_include_canvas_mfa_fragment` 포함.
- 릴리즈 빌드 (`cargo build --release --bins`, WSL): 통과 — 종료 코드 0.
- 정적 보안 린트 (`bash scripts/security_lint.sh`, WSL): 통과 — 금지 패턴 0건.
- 자산 버전 검사 (`/srv/moa/rust/target/release/moa_cli asset-version --check`, WSL): 통과 — JS 버전 `ad7640be7e1d`, ProseMirror `48553ed948f7`.
- 위키 구조·단계 검사 (`/srv/moa/rust/target/release/moa_cli wiki-check`, WSL): 통과 — 3권 71편, 구조 문제·빠진 글 0건.
- 저장소 정합성 검사 (`/srv/moa/rust/target/release/moa_cli consistency-check --strict`, WSL): 통과 — DB 행 179 / 저장소 131 / 검사 265건, 불일치 0건.
- 격리 브라우저 E2E (Windows Chrome headless Playwright → WSL `systemd-run` `127.0.0.1:18080` + 임시 DB `tbox_re_mfa_test`): 통과 — 종료 코드 0
  - `Scenario 1` (`qa_admin01`, Admin): 잘못된 OTP 입력 시 `400 "잘못된 요청입니다"` 및 모달 유지 확인 → 정상 비밀번호·TOTP로 해제 `200 OK`, 활성 패스키 유지(`false|true|1`), 관리자 필수 안내 표시 → `/community/` 및 `/tbox/settings` 접근 시 `/tbox/` `#forced-gate` `#forced-mfa`로 리다이렉트 → `#forced-mfa-slot #mfa-enroll` 클릭 시 `<canvas id="mfa-qr">` 렌더링(`width > 100`) → 새 TOTP 확인 후 `/community/`·`/tbox/settings` 잠금 해제.
  - `Scenario 2` (`qa_employee01`, Employee): `/tbox/settings`에서 QR 캔버스 등록·확인 → 동일 30초 창 재사용 `400` 거부 확인 → 해제 `200 OK` 후 강제 게이트 없이 `/community/`·`/tbox/settings` 정상 접근.
  - 테스트 종료 후 `finally`에서 `moa-mfa-e2e.service`, `tbox_re_mfa_test`, `/tmp/moa_mfa_e2e*` 전부 삭제.
- 운영 HTTPS 스모크: `curl`로 `https://moa.qaredi.com/tbox/login` (`200`), `/tbox/settings` (`302`) 확인.
- 미검증 항목: 사용자 실계정(`pkdkak1`)의 실제 기기/인증 앱 재등록 흐름 및 원격 GitHub `push`(로컬 git 자격증명 계정 차이 `403`으로 원격 반영 대기).

## 서버 적용

- DB 변경: 스키마/마이그레이션 변경 없음 (`users`, `passkeys`, `api_tokens` 기존 컬럼만 사용).
- 패키지/설정/cron/서비스: 추가 패키지·설정 변경 없음. `/usr/local/bin/{moa-server,moa_cli,moa_admin}` 릴리즈 바이너리 교체 후 `systemctl restart moa-rust.service` (`active`).
- 기존 데이터 보존과 충돌 판정: 운영 DB `tbox_re` 데이터 무변경 (`users=11`, `files=156`, `audit_logs=52476`, `passkeys=2`, `api_tokens=6`). 기존 `pkdkak1`의 활성 패스키 2건도 그대로 보존됨.
- 실패 시 대응: 기준 커밋 `a78a64c`로 체크아웃해 바이너리를 재빌드·교체하고 `systemctl restart moa-rust.service`로 즉시 복귀 가능하며, DB 스키마 변경이 없어 롤백 시 데이터 손실 없음.

## 배포 결과 (서버에서만 작성)

(클라우드 작업 및 WSL 로컬 바이너리 반영 기준 — 원격 `main` 통합 배포 완료 시 기록)

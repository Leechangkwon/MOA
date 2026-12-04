# 보안 균형형 로그인 세션 유지 · 다중 기기 동시 세션 정책

- 상태: 클라우드 검증 완료·서버 검증 대기 (`cloud/erp-module` 브랜치, `deploy/production-state.json` 미갱신)
- 작업 브랜치: `cloud/erp-module`
- 기준 main 커밋: `64cc21c3c1d1` (`origin/main`), 기준 HEAD 커밋: `6899bce5b8f6766ff475f84122b000825ea80ae2`
- 후보 커밋: 인계 후 커밋 해시 기록
- 담당 환경: Windows 저장소 + 로컬 WSL2 Ubuntu-24.04 `/srv/moa`

## 목적과 범위

기존 유휴 30분 / 절대 8시간 / 브라우저 종료 시 사라지는 세션 쿠키 / 단일 기기 1세션 강제(`DELETE FROM sessions WHERE user_id = $1`) 때문에 웹·PC 앱에서 로그인이 너무 자주 풀리는 문제를 보안을 유지하면서 해결한다.

- **적용 정책**:
  - **일반 계정(`Admin`, `Manager`, `Employee`, `origin = 'login'`)**: 유휴 타임아웃 **24시간(`SESSION_IDLE_MIN=1440`)**, 절대 최대 수명 **7일(`SESSION_MAX_HOURS=168`)**.
  - **역할·출발점 차등 보안 유지**:
    - `Guest`: 유휴 최대 **30분**(`GUEST_SESSION_IDLE_MIN = 30`), 절대 최대 **8시간**(`GUEST_SESSION_MAX_HOURS = 8`), `remember=true`여도 `Max-Age` 미부여(세션 쿠키 전용).
    - `origin = 'token'`(`F-75` 세션 열기 링크): 유휴 **10분**(`TOKEN_SESSION_IDLE_MIN = 10`), 절대 **8시간**(`TOKEN_SESSION_MAX_HOURS = 8`), 세션 쿠키 전용.
    - 민감 동작 재인증(`REAUTH_MINUTES = 15`), 매 요청 DB `is_active`/`expires_at` 검증, 비밀번호 변경·계정 비활성화·역할/팀 변경·MFA 초기화 시 전체 세션 즉시 삭제(`delete_user_sessions`)는 그대로 유지.
  - **로그인 상태 유지 체크박스(`#login-remember`, 기본 체크)**:
    - 체크(`remember: true`, 일반 계정): `Set-Cookie`에 `Max-Age={max_hours * 3600}`(7일=`604800`) 포함.
    - 해제(`remember: false`, 또는 `Guest`·`token`): `Max-Age` 생략(브라우저/앱 종료 시 삭제되는 세션 쿠키).
  - **다중 기기 동시 로그인 상한(`MAX_SESSIONS_PER_USER = 5`)**:
    - 새 로그인 시 만료 세션을 정리하고 해당 계정의 최근 4개 세션만 남긴 뒤 새 세션을 추가하여 최대 5개(웹·PC 앱·모바일 등)까지 서로 튕기지 않고 동시 유지한다.
- **변경 파일**:
  - `rust/crates/moa-core/src/security.rs`
  - `rust/crates/moa-core/src/config.rs`
  - `rust/.env.example`
  - `rust/crates/moa-db/src/auth.rs`
  - `rust/crates/moa-server/src/middleware.rs`
  - `rust/crates/moa-server/src/auth_handlers.rs`
  - `rust/crates/moa-server/src/passkey_handlers.rs`
  - `rust/crates/moa-server/src/member_handlers.rs`
  - `rust/crates/moa-server/src/token_handlers.rs`
  - `rust/crates/moa-web/src/canon_pages.rs`
  - `rust/crates/moa-web/src/pages.rs`
  - `public/assets/app.js`
  - `public/assets/passkey.js`
  - `docs/work-items/session-lifetime-policy.md`
- **범위 밖 후속 작업**:
  - Windows PC 앱(`clients/windows/`)의 쿠키 저장소 자체 변경은 포함하지 않는다(`Max-Age` 영속 쿠키 발급으로 웹/WebView2 모두 재시작 후 유지).

## 검사

- **Rust 전체 단위/통합 테스트**: `RUSTFLAGS="-D warnings" cargo test --workspace` — 종료 `0` (`moa_community` 53, `moa_core` 42 — `uses_security_balanced_session_defaults_when_omitted` 및 `enforces_role_aware_session_limits_and_cookie_max_age` 포함, `moa_db` 0, `moa_mcp` 9, `moa_server` 6 — `append_session_cookies_respects_remember_max_age_and_https` 포함, `moa_cli` 1, `moa_web` 12 — `login_form_follows_moa_split_and_autofill_rules` 포함, 경고 0)
- **릴리스 빌드**: `cargo build --release --bins` — 종료 `0` (`moa-server`, `moa_admin`, `moa_cli`)
- **보안·정적 린트**: `bash scripts/security_lint.sh` — 종료 `0` (`금지 패턴 0건`)
- **자산 버전·위키 검사**:
  - `/srv/moa/rust/target/release/moa_cli asset-version --root /srv/moa --check` — 종료 `0` (`부품 버전 735b1e51e9fc`)
  - `/srv/moa/rust/target/release/moa_cli wiki-check --root /srv/moa` — 종료 `0` (`통과 · 글 71편`)
- **격리 임시 DB E2E 검증(`tbox_session_e2e_433439`, `127.0.0.1:18089`, `SESSION_IDLE_MIN`/`SESSION_MAX_HOURS` 미지정 기본값 검증)**:
  - `Test A`: `GET /tbox/login` HTML 내 `id="login-remember" name="remember" type="checkbox" checked` 확인
  - `Test B`: 일반 직원 `remember=true` 로그인 → `Max-Age=604800`, `sessions.expires_at=168.00h` 확인
  - `Test C`: 동일 계정 `remember=false` 2번째 로그인 → `Max-Age` 미포함 확인 + 세션 1·2 모두 `GET /tbox/api/me` HTTP `200` 유지 확인
  - `Test D`: 6회 연속 로그인 시 최근 5개 세션(`200`)만 유지되고 1번째 세션(`401`)은 축출됨을 DB 카운트(`5`)와 API 응답으로 확인
  - `Test E`: 일반 직원 `last_seen_at` 2시간 경과 후 `200` 유지, 1445분(24시간 초과) 경과 후 `401` 만료 확인
  - `Test F`: `Guest` 계정은 `remember=true` 요청에도 `Max-Age` 미부여(세션 쿠키), `expires_at=8.00h` 상한, `last_seen_at` 31분 경과 후 `401` 만료 확인
- **WSL 로컬 서비스(`127.0.0.1:8080`) 스모크 & 정합성**:
  - `systemctl is-active moa-rust.service` → `active`
  - `GET http://127.0.0.1:8080/tbox/api/health` → `200` (`{"status":"ok","db":"ok"}`)
  - `GET http://127.0.0.1:8080/tbox/login` → `id="login-remember" name="remember" type="checkbox" checked` 확인
  - `/usr/local/bin/moa_cli consistency-check --strict` → 종료 `0` (`불일치 0건`)
- **미검증 항목**:
  - 실물 모바일 브라우저, Windows PC 앱(WebView2), 외부 공인 HTTPS 도메인(`https://moa.qaredi.com`)에서 24시간/7일 경과에 따른 실제 장기 세션 유지 및 패스키 실기기 로그인(`remember: false` / `true`) 검증은 현 클라우드/WSL 환경 제약으로 미실시.

## 서버 적용

- **DB 변경**: 없음 (기존 `sessions` 스키마·권한 그대로 사용).
- **패키지/설정/cron/서비스**:
  - WSL `/srv/moa/rust/.env`에서 `SESSION_IDLE_MIN=1440`, `SESSION_MAX_HOURS=168` 반영(기존 파일 권한 `0640 root:tbox-php` 및 비밀값 유지).
  - `/usr/local/bin/{moa-server,moa_admin,moa_cli}` 갱신 후 `moa-rust.service` 재시작(`active`).
  - 운영 서버 반영 시에도 운영 `.env`에 `SESSION_IDLE_MIN=1440`, `SESSION_MAX_HOURS=168`이 명시돼 있다면 해당 값을 갱신해야 한다(환경변수 키가 없으면 코드 기본값 `1440`/`168` 적용).
- **기존 데이터 보존과 충돌 판정**: `tbox_re` 데이터 변경 없음(`users=11 | files=111 | passkeys=2 | api_tokens=6` 유지, `consistency-check --strict` 불일치 0건).
- **실패 시 대응**: 스키마 변경이 없으므로 장애 시 이전 바이너리·정적 자산과 `.env`(`SESSION_IDLE_MIN=30`, `SESSION_MAX_HOURS=8`)로 즉시 복귀 가능하다. 기존 발급된 세션 행을 삭제하지 않는다.

## 배포 결과 (서버에서만 작성)

- *(운영 `deploy/production-state.json`은 서버 최종 검증 및 통합 단계 규칙에 따라 수정하지 않음)*

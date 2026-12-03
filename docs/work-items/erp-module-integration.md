# ERP 모듈(`Rea_ERP`) 통합 · 단일 PostgreSQL(`erp` 스키마) · MOA SSO 연동

- 상태: 클라우드·로컬 통합 검증 완료 (`deploy/production-state.json` 미갱신 — 원격 서버 통합 인계 규칙 준수)
- 작업 브랜치: MOA `cloud/erp-module` / `Rea_ERP` `feat/moa-module-sso` (`/srv/rea-erp`)
- 기준 main 커밋: MOA `af01b84` (`cloud/asana-work-ux`에서 분기, `origin/main` `64cc21c` 기준 37커밋 선행) / `Rea_ERP` `b22fa0b`
- 후보 커밋: 인계 시 `git log -n 1`로 확인 (본문 자기 참조 커밋 방지)
- 담당 환경: 클라우드(Windows 작업트리) + 로컬 WSL2 런타임(`Ubuntu-24.04`)

## 목적과 범위

GitHub `Leechangkwon/Rea_ERP`를 `https://moa.qaredi.com`의 1급 모듈(`/erp/`)로 통합하고, 별도 SQLite/Supabase DB를 추가하지 않고 기존 PostgreSQL 16 `tbox_re` 데이터베이스 내부의 격리된 `erp` 스키마로 DB를 통일하며, MOA 로그인 세션 기반 HMAC-SHA256 루프백 SSO 및 통합 로그아웃을 구현했다.

### MOA 저장소 변경 파일 (`cloud/erp-module`)

- `db/migrations/2026-12-03_erp_schema.sql`: 추가 전용 `erp` 스키마 및 5개 테이블(`app_state`, `gateway_state`, `mailboxes`, `mail_messages`, `mail_keys`), 최소 권한 역할 `rea_erp_app`, `tbox_backup` 읽기 권한 부여
- `config/apps.json`: `erp` 앱 엔트리 추가 (`order: 3`, `/erp/`, 아이콘 `erp`; `spaces`/`story` 순서 재정렬)
- `rust/.env.example`, `rust/crates/moa-core/src/config.rs`: `ERP_UPSTREAM_URL`(루프백 전용 검증) 및 `ERP_SSO_SECRET`(>=32바이트, `Debug` 마스킹) 추가 및 단위 테스트
- `rust/crates/moa-server/src/erp_proxy.rs`, `main.rs`, `router.rs`: `/erp`, `/erp/`, `/erp/{*rest}` 루프백 리버스 프록시, 강제 절차/약관 동의 게이트, 쿠키 격리(`__Host-tbox_session` 미전달), 클라이언트 `X-Moa-*` 위조 헤더 제거, HMAC-SHA256 `X-Moa-Sso-Payload`/`X-Moa-Sso-Sig` 서명, `/tbox/login?to=erp` 지원 및 단위 테스트 4종
- `rust/crates/moa-server/src/middleware.rs`: MOA 로그아웃 시 `__Host-erp_session`(HTTPS) / `erp_session_local`(HTTP) 동시 만료
- `rust/crates/moa-web/src/shell.rs`, `p3_pages.rs`: 앱 전환기 `erp` SVG 아이콘 및 홈 서비스 카드/바로가기 추가
- `rust/crates/moa-server/src/product_spaces_handlers.rs`, `public/assets/home-dashboard.js`, `dashboard-canvas.js`, `app.js`: 홈 바로가기(`SHORTCUT_IDS` 상한 `8 -> 9`), 로그인 복귀 경로(`LOGIN_TO_PATHS['erp'] = '/erp/'`), `RETURN_RULES` 반영
- `deploy/systemd/rea-erp.service`: `rea-erp.service` 유닛 템플릿 (`User=tbox-php`, `REA_ENV_FILE=/etc/rea-erp/runtime.env`)
- `docs/work-items/erp-module-integration.md`: 본 작업 기록서

### `Rea_ERP` 저장소 변경 파일 (`/srv/rea-erp`, `feat/moa-module-sso`)

- `package.json`, `package-lock.json`: `pg` 패키지 추가 (`npm install pg`)
- `scripts/pg-d1.cjs`, `scripts/mail-pg-store.cjs`, `worker/supabase-db.cjs`: `? -> $1..$N` 변환기(`toPgParams`), `pgD1` 어댑터(`search_path=erp`), `createPgMailStore`, `REA_STORAGE=postgres` 허용
- `scripts/runtime-config.cjs`, `scripts/standalone-server.cjs`: `REA_PG_URL`, `REA_BASE_PATH`, `REA_MOA_SSO_SECRET`, `REA_MAIL_FILES_DIR` 지원, 비밀 키 노출 차단, 루프백·`±60초`·HMAC 서명 검증(`verifyMoaSso`), `MOA_SSO_USER` 주입
- `worker/app-service.cjs`, `worker/index.js`: `resolveMoaSso` JIT 사용자 프로비저닝·역할 매핑(`Admin->admin`, `Manager/Employee->manager`, `Guest->viewer`), `acting` 역할 미리보기 적용, `/erp` 서브패스·`data-base-path`/`data-sso` 속성·`/login` 리다이렉트·CSP(`frame-ancestors 'none'`)
- `dist/auth-core.js`, `auth-ui.js`, `api-ui.js`, `purchase-mail-ui.js`, `webmail-ui.js`, `self-ui.js`, `api-manual.js`, `api-manual.html`, `login.html`, `portal.html`, `styles.css`: 서브패스 URL 헬퍼(`AuthCore.url`), 상단 MOA 전환 바(`.moa-erp-bar`), MOA 통합 로그아웃 연동(`/tbox/api/me` + `/tbox/api/logout`)
- `tests/moa-sso-subpath.cjs`: `toPgParams`, `/erp` 서브패스·SSO JIT·`acting` 미리보기·위조/만료/우회 차단·역할 권한 및 라이브 PostgreSQL `erp` 스키마 프로브 테스트
- `evidence/release-validation.json`: `check-release.cjs` 해시 매니페스트 갱신

## 검사

- **MOA Rust 워크스페이스 (`cargo test --workspace`)**: 전체 6개 크레이트 통과 (`moa-community` 53, `moa-core` 40, `moa-mcp` 9, `moa-server` 9, `moa-cli` 1, `moa-web` 12 — 합계 124개 통과, 0 실패), `cargo build --release --bin moa-server` 성공
- **MOA 보안 린트 및 상태**: `bash scripts/security_lint.sh` 종료 코드 `0`, `python scripts/work_status.py` 종료 코드 `0` (`deploy/production-state.json` 미수정 확인)
- **`Rea_ERP` 빌드·릴리스 검증**: `npm run build` (`worker_bytes: 2481252`, `embedded_assets: 73`) 및 `node scripts/check-release.cjs` (`status: passed`, `checks: 4`) 통과
- **`Rea_ERP` 신규 통합/PG 테스트 (`node --test tests/moa-sso-subpath.cjs`, `REA_PG_URL` 포함)**: 3/3 통과 (SQLite SSO/서브패스 격리 테스트 + 실 DB `erp` 스키마 `pgD1.probe()`)
- **`Rea_ERP` 기존 `npm test` 그룹 점검 (66개 그룹)**: 64/66 통과 (인증·런타임·스토리지 마이그레이션·메일·API 매뉴얼 묶음 `117/117` 포함).
  - 미수정 기존 테스트 2개 그룹 실패 투명 기록: `tests/transaction-vat-ui.cjs`(16건, 무수정 `origin/main` `b22fa0b` 워크트리에서도 동일 재현 — `request`/`plan` 날짜/시드 조건 영향 추정) 및 `tests/self-settings-integration.cjs:64` 1건(`request` 저장 후 `vatCalculation` `undefined` vs `'transaction'`). 본 통합 변경 파일(`auth-*`, `worker/*`, PG 어댑터)과 무관한 기존 프론트엔드 전표/설정 UI 테스트로 격리 확인됨.
- **PostgreSQL 격리·보존 검증**: `tbox_re` 테이블 수 `public` 48 / `community` 89 / `erp` 5 확인; `rea_erp_app` 역할이 `erp.app_state` 접근 가능하고 `public.users` 및 `community.pages` 접근 거부됨 확인
- **실제 HTTPS E2E (`https://moa.qaredi.com`, 합성 계정 `synth_erp_verify` 생성·검증 후 삭제)**:
  - 비인증: `GET /tbox/api/health` -> `200`, `GET /erp` -> `302 /erp/`, `GET /erp/` -> `302 /tbox/login?to=erp`, `GET /erp/api/self/state` -> `401`, 위조 `X-Moa-Sso-*` 헤더 비인증 호출 -> `401`
  - 인증(`Admin`, MFA·약관 충족 합성 계정): `GET /` -> `200`(`/erp/` 링크 포함), `GET /erp/` -> `200`(`data-base-path="/erp"`, `data-sso="moa"`, `Set-Cookie: __Host-erp_session`), `/erp/styles.css`·`/erp/app.js`·`/erp/menus.json` -> `200`, `GET /erp/api/self/state` -> `200`(`me.loginId='synth_erp_verify'`, `me.roleId='admin'`), `erp.app_state` row(`main|1`) 영속 확인
  - 통합 로그아웃: `POST /tbox/api/logout` -> `200`(`__Host-erp_session` `Max-Age=0` 만료 헤더 확인) 후 `GET /erp/` -> `302 /tbox/login?to=erp`
  - 검증 종료 후 `synth_erp_verify` 및 `erp.app_state` 테스트 행 삭제 확인(`0|0`)
- **미검증 항목**: 실물 스마트폰/Windows 데스크톱 브라우저 수동 화면 클릭 점검, 실제 Gmail SMTP / Cloudflare Email Routing 실메일 발송(환경 변수 미구성)

## 서버 적용

- DB 변경: `db/migrations/2026-12-03_erp_schema.sql` 적용 완료 (`erp` 스키마 5개 테이블 추가 전용 생성; 기존 `public`/`community` 스키마 무변경)
- 패키지/설정/서비스:
  - WSL2(`Ubuntu-24.04`) Node.js `v24.23.0` + `/srv/rea-erp`(`pg` 설치), `/var/lib/rea-erp/mail-files`(`tbox-php:tbox-php`, `0700`), `/etc/rea-erp/runtime.env`(`tbox-php:tbox-php`, `0600`), `rea-erp.service`(`127.0.0.1:8781`, `active`)
  - `/srv/moa/rust/.env`에 `ERP_UPSTREAM_URL=http://127.0.0.1:8781` 및 `ERP_SSO_SECRET` 추가, `/srv/moa/config/apps.json`·`public/assets/{app,home-dashboard,dashboard-canvas}.js` 및 `/usr/local/bin/moa-server` 교체 후 `moa-rust.service` 재기동(`moa-rust`, `rea-erp`, `cloudflared`, `postgresql` 모두 `active`)
- 기존 데이터 보존과 충돌 판정: `erp` 스키마는 기존 `public`(48)·`community`(89) 테이블과 이름/외래키 충돌 없이 분리되며 테스트 종료 후 `erp.app_state`는 초기 상태(`0`행)로 복구됨
- 실패 시 대응(롤백):
  - 이전 바이너리·설정·정적 파일 백업 경로: `/usr/local/bin/moa-server.bak-pre-erp` 및 `/var/backups/moa-erp-pre/`
  - 롤백 순서: `systemctl stop rea-erp.service` → 백업된 `/usr/local/bin/moa-server.bak-pre-erp` 및 `/var/backups/moa-erp-pre/*` 복원 → `systemctl restart moa-rust.service` (`erp` 스키마 및 신규 데이터는 보존되며 `DROP SCHEMA`/`DROP DATABASE`는 실행하지 않음)

## 배포 결과 (서버에서만 작성)

원격 통합 규칙(`AGENTS.md`)에 따라 본 작업에서는 `deploy/production-state.json`을 갱신하지 않았다. 원격 서버 반영·최종 검증 후 담당 환경에서 `deploy/production-state.json`을 갱신한다.

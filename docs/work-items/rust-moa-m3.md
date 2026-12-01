# MOA Rust 재구축 Milestone 3 (관리자 Sudo 재인증 · 계정 관리 · 조직/권한 · `tbox_perm` 매트릭스 편집 · 6축 감사 로그 조회)

- 상태: 로컬 WSL2 검증 완료 · 운영 서버 반영 대기
- 작업 브랜치: `cloud/rust-moa`
- 기준 main 커밋: `64cc21c` (직전 UI/UX 기준 커밋: `55c468c`)
- 후보 커밋: 이 작업 완료 후 `cloud/rust-moa` 최신 커밋 참조
- 담당 환경: 로컬 Windows 호스트 + WSL2 `Ubuntu-24.04` (`/srv/moa`) + Cloudflare Tunnel (`https://moa.qaredi.com`)

## 목적과 범위

기존 PHP MOA의 관리자 계층 보안 구조와 UI/UX 규격(`docs/UI-UX-GUIDELINES.md` 0장 원본 1:1 대조 원칙 포함) 및 `tbox_re` DB 스키마·역할 분리(`tbox_app` / `tbox_perm`)를 유지한 채 **Milestone 3 관리자 영역 전체**를 Rust(`moa-rs`)로 재구축·테스트·배포·검증했다. 기존 PHP 런타임 파일(`src/`, `public/`, `VERSION`, `CHANGELOG.*`, `deploy/production-state.json`)은 수정하지 않았다.

### 구현 내용 및 변경/추가 파일

- 설정 · 코어 불변 규칙 (`rust/.env.example`, `rust/crates/moa-core/src/`)
  - `config.rs`: `DB_PERM_USER` / `DB_PERM_PASS` 쌍 검증(`tbox_perm` 전용 풀 옵션) 및 `Debug` 출력 마스킹.
  - `security.rs`: `TEMP_PASSWORD_HOURS = 72`, `REAUTH_MINUTES = 15`, 혼동 글자(`0 O 1 l I`) 제외 16자 임시 비밀번호 생성(`generate_temp_password`), `clean_display_name` (1~40자 및 Bidi/제어문자 차단), `validate_reason_text` (1~500자), `validate_team_name` (1~50자), `is_review_account` (`qa_`·`claude_`), `is_deleted_prefix` (`deleted-`), `classify_audit_origin` (`Origin::ofAuditRow` 규격).
  - `authz.rs`: `allows_team`, `requires_expiry`, `next_forced_step` (최초 로그인 강제 절차 `[3-1]`), `locked_permission_cell`, `validate_permission_matrix_changes` (권한 매트릭스 불변 규칙 `(a)`~`(f)` — 관리자 행 고정, 업로드 시 읽기 필수, 손님 관리자등급 고정, 4×4 비개인 도메인, 1칸 이상 변경, 읽기 등급 단조성).
- DB 계층 (`rust/crates/moa-db/src/`)
  - `lib.rs`: `tbox_perm` 전용 `perm_pool` 지연 초기화(`max_connections = 2`) 및 `is_unique_violation`.
  - `auth.rs`: PostgreSQL 시계 기반 `reauth_fresh` 계산(`reauth_at > now() - make_interval(mins => 15)`), `set_session_reauth`, `delete_other_user_sessions`, `mark_mfa_step`.
  - `admin.rs` *(신규)*: 계정 목록(비밀번호 해시/TOTP 비밀 미조회), 생성·수정·임시비번/MFA 초기화 트랜잭션(세션 즉시 회수), 조직 팀 목록·생성·수정·활성 구성원 0명 검사, `tbox_perm` 트랜잭션 내 `permissions` 갱신 + 감사 로그 선기록-후커밋, 전체 공유 링크 조회(`admin_shares`), `sqlx::QueryBuilder` 바인딩 기반 6축 감사 로그 조회 + 카페 익명게시판 가림(`anon_board`).
- 서버 게이트 · 핸들러 (`rust/crates/moa-server/src/`)
  - `middleware.rs`: `[3-1]` 최초 로그인 강제 절차 관문(`check_forced_gate`, `require_gated_api_session`) 및 `[2] 로그인 → [3] CSRF → [3-1] 강제절차 → [4] Admin 인가 → [3-2] 15분 Sudo 재인증` 통합 가드(`require_admin_sudo`).
  - `auth_handlers.rs` · `files_handlers.rs`: 로그인 시 72시간 임시 비밀번호 만료 거부(`temp_expired`), `next` / `reauth_fresh` 응답 포함, 비밀번호 변경 시 다른 세션 종료, 모든 M2/계정 API에 `[3-1]` 관문 적용.
  - `admin_handlers.rs` *(신규)* · `router.rs` · `main.rs`:
    - 재인증: `GET /tbox/reauth`, `POST /tbox/api/me/reauth`
    - 관리자 허브: `GET /tbox/admin`, `GET /tbox/api/admin/shares`
    - 계정 관리: `GET /tbox/users`, `GET/POST /tbox/api/users`, `PATCH /tbox/api/users/{id}`, `POST /tbox/api/users/{id}/{password,mfa}/reset`
    - 조직·권한: `GET /tbox/org`, `GET/POST /tbox/api/org/teams`, `PATCH /tbox/api/org/teams/{id}`, `GET /tbox/api/org/teams/{id}/members`, `GET /tbox/api/org/permissions`
    - 매트릭스 편집: `GET /tbox/admin/permissions`, `GET/PATCH /tbox/api/admin/permissions`
    - 6축 감사 로그: `GET /tbox/audit`, `GET /tbox/api/audit` (`SELECT` 전 `audit.view|allow` 기록, 잘못된 필터 무시)
- SSR UI · 정적 자산 (`rust/crates/moa-web/src/{html,pages}.rs`, `rust/assets/moa-modern.{css,js}`)
  - `ASSET_VERSION = "m3-1"`, 관리자 상단 내비 `관리자` 링크 및 `.moa-admin-subnav`, 강제 절차 배너, M3 6개 화면 SSR + 제로 `innerHTML`/인라인 스크립트·스타일.

### 원본 PHP 대조 검증 (`docs/UI-UX-GUIDELINES.md` 0장 준수 기록)

1. **대조한 원본 파일**:
   - `src/handlers/{reauth,reauth_page,admin_page,admin_shares,users_page,users_list,users_create,users_update,users_password_reset,users_mfa_reset,org_page,org_teams,org_team_create,org_team_update,org_team_members,org_permissions,admin_permissions_page,admin_permissions_get,admin_permissions_update,audit_page,audit_list}.php`
   - `src/handlers/_username_common.php`, `src/Auth.php`, `src/Authz.php`, `src/Origin.php`, `src/Http.php`, `public/index.php`
2. **원본 일치 및 미이식 생략 항목**:
   - 일치: `reauth-form`(`data-to` 고정 허용 목록), 관리자 허브 카드 4종 및 `공유 링크 전체`(`admin-shares`), 계정 목록 9열 및 모달 5종(`user-create-dialog`, `user-manage-dialog`, `user-edit`, `user-rename`, `reason-dialog`) + 1회성 임시 비밀번호 표시 모달(`temp-pw-dialog`), 조직 2단 레이아웃(`.org-layout`, 팀 카드·상세·구성원·읽기 전용 4×4 매트릭스 `.matrix-grid` 및 대화상자 4종), 권한 매트릭스 편집(`.perm-table`, 변경 미리보기 `#perm-preview`, `#perm-dialog` 6자리 1회성 OTP), 감사 로그 6축 필터(`#audit-filter`) 및 11열 테이블(`#audit-body`).
   - 미이식 생략(임의 대체 없음, M4/후속 범위):
     - 허브/관리 메뉴의 `/admin/fetch-hosts` (URL 가져오기 허용 사이트), `/alerts-app` (휴대폰 경보), `/wiki` (위키), `역할로 보기`(`#act-form`), `탈퇴 요청`(`#admin-deletions`), `최근 경보`(`#admin-alerts`)
     - 계정 관리 내 `초대 관리`(`member_invites.php`) 및 `프로그램 토큰`(`api-tokens`) 카드·행동
     - `휴지통` 관리자 전체 보기 카드(M2 사용자/관리자 자료실 내 `휴지통` 탭으로 동작 중) 및 공통 셸 `사용 방법` 도움말 모달
3. **원본 버그 수정 및 근거**:
   - M3 신규 화면에서 원본 HTML의 동적 ID/구조와 `app.css` 규칙을 그대로 재사용했으며, 모달 세로·가로 중앙 정렬 안전장치(`dialog.modal { margin: auto; }`)와 `.moa-perm-checks` 정렬 보강을 `moa-modern.css`에 적용했다(`app.css` 1503~1512행 `<dialog class="modal--form">` 기반).
4. **사용자 요청 추가 / 임의 생성 확인**:
   - 원본에 없던 임의 기능/메뉴/푸터 추가 0건 (`관리자` 상단 메뉴 1개 및 이식 완료 5개 관리자 화면 내 `.moa-admin-subnav` 이동 바만 제공).

## 검사

### 1. Rust 단위 테스트 (WSL2 `Ubuntu-24.04`)

- 명령: `RUSTFLAGS="-D warnings" cargo test --workspace`
- 결과: **종료 코드 0**, 경고 0건 (`31 passed, 0 failed`: `moa-core` 22개, `moa-web` 9개)

### 2. 격리 DB(`tbox_re_test`) M3 통합 E2E 검증

- 방법: 운영 시험 DB(`tbox_re`)와 `admin01` 실제 OTP 설정을 건드리지 않기 위해 임시 DB `tbox_re_test` (`db/schema.sql` + `db/seed.sql` + `db/grants.sql` + `moa_admin`으로 생성한 합성 `admin_test`)와 `127.0.0.1:8089` 임시 서버를 띄워 검증 후 `trap`으로 완전 삭제.
- 결과 (**9/9 PASS**, 종료 코드 0):
  1. `admin_test` 2단계 로그인(`mfa_required: true` → TOTP 6자리 → `200`)
  2. 15분 Sudo 재인증 게이트(재인증 전 HTML `303 /tbox/reauth?to=users`, API `403 next:reauth` → 오입력 `400` → 정입력 `200` 후 열림)
  3. 계정 생성 검증(`qa_*` 거부 `400`, 만료일 없는 `Guest` 거부 `400`, `emp_new` 16자 `temp_password` `201`) + 최초 로그인 `[3-1]` 관문(`next:"password_change"`, `/tbox/` `303 /tbox/settings`, `/tbox/api/files` `403` → 비밀번호 변경 후 `200`)
  4. 일반 직원(`Employee`)은 재인증 후에도 모든 관리자 API(`/api/users`, `/api/org/teams`, `/api/admin/permissions`, `/api/audit`) `403` 유지
  5. 계정 변경 보호(`self_change` `400`, `last_admin` `400`), 역할·팀 변경 시 기존 세션 즉시 무효화(`sessions_revoked >= 1`, 기존 쿠키 `401`)
  6. 팀 생성(`201`)·중복 이름(`409`)·활성 구성원 존재 시 비활성화 차단(`400`)·0명 전환 후 비활성화 성공(`200`)·읽기 전용 16행 매트릭스(`editable: false`)
  7. 임시 비밀번호 재발급 + 2단계 인증 초기화 후 `mfa_recovery_required` `[3-1]` 강제 관문(`next:"mfa_setup"`)
  8. `tbox_perm` 역할을 통한 `permissions` 변경(`200`), 불변 규칙 `(a)`/`(b)`/`(c)`/`(f)` 거부(`400`), 동일 30초 TOTP 스텝 재사용 거부(`400`)
  9. 6축 감사 로그 조회(`200`), 조회 직전 `audit.view|allow` 선기록 확인, 잘못된 `ip`/`from` 필터 무시(`200`)

### 3. 실제 HTTPS 확인 (`https://moa.qaredi.com`) 및 저장소 정합성

- `systemctl is-active moa-rust cloudflared postgresql` -> 모두 `active`
- `http://127.0.0.1:8080/tbox/api/health` & `https://moa.qaredi.com/tbox/api/health` -> HTTP `200` (`status:"ok", db:"ok"`)
- Origin HTML 인라인 `<script>` 수: `0`
- 미인증 HTTPS 접근 시 로그인 리다이렉트(`303`): `/tbox/admin`, `/tbox/users`, `/tbox/org`, `/tbox/admin/permissions`, `/tbox/audit` 모두 `/tbox/login?to=...` 반환
- 정적 자산: `/tbox/assets/rust/moa-modern.js?v=m3-1` 및 `moa-modern.css?v=m3-1` HTTP `200`
- `tbox_re`의 `admin01` 계정 확인: `admin01|Admin|t|t` (실제 사용자 2단계 인증 설정 무변경), `tbox_re_test` 잔존 DB `0`건
- `python scripts/work_status.py` -> `운영 앱 파일 차이: 0`

### 미검증 항목

- 실제 데스크톱·모바일 브라우저에서 `admin01` 실로그인 후 관리자 화면 6종 클릭·모달·반응형(`1440px`/`900px`/`390px`)·라이트/다크/고대비 육안 검수
- 72시간 경과 임시 비밀번호 만료(`temp_expired`) 실측 대기 시험 (코드·쿼리 구현 완료, 72시간 경과 시뮬레이션 미실행)
- `F:\` 외장 백업 드라이브 복호화/복원(`tbox_re_restore`) 검증 (후속 별도 작업으로 진행)

## 서버 적용

- DB 변경: `tbox_re` 스키마 무변경. 기존 `db/grants.sql`의 `tbox_perm` 역할 로그인 비밀번호를 무작위 생성해 부여하고 `tbox_re`의 `permissions` 테이블 `SELECT, UPDATE` 권한을 연결했다(`tbox_app` 비밀번호 무변경).
- 패키지/설정/서비스:
  - `/usr/local/bin/moa-server`, `/usr/local/bin/moa_admin` M3 릴리스 바이너리 설치
  - `/srv/moa/rust/.env`에 `DB_PERM_USER=tbox_perm`, `DB_PERM_PASS=...` 추가 (`0600`/`0640` 서버 로컬 보관, Git 미포함)
  - `moa-rust.service` 재시작 및 `active` 확인
- 실패 시 대응: `git checkout 55c468c`로 직전 M2 바이너리 재빌드·재시작 가능 (`tbox_re` 스키마 변경 없음).

## 배포 결과 (서버에서만 작성)

- 로컬 WSL2 개발 서버(`https://moa.qaredi.com`) 검증 완료. 운영 서버 통합 시 `deploy/production-state.json`을 갱신한다.

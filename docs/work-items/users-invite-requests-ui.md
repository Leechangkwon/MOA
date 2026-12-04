# 관리자 계정 관리(`/tbox/users`) 초대 요청 승인 · 초대 링크 · AI 설정 UI 복원

- 상태: 클라우드 검증 완료·서버 검증 대기 (`cloud/erp-module` 브랜치, `deploy/production-state.json` 미갱신)
- 작업 브랜치: `cloud/erp-module`
- 기준 main 커밋: `64cc21c3c1d1` (`origin/main`), 기준 HEAD 커밋: `5f1be6d2cc8abc745bb1e7aaded9f4c44a1528b4`
- 후보 커밋: 인계 후 커밋 해시 기록
- 담당 환경: Windows 저장소 + 로컬 WSL2 Ubuntu-24.04 `/srv/moa`

## 목적과 범위

로그인 전 첫 화면(`https://moa.qaredi.com/` → `/tbox/request-invite`)에서 사용자가 초대 요청을 제출했을 때, Rust 백엔드 API(`/tbox/api/invite-requests`, `/tbox/api/invite-requests/{id}/decide`, `/tbox/api/invites`)와 `public/assets/member.js`는 이미 이식되어 있었으나 `/tbox/users` 페이지 렌더링(`canon_pages::render_users_page`)에 기존 PHP(`src/views/member_invites.php`)의 UI 섹션과 `member.js` 스크립트 로드가 누락되어 있었다. 이를 복원한다.

- **포함 범위**:
  - `rust/crates/moa-web/src/canon_pages.rs` (`render_users_page`):
    - **초대 요청** 섹션(`#invite-requests`, `#invite-requests-body`, `#invite-requests-open`) 및 승인/반려 모달(`#invite-approve-dialog`, `#invite-reject-dialog`) 복원
    - **초대 링크로 함께 시작하기** 섹션(`#member-invites`, `#invite-form`, `#invite-list`, `#installer-form`) 복원
    - **모아 AI 설정** 섹션(`#member-ai-settings`, `#ai-settings-form`, `<a href="/tbox/reauth?to=users">`) 복원
    - 버전 해시 적용 `<script defer src="{member_js}"></script>` 연결 및 단위 테스트 `users_page_includes_invite_requests_invites_and_ai_settings` 추가
- **범위 밖 후속 작업**: 없음

## 검사

- **Rust 전체 단위/통합 테스트**: `RUSTFLAGS="-D warnings" cargo test --workspace` — 종료 `0` (`moa_community` 53, `moa_core` 42, `moa_mcp` 9, `moa_server` 10, `moa_cli` 1, `moa_web` 13 — `users_page_includes_invite_requests_invites_and_ai_settings` 포함, 경고 0)
- **릴리스 빌드**: `cargo build --release --bins` — 종료 `0`
- **보안·정적 린트**: `bash scripts/security_lint.sh` — 종료 `0` (`금지 패턴 0건`)
- **자산 버전·위키 검사**:
  - `/srv/moa/rust/target/release/moa_cli asset-version --root /srv/moa --check` — 종료 `0` (`부품 버전 735b1e51e9fc`)
  - `/srv/moa/rust/target/release/moa_cli wiki-check --root /srv/moa` — 종료 `0` (`통과 · 글 71편`)
- **격리 임시 DB E2E 검증(`tbox_invite_e2e_454890`, `127.0.0.1:18090`)**:
  - 미인증 방문자 `GET /tbox/request-invite` → `POST /tbox/api/invite-requests` 제출(`code` 64자 발급)
  - 관리자 로그인·재인증(`POST /tbox/api/me/reauth`) 후 `GET /tbox/users` 응답에 `#invite-requests`, `#invite-requests-body`, `#invite-approve-dialog`, `#invite-reject-dialog`, `#member-invites`, `#member-ai-settings`, `member.js?v=` 모두 포함 확인
  - 관리자 `GET /tbox/api/invite-requests`(`open_count=1`) → `POST /tbox/api/invite-requests/{id}/decide` (`{"action":"approve","team_id":null}`) `200` 확인
  - 방문자 `POST /tbox/api/invite-requests/status` (`issue: true`) 호출 시 `status="approved"` 및 1회용 `invite_path` (`/tbox/join#invite=...`) 발급 확인
- **WSL 로컬 서비스(`127.0.0.1:8080`) 스모크 & 정합성**:
  - `systemctl is-active moa-rust.service` → `active`, `/tbox/api/health` → `200`
  - `/usr/local/bin/moa_cli consistency-check --strict` → 종료 `0` (`불일치 0건`)
- **미검증 항목**:
  - 실제 브라우저 DOM에서 `member.js`가 `/tbox/users` 모달을 열고 닫는 UI 상호작용(Playwright 클릭 검증) 및 외부 공인 HTTPS(`https://moa.qaredi.com/tbox/users`) 실사용 확인은 현 클라우드 단계에서 미실시(HTTP E2E + 단위 테스트로 검증).

## 서버 적용

- **DB 변경**: 없음
- **패키지/설정/cron/서비스**: WSL `/usr/local/bin/{moa-server,moa_admin,moa_cli}` 교체 후 `moa-rust.service` 재시작(`active`)
- **기존 데이터 보존**: `tbox_re` 데이터 변경 없음(`consistency-check --strict` 불일치 0건)
- **실패 시 대응**: HTML 템플릿 복원만 포함하므로 장애 시 이전 바이너리로 즉시 복귀 가능하다.

## 배포 결과 (서버에서만 작성)

- *(운영 `deploy/production-state.json`은 서버 최종 검증 및 통합 단계 규칙에 따라 수정하지 않음)*

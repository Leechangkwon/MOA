# consent-agree-all-button

- 상태: 클라우드 검증 완료·서버 검증 대기
- 작업 브랜치: `cloud/erp-module`
- 기준 커밋: `5f1be6d` (이후 병행 커밋 `fd1ca68`에서 `rust/crates/moa-web/src/canon_pages.rs` 반영 포함)
- 후보 커밋: `fd1ca68` + 후속 커밋 (커밋 전 기록)
- 담당 환경: 클라우드 (로컬 WSL2 `moa-server` 재빌드·`moa-rust.service` 반영 및 HTTPS 모의 검증 포함)

## 목적과 범위

`/tbox/consent` 약관·개인정보 처리방침 확인 화면과 `/tbox/join` 회원 가입 화면에서 필수 동의 체크박스를 한 번에 선택/해제할 수 있도록 **전체 동의 (`모두 동의합니다`)** 체크박스를 추가하고 양방향 동기화(`checked` + `indeterminate`)를 구현했다.

- **동의 화면 (`rust/crates/moa-web/src/canon_pages.rs`)**: `#consent-form` 상단에 `#consent-all` 체크박스(`모두 동의합니다 (이용약관 · 개인정보 처리방침)`) 추가 (`#consent-terms`, `#consent-privacy`의 `required` 유지).
- **가입 화면 (`rust/crates/moa-web/src/p3_pages.rs`)**: `#join-form` 상단에 `#join-agree-all` 체크박스(`모두 동의합니다 (이용약관 · 만 14세 이상)`) 추가.
- **스크립트 (`public/assets/member.js`)**: `wireAgreeAll(all, items)` 헬퍼 추가 — 전체 동의 클릭 시 하위 항목 일괄 체크/해제, 하위 항목 개별 변경 시 전체 동의의 `checked`·`indeterminate` 상태 자동 동기화. (`innerHTML`·`eval`·인라인 `style=` 미사용)
- **스타일 (`public/assets/moa.css`)**: `.moa-consent-all` 강조 박스 스타일 추가.

변경 파일 (`MOA`):
- `rust/crates/moa-web/src/canon_pages.rs` (`fd1ca68`에 포함됨)
- `rust/crates/moa-web/src/p3_pages.rs`
- `public/assets/member.js`
- `public/assets/moa.css`
- `docs/work-items/consent-agree-all-button.md`

범위 밖 후속 작업:
- `deploy/production-state.json`은 `AGENTS.md` 규칙에 따라 수정하지 않음.

## 검사

- `node --check /srv/moa/public/assets/member.js`: 통과 (exit 0)
- `cargo test -p moa-web`: 통과 (`14 passed, 0 failed`, `canon_pages::tests::consent_and_join_pages_include_agree_all_checkboxes` 포함)
- `cargo build --release --bin moa-server` + `/usr/local/bin/moa-server` 교체 및 `systemctl restart moa-rust.service`: `active` 확인
- `jsdom` DOM 상호작용 검증 (`NODE_PATH=/srv/rea-erp/node_modules`): 통과 (`status: "passed", checks: 4` — 전체 동의 체크→하위 체크, 하위 해제→`indeterminate: true`, 하위 재체크→`checked: true, indeterminate: false`, 전체 동의 해제→하위 해제)
- 실제 HTTPS 검증 (`https://moa.qaredi.com`, 합성 `Employee` 계정 + `public.sessions` 생성 후 `cleanup()` 삭제):
  - `GET /tbox/consent?to=/tbox/` -> `200` (`id="consent-all"`, `id="consent-terms"`, `id="consent-privacy"`, `모두 동의합니다` 확인)
  - `GET /tbox/assets/member.js` -> `200` (`wireAgreeAll`, `consent-all`, `join-agree-all` 확인)
  - `GET /tbox/assets/moa.css` -> `200` (`.moa-consent-all` 확인)
  - `GET /tbox/join` -> `200` (`id="join-agree-all"` 확인)
  - `GET /erp/` 비로그인 -> `302` (ERP 프록시 정상 유지)
  - 종료 후 합성 계정 잔여 건수 `synth_users = 0` 확인
- `python scripts/work_status.py` & `bash scripts/security_lint.sh`: 통과 (금지 패턴 0건)
- 미검증 항목: 사용자 실제 브라우저에서의 클릭·시각 확인 및 실물 모바일 기기 확인.

## 서버 적용

- DB 변경: 없음
- 패키지/설정/cron/서비스: `/usr/local/bin/moa-server` 재빌드·교체 및 `moa-rust.service` 재시작 완료 (`member.js`·`moa.css` 파일 권한 `a+r` 반영)
- 기존 데이터 보존과 충돌 판정: 기존 `public.user_consents` 스키마 및 `POST /api/me/consents` / `POST /api/register` 서버 검증 로직 변경 없음
- 모의 적용과 실제 HTTPS 확인: 로컬 `cargo test` + `jsdom` + 실 HTTPS(`/tbox/consent`, `/tbox/join`, 정적 자산, `/erp/`) 확인 완료
- 실패 시 대응: `git revert`로 이전 템플릿·JS/CSS 복구 후 `cargo build --release --bin moa-server && systemctl restart moa-rust.service` 수행. DB 변경 없음.

## 배포 결과 (서버에서만 작성)

(클라우드 작업 단계이므로 미작성. 서버 통합 검증 후 갱신.)

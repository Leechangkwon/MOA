# one-moa-shared-shell-phase1

- 상태: 클라우드 검증 완료·서버 검증 대기
- 작업 브랜치: `MOA` `cloud/erp-module` / `Rea_ERP` `feat/moa-module-sso`
- 기준 커밋: `MOA` `5dafcab` / `Rea_ERP` `f1eea62`
- 후보 커밋: `Rea_ERP` `02fe836` / `MOA` 후속 커밋 (커밋 전 기록)
- 담당 환경: 클라우드 (로컬 WSL2 `moa-server`·`rea-erp.service` 재시작 및 HTTPS 모의 검증 포함)

## 목적과 범위

사용자 요청에 따라 MOA 전체 웹사이트 중장기 개발 방향 기획서(`docs/MOA-ROADMAP-2026.md`)를 공식 작성하고, 1순위 과제인 **Phase 1: One-MOA 공통 셸 통일**을 구현·반영했다.

- **기획 문서 (`docs/MOA-ROADMAP-2026.md`)**:
  - 모듈 간 6대 공통 컴포넌트 불일치 진단 및 단일 규격 정의
  - Phase 1(공통 셸) → Phase 2(AI 근로자 명부·급여·전표 엑셀 자동화) → Phase 3(자료실↔ERP·결재·ESS 워크플로우) → Phase 4(멀티 사업장·통합 검색·경영 KPI) 단계별 로드맵 수립
- **MOA 셸 앱 메타데이터 & 프록시 테마 SSR (`MOA` `config/apps.json`, `rust/crates/moa-server/src/erp_proxy.rs`)**:
  - `config/apps.json` ERP 설명을 `"회계 · 인사급여 · 세무 · 재고"`로 현행화
  - `erp_proxy.rs`에서 MOA 쿠키(`qaredi_design`, `qaredi_wordmark`, `qaredi_theme`, `qaredi_motion`) 및 `high_contrast`를 읽어 ERP HTML `<html lang="ko"...>`에 SSR 속성으로 주입(`inject_design_attrs_into_html`)
- **ERP 공통 `.shell-tools`·테마·검색 연동 (`Rea_ERP` `dist/index.html`, `dist/auth-ui.js`, `dist/styles.css`, `dist/app.js`, `DESIGN.md`)**:
  - 우측 상단을 `[알림·계산기·메일·업무도구·안내] | [메신저] [앱(3열 아이콘 타일)] [이름 님 ▾ 계정 드롭다운]` 구조로 MOA 본체와 통일하고 SSO 모드에서 중복 `#profile` 버튼·별도 로그아웃 버튼 숨김
  - `[data-wordmark="a|b|c|d"]`, `[data-design="claude|astra|aurora|bloom|nova"]`, `[data-theme="dark"]`, `[data-contrast="high"]` CSS 토큰 및 다크모드 모듈 카드/표 스타일 추가 (`document.cookie` 미사용)
  - ERP 검색 드롭다운 하단에 `"모아 전체(작업·문서·파일)에서 검색하기 ↗"` 링크(`/?q=...`) 추가

변경 파일:
- `MOA`: `docs/MOA-ROADMAP-2026.md`, `docs/work-items/one-moa-shared-shell-phase1.md`, `config/apps.json`, `rust/crates/moa-server/src/erp_proxy.rs`
- `Rea_ERP` (`02fe836`): `DESIGN.md`, `dist/index.html`, `dist/app.js`, `dist/auth-ui.js`, `dist/styles.css`, `evidence/release-validation.json`

범위 밖 후속 작업:
- `deploy/production-state.json`은 `AGENTS.md` 규칙에 따라 수정하지 않음.
- Phase 2(AI 엑셀 자동화) 이하 구현은 사용자 확인 후 착수.

## 검사

- `cargo test -p moa-server erp_proxy`: 통과 (`5 passed, 0 failed`, `injects_design_attrs_into_erp_html_root_only` 포함)
- `cargo build --release --bin moa-server` + `/usr/local/bin/moa-server` 교체 및 `systemctl restart moa-rust.service`: `active`
- `Rea_ERP`:
  - `npm run build`: 통과 (`worker_bytes: 3013314`, `embedded_assets: 81`)
  - `node scripts/check-release.cjs`: 통과 (`5/5 checks`, `document.cookie` 0건, 금지 아이콘 0건)
  - `node --test tests/work-tabs.cjs tests/hr-tax-acc2.cjs tests/accounting-core.cjs tests/moa-sso-subpath.cjs tests/auth.cjs tests/self-auth.cjs tests/self-settings.cjs tests/self-policy.cjs`: 통과 (`73 passed, 0 failed`)
  - `node tests/menu-core.cjs`: 통과 (`10/10`)
  - `systemctl restart rea-erp.service`: `active`, `http://127.0.0.1:8781/__rea/health` `200`
- 실제 HTTPS 검증 (`https://moa.qaredi.com`, 합성 Admin 세션 + `qaredi_design=astra; qaredi_theme=dark; qaredi_wordmark=c` 쿠키):
  - `GET /erp/` -> `200`, `<html lang="ko" data-design="astra" data-motion="auto" data-wordmark="c" data-theme="dark">` SSR 주입 확인 및 `moa-shell-tools`·`moa-messenger-btn`·`moa-apps-btn` 확인
  - `GET /erp/auth-ui.js`, `GET /erp/styles.css`: `moa-app-grid`·`moa-account-trigger`·`[data-theme="dark"]` 포함 확인
  - `GET /` -> `200` (`config/apps.json` 반영 확인)
  - 종료 후 합성 계정 잔여 건수 `synth_users = 0` 확인
- `python scripts/work_status.py` & `bash scripts/security_lint.sh`: 통과 (금지 패턴 0건)
- 미검증 항목: 사용자 실제 브라우저(`Ctrl + Shift + R` 후) 클릭·다크모드 육안 확인 및 실물 모바일/Windows 화면 확인.

## 서버 적용

- DB 변경: 없음
- 패키지/설정/cron/서비스: `/usr/local/bin/moa-server` 재빌드·교체(`moa-rust.service` 재시작), `/srv/moa/config/apps.json` 교체, `rea-erp.service` 재시작 완료
- 기존 데이터 보존과 충돌 판정: 기존 `tests/auth.cjs` 단독 모드 헤더/계정 계약 유지, 데이터 변경 없음
- 모의 적용과 실제 HTTPS 확인: 로컬 Rust/Node 테스트 + 실 HTTPS 쿠키 SSR 다크모드·앱 타일·계정 메뉴 응답 확인 완료
- 실패 시 대응: `MOA` `git checkout 5dafcab -- config/apps.json rust/crates/moa-server/src/erp_proxy.rs` 후 `moa-server` 재빌드, `Rea_ERP` `git checkout f1eea62` 후 `npm run build && systemctl restart rea-erp.service`. DB 변경 없음.

## 배포 결과 (서버에서만 작성)

(클라우드 작업 단계이므로 미작성. 사용자 실브라우저 검증 후 갱신.)

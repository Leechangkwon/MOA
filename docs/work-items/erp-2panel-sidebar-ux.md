# erp-2panel-sidebar-ux

- 상태: 클라우드 검증 완료·서버 검증 대기
- 작업 브랜치: `MOA` `cloud/erp-module` / `Rea_ERP` `feat/moa-module-sso`
- 기준 main 커밋: `MOA` `1673e55` / `Rea_ERP` `5affe37`
- 후보 커밋: `Rea_ERP` `6c8693a`
- 담당 환경: 클라우드 (로컬 WSL2 `rea-erp.service` 반영 및 HTTPS 모의 검증 포함, 사용자 실브라우저·실물 기기 최종 확인 대기)

## 목적과 범위

기존 1단 사이드바(`240px`)에서 업무 영역·하위 메뉴·즐겨찾기가 세로로 겹쳐 하위 메뉴 영역이 약 `90px`로 좁아지고 상단 `#group-nav` 가로 바와 좌우 시선이 분산되던 문제를 해결하기 위해, 사용자가 승인한 **2-패널 좌측 사이드바(권장안)** 로 개편했다.

- **좌측 고정 `68px` 아이콘 레일 (`#erp-rail`)**: `홈 · 회계 · 인사 · 세무 · 재고 · 즐겨찾기 · 설정` 7개 균일 `stroke-width="1.75"` SVG 아이콘 + 짧은 라벨 구성.
- **인접 `232px` 풀하이트 세부 메뉴 패널 (`#erp-panel`)**: 헤더(`접기` 버튼 포함), `핵심 실무 바로가기` 고정 섹션, `menus.json` 759개 메뉴 전체를 포괄하는 접이식 그룹 아코디언(`.erp-acc-group`) 제공. `즐겨찾기` 레일 클릭 시 기존 작성 화면/탭을 유지한 채 즐겨찾기·최근 연 메뉴 패널 표시.
- **상단 가로 `#group-nav` 바 제거 및 즉시 화면 열림**: `#group-nav`를 완전히 숨겨 세로 밀림 `0px` 및 좌→우 1방향 탐색을 확립했고, 업무 레일 클릭 시 마지막 방문 화면(또는 기본 대표 화면)을 즉시 오픈하도록 개선.
- **패널 접기/재펼치기 및 모바일(`<=900px`) 오버레이 지원**: `#erp-panel-close` / `#erp-panel-reopen` 연동.

변경 파일 (`Rea_ERP`):
- `dist/index.html`
- `dist/app.js`
- `dist/styles.css`
- `DESIGN.md`
- `scripts/check-release.cjs`
- `tests/work-tabs.cjs`
- `evidence/release-validation.json`

범위 밖 후속 작업:
- `deploy/production-state.json`은 `AGENTS.md` 규칙에 따라 수정하지 않음(서버 검증 완료 후 갱신).
- 실제 사용자 계정 브라우저(`Ctrl + Shift + R` 강력 새로고침) 클릭 테스트 및 실물 모바일 기기 레이아웃 확인.

## 검사

- `npm run build` (`node scripts/build-worker.cjs`): 통과 (`worker_bytes: 2992802`, `embedded_assets: 81`, exit 0)
- `node scripts/check-release.cjs`: 통과 (`status: "passed"`, `version: "0.53.0"`, `static_files: 81`, `checks: 5`, 증거: `evidence/release-validation.json`)
- `node --test tests/work-tabs.cjs tests/hr-tax-acc2.cjs tests/accounting-core.cjs tests/moa-sso-subpath.cjs tests/auth.cjs tests/self-auth.cjs tests/self-settings.cjs tests/self-policy.cjs`: 통과 (`73 passed, 0 failed`, `tests/work-tabs.cjs` jsdom 17개 검증 포함)
- `node tests/menu-core.cjs`: 통과 (`status: "passed"`, `checks: 10`, `menu_count: 759`)
- WSL2 서비스 및 로컬 헬스체크 (`systemctl restart rea-erp.service`, `curl http://127.0.0.1:8781/__rea/health`): `active`, `HTTP 200`
- 실제 HTTPS 검증 (`https://moa.qaredi.com/erp/`, 합성 Admin + `user_consents` + `public.sessions` 생성 후 스크립트 종료 시 `cleanup()` 삭제):
  - 비로그인 `GET /erp/` -> `302`
  - 로그인 `GET /erp/` -> `200` (`erp-rail`, `erp-panel`, `erp-panel-reopen`, `moa-wordmark`, `moa-erp-home` 확인, 금지 유니코드·`PREVIEW`/`sample-badge` 0건)
  - `GET /erp/app.js` -> `RAIL_MODULES`, `expandedGroups` 포함 확인
  - `GET /erp/styles.css` -> `.erp-rail`, `.erp-panel` 포함 확인
  - 종료 후 합성 계정 잔여 건수 `synth_users = 0` 확인
- `MOA` 저장소 점검 (`python scripts/work_status.py`, `bash scripts/security_lint.sh`): 통과 (exit 0)
- 미검증 항목: 사용자 실제 브라우저(`moa.qaredi.com/erp/`) 마우스 클릭·스크롤 동작, 실물 모바일 기기·Windows 클라이언트 실기기 화면 확인.

## 서버 적용

- DB 변경: 없음 (`menus.json`·정적 UI 및 JS 상태 관리 변경만 포함)
- 패키지/설정/cron/서비스: `rea-erp.service` 재시작 완료 (`chmod -R a+rX /srv/rea-erp && systemctl restart rea-erp.service`), MOA Rust 바이너리·Nginx 설정 변경 없음
- 기존 데이터 보존과 충돌 판정: 사용자 `localStorage` 즐겨찾기/최근 메뉴 키(`ecount-menu-local-v1:*`) 및 PostgreSQL `erp.*`/`public.*` 데이터 무변경 보존
- 모의 적용과 실제 HTTPS 확인: 로컬 jsdom/Node 테스트 + 실제 HTTPS 엔드포인트(`https://moa.qaredi.com/erp/`, `/erp/app.js`, `/erp/styles.css`) 응답 확인 완료
- 실패 시 대응: `git checkout 5affe37 -- dist/index.html dist/app.js dist/styles.css DESIGN.md scripts/check-release.cjs tests/work-tabs.cjs` 후 `npm run build && systemctl restart rea-erp.service`로 즉시 이전 1단 사이드바 버전 복구 가능. DB 스키마·데이터 변경 없음.

## 배포 결과 (서버에서만 작성)

(클라우드 작업 단계이므로 미작성. 사용자 실브라우저 검증 및 통합 시 갱신.)

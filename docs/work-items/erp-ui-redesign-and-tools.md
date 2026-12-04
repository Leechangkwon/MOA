# ERP 헤더 UI 개편 · 4종 실무 도구 실구현 · `DESIGN.md` 재발방지 게이트

- 상태: 클라우드·로컬 통합 검증 완료 (`deploy/production-state.json` 미갱신 — 원격 서버 통합 인계 규칙 준수)
- 작업 브랜치: MOA `cloud/erp-module` / `Rea_ERP` `feat/moa-module-sso` (`/srv/rea-erp`)
- 기준 main 커밋: MOA `c626ba4` (`cloud/erp-module` 직전 커밋, 기준 `main` `64cc21c`) / `Rea_ERP` `8706756`
- 후보 커밋: 인계 시 `git log -n 1`로 확인
- 담당 환경: 클라우드(Windows 작업트리) + 로컬 WSL2 런타임(`Ubuntu-24.04`)

## 목적과 범위

ERP 상단 헤더의 크기·아이콘 불일치, 로고 줄바꿈, 중앙 빈 공백(Dead Space), `PREVIEW` 배지, 미구현 더미 유틸 버튼을 제거하고 **MOA Zinc 디자인 규칙(`DESIGN.md`)**에 맞춰 헤더를 통일하는 한편, ERP 내부 실무 유틸 기능 4종(`알림`, `계산기`, `사용 안내`, `업무 도구`)을 실구현했다. (그룹웨어 연동 3종 `메신저`·`쪽지함`·`전자결재`는 추후 별도 결정에 따라 제외 유지)

### MOA 저장소 변경 파일 (`cloud/erp-module`)
- `docs/work-items/erp-ui-redesign-and-tools.md`: 본 작업 기록서

### `Rea_ERP` 저장소 변경 파일 (`/srv/rea-erp`, `feat/moa-module-sso`)
- `DESIGN.md`: 유니코드 특수문자 아이콘 금지, `16×16` SVG 통일, `32×32px` 버튼 단일 규격, 한 줄 워드마크, 데드 스페이스 금지, 인라인 `style` 금지 규칙 명문화
- `dist/utility-ui.js`: `UtilityUI` 4종 모듈 구현 (`innerHTML`/`eval`/인라인 `style` 미사용)
  - `openAlerts`: 미정리 피드(`/api/accounting/bootstrap`), 회계 미반영 급여대장(`/api/hr/bootstrap`), 30일 이내 만기 어음(`/api/accounting/notes`), 매월 10일 원천세 D-Day 실시간 조회 및 원클릭 이동
  - `openCalculator`: 부가세 10% (공급가↔합계 역산), 원천세(사업 3.3% / 기타 8.8% 과세최저한 포함), 일반 계산기(상태기계 방식) 3탭
  - `openUnifiedGuide`: 회계 I·II 분개 / 인사·급여 / 세무 가이드 통합 탭
  - `openQuickTools`: 일반전표 · 계좌등록 · 계좌/카드 연동 · 홈택스 자료비교 · 사원등록 · 급여계산/대장 · 부가세 신고서 · 원천징수이행상황신고서 바로가기 (`menus.json` ID 검증)
- `dist/index.html`, `dist/styles.css`, `dist/app.js`: `.search-box`를 `.identity-row` 중앙(`flex: 1; max-width: 440px`)으로 배치, `.utility-tools`·`#profile`·`#bookmark-collapse`·`#widget-toggle`을 `16×16` 인라인 `<svg>` 및 `32×32px` 정사각 버튼으로 통일, `.sample-badge`(`PREVIEW`) 제거, 한 줄 `.logo` 및 in-flow `#group-nav` 적용
- `scripts/check-release.cjs`: `PREVIEW`/`.sample-badge`/금지 유니코드 심볼 차단 및 `<svg>`·`white-space:nowrap`·`DESIGN.md` 존재 여부 자동 검증 추가 (`checks: 5`)
- `evidence/release-validation.json`: `check-release.cjs` 해시 매니페스트 갱신

## 검사

- **`Rea_ERP` 빌드·디자인 게이트·테스트**: `npm run build` (`worker_bytes: 2957102`, `embedded_assets: 81`), `node scripts/check-release.cjs` (`checks: 5` 통과), `node --test` **72/72 통과**, `node tests/menu-core.cjs` **10/10 통과**
- **MOA 보안 린트 및 상태**: `python scripts/work_status.py` (종료 `0`), `bash scripts/security_lint.sh` 확인(`deploy/production-state.json` 미수정)
- **실제 HTTPS 검증 (`https://moa.qaredi.com/erp/`)**:
  - `rea-erp.service` 재기동(`active`, `http://127.0.0.1:8781/__rea/health` `200`)
  - `GET /erp/` HTML 내 인라인 `<svg>` 포함, `PREVIEW`/`.sample-badge`/금지 유니코드 심볼 `0건` 확인, `GET /erp/utility-ui.js` → HTTP `200`, 합성 계정 정리(`synth_users=0`)
- **미검증 항목**: 브라우저에서 사람이 직접 클릭·스크린샷으로 보는 시각 검수, 실물 모바일 뷰, 그룹웨어 3종(메신저·쪽지함·전자결재) MOA 연동 여부 결정

## 서버 적용

- DB 변경: 없음
- 서비스: `rea-erp.service` 재기동 완료
- 실패 시 대응: `Rea_ERP` 직전 커밋(`8706756`) 복귀 후 `npm run build` 및 `rea-erp.service` 재기동

## 배포 결과 (서버에서만 작성)

원격 통합 규칙(`AGENTS.md`)에 따라 `deploy/production-state.json`은 갱신하지 않았다.

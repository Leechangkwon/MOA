# ERP UI 1~3단계 전면 통합 — 모아 1단 화이트 셸 · 좌측 고정 사이드바 · 모아 스타일 홈 대시보드

- 상태: 클라우드·로컬 통합 검증 완료 (`deploy/production-state.json` 미갱신 — 원격 서버 통합 인계 규칙 준수)
- 작업 브랜치: MOA `cloud/erp-module` / `Rea_ERP` `feat/moa-module-sso` (`/srv/rea-erp`)
- 기준 main 커밋: MOA `6899bce` (`cloud/erp-module` 직전 커밋, 기준 `main` `64cc21c`) / `Rea_ERP` `95319f5`
- 후보 커밋: 인계 시 `git log -n 1`로 확인
- 담당 환경: 클라우드(Windows 작업트리) + 로컬 WSL2 런타임(`Ubuntu-24.04`)

## 목적과 범위

MOA 기본 화면(`moa.qaredi.com`)과 ERP 화면(`moa.qaredi.com/erp/`) 간의 시각·구조적 이질감을 없애기 위해 1~3단계를 모두 구현해 반영했다.

### 3단계 개선 요약
1. **1단계 · 모아 1단 화이트 셸 & 공식 브랜드** (`dist/auth-ui.js`, `dist/index.html`, `dist/styles.css`):
   - 상단에 덧씌우던 어두운 네이비 바(`.moa-erp-bar`)를 제거하고 MOA와 동일한 `60px` 화이트 1단 헤더 적용
   - 보라(`#6d28d9`)·주황(`#f59e0b`) 공식 `.moa-wordmark` + 은은한 `ERP` 배지, 중앙 둥근 필 검색바(`999px`), 우측 `앱` 스위처(`.moa-apps-btn` 드롭다운: 홈/업무/자료실/ERP/메신저/우리공간), 계정명 중복 제거(`pkdkak1 · pkdkak1` → `pkdkak1 님` + 이니셜 아바타)
2. **2단계 · 고정 좌측 사이드바 전환** (`dist/index.html`, `dist/styles.css`, `dist/app.js`):
   - 기존 상단 다단 메뉴·즐겨찾기를 `240px` 좌측 사이드바(`.erp-sidebar`)로 통합하고 핵심 업무(`회계 I·II`, `관리`, `세무`, `재고 I·II`)를 상단 우선 정렬
   - 메뉴 클릭 시 세로·가로 밀림이 발생하지 않도록 본문 우측 컬럼(`.erp-main-col`)과 분리 고정(`<= 900px` 모바일은 서랍형 토글)
3. **3단계 · 모아 스타일 ERP 홈 대시보드 & 푸터** (`dist/utility-ui.js`, `dist/index.html`, `dist/styles.css`, `DESIGN.md`):
   - 가짜 `업그레이드 내역`과 빈 위젯 대신 `무엇을 처리하시겠어요?` + 8종 원형 바로가기 아이콘(일반전표·계좌/카드·홈택스 비교·재무상태표·사원등록·급여계산·원천세·부가세) + 실시간 회계/급여/세무/어음 현황 카드 4종 + 최근 작업 필 렌더링(`UtilityUI.renderHomeDashboard`)
   - 기존 달력·위젯 보드는 `<details class="moa-home-details">` 접힘 영역에 보존, `DESIGN.md`와 `scripts/check-release.cjs`에 재발방지 게이트 반영

### 저장소 변경 파일
- MOA (`cloud/erp-module`): `docs/work-items/erp-moa-ui-unification.md`
- `Rea_ERP` (`/srv/rea-erp`, `feat/moa-module-sso`): `DESIGN.md`, `dist/auth-ui.js`, `dist/app.js`, `dist/index.html`, `dist/styles.css`, `dist/utility-ui.js`, `scripts/check-release.cjs`, `evidence/release-validation.json`

## 검사

- **`Rea_ERP` 빌드·디자인 게이트·테스트**: `npm run build` (`worker_bytes: 2977830`, `embedded_assets: 81`), `node scripts/check-release.cjs` (`checks: 5` 통과), `node --test` **72/72 통과**, `node tests/menu-core.cjs` **10/10 통과**
- **MOA 보안 린트 및 상태**: `python scripts/work_status.py` (종료 `0`), `bash scripts/security_lint.sh` 확인(`deploy/production-state.json` 미수정)
- **실제 HTTPS 검증 (`https://moa.qaredi.com/erp/`)**: `rea-erp.service` 재기동(`active`, `/__rea/health` `200`) 후 `moa-wordmark`, `moa-apps-btn`, `erp-sidebar`, `moa-erp-home` HTML 포함 및 네이비 바(`document.body.prepend`)/`PREVIEW`/금지 특수문자 `0건` 확인, 합성 계정 정리(`synth_users=0`)
- **미검증 항목**: 브라우저에서 사람이 직접 시각·반응형 클릭 확인, 실물 모바일 기기 확인

## 서버 적용

- DB 변경: 없음
- 서비스: `rea-erp.service` 재기동 완료
- 실패 시 대응: `Rea_ERP` 직전 커밋(`95319f5`) 복귀 후 `npm run build` 및 `rea-erp.service` 재기동

## 배포 결과 (서버에서만 작성)

원격 통합 규칙(`AGENTS.md`)에 따라 `deploy/production-state.json`은 갱신하지 않았다.

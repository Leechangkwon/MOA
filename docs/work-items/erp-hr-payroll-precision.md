# ERP 인사·급여 정밀 계산 업그레이드 (2026년 4대보험 요율 · 국세청 간이세액표 · 포괄고정OT · 고지 보수월액 · 일할계산)

- 상태: 클라우드·로컬 통합 검증 완료 (`deploy/production-state.json` 미갱신 — 원격 서버 통합 인계 규칙 준수)
- 작업 브랜치: MOA `cloud/erp-module` / `Rea_ERP` `feat/moa-module-sso` (`/srv/rea-erp`)
- 기준 main 커밋: MOA `d0bf290` (`cloud/erp-module` 직전 커밋, 기준 `main` `64cc21c`) / `Rea_ERP` `b9525b3`
- 후보 커밋: 인계 시 `git log -n 1`로 확인
- 담당 환경: 클라우드(Windows 작업트리) + 로컬 WSL2 런타임(`Ubuntu-24.04`)

## 목적과 범위

실제 2026년 국내 급여명세서 대조 시뮬레이션에서 확인된 공제액·실수령액 오차 원인을 해소해 **실제 급여명세서와 0원 오차** 수준으로 계산 정밀도를 높였다. (테스트 코드·문서 내에는 합성 테스트 데이터만 사용한다.)

### MOA 저장소 변경 파일 (`cloud/erp-module`)
- `db/migrations/2026-12-04_erp_hr_payroll_precision.sql`: `erp.hr_employees`에 `fixed_overtime_pay`, `fixed_allowance_pay`, `dependents`, `child_count`, `tax_rate_pct`, `ins_mode`, `np_base_monthly`, `hi_base_monthly`, `ei_base_monthly` 9개 컬럼 추가 및 `hr_payroll_items`(`D100`, `D200`, `D210`) 2026년 요율 명칭 갱신
- `docs/work-items/erp-hr-payroll-precision.md`: 본 작업 기록서

### `Rea_ERP` 저장소 변경 파일 (`/srv/rea-erp`, `feat/moa-module-sso`)
- `drizzle/0004_hr_payroll_precision.sql`: SQLite용 `hr_employees` 9개 컬럼 및 2026년 요율 명칭 추가
- `dist/hr-core.js`:
  - `INSURANCE_RATES_BY_YEAR` (`2025` / `2026`: 국민 `4.75%`, 건강 `3.595%`, 장기요양 `13.14%`, 고용 `0.9%`), `getInsuranceRates(year)` 추가
  - 국세청 근로소득 간이세액표(소득세법 시행령 [별표 2]) 산식 구현 (`dependents` 1~11명, 8~20세 `childCount` 자녀세액공제, `80/100/120%` 원천징수비율, 월 1,000만 원 초과 구간 가산 포함)
  - `calculatePayrollLine()`에 포괄고정OT(`fixed_overtime_pay`), 고정수당(`fixed_allowance_pay`), 공단 고지 보수월액 모드(`ins_mode: 'notified'`), 일할계산(`prorateNum/prorateDen`, 올림 반올림), 변동상여(`bonusPay`), 포괄연봉 자동분할(`splitInclusiveAnnualSalary`) 추가
- `worker/hr-service.cjs`: 9개 사원 컬럼 저장·조회 및 `overrides`·귀속연도 요율 적용
- `dist/hr-ui.js`: 사원등록/편집 폼(포괄연봉 자동분할, 4대보험 고지 보수월액, 가족수·자녀수·징수비율), 급여계산 전 사원별 일할/변동상여/기타공제 입력 표, 15개 상세 항목 급여명세서 모달 보강
- `tests/hr-tax-acc2.cjs`: 2026-07/08/09 실명세서 구조 0원 일치 검증, 다자녀/부양가족 1~4인 간이세액표 검증, HTTP API 정밀 왕복 테스트 추가
- `evidence/release-validation.json`: `check-release.cjs` 해시 매니페스트 갱신

## 검사

- **`Rea_ERP` 빌드·릴리스 검증**: `npm run build` (`worker_bytes: 2918838`, `embedded_assets: 80`), `node scripts/check-release.cjs` (`status: passed`, `checks: 4`) 통과
- **전 모듈 단위·통합·PG 테스트**: `node --test` **72/72 통과** (`tests/hr-tax-acc2.cjs` 신규 0원 일치 테스트 포함) + `node tests/menu-core.cjs` **10/10 통과**
- **MOA 보안 린트 및 상태**: `python scripts/work_status.py` (종료 `0`), `bash scripts/security_lint.sh` 확인(`deploy/production-state.json` 미수정)
- **실제 HTTPS E2E (`https://moa.qaredi.com/erp/`, 합성 Admin `synth_hrprec_test` 검증 후 삭제)**:
  - 합성 사원 `E902`(포괄기본급+고정OT+직책+식대, 공단 고지 보수월액) 등록 후 `2026-07` 계산 → `gross=3,975,000`, `np=177,930`, `hi=136,560`, `ltc=17,940`, `ei=34,180`, `tax=163,920`, `ltax=16,390`, `deduct=546,920`, `net=3,428,080` (**0원 오차**)
  - `2026-09` (`29/30` 일할 + 변동상여 `2,150,000` + 기타공제 `150,000`) 계산 → `base=3,223,008`, `ot=281,159`, `allow=2,488,334`, `gross=5,992,501`, `np=177,930`, `hi=136,560`, `ltc=17,940`, `ei=34,180`, `tax=444,860`, `ltax=44,480`, `other_deduct=150,000`, `deduct=1,005,950`, `net=4,986,551` (**0원 오차**)
  - 검증 종료 후 DB 정리 확인 (`hr_employees=0`, `hr_payroll_runs=0`, `synth_users=0`)
- **미검증 항목**: 브라우저 화면에서 직접 클릭하는 UI 동작 확인, 실물 모바일 뷰, 연말정산·퇴직정산 세액 실데이터 대조

## 서버 적용

- DB 변경: `db/migrations/2026-12-04_erp_hr_payroll_precision.sql` 적용 완료 (`erp.hr_employees` 9개 컬럼 추가, `rea_erp_app` 조회 권한 확인)
- 서비스: `rea-erp.service` 재기동(`active`, `http://127.0.0.1:8781/__rea/health` `200`)
- 실패 시 대응: `ALTER TABLE ... ADD COLUMN IF NOT EXISTS` 추가 전용 변경으로 기존 데이터 손실 없음. 롤백 시 `Rea_ERP` 직전 커밋(`b9525b3`) 복귀 후 `npm run build` 및 `rea-erp.service` 재기동

## 배포 결과 (서버에서만 작성)

원격 통합 규칙(`AGENTS.md`)에 따라 `deploy/production-state.json`은 갱신하지 않았다.

# ERP Phase 2~4: 관리(인사·근태·급여·4대보험) · 세무(부가세·원천세·법인세·퇴직충당) · 회계 II(고정자산·예산·계약·어음) 구현

- 상태: 클라우드·로컬 통합 검증 완료 (`deploy/production-state.json` 미갱신 — 원격 서버 통합 인계 규칙 준수)
- 작업 브랜치: MOA `cloud/erp-module` / `Rea_ERP` `feat/moa-module-sso` (`/srv/rea-erp`)
- 기준 main 커밋: MOA `5a309ed` (`cloud/erp-module` 직전 커밋, 기준 `main` `64cc21c`) / `Rea_ERP` `b696682` (`feat/moa-module-sso` Phase 1 커밋)
- 후보 커밋: 인계 시 `git log -n 1`로 확인
- 담당 환경: 클라우드(Windows 작업트리) + 로컬 WSL2 런타임(`Ubuntu-24.04`)

## 목적과 범위

이카운트 ERP의 `관리`(`top=6`), `세무`(`top=7`), `회계 II`(`top=5`) 및 고정자산·부가기능(`top=4`) 전반을 `https://moa.qaredi.com/erp/`에 구현해 **Phase 1~4 전체 ERP 기능**을 완성했다. 기존 MOA `public.users`와 독립된 `erp` 스키마 마스터 분리 원칙, Excel/CSV 및 외부 API 연동 병행 원칙을 유지했다.

### MOA 저장소 변경 파일 (`cloud/erp-module`)
- `db/migrations/2026-12-03_erp_phases_2_3_4.sql`: `erp.hr_employees`, `hr_payroll_items`, `hr_attendance`, `hr_payroll_runs`, `hr_payroll_lines`, `hr_insurance_filings`, `tax_other_incomes`, `tax_returns`, `tax_checklists`, `acc_fixed_assets`, `acc_budgets`, `acc_cash_plans`, `acc_contracts`, `acc_notes` 14개 테이블 생성 및 `rea_erp_app`/`tbox_backup` 권한 부여
- `docs/work-items/erp-phases-2-3-4.md`: 본 작업 기록서

### `Rea_ERP` 저장소 변경 파일 (`/srv/rea-erp`, `feat/moa-module-sso`)
- `drizzle/0003_phases_2_3_4.sql`: SQLite용 Phase 2~4 14개 테이블 스키마 추가
- `dist/accounting-core.js`: `2130 감가상각누계액`(`asset`/`credit`/`contra_fixed`), `8180 감가상각비`(`expense`/`debit`/`opex`) 추가(총 60개 기본 계정), `computeArApAging`, `computeMonthlyDepreciation`, `computeBudgetVsActual`, `computeCashForecast` 추가, `computeBalanceSheet` 차감계정(`normal_side === 'credit'`) 부호 반전 보정
- `dist/hr-core.js`, `worker/hr-service.cjs`, `dist/hr-ui.js`: 사원등록·10개 기본 수당/공제 항목 시드·근태/연차·일용직·4대보험/원천세 급여계산·급여대장 회계전표 자동 반영(`/api/hr/*`, `top=6`)
- `dist/tax-core.js`, `worker/tax-service.cjs`, `dist/tax-ui.js`: 부가세 신고서(불공제 제외 집계)·사업(3.3%)/기타(8.8%) 소득 등록 및 자동분개·원천징수이행상황신고서·법인세 체크리스트 및 재무 요약·퇴직금/충당금 추계(`/api/tax/*`, `top=7`)
- `worker/accounting-service.cjs`, `dist/accounting-ui.js`: 고정자산/감가상각 자동전표·예산 대 실적·자금계획·정기계약 일괄청구(매출전표 생성)·어음/수표·채권/채무 연령분석(`/api/accounting/fixed-assets*`, `/budgets`, `/cash-plans`, `/contracts*`, `/notes`, `/reports/ar-ap-aging`, `/reports/budget-vs-actual`, `/reports/cash-forecast`, `top=4`/`top=5`)
- `dist/self-core.js`, `worker/index.js`, `scripts/build-worker.cjs`, `dist/index.html`, `dist/app.js`: `hr.read`/`hr.write`/`tax.read`/`tax.write` 권한 추가 및 라우터/번들/UI 연결
- `tests/hr-tax-acc2.cjs`: `HrCore`, `TaxCore`, Phase 2~4 HTTP E2E 및 PostgreSQL `erp.*` 왕복 테스트
- `evidence/release-validation.json`: `check-release.cjs` 해시 매니페스트 갱신

## 검사

- **`Rea_ERP` 빌드·릴리스 검증**: `npm run build` (`worker_bytes: 2889492`, `embedded_assets: 80`) 및 `node scripts/check-release.cjs` (`status: passed`, `checks: 4`) 통과
- **Phase 1~4 통합 테스트 (`tests/hr-tax-acc2.cjs`, `accounting-core.cjs`, `moa-sso-subpath.cjs`, `auth.cjs`, `self-auth.cjs`, `self-settings.cjs`, `self-policy.cjs`, 실 DB `REA_PG_URL` 포함)**: **71/71 통과** (0 실패) + `tests/menu-core.cjs` **10/10 통과**
- **MOA 보안 린트 및 상태**: `bash scripts/security_lint.sh` (`결과: 통과 (금지 패턴 0건)`), `python scripts/work_status.py` (종료 `0`, `deploy/production-state.json` 미수정)
- **PostgreSQL `tbox_re` 격리**: `community=89`, `erp=29`, `public=48` 테이블 확인; `rea_erp_app`의 타 스키마 접근 차단(`permission denied`) 유지
- **실제 HTTPS E2E (`https://moa.qaredi.com/erp/`, 합성 Admin 계정 검증 후 삭제)**:
  - 정적 자산 `hr-core.js`, `hr-ui.js`, `tax-core.js`, `tax-ui.js`, `accounting-core.js`, `accounting-ui.js` → 모두 HTTP `200`
  - Phase 2 HR: `/api/hr/employees` 등록, `/api/hr/bootstrap` (`10`개 급여항목·사원 `1`명), `/api/hr/payroll-runs/calculate`, `/api/hr/payroll-runs/post-journal` → 모두 `200`
  - Phase 3 세무: `/api/tax/other-incomes` (`business_33` 1,000,000원 및 자동전표), `/api/tax/withholding-return` (`grandTotalTax=205,780`), `/api/tax/checklists`, `/api/tax/corporate-summary`, `/api/tax/vat-return` → 모두 `200`
  - Phase 4 회계 II: `/api/accounting/bootstrap` (`60`개 계정 시드), `/api/accounting/fixed-assets` 및 `/depreciate` (100,000원 자동상각), `/api/accounting/budgets` 및 `/reports/budget-vs-actual`, `/api/accounting/contracts` 및 `/bill` (1,100,000원 청구전표), `/api/accounting/notes`, `/api/accounting/reports/balance-sheet` (`totalAssets=-3,618,060 == totalLiabilitiesAndEquity=-3,618,060`, `balanced: true`) → 모두 `200`
  - 검증 종료 후 합성 테스트 데이터 정리 확인 (`acc_accounts=60`, `hr_payroll_items=10`, `acc_journals=0`, `hr_employees=0`, `acc_fixed_assets=0`, `tax_other_incomes=0`, `synth_p234_test=0`)
- **미검증 항목**: 브라우저에서 사람 손으로 클릭해 보는 화면별 인터랙티브 UI 확인, 실물 휴대폰/Windows 앱 내장 뷰 점검, 외부 API 사업자(CODEF/팝빌/바로빌) 실운영 인증키 송수신

## 서버 적용

- DB 변경: `db/migrations/2026-12-03_erp_phases_2_3_4.sql` 적용 완료 (`erp` 스키마 14개 테이블 추가 → 총 29 테이블, `acc_accounts` 60개·`hr_payroll_items` 10개 시드)
- 서비스: `rea-erp.service` 재기동(`active`, `http://127.0.0.1:8781/__rea/health` `200`)
- 실패 시 대응: 기존 `public`, `community`, Phase 1 테이블 데이터 무변경. 신규 기능 롤백 시 `Rea_ERP` Phase 1 커밋(`b696682`)으로 복귀 후 `npm run build` 및 `rea-erp.service` 재기동 (신규 `erp` 테이블 삭제/초기화 불필요)

## 배포 결과 (서버에서만 작성)

원격 통합 규칙(`AGENTS.md`)에 따라 `deploy/production-state.json`은 갱신하지 않았다.

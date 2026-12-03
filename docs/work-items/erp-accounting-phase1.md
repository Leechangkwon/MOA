# ERP Phase 1: 회계 I 핵심 원장 · 전표 · 계좌/카드 CSV+API 연동 · 홈택스 비교 · 재무제표

- 상태: 클라우드·로컬 통합 검증 완료 (`deploy/production-state.json` 미갱신 — 원격 서버 통합 인계 규칙 준수)
- 작업 브랜치: MOA `cloud/erp-module` / `Rea_ERP` `feat/moa-module-sso` (`/srv/rea-erp`)
- 기준 main 커밋: MOA `4e673fc` / `Rea_ERP` `e6daeb0`
- 후보 커밋: 인계 시 `git log -n 1`로 확인
- 담당 환경: 클라우드(Windows 작업트리) + 로컬 WSL2 런타임(`Ubuntu-24.04`)

## 목적과 범위

이카운트 ERP의 `회계 I` 실무 구조와 Q&A·온라인매뉴얼·동영상강좌 분석을 바탕으로, `https://moa.qaredi.com/erp/`에 **Phase 1 회계 I 핵심 기능**(단일 PostgreSQL `tbox_re` `erp` 스키마 기반)을 구현하고 비전공자용 실무 가이드·분개 도우미를 내장했다.

### MOA 저장소 변경 파일 (`cloud/erp-module`)
- `db/migrations/2026-12-03_erp_accounting_phase1.sql`: `erp.acc_accounts`, `acc_partners`, `acc_bank_accounts`, `acc_cards`, `acc_journals`, `acc_journal_lines`, `acc_vat_vouchers`, `acc_feeds`, `acc_period_locks`, `acc_api_connections` 10개 테이블 추가 전용 생성 및 `rea_erp_app`/`tbox_backup` 권한 부여
- `docs/work-items/erp-accounting-phase1.md`: 본 작업 기록서

### `Rea_ERP` 저장소 변경 파일 (`/srv/rea-erp`, `feat/moa-module-sso`)
- `drizzle/0002_accounting_phase1.sql`, `scripts/pg-d1.cjs`, `scripts/sqlite-d1.cjs`: SQLite 스키마 동등성 및 양 DB 트랜잭션 헬퍼(`tx(fn)`) 추가
- `dist/accounting-core.js`: 표준 계정과목표(58개)·부가세유형(불공제 포함)·12종 실무 분개 가이드·복식부기 검증·자동분개 빌더·시산표/손익계산서/재무상태표/자금일보/원장/채권채무 계산·홈택스 4분류 대조·CSV 파서/내보내기
- `worker/accounting-service.cjs`, `worker/index.js`, `scripts/build-worker.cjs`, `scripts/runtime-config.cjs`, `scripts/standalone-server.cjs`, `dist/self-core.js`: `/api/accounting/*` 전표·마감잠금·CSV/API 피드·재고회계반영·홈택스 비교·외부 API 연결(`CODEF`/`팝빌`/`바로빌`/`Webhook`, 비밀키는 `ACCOUNTING_SECRETS`로만 격리 주입)·재무제표 API 및 권한(`accounting.read`/`accounting.write`) 추가
- `dist/accounting.css`, `dist/accounting-ui.js`, `dist/index.html`, `dist/app.js`: `top=4`(`회계 I`) 전체 메뉴 화면, CSV/외부 API 연동 UI, 실무 가이드/분개 도우미 드로어 연결
- `tests/accounting-core.cjs`: 복식부기·불공제·CSV/홈택스 대조·Worker API·마감·권한 및 PostgreSQL 트랜잭션 검증 테스트
- `evidence/release-validation.json`: `check-release.cjs` 해시 매니페스트 갱신

## 검사

- **`Rea_ERP` 빌드·릴리스 검증**: `npm run build` (`worker_bytes: 2711982`, `embedded_assets: 76`) 및 `node scripts/check-release.cjs` (`status: passed`, `checks: 4`) 통과
- **회계·인증·SSO 통합 테스트 (`tests/accounting-core.cjs`, `moa-sso-subpath.cjs`, `auth.cjs`, `self-auth.cjs`, `self-settings.cjs`, `self-policy.cjs`, 실 DB `REA_PG_URL` 포함)**: **67/67 통과** (0 실패) + `tests/menu-core.cjs` **10/10 통과**
- **MOA 보안 린트 및 상태**: `bash scripts/security_lint.sh` (종료 `0`), `python scripts/work_status.py` (종료 `0`, `deploy/production-state.json` 미수정)
- **PostgreSQL `tbox_re` 격리**: 테이블 수 `community=89`, `erp=15`, `public=48`; `rea_erp_app`의 `public.users`/`community.pages` 접근 거부(`permission denied`) 유지
- **실제 HTTPS E2E (`https://moa.qaredi.com/erp/`, 합성 Admin 계정 검증 후 삭제)**:
  - `GET /erp/accounting.css`, `/erp/accounting-core.js`, `/erp/accounting-ui.js` → 모두 `200`
  - `GET /erp/api/accounting/bootstrap` → `200` (`seeded_accounts=58`)
  - `POST /erp/api/accounting/journals` (`sales` 1,000,000+100,000 / `expense` 50,000) → `200`
  - `GET /erp/api/accounting/reports/trial-balance`, `/income-statement`, `/balance-sheet` → 모두 `200` (`balanced: true`, `totalRevenue=1,000,000`, `totalExpense=50,000`, `netIncome=950,000`, `totalAssets=1,050,000 == totalLiabilitiesAndEquity`)
  - 검증 종료 후 합성 테스트 전표/계정 정리 확인 (`erp.acc_journals=0`, `erp.acc_accounts=58`, `synth_acc_verify=0`)
- **미검증 항목**: 외부 중계 사업자(CODEF/팝빌/바로빌) 실계정 API 키를 넣은 실전 스크래핑 송수신, Phase 2(관리)·Phase 3(세무)·Phase 4(회계 II) 구현

## 서버 적용

- DB 변경: `db/migrations/2026-12-03_erp_accounting_phase1.sql` 적용 완료 (`erp` 스키마 10개 테이블 추가, `erp.acc_accounts` 58개 기본 계정 시드)
- 서비스: `rea-erp.service` 재기동(`active`, `http://127.0.0.1:8781/__rea/health` 200 OK)
- 실패 시 대응: 기존 `app_state`/`gateway_state`/`public`/`community` 테이블 무변경. 신규 UI/API 롤백 시 `Rea_ERP` 이전 커밋(`e6daeb0`) 복귀 후 `rea-erp.service` 재기동

## 배포 결과 (서버에서만 작성)

원격 통합 규칙(`AGENTS.md`)에 따라 `deploy/production-state.json`은 갱신하지 않았다.

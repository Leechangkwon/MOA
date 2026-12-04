# erp-moa-scale-parity

- 상태: 클라우드 검증 완료·서버 검증 대기
- 작업 브랜치: `MOA` `cloud/erp-module` / `Rea_ERP` `feat/moa-module-sso`
- 기준 커밋: `MOA` `67df49c` / `Rea_ERP` `6c8693a`
- 후보 커밋: `Rea_ERP` `f1eea62` / `MOA` 후속 커밋 (커밋 전 기록)
- 담당 환경: 클라우드 (로컬 WSL2 `rea-erp.service` 재시작 + `/srv/moa/public/assets` 반영 및 HTTPS 모의 검증 포함)

## 목적과 범위

MOA 본체(`/tbox/`, `/community/`) 대비 ERP(`/erp/`) 화면이 전반적으로 작게 보이고(`12px` 글꼴·`36px` 상단 칩·`max-width` 중앙 정렬), MOA 내부 좁은 폼 화면(`/tbox/reauth` 등)의 폭(`400px` vs `460px` vs 풀폭)이 페이지마다 달라 보이던 문제를 MOA 단일 규격으로 통일했다.

- **ERP 기본 글꼴·헤더·2-패널 크기 통일 (`Rea_ERP` `dist/styles.css`, `dist/index.html`, `dist/auth.css`)**:
  - 기본 폰트 및 크기: MOA `--font` 시스템 글꼴 패밀리 + **`14px`** (`line-height: 1.5`, `word-break: keep-all`)
  - 상단 헤더: 높이 `64px`, `#moa-apps-btn`·`.account-actions` 높이 **`44px`**, 앱 스위처 SVG `20×20px`, `auth.css`의 `11px` 덮어쓰기 제거(`.auth-status` `14px`)
  - 2-패널 사이드바: MOA `--rail-w`/`--sidebar-w`와 동일한 **`64px` 레일 + `240px` 패널**, 메뉴 항목 **`14px`**
  - 본문 영역: `#dashboard` · `#menu-page`를 MOA `.main`과 동일한 **좌측 정렬 풀폭(`max-width: none; padding: 28px 32px 40px`)** 및 `24px` 페이지 제목으로 통일
- **ERP 모듈별 CSS(`accounting.css`, `inventory.css`, `self.css`) 스케일 통일**:
  - 회계·인사·세무(`.acc-*`), 재고(`.inventory-page`, `.inventory-app`), Self-Customizing(`.self-app`)의 입력창·버튼 높이를 `34~36px`, 글자 크기를 `13~14px`, 제목을 `16~24px`로 상향 통일
- **MOA 본체 좁은 폼 폭 통일 (`MOA` `public/assets/app.css`, `public/assets/moa.css`)**:
  - 셸 본문 내 `.main > .panel--narrow`(`/tbox/reauth`, `#forced-gate`)와 `.moa-setup-card .form`(`/tbox/consent` 등)의 최대 폭을 **`560px`** 로 통일

변경 파일:
- `Rea_ERP` (`f1eea62`): `DESIGN.md`, `dist/index.html`, `dist/styles.css`, `dist/auth.css`, `dist/accounting.css`, `dist/inventory.css`, `dist/self.css`, `evidence/release-validation.json`
- `MOA`: `public/assets/app.css`, `public/assets/moa.css`, `docs/work-items/erp-moa-scale-parity.md`

범위 밖 후속 작업:
- `deploy/production-state.json`은 `AGENTS.md` 규칙에 따라 수정하지 않음.

## 검사

- `npm run build` (`Rea_ERP`): 통과 (`worker_bytes: 2996422`, `embedded_assets: 81`)
- `node scripts/check-release.cjs`: 통과 (`status: "passed"`, `version: "0.53.0"`, `checks: 5`, 증거: `evidence/release-validation.json`)
- `node --test tests/work-tabs.cjs tests/hr-tax-acc2.cjs tests/accounting-core.cjs tests/moa-sso-subpath.cjs tests/auth.cjs tests/self-auth.cjs tests/self-settings.cjs tests/self-policy.cjs`: 통과 (`73 passed, 0 failed`, `tests/work-tabs.cjs` 17개 검증 포함)
- `node tests/menu-core.cjs`: 통과 (`checks: 10`, `menu_count: 759`)
- 서비스 및 로컬 헬스체크: `rea-erp.service` `active`, `http://127.0.0.1:8781/__rea/health` `200`
- 실제 HTTPS 검증 (`https://moa.qaredi.com`, 합성 Admin 세션 생성·종료 시 삭제):
  - `GET /tbox/assets/app.css`, `/tbox/assets/moa.css`: `.main > .panel--narrow` 및 `560px` 규칙 반영 확인
  - `GET /erp/` (`200`), `/erp/styles.css`, `/erp/auth.css`, `/erp/accounting.css`, `/erp/inventory.css`, `/erp/self.css` 모두 MOA 스케일 토큰 포함 확인
  - 종료 후 합성 계정 잔여 건수 `synth_users = 0` 확인
- `python scripts/work_status.py` & `bash scripts/security_lint.sh`: 통과 (금지 패턴 0건)
- 미검증 항목: 사용자 실제 브라우저(`Ctrl + Shift + R` 후) 시각 비교 및 실물 모바일/Windows 화면 확인.

## 서버 적용

- DB 변경: 없음
- 패키지/설정/cron/서비스: `rea-erp.service` 재시작 및 `/srv/moa/public/assets/{app.css,moa.css}` 파일 교체·권한 부여(`chmod a+r`) 완료 (`moa-server` Rust 바이너리 재빌드 불필요)
- 기존 데이터 보존과 충돌 판정: 데이터·권한·기능 로직 무변경, CSS/아이콘 크기 변경만 포함
- 모의 적용과 실제 HTTPS 확인: 로컬 테스트 73개 + `check-release` + 실제 HTTPS 정적/프록시 CSS 응답 확인 완료
- 실패 시 대응: `Rea_ERP` `git checkout 6c8693a` + `npm run build && systemctl restart rea-erp.service`, `MOA` `git checkout 67df49c -- public/assets/app.css public/assets/moa.css` 복사. DB 변경 없음.

## 배포 결과 (서버에서만 작성)

(클라우드 작업 단계이므로 미작성. 사용자 실브라우저 검증 후 통합 시 갱신.)

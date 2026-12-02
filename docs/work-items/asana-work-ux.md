# MOA 「내 업무」 Asana 워크플로 개선 (`cloud/asana-work-ux`)

Windows 앱은 같은 웹 화면과 계정을 사용한다. 구현은 [Windows 클라이언트](../../clients/windows/), 재현·검수·실행 방법은 [Windows 앱 인계서](moa-windows-app.md)에 있다.

- 상태: 구현 및 서버 검증 완료 (`cloud/asana-work-ux` 브랜치, `deploy/production-state.json` 미갱신)
- 작업 브랜치: `cloud/asana-work-ux`
- 기준 커밋: `403339772d43a5979b933b60669ccc5533f99255` (`cloud/rust-moa`)
- 담당 환경: Windows 저장소 + 로컬 WSL2 Ubuntu-24.04 `/srv/moa`

## 목적과 범위

바탕화면 Asana 인계 패키지(`moa-asana-handoff`)의 워크플로와 실측 UI 구조를 모아(MOA) 순수 Rust 업무 모듈에 단계적으로 반영한다.

- **포함 범위 (`M0`~`M3`)**:
  - `M0`: 기존 Rust 업무·페이지 API 계약 정합화(`my_tasks`, `pages_get`, `pages_properties`, `pages_create`, `pages_list`) 및 추가 전용 DB 스키마·권한 마이그레이션
  - `M1` (P0): 목록 37px(모바일 44px) 행 밀도 & 인라인 편집(제목·담당·마감), 520~700px 오른쪽 작업 상세 폭 및 닫기/뒤로가기 상태·스크롤·포커스 복원, 협업 참여자, 승인 결정 바, `X-Idempotency-Key` 멱등성, 업무 홈 위임 작업 위젯 및 접기 상태 유지
  - `M2` (P1): 전용 수신함(`/community/inbox`, 4탭), 내 작업 5탭(`목록`·`보드`·`달력`·`대시보드`·`지식`) 및 개인 섹션(`due`/`personal`/`project`)·KST 주/월 캘린더, 프로젝트 구성 탭 바(11종)·마지막 방문 탭 기억·목록 도구 막대(필터/다중 정렬/그룹/옵션/이 보기 검색)
  - `M3` (P2): 멀티홈 다중 프로젝트 배치, 작업 선후행 종속(FS/SS/FF/SF)·순환 차단·자동 일정 이동·SVG 간트/기준선·날짜 없음 목록, 대시보드 KPI·차트·포트폴리오 위젯, 다중 선택(`Shift+클릭`) 일괄 실행, 작업 복제 및 CSV 내보내기
- **범위 밖 후속 작업**:
  - 전사 목표(OKR·전략 맵), 근무시간 기록표·사용자 요율·예산, 전사 워크로드/수용량 계획, AI Meetings 자동 녹취, 이미지/PDF 핀 교정(Proofing), Jira/Salesforce/BI 양방향 동기화, Service/Client/Command/StackAI
- **변경 파일**:
  - DB: `db/migrations/2026-12-02_asana_work_ux.sql`, `db/community/schema.sql`, `db/community/grants.sql`
  - Rust: `rust/crates/moa-community/src/{lib,shared_sql,pages_handlers,work_asana_handlers,databases_handlers,db_props,comments_notify,shell_views,work_docs}.rs`, `rust/crates/moa-web/src/shell.rs`
  - Frontend: `public/assets/app.css`, `public/assets/community/{community.css,editor.js,work.js,database.js,calendar.js,dashboard.js,inbox.js,project-tabs.js,gantt.js,page.js,editor-runtime.js,editor-schema.js,suggestions.js,table-editor.js,templates.js}`, `public/assets/messenger.js`
  - UI/레이아웃 개편 (2차, `cloud/asana-work-ux` 후속 커밋):
    - 사이드바 수신함(`#nav-work-inbox`) `<template id="tpl-icon-inbox">` 복구(`moa-web/src/shell.rs`)
    - 업무 홈(`/community/`): 중앙 히어로 + 날짜·통계 알약(`#work-home-stats`) + 2열 Asana 위젯 그리드(`.asana-home-grid`: 내 작업 `[예정|기한 초과|완료됨]` 서브탭, 내 프로젝트, 내가 배정한 작업, 수신함 활동 미리보기)
    - 내 작업(`/community/my-tasks`): 3단 Asana 계층(헤더 → 36px 탭 바 → 48px 도구막대), 기본 `개인 섹션`(`personal`) 5열 스프레드시트 격자(`.asana-sheet`: 작업 이름·마감일·프로젝트·상태 알약·섹션 이동), 보드 카드 완료 체크·인라인 추가 지원
    - 프로젝트(`/community/p/{id}`): 레거시 DB 바 숨김(`.db-legacy-head`), 탭 바 아래 `#project-toolbar-slot` 고정 배치, 동기 `목록` 기본 뷰 선택(첫 페인트 표 깜빡임 제거), `개요` 첫 탭·`+ 탭 추가` 통일, 섹션 추가 API 페이로드(`{ options, version }`) 및 묶기(`섹션`/`상태`/`담당자`) 연동, 5열 스프레드시트 세로 격자선·인라인 상태 알약(`.asana-status-pill`), 우측 Split 패널 Sticky 헤더(`56px`) 및 `[✓ 완료 표시]`/`[✓ 완료됨]` 강조 버튼(`.asana-complete-btn`)
  - UI/디자인 지침 보완 — 고정 슬롯 대시보드 · 공간 항상성 (3차):
    - `DESIGN.md`: `2.41 고정 슬롯 대시보드 · 공간 항상성` 신설, 6장 체크리스트 및 8장 변경 이력 추가
    - `rust/crates/moa-community/src/shell_views.rs`: 업무 홈 4개 위젯(`tasks`, `projects`, `delegated`, `inbox`)의 개별 `접기` 아코디언 제거, 3구역 고정 구조(`.asana-widget__head`, `.asana-widget__body`, `.asana-widget__foot`), 헤더 `전폭/반폭` 전환(`data-widget-span`), 상단 `위젯 설정` 버튼(`#work-home-layout-btn`) 및 native `<dialog id="work-home-layout-dialog">` 추가
    - `public/assets/community/community.css`: `--widget-h-md: 360px` / `--widget-h-sm: 220px` 고정 높이 슬롯, `scrollbar-gutter: stable` 본문 단독 스크롤, 반폭(`:not(.is-wide)`) 한 줄 3요소 열 예산(제목 우선 ≥60%), `tabular-nums`, 모바일(`<720px`) 단일 열 폴백 및 44px 터치 대상
    - `public/assets/community/work.js`: `docSpaceLabel`·`assignedByLabel` 추가로 `doc_space`/`assigned_by` `[object Object]` 직렬화 결함 수정, 행 툴팁(`line.title`) 보강, 목록 제한 상향(`25`·`15`), 바닥 요약 갱신, 계정별 `localStorage`(`moa:work-home-layout:v1:<user>`) 위젯 배치 제어·최소 1개 노출 가드·기본 복원 구현
    - JS 자산 해시 갱신 (`ad7640be7e1d`): `public/assets/community/{dashboard,database,editor-runtime,editor,gantt,page,suggestions,table-editor,templates,work}.js`, `public/assets/messenger.js`
  - **Windows PC 앱 (`MoaWork` 0.2.0) 마무리 및 웹 연동 (후속)**:
    - `public/assets/community/work.js`: 빠른 작성 빈 제목 제출 비활성화 + 초안별 `X-Idempotency-Key` 유지, `BroadcastChannel('moa:work-sync')` 다중 탭 실시간 생성·수정·완료·삭제 반영, 브라우저 작업 상세 `더보기`의 `PC 앱에서 열기`(`moawork://open?url=...`) 추가, `?focus=comments` 비동기 댓글 로딩 후 스크롤 보정(JS 자산 해시 `5fb09744e3dc`).
    - `clients/windows/` + `tests/windows-client/`: `moawork:` 프로토콜 등록(`ProtocolRegistrar.cs`) 및 단일 인스턴스 딥링크 라우팅, 다중 모니터 이탈 복구·설정 저장(`DesktopSettings.cs`), 오프라인 복구 UI(`WorkPage.cs`), 트레이 내 작업 미니 창(`TrayPopupForm.cs`), UTC 벽시계 집중 타이머(`FocusTimer.cs`), 집중 중 알림 보류·미리 보기 분리·로그아웃/계정 전환 시 기록 초기화(`Notifications.cs`, `MainWindow.cs`), 설정 대화상자(`DesktopSettingsDialog.cs`).
    - 상세 구현·빌드·검수 기록은 [Windows 앱 인계서](moa-windows-app.md)에 기록했다.
  - **프로젝트 자동화 규칙 빌더·엔진 (후속)**:
    - Asana 스타일 `[구축 | 활동]` 규칙 빌더, 인라인 섹션 생성, 동기 단일 패스 실행 엔진, 좌하단 실행 토스트(`735b1e51e9fc`) 구현 및 검증 기록은 [프로젝트 자동화 규칙 인계서](project-automation-rules.md)에 기록했다.

## 검사

- **Rust 단위/통합 테스트 (3차 최종)**: `RUSTFLAGS="-D warnings" cargo test --workspace` — 종료 0 (`111 passed; 0 failed`: `moa-community` 48, `moa-core` 38, `moa-db` 0, `moa-mcp` 9, `moa-server` 4, `moa_cli` 1, `moa-web` 11)
- **릴리스 빌드 (3차 최종)**: `cargo build --release --bins` — 종료 0
- **보안·정적 린트**: `bash /srv/moa/scripts/security_lint.sh /srv/moa` — 종료 0 (`금지 패턴 0건`)
- **JS 자산 해시·위키·정합성**:
  - `/usr/local/bin/moa_cli asset-version --check --root /srv/moa` — 종료 0 (`부품 버전 ad7640be7e1d · ProseMirror 버전 48553ed948f7 · 파일 50개 · 상대 import 100개 · 폴더 밖 진입 1개`)
  - `/usr/local/bin/moa_cli wiki-check --root /srv/moa` — 종료 0 (`통과, 글 71편`)
  - `/usr/local/bin/moa_cli consistency-check --strict` — 종료 0 (`DB 행 179개 / 저장소 파일 131개 / 검사 265건 · 불일치 0건`)
- **격리 DB(`tbox_re_layout_test`, `127.0.0.1:18080`) Playwright E2E 레이아웃 안정성 검증 (3차 최종)**:
  - 데스크톱 `1440×900`: 4개 위젯 모두 `360px` 고정 높이(`top: 264/640`, `width: 568px`), `예정`(`scrollHeight 603 > clientHeight 222`) ↔ `기한 초과` ↔ `완료됨` 탭 전환 시 4개 카드 `getBoundingClientRect()` 변동 `0px`, `[object Object]` 노출 `0건`, 반폭 작업 제목 최소 폭 `282.2px`, `전폭`(`1152px`) 전환 및 `위젯 설정` 순서·폭 변경 새로고침 후 `localStorage` 복원·초기화 통과, 앱 JS `pageerror` `0건` (격리 HTTP 환경의 passkey WebAuthn 503 제외)
  - 모바일 `390×844`: 가로 오버플로우 `0px` (`scrollWidth 390 == innerWidth 390`), `[object Object]` `0건`
  - 검증 후 임시 서버·`tbox_re_layout_test` DB·임시 파일 정리 완료
- **격리 DB(`tbox_re_asana_test`) 2차 수용 검증 (기준선 유지)**:
  - `2026-12-02_asana_work_ux.sql` 2회 연속 적용(`ON_ERROR_STOP=1`) + `db/community/grants.sql` + 최소 권한 거부(`SET ROLE tbox_app`) + HTTP 시나리오 `01~10 PASS`
- **실서버(`127.0.0.1:8080` & `https://moa.qaredi.com`) 스모크**:
  - `moa-rust.service` `active`, `tbox_re` DB 행 보존(`11|108|14|6|1|0|156|18|3`), `https://moa.qaredi.com/tbox/login`, `/tbox/assets/community/community.css?v=ad7640be7e1d`, `/tbox/assets/community/work.js?v=ad7640be7e1d` HTTP `200` 및 신규 규칙/함수 서빙 확인
- **미검증 항목**:
  - 실물 모바일 단말(Android/iOS) · Safari · OS 글자 확대 · 스크린리더 실검증 미실시
  - 로그인 상태 실서버(`https://moa.qaredi.com/community/`) 브라우저 시각 확인은 사용자 세션 범위라 격리 합성 DB(`127.0.0.1:18080`) Playwright 검증으로 대체함

## 서버 적용

- **백업**: `bash /srv/moa/scripts/backup_db.sh` (`db-20261202-1104.dump.gpg`, 6,654,192 bytes) & `bash /srv/moa/scripts/verify_backup.sh` (`통과 (검증 2건, 문제 0건)`)
- **DB 변경**: `tbox_re`에 `db/migrations/2026-12-02_asana_work_ux.sql` (`-v ON_ERROR_STOP=1`) 및 `db/community/grants.sql` 적용 완료
- **설정/바이너리/서비스**: `/srv/moa/rust/.env` (`0640 root:tbox-php`) 재구성(회전된 `tbox_app`/`tbox_perm` 및 시크릿), `/usr/local/bin/{moa-server,moa_cli,moa_admin}` 교체 후 `moa-rust.service` 재시작 (`active`)
- **데이터 보존 확인**: `tbox_re` 업그레이드 전·후 핵심 행 수 일치 (`11|111|45|18|106|9|23|7|12`)
- **실패 시 대응**: 추가 전용 스키마·새 테이블을 삭제하지 않고 이전 바이너리·자산으로 복귀 가능.

## 배포 결과

- *(운영 `deploy/production-state.json`은 사용자 확인/최종 배포 규칙에 따라 수정하지 않고 유지함)*

# MOA 「내 업무」 Asana 워크플로 개선 (`cloud/asana-work-ux`)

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

## 검사

- **Rust 단위/통합 테스트**: `RUSTFLAGS="-D warnings" cargo test --workspace` — 종료 0 (`111 passed; 0 failed`: `moa-community` 48, `moa-core` 38, `moa-db` 0, `moa-mcp` 9, `moa-server` 4, `moa_cli` 1, `moa-web` 11)
- **릴리스 빌드**: `cargo build --release --bins` — 종료 0
- **보안·정적 린트**: `bash /srv/moa/scripts/security_lint.sh /srv/moa` — 종료 0 (`금지 패턴 0건`)
- **JS 자산 해시·위키·정합성**:
  - `/srv/moa/rust/target/release/moa_cli asset-version --check --root /srv/moa` — 종료 0 (`부품 버전 a4bce7841434 · ProseMirror 버전 48553ed948f7 · 파일 50개 · 상대 import 100개 · 폴더 밖 진입 1개`)
  - `/usr/local/bin/moa_cli wiki-check --root /srv/moa` — 종료 0 (`통과, 글 71편`)
  - `/usr/local/bin/moa_cli consistency-check --strict` — 종료 0 (`불일치 0건`)
- **격리 DB(`tbox_re_asana_test`) 2회 멱등 마이그레이션 & 최소 권한 차단 & 시나리오 01~10**:
  - `2026-12-02_asana_work_ux.sql` 2회 연속 적용(`ON_ERROR_STOP=1`) + `db/community/grants.sql` 통과
  - `SET ROLE tbox_app` 거부 확인 (`project_messages` `DELETE`, `page_property_events`/`project_status_updates`/`portfolio_events` `UPDATE`·`DELETE` 모두 permission denied)
  - 임시 서버(`127.0.0.1:18080`) HTTP 수용 시나리오 `01~10` 전부 `PASS` (`ALL SCENARIOS 01-10 PASSED!`, 2차 개편 HTML DOM `tpl-icon-inbox`·`asana-home-grid`·`my-tasks-toolbar`·`my-tasks-head`·`personal selected`·`project-toolbar-slot`·`asana-sheet` 포함 확인)
- **실서버(`127.0.0.1:8080` & `https://moa.qaredi.com`) 스모크**:
  - 로컬 HTTP 12종 및 HTTPS `moa.qaredi.com` (`/tbox/login`, `app.css`, `community.css`, `work.js`, `database.js`) HTTP `200` 확인 및 `.asana-sheet`·`asana-complete-btn`·`project-toolbar-slot` 실제 서빙 확인
- **미검증 항목**:
  - `node --check`: Windows/WSL 환경 모두 `node` 바이너리가 없어 2차 개편 직후 단독 구문 검사는 미실행(`moa_cli asset-version --check`로 50개 모듈 import 스캔 통과)
  - 실물 모바일 단말(Android/iOS) 및 로그인 상태 실브라우저 시각·인터랙션 회귀(6개 테마, 터치 드래그, 간트 스크롤)는 헤드리스 HTTP 검증 범위 밖으로 미실시

## 서버 적용

- **백업**: `bash /srv/moa/scripts/backup_db.sh` (`db-20261202-1104.dump.gpg`, 6,654,192 bytes) & `bash /srv/moa/scripts/verify_backup.sh` (`통과 (검증 2건, 문제 0건)`)
- **DB 변경**: `tbox_re`에 `db/migrations/2026-12-02_asana_work_ux.sql` (`-v ON_ERROR_STOP=1`) 및 `db/community/grants.sql` 적용 완료
- **설정/바이너리/서비스**: `/srv/moa/rust/.env` (`0640 root:tbox-php`) 재구성(회전된 `tbox_app`/`tbox_perm` 및 시크릿), `/usr/local/bin/{moa-server,moa_cli,moa_admin}` 교체 후 `moa-rust.service` 재시작 (`active`)
- **데이터 보존 확인**: `tbox_re` 업그레이드 전·후 핵심 행 수 일치 (`11|111|45|18|106|9|23|7|12`)
- **실패 시 대응**: 추가 전용 스키마·새 테이블을 삭제하지 않고 이전 바이너리·자산으로 복귀 가능.

## 배포 결과

- *(운영 `deploy/production-state.json`은 사용자 확인/최종 배포 규칙에 따라 수정하지 않고 유지함)*

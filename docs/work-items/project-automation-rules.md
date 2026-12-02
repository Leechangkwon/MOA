# Asana 스타일 프로젝트 자동화 규칙 (Project Automation Rules)

- 상태: 클라우드 검증 완료·서버 검증 대기 (`cloud/asana-work-ux` 브랜치, `deploy/production-state.json` 미갱신)
- 작업 브랜치: `cloud/asana-work-ux`
- 기준 커밋: `7b51c88080f80e362b61da06b7e7fda37b1fe32b` (`cloud/asana-work-ux`)
- 담당 환경: Windows 저장소 + 로컬 WSL2 Ubuntu-24.04 `/srv/moa`

## 목적과 범위

사용자가 업로드한 Asana 프로젝트 자동화 규칙 빌더(`작업 완료 시 '업무(완료 후)' 섹션으로 이동`: `[구축 | 활동]`, `사용 중` 토글, `1. 트리거` → `2. 작업` 노드 카드, 좌하단 `⚡ N개의 자동화를 실행했습니다` 토스트)와 동일한 기능을 MOA 순수 Rust 업무 모듈에 처음부터 끝까지 구현한다.

- **포함 범위**:
  - **DB 스키마 & 최소 권한 (`db/migrations/2026-12-02_asana_work_ux.sql`, `db/community/schema.sql`, `db/community/grants.sql`)**:
    - `community.project_rules` (프로젝트당 최대 50개, 논리 삭제 `deleted_at`만 허용 — `tbox_app` `SELECT, INSERT, UPDATE`)
    - `community.project_rule_runs` (`C:S-14` 불변 실행 기록 — `tbox_app` `SELECT, INSERT`만 허용, `UPDATE, DELETE` 미부여)
  - **Rust 백엔드 CRUD 및 단일 패스 비재귀 실행 엔진 (`rust/crates/moa-community/src/`)**:
    - `project_rules_handlers.rs`: `GET|POST /community/api/projects/{id}/rules`, `PATCH|DELETE /community/api/projects/{id}/rules/{rule_id}`, `GET /community/api/projects/{id}/rules/runs`
    - 지원 트리거 4종(`completion_changed`, `status_changed`, `section_changed`, `task_added`) 및 동작 5종(`move_section`, `set_status`, `set_assignee`, `set_due_offset`, `add_comment`), 모든 동작에서 `decide_page_change` 및 `set_assignee` 시점 `decide_assign_target` 재검증, `add_comment` 검색 색인(`search_tsv`) 생성.
    - `pages_handlers.rs` (`pages_create`, `pages_properties`), `databases_handlers.rs` (`page_values`), `work_asana_handlers.rs` (`page_projects_add`, `page_projects_patch`, `work_tasks_bulk`) 실행 훅 및 응답 `triggered_rules` 반환.
  - **프론트엔드 빌더 · 토스트 · 탭 전환 수정 (`public/assets/community/`)**:
    - `project-rules.js`: 빠른 시작 템플릿 3종, 규칙 목록/`사용 중` 스위치, Asana 스타일 시각적 빌더(`[구축 | 활동]`, 점선 캔버스, 인라인 `+ 새 섹션 만들기`, 실행 활동 로그), 좌하단 실시간 실행 토스트 `showTriggeredRulesToast` (`#moa-rule-toast`).
    - `database.js`: 프로젝트 `규칙` 가상 탭(`renderProjectRulesTab`) 연결, 가상 탭에서 저장 보기(`목록` 등)로 돌아올 때 `viewType = 'table'`로 떨어지던 기존 버그 및 가상 탭 상단 `뷰 설정` 버튼 노출 수정, `triggered_rules` 토스트/행 새로고침 연동.
    - `work.js`: 외부 `/automations` 이탈 링크(`[data-project-rules]`) 제거 및 작업 체크/상태/상세 패널/멀티홈/일괄 실행/인라인 추가 시 `triggered_rules` 토스트·목록 동기화 연동.
    - `community.css`: 디자인 토큰 전용(`.rule-builder`, `.rule-canvas`, `.rule-node`, `.rule-switch`, `.rule-activity`, `.rule-toast`, 모바일 44px 터치 대응).
    - JS 자산 해시 갱신 (`735b1e51e9fc`): `dashboard.js`, `database.js`, `editor-runtime.js`, `editor.js`, `gantt.js`, `page.js`, `suggestions.js`, `table-editor.js`, `templates.js`, `work.js`, `../messenger.js`.
- **범위 밖 후속 작업**:
  - 기존 문서·정기 자동화(`community.automations`, `/community/automations`)와 AI 에이전트 규칙 액션은 현 범위에 포함하지 않고 유지했다.

## 검사

- **Rust 단위/통합 테스트**: `RUSTFLAGS="-D warnings" cargo test --workspace` — 종료 0 (`moa-community` 53개 중 신규 `project_rules_handlers::tests` 4개 포함 전체 통과, 경고 0)
- **릴리스 빌드**: `RUSTFLAGS="-D warnings" cargo build --release --bins` — 종료 0 (`moa-server`, `moa_admin`, `moa_cli`)
- **보안·정적 린트**: `bash /srv/moa/scripts/security_lint.sh /srv/moa` — 종료 0 (`금지 패턴 0건`)
- **CSS 리터럴 hex 검사**: 신규 규칙 CSS 블록 내 `#hex` 리터럴 0건 확인
- **자산 버전·위키 검사**:
  - `/srv/moa/rust/target/release/moa_cli asset-version --root /srv/moa --check` — 종료 0 (`부품 버전 735b1e51e9fc`)
  - `/srv/moa/rust/target/release/moa_cli wiki-check --root /srv/moa` — 종료 0 (`통과, 글 71편`)
- **격리 임시 DB 마이그레이션 멱등성 & 최소 권한 검증 (`tbox_re_rules_test`)**:
  - `db/migrations/2026-12-02_asana_work_ux.sql` 2회 연속 적용(`-v ON_ERROR_STOP=1`) + `db/community/grants.sql` 통과
  - `SET LOCAL ROLE tbox_app`에서 `DELETE FROM community.project_rules`, `UPDATE community.project_rule_runs`, `DELETE FROM community.project_rule_runs` 모두 `insufficient_privilege` 거부 확인 후 임시 DB 삭제
- **격리 DB(`tbox_re_rules_e2e`, `127.0.0.1:18083`) Playwright E2E 검증**:
  - `(공통)기획실` 프로젝트 생성 → 프로젝트 내부 `규칙` 탭 → `작업 완료 시 특정 섹션으로 이동` 프리셋 빌더 → 인라인 `+ 새 섹션 만들기`로 `업무(완료 후)` 추가 → 저장(`작업 완료 시 '업무(완료 후)' 섹션으로 이동`)
  - `목록` 탭 복귀(테이블 회귀 없이 5열 Asana 목록 유지) → `01. 진행`에 `자동화 이동 검증 작업` 추가 → 완료 체크 클릭 시 좌하단 `#moa-rule-toast`(`1개의 자동화를 실행했습니다`) 표시 및 작업이 `업무(완료 후)` 섹션으로 즉시 이동 확인
  - 규칙 → `활동` 탭에서 `성공` 실행 이력 기록 확인, `390×844` 모바일 가로 오버플로우 `0px`, JS `pageerror` `0건`, 종료 후 임시 서버·DB 정리 완료
- **WSL 로컬 서비스(`127.0.0.1:8080`) 스모크 & 정합성**:
  - `/usr/local/bin/moa_cli consistency-check --strict` — 종료 0 (`불일치 0건`)
  - `http://127.0.0.1:8080/tbox/assets/community/project-rules.js?v=735b1e51e9fc` 및 `community.css?v=735b1e51e9fc` HTTP `200`
- **미검증 항목**:
  - 실물 모바일 단말(Android/iOS), 외부 공인 도메인(`https://moa.qaredi.com`)에서의 실사용 세션 검증 미실시 (격리 DB Playwright E2E 및 로컬 `127.0.0.1:8080` 정적/정합성 검증으로 확인)

## 서버 적용

- **DB 백업 및 검증**: `bash /srv/moa/scripts/backup_db.sh` (`db-20261202-1746.dump.gpg`, 6,665,076 bytes) & `bash /srv/moa/scripts/verify_backup.sh` (`통과 (검증 2건, 문제 0건)`)
- **DB 변경**: `tbox_re`에 `db/migrations/2026-12-02_asana_work_ux.sql` (`-v ON_ERROR_STOP=1`) 및 `db/community/grants.sql` 적용 완료
- **바이너리/서비스**: `/usr/local/bin/{moa-server,moa_admin,moa_cli}` 교체 후 `moa-rust.service` 재시작 (`active`)
- **기존 데이터 보존**: `tbox_re` 마이그레이션 전후 핵심 행 수 일치 (`users=11 | files=156 | passkeys=2 | api_tokens=6`)
- **실패 시 대응**: 추가 전용 테이블 2종(`project_rules`, `project_rule_runs`)은 기존 데이터를 건드리지 않으므로, 장애 시 테이블을 삭제하지 않고 이전 바이너리·정적 자산(`7b51c88`)으로 즉시 복귀 가능하다.

## 배포 결과 (서버에서만 작성)

- *(운영 `deploy/production-state.json`은 서버 최종 검증 및 통합 단계 규칙에 따라 수정하지 않음)*

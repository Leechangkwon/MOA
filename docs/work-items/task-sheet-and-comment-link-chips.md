# 작업 상세 여백·스티키 스크롤 개선 및 댓글 링크 제목 칩 (`task-sheet-and-comment-link-chips`)

- 상태: 서버 검증 완료·배포 대기 (`moa-rust.service` WSL 로컬 운영 바이너리·정적 자산 반영 및 격리 E2E 완료 · 원격 GitHub push 대기)
- 작업 브랜치: `cloud/asana-work-ux`
- 기준 커밋: `098f4dd`
- 담당 환경: 클라우드 / WSL 로컬 서버

## 목적과 범위

1. **작업 전체 화면(`#task-full`) 및 우측 상세 패널(`aside#task-pane`) 여백/스크롤 번짐 수정**:
   - `GET /community/p/<task_uuid>`에서 `.task-pane`의 `box-shadow`는 남고 `.task-pane--full`은 좌우 여백 `0` · 투명 배경으로 겹쳐 카드 테두리에 글자·버튼이 딱 붙어 보이던 문제와, 우측 상세 패널에서 `.task-pane` 상단 여백(`16px`) 때문에 스크롤 시 스티키 헤더(`.task-pane__head`) 위로 본문이 비치던 문제를 [community.css](../../public/assets/community/community.css)에서 수정했다.
   - `#task-full`을 `var(--surface)` · `var(--line)` · `var(--r-card)` · `box-shadow: none` 기반의 가운데 카드 시트(`0 32px 56px`, 모바일 `0 18px 48px`)로 정리하고 `.task-pane:not(.task-pane--full)` 상단 여백을 `0`으로 맞췄다.
2. **Asana 스타일 댓글 내부 링크 제목 칩 및 클릭 이어보기**:
   - 댓글 목록 API(`GET /community/api/pages/{id}/comments`)가 본문 내 `/community/p/<uuid>` 및 `?task=<uuid>` 링크를 배치 조회(`community_page_rows_by_public_ids_nodoc`)해 **요청자의 `decide_page_read` 권한을 통과한 대상만** `link_previews`(`kind`, `title`, `status`, `done`, `project_id`)로 내려주도록 [shared_sql.rs](../../rust/crates/moa-community/src/shared_sql.rs)와 [comments_notify.rs](../../rust/crates/moa-community/src/comments_notify.rs)를 확장했다.
   - [editor.js](../../public/assets/community/editor.js)의 `commentBodyInto()` 공용 렌더러(DOM `createElement`/`textContent` 전용, `http:`/`https:` URL 검증, 마크다운 `[제목](URL)` + 일반 URL 동시 지원)를 [work.js](../../public/assets/community/work.js)와 [page.js](../../public/assets/community/page.js)에 연결해, 권한 있는 내부 링크는 상태 표시 + 제목 칩(`.comment-link-chip`)으로 렌더링되고 같은 프로젝트/작업 홈·내 작업·수신함 Split 패널 안에서는 클릭 시 우측 패널에서 바로 해당 작업으로 전환되며 브라우저 뒤로가기로 이전 작업으로 돌아갈 수 있게 했다.
3. **입력 중 실시간 링크 → `[✓ 제목]` 칩 변환 (제출 전 즉시 변환)**:
   - 단건·배치 실시간 미리보기 조회용 `GET /community/api/link-previews?ids=...` 엔드포인트(`resolve_readable_link_previews` 공용 RBAC 헬퍼 공유)를 [comments_notify.rs](../../rust/crates/moa-community/src/comments_notify.rs) · [lib.rs](../../rust/crates/moa-community/src/lib.rs)에 추가했다.
   - 공용 댓글 입력 컴포넌트([mention-input.js](../../public/assets/community/mention-input.js))에서 내부 링크 붙여넣기(`paste`) · 입력 후 잠시 멈춤(`input` 250ms, 작성 끝 제외) · 포커스 이탈 시 즉시 `GET /api/link-previews`를 조회해 입력창 안의 생 URL을 `[✓ 제목]` / `[■ 제목]` / `[📄 제목]` 형태 및 `.mention-backdrop` 칩 강조(`.mention-link--chip`, `.mention-link--done`)로 바로 바꾸고, `Backspace` 한 번으로 칩 전체를 원자적으로 삭제할 수 있게 했다.
   - 전송·임시저장·인라인 수정 시에는 `expandLinks()`가 칩을 원본 정규 URL로 되돌려 저장하므로 기존 알림·역링크·이력·임시저장 암호화 계약을 그대로 유지한다([work.js](../../public/assets/community/work.js), [page.js](../../public/assets/community/page.js)).

변경 파일 (`8adc30d` 및 후속 커밋):
- `rust/crates/moa-community/src/shared_sql.rs`
- `rust/crates/moa-community/src/comments_notify.rs`
- `rust/crates/moa-community/src/lib.rs`
- `public/assets/community/mention-input.js`
- `public/assets/community/editor.js`
- `public/assets/community/page.js`
- `public/assets/community/work.js`
- `public/assets/community/community.css`
- `moa_cli asset-version` 갱신 대상 JS 8종(`dashboard.js`, `database.js`, `editor-runtime.js`, `gantt.js`, `suggestions.js`, `table-editor.js`, `templates.js`, `public/assets/messenger.js`)
- `docs/work-items/task-sheet-and-comment-link-chips.md`

## 검사

- Rust 단위·워크스페이스 테스트 (`RUSTFLAGS="-D warnings" cargo test --workspace`, WSL): 통과 — 종료 코드 0 (`moa-community` 49, `moa-core` 39, `moa-mcp` 9, `moa-server` 5, `moa_cli` 1, `moa-web` 12 = 총 115건 통과, 실패 0). 신규 테스트 `extracts_unique_page_and_task_uuids_from_comment_links` 포함.
- 릴리즈 빌드 (`cargo build --release --bins`, WSL): 통과 — 종료 코드 0.
- 정적 보안 린트 (`bash scripts/security_lint.sh`, WSL): 통과 — 금지 패턴 0건.
- 자산 버전 검사 (`/srv/moa/rust/target/release/moa_cli asset-version --check`, WSL): 통과 — JS 버전 `cb3868f7640d`, ProseMirror `48553ed948f7`.
- 위키 구조·단계 검사 (`/srv/moa/rust/target/release/moa_cli wiki-check`, WSL): 통과 — 3권 71편, 누락 0건.
- 저장소 정합성 검사 (`/srv/moa/rust/target/release/moa_cli consistency-check --strict`, WSL): 통과 — DB 행 179 / 저장소 131 / 검사 265건, 불일치 0건.
- 격리 브라우저 E2E 1 (`verify_task_ui_and_comment_links.py`, `127.0.0.1:18081` + `tbox_re_ui_test`, 종료 시 삭제): 통과 — `#task-full` 여백(`>= 28px` / `>= 16px`), `aside#task-pane` 상단 스크롤 비침 0, `link_previews` 권한 검증, `.comment-link-chip` 클릭 시 패널 내 전환 및 `history.back()` 복원.
- 격리 브라우저 E2E 2 (`verify_live_composer_chip.py`, `127.0.0.1:18081` + `tbox_re_livechip_test`, 종료 시 삭제): 통과 — 제출 전 링크 붙여넣기 즉시 `[✓ 11/16 미니미팅 반영 개발]` + `.mention-backdrop .mention-link--done` 칩 변환, 추가 텍스트 작성 후 제출 시 DB 원문 URL + 문구 보존, 원자적 `Backspace` 단일 칩 삭제, 비공개 문서 URL 비변환·비노출(`GET /community/api/link-previews`) 전부 통과.
- 미검증 항목: 운영 HTTPS 화면(`https://moa.qaredi.com`)에서 사용자 계정 직접 실확인 및 원격 GitHub `push`.

## 서버 적용

- DB 변경: 없음 (기존 `community.pages` / `community.comments` / `community.page_shares` 테이블 및 RLS·Authz 규칙만 사용).
- 패키지/설정/cron/서비스: 추가 패키지·설정 변경 없음. `/usr/local/bin/{moa-server,moa_cli,moa_admin}` 교체 및 `systemctl restart moa-rust.service` (`active`), 정적 JS/CSS 동기화 완료.
- 기존 데이터 보존과 충돌 판정: 운영 DB `tbox_re` 무변경 (`users=11`, `files=156`, `passkeys=2`, `api_tokens=6`).
- 실패 시 대응: 기준 커밋 `098f4dd`로 체크아웃해 바이너리 재빌드·정적 자산 복원 후 `systemctl restart moa-rust.service`로 즉시 복귀 가능.

## 배포 결과 (서버에서만 작성)

(클라우드 작업 및 WSL 로컬 반영 기준 — 원격 `main` 통합 배포 완료 시 기록)

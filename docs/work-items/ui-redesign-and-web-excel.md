# ui-redesign-and-web-excel — MOA DESIGN.md 기반 UI/UX 전면 재구성 및 웹 엑셀·문서 편집기 이식

- 상태: 클라우드·로컬 WSL2 서버 검증 완료 (실물 휴대폰 직접 터치·실제 Notion OAuth 브라우저 로그인 팝업은 미검증)
- 작업 브랜치: `cloud/data-atlas-rag`
- 기준 main 커밋: `64cc21c3` (`cloud/data-atlas-rag` 직전 커밋 `02c5aebb` 위)
- 담당 환경: 클라우드 + 로컬 WSL2 서버 (`Ubuntu-24.04` `/srv/moa`)

## 목적과 범위

최근 일주일 이내에 구축·이식된 데이터 지도(`/atlas/`), 데이터 수집기(`/atlas/#collector`), RAG 대시보드(`/atlas/#rag`, `/report.html`), 통합 메신저 허브(`/hub/`) 화면이 MOA 공식 디자인 지침(`DESIGN.md`, `app.css`, `design.css`, `moa.css`)과 어긋나 과도한 박스 중첩·중복 네비게이션·하드코딩 색상·배지 겹침 문제를 안고 있었으며, `E:\moa-mini`에 있던 **웹 엑셀·문서 편집기**가 누락되어 있었다.

이번 작업에서 다음 두 축을 함께 완결한다.

1. **`E:\moa-mini` 웹 엑셀 & 문서 편집기 완전 이식 (`/atlas/#explorer`, "문서 · 웹 엑셀")**:
   - `excel_formula.js`(115개+ 엑셀 수식·동적 배열 엔진) 및 `workbook_editor.js`(멀티시트 그리드, 수식 입력줄 `fx`, 드래그 범위 선택, 셀 병합, 틀 고정, 정렬·필터, 실행취소/다시실행, 찾기·바꾸기, 통화/백분율/서식)를 MOA 엄격 CSP(`innerHTML`/`.style.`/`eval` 0건) 준수 ES 모듈(`atlas-excel-formula.js`, `atlas-workbook-editor.js`)로 이식하고 `import()` 지연 로딩 적용.
   - 마크다운 문서 편집기(`문서 편집`), `+ 새 웹 엑셀` / `+ 새 문서` 생성, `넓게 보기` 전환, PostgreSQL `editor_payload_json`/`editor_version` 저장 및 순수 Rust 멀티시트 `.xlsx` 내보내기(`<f>` 수식 + 캐시 숫자값, 수식 인젝션 방어) 구현.
2. **최근 1주일 신규 UI/UX 전면 재구성 (`DESIGN.md` 준수 · 6개 MOA 테마 + 라이트/다크/고대비)**:
   - `/atlas/` 사이드바(`shell.rs`)를 `.nav-title` 그룹(`현황 · 분석` / `문서 · 수집` / `연계 앱`)으로 정리하고, 데스크톱(`>=960px`)의 중복 가로 탭 바 제거(모바일 `<=960px`에서는 활성 탭 자동 중앙 스크롤 가로 탭 유지).
   - `.page-head` 언박스드 헤더 도입, 화면당 Primary CTA 1개 원칙 적용, KPI 카드는 `부서별 지도`·`커버리지`에만 노출.
   - `데이터 수집기`에서 거대한 파일 업로드·직접 붙여넣기 폼을 본문에서 걷어내고 MOA 표준 `.atlas-dialog`(헤더 `✕`, 푸터 좌 `닫기` / 우 Primary 1개) 모달로 이관 (`DESIGN.md` 2.7).
   - `질의 · 보고서` 상단 이중 박스 제거 및 `최근 실행 이력`을 알약 벽에서 차분한 헤어라인 리스트(`.atlas-history-list`)로 전환.
   - `atlas-dashboard.css` 하드코딩 슬레이트/틸 헥스 색상을 MOA CSS 토큰(`--surface`, `--surface-2`, `--fg`, `--line`, `--primary`, `--accent-soft`)으로 전환(독립 `/report.html` 폴백 유지).
   - `/hub/` (`mhub.css`) 전면 재작성: MOA 토큰·차분한 `.moa-messenger` 버블 및 헤어라인 행 적용, 좌측/모바일 플랫폼 레일 `99+` 배지가 라벨(`ALL`/`카톡`)과 절대 겹치지 않도록 플렉스 흐름 배치.
3. **모바일 전용(360px · 390px) UI/UX 집중 개선 (`atlas.css`, `atlas.js`, `atlas-dashboard.css`, `atlas-dashboard.js`, `atlas-workbook.css`, `mhub.css`, `mhub.js`)**:
   - 모바일 탭을 숨겨진 가로 스크롤 대신 **균일 4열 2행 그리드**(7개 전체 탭 1탭 접근: `업무 보드`·`질의·보고`·`부서 지도`·`커버리지` / `웹 엑셀`·`수집기`·`커넥터`)로 개편.
   - 모바일 헤더 압축(부제 숨김, `업무 보드` 1줄 헤더) 및 업무 보드 상단 정리(2등분 AI 버튼·압축 배너·장황한 설명문 숨김)로 `360x780` 첫 화면에 **1순위 긴급 과업 즉시 노출**.
   - `질의 · 보고서` 추천 질문 버튼(`.atlas-preset-btn`)과 보고서 내 추가 질의 칩(`.adash-followup-prompts`) 줄바꿈 허용으로 좌우 텍스트 잘림 버그 완전 해결, 모바일 집계표 최소폭 완화.
   - 모바일 웹 엑셀 저장 바 압축(선택 메모 필드 숨김, 저장·엑셀 받기 1줄 병렬 배치, 그리드 `min-height: 280px`)으로 첫 화면에서 전체 시트·수식줄·하단 시트 탭까지 동시 표시.
   - `/hub/` 모바일 상단 레일을 1줄 5버튼(`전체 99+` · `카톡 99+` · `TG` · `↻` · `⚙`, `aria-label` 포함)으로 정리해 오른쪽 잘림 없이 모든 컨트롤 한 화면 표시.
4. **Google Workspace형 단일 사이드바 · 데드 스페이스 제거(풀-블리드) 개편 (`shell.rs`, `mhub_handlers.rs`, `app.css`, `atlas.css`, `atlas.js`, `atlas-workbook.css`, `mhub.css`, `mhub.js`)**:
   - 서비스 전환은 우측 상단 3열 앱 런처(`#app-grid`, Google 9-dot 스타일)로 일원화하고 좌측 사이드바 하단의 12개 중복 `모아 서비스` 목록(`.sidebar-apps`)을 접어 숨겨 모든 서비스의 좌측 사이드바 100%를 현재 앱 전용으로 확보.
   - `/hub/` 통합 메신저: 데스크톱 중복 74px 내부 레일(`.mhub-rail`)을 제거하고 `전체 대화(99+)`·`카카오톡 · Iris(99+)`·`텔레그램`·`즐겨찾기`·`안읽은 대화`·`대화방 동기화`·`연결 · 봇 설정`을 MOA 좌측 사이드바(`ShellModule::Hub`)로 통합(Gmail 구조). `.main` 패딩 압축으로 대화창 폭 `+110px`·높이 `+60px` 이상 확장(모바일 `<=900px`는 1줄 5버튼 바 유지).
   - `/atlas/` 문서 · 웹 엑셀: 사이드바 중복 `연계 앱` 제거 + 상단 `+ 새 웹 엑셀` 주 버튼 배치, 엑셀/문서 편집 진입 시 `body.atlas-sheet-focus` 풀-블리드 모드 자동 적용(중복 페이지 헤더·중첩 카드 패딩·우하단 `? 사용 안내` 겹침 제거, `전체 화면` 사이드바 접기 버튼 추가, `.wb-grid-viewport` 뷰포트 전체 높이 확장).
5. **실제 엑셀 동등 수준 웹 엑셀 확장 (`atlas-workbook-editor.js`, `atlas-workbook.css`, `atlas_handlers.rs`, `atlas.css`, `mhub.css`)**:
   - **초기 캔버스 대폭 확장**: 모든 신규/기존 시트 진입 시 기본 **50행 × 26열(`A~Z`, `1~50`)** 그리드 자동 제공(저장/내보내기 시 뒤쪽 빈 행·열은 자동 압축해 DB·RAG·`.xlsx` 경량 유지, 서버 저장 한도 5,000행 × 200열 · 8MB로 확장).
   - **다중 행/열 일괄 삽입·삭제 + 수식 참조 자동 시프트(`shiftSheetAxis`)**: 행/열 머리글 클릭·드래그로 다중 행/열 선택 후 리본(`행·열 ▾`)·우클릭 컨텍스트 메뉴·하단 빠른 확장 바(`하단에 [50]행 추가` · `우측에 [10]열 추가`)·개수 지정 모달(`1~1,000행` / `1~100열`)로 일괄 삽입·삭제. 삽입·삭제 시 `=SUM(C2:C3)` 같은 수식 참조, 병합, 서식, 행 높이·열 너비, 틀 고정이 실제 엑셀과 동일하게 자동 이동 및 재계산됨.
   - **엑셀 핵심 조작 동등성**: 우하단 **자동 채우기 핸들** 드래그(연속 숫자·`YYYY-MM`·`N월` 및 상대참조 수식 자동 이동), 셀·행·열 **우클릭 컨텍스트 메뉴**(인라인 스타일 0건), 끝단 이동 시 자동 확장(`↓` +20행, `→`/`Tab` +5열), `Ctrl+방향키` 데이터 경계 점프, `Ctrl+A`/`Ctrl+X`/`Ctrl+B`/`Ctrl+I`/`Tab`/`Shift+Tab`/`Home`/`Ctrl+Home`/`Ctrl+End` 단축키 지원.
   - 상단 `.shell-tools` 높이 `44px` 보정으로 우측 상단 `메신저 | 앱 | 계정` 칩 윗변 잘림 수정.

### 변경 및 신규 파일
- DB 마이그레이션 (추가형 · 멱등):
  - `db/migrations/2026-12-29_atlas_editor_payload.sql` (`atlas_assets.editor_payload_json JSONB`, `atlas_assets.editor_version INTEGER NOT NULL DEFAULT 1`)
- Rust 백엔드 & 셸:
  - `rust/crates/moa-core/src/atlas_deliverables.rs` (`build_custom_workbook_xlsx_bytes` 멀티시트 `.xlsx` 빌더 + 단위 테스트)
  - `rust/crates/moa-db/src/atlas.rs` (`get_atlas_asset_public_id`, `get_atlas_asset_editor_meta`, `save_atlas_asset_editor_update`)
  - `rust/crates/moa-server/src/atlas_handlers.rs`, `rust/crates/moa-server/src/router.rs` (`GET /atlas/api/assets/{id}/editor`, `PUT /atlas/api/assets/{id}/workbook`, `PUT /atlas/api/assets/{id}/document`, `POST /atlas/api/assets/new-workbook`, `POST /atlas/api/assets/new-document`, `GET /atlas/api/assets/{id}/export-xlsx`)
  - `rust/crates/moa-web/src/shell.rs` (`atlas-workbook.css` 허용 목록 추가, Atlas 사이드바 `.nav-title` 그룹화 및 `문서 · 웹 엑셀` 명칭 정리)
- 프론트엔드 자산:
  - `public/assets/atlas-excel-formula.js` (신규, 118KB)
  - `public/assets/atlas-workbook-editor.js` (신규, 128KB, `mountMoaWorkbookEditor` JSON PUT 모드 + `X-CSRF-Token`)
  - `public/assets/atlas-workbook.css` (신규, MOA 토큰 100% + 계단식 폭 클래스, 인라인 스타일 0건)
  - `public/assets/atlas.css`, `public/assets/atlas.js`, `public/assets/atlas-dashboard.css`, `public/assets/mhub.css`
- 테스트:
  - `tests/atlas/test_atlas_ui.mjs` (Section 8: 웹 엑셀 모듈·수식 엔진·CSS 엄격 CSP 정적 계약 추가)
  - `tests/atlas/test_atlas_mobile_browser.py` (7탭 + 데스크톱 사이드바/모바일 탭 분기 반영)

## 검사

1. **DB 마이그레이션 2회 멱등 검증 (`tbox_re`)**:
   - `2026-12-29_atlas_editor_payload.sql` 2회 연속 적용 통과 (`ALTER TABLE` -> 2회차 `NOTICE: already exists, skipping`).
2. **JS 구문 · UI 계약 · 보안 린트**:
   - `node --check` (`atlas.js`, `atlas-dashboard.js`, `atlas-workbook-editor.js`, `atlas-excel-formula.js`, `mhub.js`): 통과 (exit 0)
   - `node /srv/moa/tests/atlas/test_atlas_ui.mjs`: **ALL PASSED** (0 XSS, 0 inline styles, IME & a11y verified)
   - `node /srv/moa/tests/mhub/test_mhub_ui.mjs`: **MHUB_AND_COLLECTOR_UI_TESTS: ALL PASSED**
   - `bash /srv/moa/scripts/security_lint.sh /srv/moa`: **통과 (금지 패턴 0건)**
3. **Rust 단위 테스트 및 릴리즈 빌드**:
   - `cargo test -p moa-core -p moa-web -p moa-server`: `moa-core` **73 passed**, `moa-web` **22 passed**, `moa-server` **53 passed (2 ignored)**, `moa_cli` **1 passed** — **실패 0건**.
   - `cargo build --release -p moa-server` + `systemctl restart moa-rust` + `/api/health` (`{"status":"ok","db":"ok"}`).
4. **실서버 API E2E + Playwright 다중 뷰포트 시각 검증** (`verify_editor_and_redesign.py`):
   - 웹 엑셀·문서 편집기 API 6종 E2E 통과 (`new-workbook` -> `editor` -> `PUT workbook` -> `export-xlsx` ZIP 내 `<f>SUM(C2:C3)</f>` 확인 -> `new-document` -> `PUT document`), 테스트 레코드 정리 후 기존 운영 자산 100% 보존 (`company=189`, `reference_vault=798`).
   - 15개 화면 캡처(`Desktop 1440px` 라이트/다크, `Mobile 360px` 전 탭·웹 엑셀·허브, 실도메인 HTTPS `https://moa.qaredi.com` `390px`) 전부 **가로 넘침 `0px`, 콘솔/페이지 오류 `0건`** 확인 및 전 화면 스크린샷 직접 육안 검수 완료(초기 검수 및 모바일 추가 검수에서 발견된 `/hub/` 레일 잘림·배지 겹침, 수집기 행 다중 Primary 버튼, RAG 추천 질문/추가 질의 칩 잘림, 모바일 숨겨진 4개 탭·과밀 상단·웹 엑셀 1행 노출 문제를 전부 수정 후 재캡처 확인).
5. **전체 6뷰포트 모바일·데스크톱 회귀 스위트 (`python E:\MOA\tests\atlas\test_atlas_mobile_browser.py`)**:
   - `galaxy_s23_light (360x800)`, `galaxy_s23_dark (360x800)`, `iphone_se (375x667)`, `iphone_14 (390x844)`, `ipad_mini (768x1024)`, `desktop_1440 (1440x900)`, `HTTPS_MOBILE_390_OK` 전부 통과 (`44px` 터치 타깃·`16px` 입력 폰트·모달 뷰포트 경계·7탭 전환·RAG 가변 블록·4컷 전환·독립 `/report.html`·4슬라이드 `review_static`·기준 DB 건수 보존 `BASELINE_COUNTS: 11,156,1,4,189,798` 확인).
6. **미검증 항목**:
   - 실물 휴대폰(iOS Safari / Android Chrome) 물리 터치·가상 키보드 조작.
   - 실제 Notion 개발자 포털에 리디렉션 URI 등록 후 OAuth 2.0 외부 브라우저 동의 팝업 완주.
   - MOA 6개 테마 중 기본 `moa`(라이트·다크) 외 나머지 5개 테마(`claude`/`astra`/`aurora`/`bloom`/`nova`) 전수 스크린샷 캡처(모든 스타일은 MOA 공통 CSS 토큰으로 작성됨).

## 서버 적용

- DB 변경: `db/migrations/2026-12-29_atlas_editor_payload.sql` (`ALTER TABLE public.atlas_assets ADD COLUMN IF NOT EXISTS ...` 추가형·비파괴, `tbox_app` 기존 테이블 권한 자동 승계).
- 패키지/설정/cron/서비스: 신규 외부 패키지·cron 없음. `moa-rust` 릴리즈 바이너리 교체 및 `public/assets/*` 배포 후 `systemctl restart moa-rust`.
- 기존 데이터 보존과 충돌 판정: 기존 `atlas_assets`(사내 189건 · 참고자료실 798건) 및 `mhub_rooms`(152개) 무손실 유지. 참고자료실(`is_reference_archive=true`) 편집 차단 정책 유지.
- 실패 시 대응: 추가된 2개 컬럼(`editor_payload_json`, `editor_version`)은 Nullable/Default이므로 이전 바이너리로 즉시 롤백 가능(DB 삭제·복원 불필요).

## 배포 결과 (서버에서만 작성)

- `deploy/production-state.json`은 클라우드 단계 규칙에 따라 갱신하지 않음.

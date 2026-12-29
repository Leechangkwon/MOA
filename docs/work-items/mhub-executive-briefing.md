# 통합 메신저 실시간 대표 브리핑 · 노션 출처 연결 · 승인 대기함 (`/hub/`)

- 상태: 클라우드 검증 완료·서버 검증 대기 (로컬 WSL2 실서비스 및 `https://moa.qaredi.com` 반영·시각 검증 완료, 운영 `deploy/production-state.json` 미갱신)
- 작업 브랜치: `cloud/data-atlas-rag`
- 기준 main 커밋: `64cc21c3` (직전 브랜치 커밋 `757acdf1`)
- 후보 커밋: 본 커밋 기록 참조
- 담당 환경: 클라우드 (로컬 WSL2 `Ubuntu-24.04` 통합 검증 포함)

## 목적과 범위

- **배경**: 여러 카카오톡 업무방에 대표님 결정 요청, 대면 미팅 일정, 시간대별 순위 보고가 산재되어 있고, 일일 보고 문구(`- 상표 비용 지급일 2건` 등)만으로는 금액·마감·근거 문서를 파악하기 어려운 문제를 해결.
- **대상 범위**: 즐겨찾기(`is_favorite = true`)로 지정된 핵심 대화방만 동적 실시간 분석 (`명진` 제외된 현재 즐겨찾기 4방: `TU 전략기획 SEO`, `TU 3.0 브랜드 마케팅`, `TU 홈페이지 2.0 (SEO)`, `제티 AI POC`).
- **핵심 구현**:
  1. **실시간 대표 브리핑 대시보드 (`/hub/` 좌측 사이드바 `✦ 대표 브리핑` & 모바일 상단 레일 `✦ 브리핑`)**:
     - `전체 요약`: 4대 KPI(대표 결정 필요·다가오는 일정·감시 중 즐겨찾기 방·연결된 노션/시트 출처), 대표 결정 필요·컨펌 현황(미결정/마감 경과/반복 보고/컨펌 여부 자동 판별 + 누락 정보 보강 포인트), 다가오는 대면 일정·마감, 마케팅·운영 핵심 변동(시간대별 바비톡/강남언니 반복 순위 보고 자동 압축 + 일일 DB/광고비 + 대표 지시), 진행·정체 현황 보고.
     - `방별 요약`: 즐겨찾기 각 대화방별 상태 신호등·핵심 1줄·분류별 하이라이트·연결된 노션/시트 출처·`방 바로 열기`·초안 생성 버튼.
     - `승인 대기함`: 외부·대표 방 자동 발송을 원천 차단하고, **`나와의 채팅 (내 계정)` 사전 발송** / **클립보드 복사** / **수정 후 관리자 명시적 승인 전송**(`POST /hub/api/drafts/{id}/approve-send`) 3단계 안전 흐름 제공.
  2. **사내 노션 · 구글 시트 근거 출처 자동 매칭 (Company-Only 격리)**:
     - `public.atlas_assets`에서 `visibility = 'company' AND is_reference_archive = false` 조건을 SQL 수준에서 강제(개인 참고 자료실 798건·비공개 문서 원천 배제).
     - 노션 32-hex ID 직접 매칭 + 도메인 핵심어/결정 요청 매칭으로 `/atlas/?asset=<public_id>`(MOA 데이터 지도 바로 열기)와 외부 원본(`https://www.notion.so/...` / Google Sheets URL) 칩을 대시보드와 말풍선 코파일럿에 제공.
  3. **0원 실시간 캐시 + 선택적 Gemini AI 심층 정리**:
     - 즐겨찾기 방 메시지 ID/시각 및 사내 `atlas_assets` 갱신 시각 SHA-256 지문으로 `public.mhub_briefing_snapshots` 캐시.
     - `GET /hub/api/briefing` 및 폴링 자동 갱신은 0원 결정론적 엔진으로 동작하며, 사용자가 `✦ AI 심층 정리`를 누를 때만 PHI 마스킹 후 Gemini Flash 편집 오버레이 실행.
  4. **대화방 말풍선 `✦ 해독 · 초안` 코파일럿**:
     - 개별 메시지 클릭 시 우측 `AI 해독` 탭에서 쉬운 해독, 노션/시트 교차 확인 금액·사실, 빠진 정보, 대표님 예상 질문, `대표 보고 보완 초안` 및 `담당자 확인 질문 초안`을 즉시 제공.
- **변경 파일**:
  - `db/migrations/2026-12-29_mhub_executive_briefing.sql` (신규)
  - `rust/crates/moa-core/src/lib.rs`
  - `rust/crates/moa-core/src/mhub_briefing.rs` (신규)
  - `rust/crates/moa-db/src/mhub.rs`
  - `rust/crates/moa-web/src/shell.rs`
  - `rust/crates/moa-server/src/atlas_handlers.rs`
  - `rust/crates/moa-server/src/mhub_handlers.rs`
  - `rust/crates/moa-server/src/router.rs`
  - `public/assets/mhub.js`
  - `public/assets/mhub.css`
  - `tests/mhub/test_mhub_ui.mjs`
  - `docs/work-items/mhub-executive-briefing.md` (신규)

## 검사

- **DB 마이그레이션 멱등 적용 (2회 연속)**: `psql -v ON_ERROR_STOP=1 -d tbox_re -f db/migrations/2026-12-29_mhub_executive_briefing.sql` → 종료 0 (`IF NOT EXISTS` 2회차 정상 스킵).
- **Rust 단위·셸 테스트**:
  - `cargo test -p moa-core mhub_briefing` → 4 passed / 0 failed.
  - `cargo test -p moa-web hub_shell_renders_canonical_layout_and_sidebar` → 1 passed / 0 failed.
  - `cargo build --release -p moa-server --bin moa-server` → 종료 0.
- **JS 문법 · UI 계약 · 보안 린트**:
  - `node --check public/assets/mhub.js` → 통과.
  - `node tests/mhub/test_mhub_ui.mjs` → `MHUB_AND_COLLECTOR_UI_TESTS: ALL PASSED` (`innerHTML`/`.style.`/`eval` 0건, IME 가드, `visibilitychange` 정지, 44px 터치 타깃, 16px 입력 가드).
  - `bash scripts/security_lint.sh` → 금지 패턴 0건 통과.
- **실데이터 API E2E (합성 초안만 사용, 외부 실대화방 무발송 원칙 준수)**:
  - 즐겨찾기 4개 방(`TU 전략기획 SEO`, `TU 3.0 브랜드 마케팅`, `TU 홈페이지 2.0 (SEO)`, `제티 AI POC`)만 분석 (`명진` 제외 확인), `나와의 채팅 (내 계정)`(`148466774724726`) 자동 감지.
  - `상표 비용 지급일 2건`에 노션 `[결정 요청]` 2건(`3,375,966원`·`1,760,000원`) 자동 매칭, 연결 근거 33건 중 `is_reference_archive = true` 또는 `visibility <> 'company'` 유출 0건 확인.
  - 말풍선 코파일럿(`msg_id=399`) 사내 노션/시트 6건 연결 확인, 주민번호 패턴 초안 저장 `HTTP 422` 차단, 빈 대상 방 승인 전송 `HTTP 400` 거부 확인.
- **브라우저 시각 검증 (Playwright Chromium)**:
  - 데스크톱 `1440×900` 라이트(`전체 요약`, `방별 요약`, `승인 대기함`, `AI 해독` 코파일럿) & 다크 모드: 가로 넘침 0px, JS/API 오류 0건(만료된 카카오 CDN 썸네일 `/hub/api/media` 502 제외).
  - 모바일 `360×780` & 실제 HTTPS `https://moa.qaredi.com/hub/` (`390×844`): 가로 넘침 0px, JS 오류 0건, 스크린샷 직접 검수 완료.
- **미검증 항목**:
  - 실제 실물 휴대폰(iOS Safari / Android Chrome) 터치 실기 검증 (브라우저 모의 시험으로만 확인).
  - 실제 카카오톡 외부 방 대상 `approve-send` 및 `send-self` 실전송 (테스트 중 불필요한 카톡 메시지 발송 방지를 위해 실발송 생략; 사용자가 직접 `나와의 채팅으로 받기`로 확인 가능).

## 서버 적용

- DB 변경: `db/migrations/2026-12-29_mhub_executive_briefing.sql` (`mhub_briefing_snapshots`, `mhub_draft_queue` 신규 추가, `tbox_app` CRUD + 시퀀스 USAGE, `tbox_backup` SELECT 권한 부여). 기존 테이블 삭제/변경 없음.
- 패키지/설정/cron/서비스: 추가 패키지·cron 없음. `moa-server` 릴리즈 바이너리 교체 후 `systemctl restart moa-rust.service` 및 `/tbox/api/health` 확인.
- 기존 데이터 보존과 충돌 판정: 기존 `atlas_assets`(사내 190 / 참고 798), `mhub_rooms`, `mhub_messages` 무손실 유지.
- 모의 적용과 실제 HTTPS 확인: 로컬 WSL2 `tbox_re` 2회 멱등 적용, `http://127.0.0.1:8080/tbox/api/health` (`db: ok`), `https://moa.qaredi.com/hub/` Playwright 390px 확인 완료.
- 실패 시 대응: 이전 바이너리(`757acdf1`) 복귀만으로 즉시 롤백 가능. 신규 테이블 2개는 기존 쿼리와 충돌하지 않으므로 삭제하지 않고 보존.

## 배포 결과 (서버에서만 작성)

(서버 통합·실제 운영 검증 완료 후 작성, `deploy/production-state.json`은 서버 검증 후에만 갱신)

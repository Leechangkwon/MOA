# PRD — 모아(MOA) 본서버 데이터 지도 · 마켓 및 Notion · Google 통합 수집·RAG 플랫폼

## 1. 프로젝트 목적 및 본서버(`E:\MOA`) 단일화 배경

`E:\moa-mini`(Python/SQLite)는 초기 검증을 위한 POC였고, 실제 운영 본서버는 **`E:\MOA` (순수 Rust `Axum` + `Tokio` + `SQLx` + WSL2 PostgreSQL 16 `tbox_re`, `https://moa.qaredi.com`)** 입니다.
본 프로젝트는 POC에서 검증된 데이터 지도·수집 아이디어를 **모아(`E:\MOA`)의 순수 Rust 스택으로 완전히 재작성**하고 기수집 데이터를 PostgreSQL로 이관하여, 기존 모아의 `/sql/`(DuckDB-Wasm · 치과/MSO 4슬라이드 리포트), `/review/`(슬라이드 피드백 보드), `/tbox/`(자료실), `/community/`(업무·메신저)와 하나의 통합 플랫폼으로 완성하는 것을 목표로 합니다.

| 단계 | 핵심 목표 | 완료 기준 |
|---|---|---|
| **1차 목표 (Phase 1)** | **`moa-mini` 데이터 이관 + Notion · Google(Drive/Sheets/Slides/Docs) · BigQuery 가공본 · 무료 Looker Studio 연동 수집 및 데이터 지도(`/atlas/`) 통합 조회** | 출근 즉시 부서별 업무·데이터 현황, 연월(`'24~'26`) 확보/누락 공백, 원천 계보(Lineage)를 `/atlas/` 한 화면에서 조회하고, 이전 직장 참고자료(798파일)는 `pkdkak1` 본인 스위치로만 격리 열람 |
| **2차 목표 (Phase 2)** | **Google Gemini 하이브리드 RAG · 이종 시트/BQ 가공본 결정론적 병합 집계 · 원클릭 보고서 생성** | *"25~26년 기공료 합쳐서 보고해 줘"* 같은 자연어 질의로 흩어진 시트·BigQuery 가공본·노션 문서를 연결해 오차 0원 집계표와 카톡 요약·`.xlsx`·4슬라이드 보고서 출력 |

---

## 2. 본서버(`E:\MOA`) 및 POC(`E:\moa-mini`) 실측 결과 요약 (2026-12-28 실측)

| 실측 대상 | 실측 결과 | 아키텍처 반영 사항 |
|---|---|---|
| **본서버 런타임** | WSL2 `Ubuntu-24.04` (`/srv/moa`), Rust `stable-x86_64-unknown-linux-gnu` (`cargo`), PostgreSQL `16.16` (`tbox_re`), `/usr/bin/pdftotext` 설치 확인, 로컬 `8080` 및 공개 `https://moa.qaredi.com` `200 OK` 가동 중 | Python POC 코드를 그대로 가져오는 것이 아니라 **`moa-core` / `moa-db` / `moa-web` / `moa-server` 순수 Rust 크레이트**로 네이티브 재작성 |
| **본인 관리자 계정** | `public.users` 조회 결과 활성 본인 관리자 계정은 **`id = 1` (`username = 'pkdkak1'`, `role = 'Admin'`)** 임을 확인(`moa-mini` 계정과 동일) | 이전 직장 참고자료(`참조 자료함`)의 단독 소유자를 `owner_user_id = 1` (`pkdkak1`)로 고정하고 다른 관리자 포함 타인 열람 0건 차단 |
| **POC DB 이관 경로** | WSL2 내부에서 `/mnt/e/moa-mini/data/storage/moa_mini.db`(2.13 GB) 직접 읽기 가능 확인 | `moa_cli migrate-moa-mini` CLI 명령을 구현해 9개 부서, 노션 160건, 금고 798파일(13,504블록)을 PostgreSQL `tbox_re`로 멱등 이관 |
| **POC 기수집 분포** | 노션 **160건**은 `strategy`(전략기획본부)에만 수집되어 있으며, 금고 `archive_nodes` **1,192개**(엑셀 488 · 폴더 394 · PDF 90 · PPT 85 · 문서 38 · 이미지 90 · 기타 7) · `archive_smart_blocks` **13,504블록**은 최상위가 `참조 자료함 (이전 직장)`임 | 노션 160건은 현 회사(`is_reference_archive = false`)로, 이전 직장 금고 798파일/13,504블록은 `is_reference_archive = true, visibility = 'owner_only'`로 자동 분리 이관 |
| **무료 Looker Studio 제약** | Google 공식 `datastudio.googleapis.com` API는 전사 Google Workspace 최고관리자의 도메인 전체 위임(Domain-Wide Delegation) 없이는 개인 OAuth 호출이 불가능하며 차트 수치도 미제공 | **① 노션/문서 내 `lookerstudio.google.com` 링크 자동 발굴 + ② 연결된 Google Sheets/BigQuery 가공본 상류 계보 매핑 + ③ PDF/CSV 내보내기 스냅샷 첨부** 3중 방식으로 최고관리자 권한 없이 100% 대응 |
| **원천 & BigQuery 규모** | 회사 원천 데이터는 주로 Google Sheets이며, BigQuery는 원천의 가공본 위주임 | Google Sheets 전 탭 정형 표뿐 아니라 **BigQuery 가공본(VIEW/마트/쿼리 결과)도 `dryRun` 상한 검증 후 PostgreSQL `atlas_blocks`로 직접 수집·스냅샷 적재** |

---

## 3. 상세 기능 요구사항 (`F-01` ~ `F-16` 1차 범위, `F-21` ~ `F-25` 2차 범위)

### 3.1 1차 범위 (연동 · 이관 · 데이터 지도 · 통합 조회)

| ID | 요구사항명 | 상세 명세 |
|---|---|---|
| **F-01** | **`moa-mini` → `MOA` 무손실 이관** | `moa_cli migrate-moa-mini`로 `moa_mini.db`의 부서 9종, 노션 160건, 금고 798파일/13,504블록을 `tbox_re` `atlas_*` 테이블로 중복 없이(`ON CONFLICT DO UPDATE`) 이관 |
| **F-02** | **이전 직장 자료 본인 전용 잠금 (`owner_only`)** | `is_reference_archive = true` 또는 `visibility = 'owner_only'` 자산은 **`user.id == 1` (`pkdkak1`)이고 역할로 보기(`acting`) 중이 아닐 때만** 조회 가능(다른 `Admin`·`Manager`·`Employee`·`Guest` 계정에서는 SQL 단계에서 0건 차단, 스위치 UI 자체 미노출). 본인에게도 기본값(`include_reference = false`)에서는 숨겨지고 상단 **`[🔒 이전 직장 참고자료 보기]`** 스위치를 켰을 때만 노출 |
| **F-03** | **부서 마스터 & 루트 매핑** | 초기 9개 부서(`전사 공통`, `전략기획본부`, `브랜드마케팅본부`, `비주얼&브랜딩실`, `데이터팀`, `운영지원실`, `재무본부`, `인사팀`, `임상·진료 강남점`)를 제공하고, 출근 후 실제 조직도에 맞게 부서 추가/수정 및 노션 루트·Google Drive 폴더 매핑 가능 |
| **F-04** | **Notion 전 부서 & DB 정형 수집** | `api.notion.com/v1` 읽기 전용 연동으로 페이지 본문 마크다운(페이지네이션 전체)과 **노션 데이터베이스(`POST /v1/databases/{id}/query`)** 의 속성(`status`, `date`, `number`, `select`, `people`)을 정형 테이블(`notion_db_table`)로 함께 수집 |
| **F-05** | **Google 통합 인증 (OAuth 2.0 + SA)** | 개인 회사 계정 **Google OAuth 2.0 (PKCE `S256`)** 과 **GCP Service Account JSON(순수 Rust `RS256` JWT)** 모두 지원. 읽기 전용 스코프(`*.readonly`)만 요청하며 비밀/토큰은 `APP_SECRET` 기반 `AES-256-GCM` 암호화로 PostgreSQL에 저장 |
| **F-06** | **Google Drive 트리 증분 스캐너** | 내 드라이브·공유 드라이브 지정 폴더의 파일 메타데이터·수정시각·원본 URL을 수집하고 `changes` 커서로 증분 동기화 |
| **F-07** | **Google Sheets 전 탭 정형 수집기** | 회사 핵심 원천인 스프레드시트의 모든 시트 탭을 읽어 2줄 병합 헤더 전개, 합계/소계 행 구분, 단위(`원`/`만원`/`억원`/`%`)·연월(`YYYY-MM`) 추론 후 PostgreSQL `atlas_blocks`(`sheet_table`)에 정형 행렬로 적재 |
| **F-08** | **Google Slides(PPT) 본문·표 수집기** | 각 슬라이드의 제목·본문·발표자 노트와 **슬라이드 내부 표(`pageElements[].table`)** 를 분리 추출해 `ppt_slide`/`ppt_table`로 적재 |
| **F-09** | **Google Docs 섹션·표 수집기** | `HEADING_1..3` 계층 경로와 문서 내부 표를 구조화해 `doc_section`/`doc_table`로 적재 |
| **F-10** | **BigQuery 가공본 스키마·결과 수집기** | `INFORMATION_SCHEMA` 테이블/뷰/컬럼/파티션 범위/VIEW SQL 계보 수집에 더해, 가공본 테이블·저장 쿼리를 `dryRun` 상한(기본 1 GiB) 검증 후 실행해 결과 스냅샷을 `atlas_blocks`(`bq_result_table`)에 직접 적재 |
| **F-11** | **무료 Looker Studio 카탈로그 & 계보 매퍼** | 노션/Docs/Slides 내 `lookerstudio.google.com` URL 자동 추출 등록, 수동 리포트 URL 등록, 연결된 Google Sheets 탭·BigQuery 가공본 상류 계보 매핑 및 내보낸 PDF/CSV 스냅샷 파싱 첨부 |
| **F-12** | **자동 프로파일러** | 수집된 모든 시트·문서·가공본에서 `YYYY-MM` 월별 커버리지와 주제 태그(`기공료`, `매출/수납`, `재료비`, `마케팅비`, `인건비`, `상담동의율`, `미수금`)를 자동 추출 |
| **F-13** | **데이터 지도 — 부서별 업무·데이터 맵** | 9개 부서별 ① 완료 업무/산출물, ② 현재 진행 중 업무/정기 루틴, ③ 보유 노션·시트·PPT·BQ·Looker Studio 자산을 한눈에 조회 |
| **F-14** | **데이터 지도 — `'24~'26년` 커버리지 레이더** | `주제 × 연월(2024-01~2026-12)` 매트릭스에서 확보(🟢)·분산(🟡)·누락(🔴) 상태를 시각화하고 셀 클릭 시 해당 연월의 모든 원천 목록 즉시 표시 |
| **F-15** | **전사 통합 검색 & 멀티포맷 인스펙터** | 단일 검색창(`TSVECTOR` + 한글 부분일치)에서 시트 표·BQ 가공본 표·PPT 표·노션 DB·문서를 즉시 미리보고, 정형 표는 **원클릭 `/sql/` DuckDB 워크벤치로 전송** 및 원본 URL 열기 지원 |
| **F-16** | **데이터 계보(Lineage) 뷰** | `Google Sheets 원천 → BigQuery 가공본 → Looker Studio / 보고 PPT` 상·하류 연결 그래프 확인 |

### 3.2 2차 범위 (하이브리드 RAG · 병합 집계 · 인사이트 보고)

- **F-21**: Google Gemini Embedding(`gemini-embedding-001`, 768d) + PostgreSQL FTS 하이브리드 RRF 의미 검색
- **F-22**: 부서별 인수인계 AI 브리핑 자동 생성 (출처 번호 `[1]` 포함)
- **F-23**: 이종 출처(예: `'25년` Google Sheets + `'26년` BigQuery 가공본) 컬럼 자동 매핑 + 결정론적 SQL 병합 집계(AI 암산 금지, 오차 0원)
- **F-24**: 확정 집계 수치 + 노션/PPT 정성 근거를 결합한 대표 보고 인사이트 합성
- **F-25**: 원클릭 보고서 패키저 (카톡 3줄 요약 · 다중 탭 검증 `.xlsx` · 4슬라이드 리포트 `/review/` 연동)

---

## 4. 보안 · 개인정보 · 운영 규칙 (`E:\MOA` 기준 100% 준수)

1. **Git 청결성 (`AGENTS.md`)**: 이관된 `moa-mini` 데이터, 회사 수집 데이터, OAuth 토큰, `.env`는 절대 Git에 커밋하지 않으며 오직 `tbox_re` DB와 서버 런타임에만 저장합니다.
2. **SSRF & 리다이렉트 차단 (`scripts/security_lint.sh`)**: 모든 외부 API 호출은 `moa_core::fetch_guard::resolve_public_ip` + `reqwest::redirect::Policy::none()` + `https_only(true)`를 사용합니다.
3. **Zero-PHI & 민감정보 게이트**: 수집·파싱 텍스트/표는 `moa_core::sensitive` 패턴(주민번호·카드번호·키워드) 검사를 거쳐 민감정보가 포함되면 마스킹 또는 AI 외부 전송 차단 처리합니다.
4. **Strict CSP & Pure Rust**: `unsafe` Rust 0건, SQL `format!` 문자열 결합 0건, 프론트엔드 `innerHTML`/`.style.` 0건(`createElement` + `textContent` 전용).

---

## 5. 단계별 수락 기준 (Acceptance Criteria)

- **1차 완료 기준 (`AC-1`)**:
  1. `scripts/security_lint.sh` 0건, `cargo test` 전수 통과, `node --check` & UI XSS 테스트 통과.
  2. `moa_cli migrate-moa-mini` 실행으로 노션 160건 + 이전 직장 금고 798파일(13,504블록) 이관 확인 및 기존 `tbox_re` 110+개 테이블 무손상 확인.
  3. `pkdkak1` 로그인 시 기본 화면(`include_reference=false`)에서는 이전 직장 798파일이 0건 숨겨지고, 스위치 ON 시에만 조회되며, 다른 계정(`claude_admin01`, `employee01`, `Guest`)에서는 스위치 조작에도 **0건 차단** 확인.
  4. Notion DB, Google Drive/Sheets/Slides/Docs, BigQuery 가공본, 무료 Looker Studio 커넥터 모의/실제 수집 및 `/atlas/` 4개 탭 실서버 HTTP/HTTPS(`https://moa.qaredi.com/atlas/`) 동작 확인.

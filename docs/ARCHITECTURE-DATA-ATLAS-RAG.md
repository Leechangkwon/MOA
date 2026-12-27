# ARCHITECTURE — 모아(MOA) 순수 Rust 데이터 지도 · 멀티 커넥터 · 하이브리드 RAG

## 1. MOA Rust 크레이트 배치 및 설계 원칙

본서버 `E:\MOA`의 4개 핵심 크레이트 계층과 기존 보안 린트(`scripts/security_lint.sh`)에 맞추어 아래와 같이 모듈을 배치합니다.

| 크레이트 | 신규/수정 모듈 | 핵심 책임 |
|---|---|---|
| **`moa-core`** | `atlas_crypto.rs` | `APP_SECRET`에서 HKDF-SHA256으로 파생한 키로 커넥터 토큰·SA 비밀키를 `AES-256-GCM` 암호화/복호화 + **외부 크레이트 추가 없는 100% Safe Pure-Rust PKCS#8 `RS256` JWT 서명기** (`#![forbid(unsafe_code)]`) |
| **`moa-core`** | `atlas_profiler.rs` | 다중 시트 병합 헤더 전개, 한국어 날짜/`YYYY-MM` 연월 커버리지 추출, 주제/지표(`기공료` 등) 태깅, `lookerstudio.google.com` 링크 발굴, BigQuery `VIEW` SQL 상류 테이블 파싱, `sensitive.rs` 기반 PHI/민감정보 마스킹 |
| **`moa-core`** | `atlas_connectors.rs` | **Notion** (`pages` + `databases/query`), **Google OAuth 2.0 PKCE & SA**, **Google Drive / Sheets / Slides(PPT) / Docs**, **BigQuery 가공본(스키마 + `dryRun` 결과 스냅샷)**, **무료 Looker Studio 메타·스냅샷** — 전 모듈 `resolve_public_ip` + `redirect::Policy::none()` + `https_only(true)` 강제 |
| **`moa-db`** | `atlas.rs` | `sqlx` 파라미터 바인딩 쿼리 전용 (`format!` SQL 결합 0건), **`owner_only` + `include_reference` 격리 SQL** 및 역할/팀 권한(`Guest` 403, `acting` 차단) 강제 |
| **`moa-web`** | `shell.rs`, `p3_pages.rs` | `ShellModule::Atlas` 추가, `config/apps.json` 및 홈 바로가기/카드에 `데이터 지도`(`/atlas/`) 등록 |
| **`moa-server`** | `atlas_handlers.rs` | `/atlas/` Strict-CSP HTML 셸, `/atlas/api/*` JSON API, Google OAuth 콜백, `/sql/` 워크벤치 연동 브리지 |
| **`moa-server`** | `cli/migrate_moa_mini.rs` | WSL2에서 `/mnt/e/moa-mini/data/storage/moa_mini.db` 스트림을 읽어 `tbox_re` PostgreSQL로 멱등 이관하는 `moa_cli migrate-moa-mini` |

---

## 2. 전체 시스템 아키텍처 다이어그램

```mermaid
flowchart TB
    subgraph External["외부 읽기 전용 원천 + POC 이관"]
        POC["moa-mini SQLite (2.13GB)\n(노션 160건 · 이전 직장 금고 798파일/13,504블록)"]
        N["Notion API v1\n(페이지 + databases/query)"]
        GW["Google Workspace API\n(Drive · Sheets 전탭 · Slides 표 · Docs)"]
        BQ["BigQuery API\n(가공 VIEW/마트 스키마 + DryRun 결과 스냅샷)"]
        LS["무료 Looker Studio\n(링크 자동 발굴 + Sheets/BQ 계보 + PDF/CSV 스냅샷)"]
    end

    subgraph CoreRust["moa-core (Pure Rust · No Redirect · Safe Crypto)"]
        CR["atlas_crypto.rs\n(AES-256-GCM + HKDF + Pure-Rust RS256 JWT)"]
        CON["atlas_connectors.rs\n(IP 고정 HTTPS 클라이언트 · *.readonly)"]
        PR["atlas_profiler.rs\n(병합헤더 · YYYY-MM · 계보파서 · PHI 게이트)"]
    end

    subgraph Postgres["PostgreSQL 16 (tbox_re) + moa-db"]
        AT["atlas_departments · atlas_connections · atlas_oauth_states"]
        AS["atlas_assets (company_live / owner_only reference_archive)"]
        AB["atlas_columns · atlas_blocks (JSONB 행렬 + TSVECTOR GIN)"]
        AL["atlas_lineage_edges (Sheets -> BQ 가공본 -> Looker Studio/PPT)"]
    end

    subgraph WebAndPhase2["1차 조회 콘솔 & 2차 Gemini RAG"]
        UI["1차: /atlas/ 데이터 지도 콘솔\n(부서 맵 · 연월 히트맵 · 통합 인스펙터 · 계보 · 이전직장 스위치)"]
        SQLW["기존 /sql/ DuckDB 워크벤치\n(인스펙터에서 원클릭 데이터 전송)"]
        RAG["2차: Gemini Embedding + RRF\n+ 결정론적 SQL 병합 집계 + 보고서 패키저"]
    end

    POC -->|"moa_cli migrate-moa-mini"| PR
    N & GW & BQ & LS --> CON
    CR <--> CON
    CON --> PR --> Postgres
    Postgres --> UI
    UI -->|"정형 표 전송"| SQLW
    Postgres -.->|"Phase 2 무변경 확장"| RAG
```

---

## 3. PostgreSQL 16 스키마 설계 (`db/migrations/2026-12-28_data_atlas_phase1.sql`)

```mermaid
erDiagram
    atlas_departments ||--o{ atlas_assets : "dept_code"
    atlas_connections ||--o{ atlas_assets : "connection_id"
    atlas_assets ||--o{ atlas_columns : "has columns"
    atlas_assets ||--o{ atlas_blocks : "has blocks"
    atlas_assets ||--o{ atlas_lineage_edges : "upstream / downstream"

    atlas_assets {
        BIGSERIAL id PK
        UUID public_id UK
        TEXT source_system
        TEXT external_id
        TEXT external_url
        TEXT title
        TEXT dept_code
        TEXT doc_genre
        TEXT work_status
        BOOLEAN is_reference_archive "이전 직장 자료=true"
        BIGINT owner_user_id "pkdkak1=1"
        TEXT visibility "owner_only|private|team|company"
        TEXT period_min "YYYY-MM"
        TEXT period_max "YYYY-MM"
        TEXT[] covered_months
        TEXT[] topic_tags
        INTEGER row_count
        INTEGER block_count
        TSVECTOR search_tsv
    }
    atlas_blocks {
        BIGSERIAL id PK
        UUID public_id UK
        BIGINT asset_id FK
        INTEGER block_index
        TEXT block_kind
        TEXT location_label
        JSONB headers_json
        JSONB rows_json
        TEXT plain_text
        TEXT[] period_months
        TEXT[] topic_tags
        TSVECTOR search_tsv
    }
```

### 3.1 이전 직장 자료(`owner_only`) 완벽 격리 SQL 계약
모든 `/atlas/api/*` 조회 쿼리의 `WHERE` 절은 아래 단일 권한 술어를 공통으로 강제합니다.
```sql
(
  CASE
    WHEN a.is_reference_archive OR a.visibility = 'owner_only' THEN
      (NOT $4 AND a.owner_user_id = $1 AND (NOT a.is_reference_archive OR $5))
    WHEN a.visibility = 'private' THEN
      ((NOT $4 AND a.owner_user_id = $1) OR ($2 AND NOT $4))
    WHEN a.visibility = 'team' THEN
      (a.owner_user_id = $1 OR ($2 AND NOT $4) OR ($3 IS NOT NULL AND a.team_id = $3))
    WHEN a.visibility = 'company' THEN
      true
    ELSE false
  END
)
```
- 다른 `Admin` 계정(`claude_admin01` 등)이 URL 쿼리 `?include_reference=1`을 강제 전송해도 `a.owner_user_id = $1` 조건에 걸려 **0건**만 반환됩니다.
- `pkdkak1` 본인에게도 기본값(`$5 = false`)에서는 부서 통계, `'24~'26` 커버리지 히트맵, 통합 검색 어디에도 이전 직장 798개 파일이 섞이지 않습니다.

---

## 4. 무료 Looker Studio + BigQuery 가공본 수집 전략

1. **무료 Looker Studio**: 별도 유료 API 권한 없이도 ① 노션·Docs·Slides 수집 중 발견된 `https://lookerstudio.google.com/reporting/...` URL을 자동으로 `atlas_assets` (`source_system = 'looker_studio'`)에 등재하고, ② 연결된 Google Sheets 탭 또는 BigQuery 가공본 자산을 `atlas_lineage_edges` (`source_to_looker_studio`)로 연결하며, ③ 대시보드에서 내보낸 PDF/CSV 스냅샷을 첨부하면 본문/표까지 검색 가능합니다.
2. **BigQuery 가공본**: `INFORMATION_SCHEMA` 메타와 `VIEW` SQL 계보(`bq_view_source`)를 수집하고, 사용자가 선택한 가공 테이블/뷰 또는 저장 쿼리는 `dryRun` 바이트 상한(기본 `1 GiB`) 확인 후 실행해 결과 표(`bq_result_table`)를 PostgreSQL `atlas_blocks`에 스냅샷으로 저장합니다.

---

## 5. Phase 2 (2차 목표: Gemini 하이브리드 RAG & 보고) 확장 구조

1차 완료 후 `atlas_block_embeddings` (`768`차원 `REAL[]`) 테이블만 추가하면, Phase 2에서는:
1. `moa_core::gemini`에 `gemini-embedding-001`(`:embedContent`, `:batchEmbedContents`)을 추가해 `atlas_blocks`를 증분 임베딩하고,
2. PostgreSQL `search_tsv` + 벡터 코사인 유사도 RRF 결합 검색으로 흩어진 시트·BQ 가공본·노션 문서를 찾은 뒤,
3. 이종 테이블 열 정렬(Gemini) + 결정론적 합산(SQL/집계기)으로 `'25~'26년 기공료` 통합 보고서(카톡 3줄 요약 · `.xlsx` · 4슬라이드 `/review/` 연동)를 완성합니다.

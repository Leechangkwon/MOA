-- MOA Data Atlas Phase 1 (Pure Rust /atlas/)
-- 100% additive & idempotent migration.
-- Preserves all existing tbox_re tables and grants tbox_app / tbox_backup access.

BEGIN;
SET LOCAL ROLE tbox_owner;

CREATE TABLE IF NOT EXISTS public.atlas_departments (
    dept_code TEXT PRIMARY KEY,
    dept_name TEXT NOT NULL,
    domain TEXT NOT NULL DEFAULT 'general',
    mission_summary TEXT NOT NULL DEFAULT '',
    past_work_summary TEXT NOT NULL DEFAULT '',
    current_focus_summary TEXT NOT NULL DEFAULT '',
    notion_root_id TEXT NOT NULL DEFAULT '',
    drive_folder_id TEXT NOT NULL DEFAULT '',
    bq_dataset_id TEXT NOT NULL DEFAULT '',
    sort_order INT NOT NULL DEFAULT 100,
    last_collected_at TIMESTAMPTZ,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

INSERT INTO public.atlas_departments (
    dept_code, dept_name, domain, mission_summary, past_work_summary, current_focus_summary, sort_order
) VALUES
    ('common_hq', '전사 공통 · 경영진', 'executive', '전사 의사결정 · 경영지표 · 공지 · 공통 규정 관리', '전사 KPI · 경영 회의록 · 공통 양식', '주간/월간 전사 경영 리포트 및 인수인계 총괄', 10),
    ('strategy', '기획실 · 경영전략', 'strategy', '사업계획 · MSO/지점 성과분석 · 대외협력 · 신사업 기획', '노션 기획문서 · 월간 손익 브리핑 · 전략 보고서', '전사 데이터 지도 통합 및 대표 의사결정 리포트', 20),
    ('finance', '재무 · 회계 · 세무', 'finance', '자금수지 · 손익결산 · 세금계산서 · 미수금 · 지출결의', '월별 손익계산서 · 자금일보 · 세무 정산', '지점별 수익성 마감 및 미수/현금흐름 관리', 30),
    ('data_team', '데이터 · BI · 엔지니어링', 'data', 'BigQuery 마트 · Google Sheets 자동화 · Looker Studio 대시보드', 'BigQuery 가공 VIEW · Looker 대시보드 · ETL 스크립트', '원천 시트-BigQuery-대시보드 계보 정비 및 마트 운영', 40),
    ('ops_support', '운영지원 · 구매 · 기공/재료', 'operations', '치과 기공료 정산 · 재료/임플란트 구매 · 시설/비품 관리', '거래처별 기공료 내역 · 발주/단가표 · 재고 관리', '외주 기공료 · 재료비 월별 집계 및 원가 관리', 50),
    ('brand_mkt', '브랜드 · 퍼포먼스 마케팅', 'marketing', '신환 유입 · 광고매체 집행 · DB단가/ROAS 분석', '매체별 광고비 정산 · 신환 유입 퍼널 시트', '채널별 CPA/동의 전환율 분석 및 캠페인 운영', 60),
    ('visual_brand', '비주얼 · 콘텐츠 디자인', 'creative', '브랜드 아이덴티티 · 원내/온라인 디자인 · 촬영/제작물', '디자인 가이드 · 프로모션 제작물 아카이브', '브랜드 크리에이티브 및 캠페인 소재 제작', 70),
    ('hr', '인사 · 조직문화 · 총무', 'hr', '채용 · 급여/근태 · 평가 · 온보딩 · 복리후생', '조직도 · 인사규정 · 급여/근태 마감 시트', '인력운영 계획 및 부서별 온보딩/인수인계 지원', 80),
    ('clinical_gangnam', '임상 · 강남본원 진료/상담', 'clinical', '진료 매출 · 비급여/급여 수납 · 상담 동의율 · 예약/노쇼 관리', '일일/월간 진료실적 · 상담실장 동의율 시트', '일일 수납 마감 및 치료계획 미동의 F/U 관리', 90)
ON CONFLICT (dept_code) DO NOTHING;

CREATE TABLE IF NOT EXISTS public.atlas_connections (
    id BIGSERIAL PRIMARY KEY,
    public_id UUID NOT NULL DEFAULT gen_random_uuid() UNIQUE,
    owner_user_id BIGINT NOT NULL REFERENCES public.users(id),
    provider TEXT NOT NULL CHECK (provider IN ('notion', 'google_oauth', 'google_sa', 'bigquery', 'looker_studio')),
    label TEXT NOT NULL,
    default_dept_code TEXT NOT NULL DEFAULT 'strategy' REFERENCES public.atlas_departments(dept_code),
    account_hint TEXT NOT NULL DEFAULT '',
    config_json JSONB NOT NULL DEFAULT '{}'::jsonb,
    encrypted_secret BYTEA,
    secret_nonce BYTEA,
    cursor_value TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL DEFAULT 'ready' CHECK (status IN ('ready', 'active', 'error', 'disabled')),
    items_synced INT NOT NULL DEFAULT 0,
    last_tested_at TIMESTAMPTZ,
    last_synced_at TIMESTAMPTZ,
    last_error TEXT NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS public.atlas_oauth_states (
    state_hash TEXT PRIMARY KEY,
    user_id BIGINT NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
    provider TEXT NOT NULL DEFAULT 'google_oauth',
    label TEXT NOT NULL,
    default_dept_code TEXT NOT NULL DEFAULT 'strategy',
    config_json JSONB NOT NULL DEFAULT '{}'::jsonb,
    encrypted_verifier BYTEA NOT NULL,
    verifier_nonce BYTEA NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL DEFAULT (now() + interval '10 minutes'),
    used_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS public.atlas_assets (
    id BIGSERIAL PRIMARY KEY,
    public_id UUID NOT NULL DEFAULT gen_random_uuid() UNIQUE,
    connection_id BIGINT REFERENCES public.atlas_connections(id) ON DELETE SET NULL,
    source_system TEXT NOT NULL CHECK (source_system IN (
        'notion_page', 'notion_db',
        'google_sheets', 'google_slides', 'google_docs', 'google_drive_file',
        'bigquery_table', 'bigquery_view', 'bigquery_query',
        'looker_studio', 'reference_vault'
    )),
    external_id TEXT NOT NULL,
    external_url TEXT NOT NULL DEFAULT '',
    folder_trail TEXT NOT NULL DEFAULT '',
    title TEXT NOT NULL,
    summary TEXT NOT NULL DEFAULT '',
    dept_code TEXT NOT NULL DEFAULT 'strategy' REFERENCES public.atlas_departments(dept_code),
    doc_genre TEXT NOT NULL DEFAULT 'general',
    work_status TEXT NOT NULL DEFAULT 'active' CHECK (work_status IN ('historical', 'active', 'recurring', 'reference', 'archived')),
    is_reference_archive BOOLEAN NOT NULL DEFAULT false,
    owner_user_id BIGINT NOT NULL REFERENCES public.users(id),
    team_id BIGINT REFERENCES public.teams(id),
    visibility TEXT NOT NULL DEFAULT 'company' CHECK (visibility IN ('owner_only', 'private', 'team', 'company')),
    sensitivity_flags JSONB NOT NULL DEFAULT '{}'::jsonb,
    period_min TEXT NOT NULL DEFAULT '',
    period_max TEXT NOT NULL DEFAULT '',
    covered_months TEXT[] NOT NULL DEFAULT '{}',
    topic_tags TEXT[] NOT NULL DEFAULT '{}',
    sheet_or_tab_names TEXT[] NOT NULL DEFAULT '{}',
    row_count INT NOT NULL DEFAULT 0,
    block_count INT NOT NULL DEFAULT 0,
    byte_size BIGINT NOT NULL DEFAULT 0,
    file_ext TEXT NOT NULL DEFAULT '',
    content_sha256 TEXT NOT NULL DEFAULT '',
    source_updated_at TIMESTAMPTZ,
    last_collected_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    search_tsv TSVECTOR,
    CONSTRAINT uq_atlas_assets_source_ext UNIQUE (source_system, external_id, is_reference_archive),
    CONSTRAINT chk_atlas_reference_owner_only CHECK (NOT is_reference_archive OR visibility = 'owner_only')
);

CREATE TABLE IF NOT EXISTS public.atlas_columns (
    id BIGSERIAL PRIMARY KEY,
    asset_id BIGINT NOT NULL REFERENCES public.atlas_assets(id) ON DELETE CASCADE,
    sheet_or_section TEXT NOT NULL DEFAULT '',
    col_ordinal INT NOT NULL DEFAULT 0,
    col_name TEXT NOT NULL,
    normalized_metric TEXT NOT NULL DEFAULT '',
    data_type TEXT NOT NULL DEFAULT 'text',
    unit_hint TEXT NOT NULL DEFAULT '',
    sample_values JSONB NOT NULL DEFAULT '[]'::jsonb,
    UNIQUE (asset_id, sheet_or_section, col_ordinal)
);

CREATE TABLE IF NOT EXISTS public.atlas_blocks (
    id BIGSERIAL PRIMARY KEY,
    public_id UUID NOT NULL DEFAULT gen_random_uuid() UNIQUE,
    asset_id BIGINT NOT NULL REFERENCES public.atlas_assets(id) ON DELETE CASCADE,
    block_index INT NOT NULL DEFAULT 0,
    block_kind TEXT NOT NULL,
    block_title TEXT NOT NULL DEFAULT '',
    location_label TEXT NOT NULL DEFAULT '',
    headers_json JSONB NOT NULL DEFAULT '[]'::jsonb,
    rows_json JSONB NOT NULL DEFAULT '[]'::jsonb,
    plain_text TEXT NOT NULL DEFAULT '',
    period_months TEXT[] NOT NULL DEFAULT '{}',
    topic_tags TEXT[] NOT NULL DEFAULT '{}',
    row_count INT NOT NULL DEFAULT 0,
    block_sha256 TEXT NOT NULL DEFAULT '',
    search_tsv TSVECTOR,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (asset_id, block_index)
);

CREATE TABLE IF NOT EXISTS public.atlas_lineage_edges (
    id BIGSERIAL PRIMARY KEY,
    upstream_asset_id BIGINT NOT NULL REFERENCES public.atlas_assets(id) ON DELETE CASCADE,
    downstream_asset_id BIGINT NOT NULL REFERENCES public.atlas_assets(id) ON DELETE CASCADE,
    relation_kind TEXT NOT NULL CHECK (relation_kind IN (
        'bq_view_source', 'sheets_to_bq', 'source_to_looker_studio', 'source_to_slide', 'doc_embeds_link', 'manual_link'
    )),
    evidence_note TEXT NOT NULL DEFAULT '',
    created_by BIGINT REFERENCES public.users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT chk_atlas_no_self_lineage CHECK (upstream_asset_id <> downstream_asset_id),
    UNIQUE (upstream_asset_id, downstream_asset_id, relation_kind)
);

CREATE INDEX IF NOT EXISTS idx_atlas_connections_owner ON public.atlas_connections (owner_user_id, provider);
CREATE INDEX IF NOT EXISTS idx_atlas_oauth_states_exp ON public.atlas_oauth_states (expires_at);
CREATE INDEX IF NOT EXISTS idx_atlas_assets_dept_ref ON public.atlas_assets (dept_code, is_reference_archive, updated_at DESC);
CREATE INDEX IF NOT EXISTS idx_atlas_assets_owner_vis ON public.atlas_assets (owner_user_id, visibility, is_reference_archive);
CREATE INDEX IF NOT EXISTS idx_atlas_assets_months_gin ON public.atlas_assets USING GIN (covered_months);
CREATE INDEX IF NOT EXISTS idx_atlas_assets_topics_gin ON public.atlas_assets USING GIN (topic_tags);
CREATE INDEX IF NOT EXISTS idx_atlas_assets_tsv_gin ON public.atlas_assets USING GIN (search_tsv);
CREATE INDEX IF NOT EXISTS idx_atlas_columns_asset ON public.atlas_columns (asset_id, col_ordinal);
CREATE INDEX IF NOT EXISTS idx_atlas_blocks_asset_idx ON public.atlas_blocks (asset_id, block_index);
CREATE INDEX IF NOT EXISTS idx_atlas_blocks_months_gin ON public.atlas_blocks USING GIN (period_months);
CREATE INDEX IF NOT EXISTS idx_atlas_blocks_topics_gin ON public.atlas_blocks USING GIN (topic_tags);
CREATE INDEX IF NOT EXISTS idx_atlas_blocks_tsv_gin ON public.atlas_blocks USING GIN (search_tsv);
CREATE INDEX IF NOT EXISTS idx_atlas_lineage_up ON public.atlas_lineage_edges (upstream_asset_id);
CREATE INDEX IF NOT EXISTS idx_atlas_lineage_down ON public.atlas_lineage_edges (downstream_asset_id);

CREATE OR REPLACE FUNCTION public.atlas_assets_tsv_trigger() RETURNS trigger AS $$
BEGIN
    NEW.search_tsv := to_tsvector(
        'simple',
        coalesce(NEW.title, '') || ' ' || coalesce(NEW.summary, '') || ' ' || coalesce(NEW.folder_trail, '')
    );
    RETURN NEW;
END
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_atlas_assets_tsv ON public.atlas_assets;
CREATE TRIGGER trg_atlas_assets_tsv
    BEFORE INSERT OR UPDATE OF title, summary, folder_trail ON public.atlas_assets
    FOR EACH ROW EXECUTE FUNCTION public.atlas_assets_tsv_trigger();

CREATE OR REPLACE FUNCTION public.atlas_blocks_tsv_trigger() RETURNS trigger AS $$
BEGIN
    NEW.search_tsv := to_tsvector(
        'simple',
        coalesce(NEW.block_title, '') || ' ' || coalesce(NEW.location_label, '') || ' ' || coalesce(NEW.plain_text, '')
    );
    RETURN NEW;
END
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_atlas_blocks_tsv ON public.atlas_blocks;
CREATE TRIGGER trg_atlas_blocks_tsv
    BEFORE INSERT OR UPDATE OF block_title, location_label, plain_text ON public.atlas_blocks
    FOR EACH ROW EXECUTE FUNCTION public.atlas_blocks_tsv_trigger();

GRANT SELECT, INSERT, UPDATE, DELETE ON
    public.atlas_departments,
    public.atlas_connections,
    public.atlas_oauth_states,
    public.atlas_assets,
    public.atlas_columns,
    public.atlas_blocks,
    public.atlas_lineage_edges
TO tbox_app;

GRANT USAGE, SELECT ON
    SEQUENCE public.atlas_connections_id_seq,
    public.atlas_assets_id_seq,
    public.atlas_columns_id_seq,
    public.atlas_blocks_id_seq,
    public.atlas_lineage_edges_id_seq
TO tbox_app;

GRANT SELECT ON
    public.atlas_departments,
    public.atlas_connections,
    public.atlas_oauth_states,
    public.atlas_assets,
    public.atlas_columns,
    public.atlas_blocks,
    public.atlas_lineage_edges
TO tbox_backup;

COMMIT;

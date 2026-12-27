-- MOA Data Atlas Phase 2: Hybrid RAG Embeddings & Deterministic Aggregation Runs
-- 100% additive & idempotent migration.

BEGIN;
SET LOCAL ROLE tbox_owner;

ALTER TABLE public.atlas_connections DROP CONSTRAINT IF EXISTS atlas_connections_provider_check;
ALTER TABLE public.atlas_connections ADD CONSTRAINT atlas_connections_provider_check
    CHECK (provider IN ('notion', 'google_oauth', 'google_sa', 'bigquery', 'looker_studio', 'gemini'));

CREATE TABLE IF NOT EXISTS public.atlas_block_embeddings (
    block_id BIGINT PRIMARY KEY REFERENCES public.atlas_blocks(id) ON DELETE CASCADE,
    asset_id BIGINT NOT NULL REFERENCES public.atlas_assets(id) ON DELETE CASCADE,
    model_name TEXT NOT NULL DEFAULT 'gemini-embedding-001',
    dims INT NOT NULL DEFAULT 768 CHECK (dims BETWEEN 64 AND 3072),
    vec REAL[] NOT NULL,
    text_sha256 TEXT NOT NULL DEFAULT '',
    embedded_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_atlas_block_embeddings_asset
    ON public.atlas_block_embeddings (asset_id);

CREATE TABLE IF NOT EXISTS public.atlas_rag_runs (
    id BIGSERIAL PRIMARY KEY,
    public_id UUID NOT NULL DEFAULT gen_random_uuid() UNIQUE,
    actor_user_id BIGINT NOT NULL REFERENCES public.users(id),
    run_kind TEXT NOT NULL CHECK (run_kind IN ('hybrid_qa', 'merge_aggregate', 'dept_briefing')),
    query_text TEXT NOT NULL,
    target_metric TEXT NOT NULL DEFAULT '',
    period_start TEXT NOT NULL DEFAULT '',
    period_end TEXT NOT NULL DEFAULT '',
    dept_code TEXT NOT NULL DEFAULT '',
    used_reference_archive BOOLEAN NOT NULL DEFAULT false,
    visibility TEXT NOT NULL DEFAULT 'private' CHECK (visibility IN ('owner_only', 'private', 'company')),
    ai_mode TEXT NOT NULL DEFAULT 'deterministic' CHECK (ai_mode IN ('deterministic', 'gemini_hybrid')),
    result_json JSONB NOT NULL DEFAULT '{}'::jsonb,
    review_doc_public_id UUID,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT chk_atlas_rag_ref_owner_only CHECK (NOT used_reference_archive OR visibility = 'owner_only')
);

CREATE INDEX IF NOT EXISTS idx_atlas_rag_runs_actor
    ON public.atlas_rag_runs (actor_user_id, created_at DESC);

GRANT SELECT, INSERT, UPDATE, DELETE ON
    public.atlas_block_embeddings,
    public.atlas_rag_runs
TO tbox_app;

GRANT USAGE, SELECT ON
    SEQUENCE public.atlas_rag_runs_id_seq
TO tbox_app;

GRANT SELECT ON
    public.atlas_block_embeddings,
    public.atlas_rag_runs
TO tbox_backup;

COMMIT;

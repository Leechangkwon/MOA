-- MOA SQL Workbench & Hospital Data Orchestration App (/sql/). Additive, repeatable.
\set ON_ERROR_STOP on
BEGIN;
SET LOCAL ROLE tbox_owner;
SET LOCAL lock_timeout = '5s';

CREATE TABLE IF NOT EXISTS public.sql_assets (
    id bigserial PRIMARY KEY,
    public_id uuid NOT NULL UNIQUE DEFAULT gen_random_uuid(),
    title text NOT NULL CHECK (char_length(trim(title)) BETWEEN 1 AND 200),
    description text NOT NULL DEFAULT '' CHECK (char_length(description) <= 2000),
    dialect text NOT NULL DEFAULT 'bigquery'
        CHECK (dialect IN ('bigquery', 'duckdb', 'postgresql', 'mysql', 'lookml', 'sheets_formula', 'dataform_sqlx')),
    category text NOT NULL DEFAULT 'general'
        CHECK (category IN ('general', 'revenue', 'emr', 'appointment', 'marketing', 'cohort', 'looker', 'staging', 'mart', 'report', 'dq')),
    body text NOT NULL DEFAULT '' CHECK (char_length(body) <= 200000),
    params_json jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (octet_length(params_json::text) <= 32768),
    tags jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (octet_length(tags::text) <= 4096),
    visibility text NOT NULL DEFAULT 'private' CHECK (visibility IN ('private', 'team', 'company')),
    team_id bigint REFERENCES public.teams(id) ON DELETE SET NULL,
    current_version integer NOT NULL DEFAULT 1 CHECK (current_version > 0),
    is_starred boolean NOT NULL DEFAULT false,
    created_by bigint NOT NULL REFERENCES public.users(id),
    updated_by bigint NOT NULL REFERENCES public.users(id),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    archived_at timestamptz
);

CREATE INDEX IF NOT EXISTS sql_assets_active_idx
    ON public.sql_assets (updated_at DESC)
    WHERE archived_at IS NULL;

CREATE INDEX IF NOT EXISTS sql_assets_owner_idx
    ON public.sql_assets (created_by, updated_at DESC)
    WHERE archived_at IS NULL;

CREATE TABLE IF NOT EXISTS public.sql_asset_versions (
    id bigserial PRIMARY KEY,
    asset_id bigint NOT NULL REFERENCES public.sql_assets(id) ON DELETE CASCADE,
    version_no integer NOT NULL CHECK (version_no > 0),
    dialect text NOT NULL
        CHECK (dialect IN ('bigquery', 'duckdb', 'postgresql', 'mysql', 'lookml', 'sheets_formula', 'dataform_sqlx')),
    body text NOT NULL DEFAULT '' CHECK (char_length(body) <= 200000),
    params_json jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (octet_length(params_json::text) <= 32768),
    change_summary text NOT NULL DEFAULT '' CHECK (char_length(change_summary) <= 1000),
    created_by bigint NOT NULL REFERENCES public.users(id),
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (asset_id, version_no)
);

CREATE INDEX IF NOT EXISTS sql_asset_versions_asset_idx
    ON public.sql_asset_versions (asset_id, version_no DESC);

CREATE TABLE IF NOT EXISTS public.sql_glossaries (
    id bigserial PRIMARY KEY,
    public_id uuid NOT NULL UNIQUE DEFAULT gen_random_uuid(),
    term text NOT NULL CHECK (char_length(trim(term)) BETWEEN 1 AND 120),
    code text NOT NULL DEFAULT '' CHECK (char_length(code) <= 80),
    domain text NOT NULL DEFAULT 'hospital'
        CHECK (domain IN ('hospital', 'revenue', 'emr', 'marketing', 'cohort', 'looker', 'general')),
    definition text NOT NULL DEFAULT '' CHECK (char_length(definition) <= 4000),
    formula_sql text NOT NULL DEFAULT '' CHECK (char_length(formula_sql) <= 20000),
    owner_note text NOT NULL DEFAULT '' CHECK (char_length(owner_note) <= 1000),
    visibility text NOT NULL DEFAULT 'private' CHECK (visibility IN ('private', 'team', 'company')),
    team_id bigint REFERENCES public.teams(id) ON DELETE SET NULL,
    created_by bigint NOT NULL REFERENCES public.users(id),
    updated_by bigint NOT NULL REFERENCES public.users(id),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    archived_at timestamptz
);

CREATE INDEX IF NOT EXISTS sql_glossaries_active_idx
    ON public.sql_glossaries (updated_at DESC)
    WHERE archived_at IS NULL;

CREATE TABLE IF NOT EXISTS public.sql_pipelines (
    id bigserial PRIMARY KEY,
    public_id uuid NOT NULL UNIQUE DEFAULT gen_random_uuid(),
    title text NOT NULL CHECK (char_length(trim(title)) BETWEEN 1 AND 200),
    description text NOT NULL DEFAULT '' CHECK (char_length(description) <= 2000),
    visibility text NOT NULL DEFAULT 'private' CHECK (visibility IN ('private', 'team', 'company')),
    team_id bigint REFERENCES public.teams(id) ON DELETE SET NULL,
    dag_json jsonb NOT NULL DEFAULT '{"nodes":[],"edges":[],"params":[]}'::jsonb
        CHECK (octet_length(dag_json::text) <= 262144),
    created_by bigint NOT NULL REFERENCES public.users(id),
    updated_by bigint NOT NULL REFERENCES public.users(id),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    archived_at timestamptz
);

CREATE INDEX IF NOT EXISTS sql_pipelines_active_idx
    ON public.sql_pipelines (updated_at DESC)
    WHERE archived_at IS NULL;

GRANT SELECT, INSERT, UPDATE, DELETE ON
    public.sql_assets,
    public.sql_asset_versions,
    public.sql_glossaries,
    public.sql_pipelines
    TO tbox_app;

GRANT USAGE, SELECT ON SEQUENCE
    public.sql_assets_id_seq,
    public.sql_asset_versions_id_seq,
    public.sql_glossaries_id_seq,
    public.sql_pipelines_id_seq
    TO tbox_app;

GRANT SELECT ON
    public.sql_assets,
    public.sql_asset_versions,
    public.sql_glossaries,
    public.sql_pipelines
    TO tbox_backup;

GRANT SELECT ON SEQUENCE
    public.sql_assets_id_seq,
    public.sql_asset_versions_id_seq,
    public.sql_glossaries_id_seq,
    public.sql_pipelines_id_seq
    TO tbox_backup;

COMMIT;

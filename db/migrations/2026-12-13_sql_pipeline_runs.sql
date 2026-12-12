-- MOA SQL Workbench: Pipeline Execution Audit Log (/sql/api/pipeline-runs). Additive, repeatable.
\set ON_ERROR_STOP on
BEGIN;
SET LOCAL ROLE tbox_owner;
SET LOCAL lock_timeout = '5s';

CREATE TABLE IF NOT EXISTS public.sql_pipeline_runs (
    id bigserial PRIMARY KEY,
    public_id uuid NOT NULL UNIQUE DEFAULT gen_random_uuid(),
    pipeline_id bigint REFERENCES public.sql_pipelines(id) ON DELETE SET NULL,
    pipeline_key text NOT NULL DEFAULT '' CHECK (char_length(pipeline_key) <= 120),
    pipeline_title text NOT NULL CHECK (char_length(trim(pipeline_title)) BETWEEN 1 AND 200),
    report_month text NOT NULL DEFAULT '' CHECK (char_length(report_month) <= 20),
    status text NOT NULL CHECK (status IN ('ok', 'warn', 'fail')),
    node_count integer NOT NULL DEFAULT 0 CHECK (node_count >= 0 AND node_count <= 200),
    dq_passed integer NOT NULL DEFAULT 0 CHECK (dq_passed >= 0),
    dq_warned integer NOT NULL DEFAULT 0 CHECK (dq_warned >= 0),
    dq_failed integer NOT NULL DEFAULT 0 CHECK (dq_failed >= 0),
    had_unmasked_phi boolean NOT NULL DEFAULT false,
    sources_json jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (octet_length(sources_json::text) <= 16384),
    summary_json jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (octet_length(summary_json::text) <= 16384),
    review_doc_public_id uuid,
    visibility text NOT NULL DEFAULT 'private' CHECK (visibility IN ('private', 'team', 'company')),
    team_id bigint REFERENCES public.teams(id) ON DELETE SET NULL,
    executed_by bigint NOT NULL REFERENCES public.users(id),
    executed_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS sql_pipeline_runs_recent_idx
    ON public.sql_pipeline_runs (executed_at DESC);

CREATE INDEX IF NOT EXISTS sql_pipeline_runs_actor_idx
    ON public.sql_pipeline_runs (executed_by, executed_at DESC);

GRANT SELECT, INSERT, UPDATE ON
    public.sql_pipeline_runs
    TO tbox_app;

GRANT USAGE, SELECT ON SEQUENCE
    public.sql_pipeline_runs_id_seq
    TO tbox_app;

GRANT SELECT ON
    public.sql_pipeline_runs
    TO tbox_backup;

GRANT SELECT ON SEQUENCE
    public.sql_pipeline_runs_id_seq
    TO tbox_backup;

COMMIT;

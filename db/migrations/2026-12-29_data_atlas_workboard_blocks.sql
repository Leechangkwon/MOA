-- MOA Data Atlas Phase 3: Persistent Workboard Snapshots (0-KRW read, incremental Flash refresh on sync)
-- 100% additive & idempotent migration.

BEGIN;
SET LOCAL ROLE tbox_owner;

CREATE TABLE IF NOT EXISTS public.atlas_workboard_snapshots (
    id BIGSERIAL PRIMARY KEY,
    scope_key TEXT NOT NULL UNIQUE,
    source_fingerprint TEXT NOT NULL DEFAULT '',
    anchor_date TEXT NOT NULL DEFAULT '2027-01-04',
    ai_mode TEXT NOT NULL DEFAULT 'deterministic' CHECK (ai_mode IN ('deterministic', 'gemini_hybrid')),
    ai_model TEXT NOT NULL DEFAULT 'deterministic-rust',
    asset_count INT NOT NULL DEFAULT 0,
    changed_asset_count INT NOT NULL DEFAULT 0,
    board_json JSONB NOT NULL DEFAULT '{}'::jsonb,
    synced_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS public.atlas_workboard_checks (
    user_id BIGINT NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
    item_key TEXT NOT NULL,
    checked BOOLEAN NOT NULL DEFAULT true,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, item_key)
);

CREATE INDEX IF NOT EXISTS idx_atlas_workboard_checks_user
    ON public.atlas_workboard_checks (user_id, updated_at DESC);

GRANT SELECT, INSERT, UPDATE, DELETE ON
    public.atlas_workboard_snapshots,
    public.atlas_workboard_checks
TO tbox_app;

GRANT USAGE, SELECT ON
    SEQUENCE public.atlas_workboard_snapshots_id_seq
TO tbox_app;

GRANT SELECT ON
    public.atlas_workboard_snapshots,
    public.atlas_workboard_checks
TO tbox_backup;

COMMIT;

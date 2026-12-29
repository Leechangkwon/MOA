BEGIN;

ALTER TABLE public.atlas_assets
    ADD COLUMN IF NOT EXISTS editor_payload_json JSONB;

ALTER TABLE public.atlas_assets
    ADD COLUMN IF NOT EXISTS editor_version INTEGER NOT NULL DEFAULT 1;

COMMIT;

BEGIN;

CREATE TABLE IF NOT EXISTS public.atlas_oauth_apps (
    provider         TEXT PRIMARY KEY CHECK (provider IN ('notion', 'google')),
    client_id        TEXT NOT NULL DEFAULT '',
    redirect_uri     TEXT NOT NULL DEFAULT '',
    encrypted_secret BYTEA NOT NULL,
    secret_nonce     BYTEA NOT NULL,
    updated_by       BIGINT REFERENCES public.users(id) ON DELETE SET NULL,
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now()
);

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'tbox_app') THEN
        GRANT SELECT, INSERT, UPDATE, DELETE ON public.atlas_oauth_apps TO tbox_app;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'tbox_backup') THEN
        GRANT SELECT ON public.atlas_oauth_apps TO tbox_backup;
    END IF;
END $$;

COMMIT;

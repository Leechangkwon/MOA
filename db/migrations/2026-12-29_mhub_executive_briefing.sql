-- MOA Unified Messenger Hub — Real-Time Executive Briefing & Human-in-the-Loop Draft Queue
-- Idempotent migration (safe to apply multiple times; never drops existing tables/data).

CREATE TABLE IF NOT EXISTS public.mhub_briefing_snapshots (
    id                 BIGSERIAL PRIMARY KEY,
    scope_key          TEXT NOT NULL UNIQUE,
    source_fingerprint TEXT NOT NULL,
    favorite_room_ids  TEXT[] NOT NULL DEFAULT '{}',
    message_count      INTEGER NOT NULL DEFAULT 0,
    ai_mode            TEXT NOT NULL DEFAULT 'deterministic',
    ai_model           TEXT NOT NULL DEFAULT 'deterministic-rust',
    briefing_json      JSONB NOT NULL DEFAULT '{}'::jsonb,
    updated_at         TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS public.mhub_draft_queue (
    id               BIGSERIAL PRIMARY KEY,
    public_id        UUID NOT NULL DEFAULT gen_random_uuid() UNIQUE,
    draft_kind       TEXT NOT NULL CHECK (draft_kind IN ('ceo_digest', 'report_supplement', 'staff_followup', 'reply_draft')),
    target_room_id   TEXT NOT NULL DEFAULT '',
    target_room_name TEXT NOT NULL DEFAULT '',
    source_msg_id    BIGINT,
    title            TEXT NOT NULL,
    body_text        TEXT NOT NULL,
    sources_json     JSONB NOT NULL DEFAULT '[]'::jsonb,
    status           TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'sent_self', 'approved_sent', 'dismissed')),
    sent_self_at     TIMESTAMPTZ,
    approved_sent_at TIMESTAMPTZ,
    created_by       BIGINT NOT NULL,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_mhub_draft_queue_status_created
    ON public.mhub_draft_queue (status, created_at DESC);

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'tbox_app') THEN
        GRANT SELECT, INSERT, UPDATE, DELETE ON public.mhub_briefing_snapshots TO tbox_app;
        GRANT USAGE, SELECT ON SEQUENCE public.mhub_briefing_snapshots_id_seq TO tbox_app;
        GRANT SELECT, INSERT, UPDATE, DELETE ON public.mhub_draft_queue TO tbox_app;
        GRANT USAGE, SELECT ON SEQUENCE public.mhub_draft_queue_id_seq TO tbox_app;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'tbox_backup') THEN
        GRANT SELECT ON public.mhub_briefing_snapshots TO tbox_backup;
        GRANT SELECT ON public.mhub_draft_queue TO tbox_backup;
    END IF;
END $$;

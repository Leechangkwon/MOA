-- MOA Data Collector & Unified Messenger Hub (KakaoTalk Iris + Telegram Bot)
-- Additive, idempotent migration — preserves all existing tables and data.

BEGIN;

-- 1. Extend atlas_assets source_system check & atlas_departments for department-scoped zero-duplicate collection
ALTER TABLE public.atlas_assets
  DROP CONSTRAINT IF EXISTS atlas_assets_source_system_check;

ALTER TABLE public.atlas_assets
  ADD CONSTRAINT atlas_assets_source_system_check CHECK (
    source_system = ANY (ARRAY[
      'notion_page'::text,
      'notion_db'::text,
      'notion_export'::text,
      'google_sheets'::text,
      'google_slides'::text,
      'google_docs'::text,
      'google_drive_file'::text,
      'bigquery_table'::text,
      'bigquery_view'::text,
      'bigquery_query'::text,
      'looker_studio'::text,
      'reference_vault'::text,
      'collector_upload'::text,
      'collector_manual'::text,
      'kakao_export'::text,
      'telegram_export'::text,
      'telegram_bot'::text
    ])
  );

ALTER TABLE public.atlas_departments
  ADD COLUMN IF NOT EXISTS notion_root_label TEXT NOT NULL DEFAULT '';

ALTER TABLE public.atlas_departments
  ADD COLUMN IF NOT EXISTS exclude_keywords TEXT[] NOT NULL DEFAULT '{}';

ALTER TABLE public.atlas_departments
  ADD COLUMN IF NOT EXISTS default_sensitivity TEXT NOT NULL DEFAULT 'company';

-- Enforce 1-Notion-root-1-department ownership for non-empty notion_root_id values
CREATE UNIQUE INDEX IF NOT EXISTS idx_atlas_departments_unique_notion_root
  ON public.atlas_departments (notion_root_id)
  WHERE notion_root_id <> '';

UPDATE public.atlas_departments
SET notion_root_label = CASE dept_code
      WHEN 'common_hq' THEN 'TU게더 허브'
      WHEN 'strategy' THEN '전략기획본부'
      WHEN 'brand_mkt' THEN '브랜드마케팅본부'
      WHEN 'visual_brand' THEN '비주얼&브랜딩실'
      WHEN 'data_team' THEN '데이터팀'
      WHEN 'ops_support' THEN '운영지원실'
      WHEN 'finance' THEN '재무본부'
      WHEN 'hr' THEN '인사팀'
      WHEN 'clinical_gangnam' THEN '강남점 진료·상담'
      ELSE dept_name
    END
WHERE notion_root_label = '';

UPDATE public.atlas_departments
SET exclude_keywords = ARRAY['TU 계정']
WHERE dept_code IN ('common_hq', 'strategy')
  AND cardinality(exclude_keywords) = 0;

UPDATE public.atlas_departments
SET default_sensitivity = 'private'
WHERE dept_code IN ('finance', 'hr')
  AND default_sensitivity = 'company';

-- 2. Collector deduplication registry (canonical_key + content_sha256)
CREATE TABLE IF NOT EXISTS public.atlas_collector_registry (
  canonical_key       TEXT PRIMARY KEY,
  source_type         TEXT NOT NULL,
  external_id         TEXT NOT NULL DEFAULT '',
  owner_dept_code     TEXT NOT NULL REFERENCES public.atlas_departments(dept_code) ON UPDATE CASCADE,
  asset_id            BIGINT REFERENCES public.atlas_assets(id) ON DELETE SET NULL,
  content_sha256      TEXT NOT NULL,
  title               TEXT NOT NULL DEFAULT '',
  status              TEXT NOT NULL DEFAULT 'active',
  first_collected_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
  last_collected_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_atlas_collector_reg_sha
  ON public.atlas_collector_registry (content_sha256);

CREATE INDEX IF NOT EXISTS idx_atlas_collector_reg_dept
  ON public.atlas_collector_registry (owner_dept_code, last_collected_at DESC);

-- 3. Collector run audit log
CREATE TABLE IF NOT EXISTS public.atlas_collector_runs (
  id                         BIGSERIAL PRIMARY KEY,
  public_id                  UUID NOT NULL DEFAULT gen_random_uuid() UNIQUE,
  dept_code                  TEXT NOT NULL REFERENCES public.atlas_departments(dept_code) ON UPDATE CASCADE,
  source_mode                TEXT NOT NULL,
  actor_user_id              BIGINT REFERENCES public.users(id) ON DELETE SET NULL,
  total_seen                 INTEGER NOT NULL DEFAULT 0,
  inserted_count             INTEGER NOT NULL DEFAULT 0,
  updated_count              INTEGER NOT NULL DEFAULT 0,
  skipped_unchanged          INTEGER NOT NULL DEFAULT 0,
  skipped_cross_dept         INTEGER NOT NULL DEFAULT 0,
  skipped_duplicate_content  INTEGER NOT NULL DEFAULT 0,
  skipped_security           INTEGER NOT NULL DEFAULT 0,
  detail_json                JSONB NOT NULL DEFAULT '{}'::jsonb,
  created_at                 TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_atlas_collector_runs_created
  ON public.atlas_collector_runs (created_at DESC);

-- 4. Unified Messenger Hub platforms (KakaoTalk Iris + Telegram Bot)
CREATE TABLE IF NOT EXISTS public.mhub_platforms (
  platform          TEXT PRIMARY KEY,
  label             TEXT NOT NULL,
  enabled           BOOLEAN NOT NULL DEFAULT true,
  mode              TEXT NOT NULL DEFAULT 'mock',
  endpoint_url      TEXT NOT NULL DEFAULT '',
  webhook_url       TEXT NOT NULL DEFAULT '',
  encrypted_secret  BYTEA,
  secret_nonce      BYTEA,
  last_offset       BIGINT NOT NULL DEFAULT 0,
  last_status       TEXT NOT NULL DEFAULT '',
  sort_order        INTEGER NOT NULL DEFAULT 50,
  updated_at        TIMESTAMPTZ NOT NULL DEFAULT now()
);

INSERT INTO public.mhub_platforms
  (platform, label, enabled, mode, endpoint_url, webhook_url, last_status, sort_order)
VALUES
  ('kakao', '카카오톡', true, 'live', 'http://127.0.0.1:3000', 'http://127.0.0.1:8080/api/webhooks/iris', 'Redroid Iris 대기 (동기화 버튼을 눌러 방을 불러오세요)', 10),
  ('telegram', '텔레그램', true, 'mock', 'https://api.telegram.org', 'http://127.0.0.1:8080/api/webhooks/telegram', 'Mock 텔레그램 봇 시뮬레이터 활성', 20)
ON CONFLICT (platform) DO NOTHING;

-- 5. Unified Messenger Hub rooms
CREATE TABLE IF NOT EXISTS public.mhub_rooms (
  room_id          TEXT PRIMARY KEY,
  room_name        TEXT NOT NULL,
  source           TEXT NOT NULL DEFAULT 'mock',
  platform         TEXT NOT NULL DEFAULT 'kakao',
  room_kind        TEXT NOT NULL DEFAULT 'group',
  member_count     INTEGER NOT NULL DEFAULT 0,
  last_preview     TEXT NOT NULL DEFAULT '',
  last_message_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
  last_ts          BIGINT NOT NULL DEFAULT 0,
  unread_count     INTEGER NOT NULL DEFAULT 0,
  is_favorite      BOOLEAN NOT NULL DEFAULT false,
  room_note        TEXT NOT NULL DEFAULT '',
  updated_at       TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_mhub_rooms_order
  ON public.mhub_rooms (is_favorite DESC, last_ts DESC, updated_at DESC);

CREATE INDEX IF NOT EXISTS idx_mhub_rooms_platform
  ON public.mhub_rooms (platform, last_ts DESC);

-- 6. Unified Messenger Hub messages
CREATE TABLE IF NOT EXISTS public.mhub_messages (
  id                BIGSERIAL PRIMARY KEY,
  room_id           TEXT NOT NULL REFERENCES public.mhub_rooms(room_id) ON DELETE CASCADE,
  room_name         TEXT NOT NULL DEFAULT '',
  platform          TEXT NOT NULL DEFAULT 'kakao',
  direction         TEXT NOT NULL DEFAULT 'inbound',
  sender            TEXT NOT NULL DEFAULT '',
  msg_type          TEXT NOT NULL DEFAULT 'text',
  body              TEXT NOT NULL DEFAULT '',
  attachments_json  JSONB NOT NULL DEFAULT '[]'::jsonb,
  raw_json          JSONB NOT NULL DEFAULT '{}'::jsonb,
  msg_ts            BIGINT NOT NULL DEFAULT 0,
  kakao_log_id      TEXT NOT NULL DEFAULT '',
  is_pinned         BOOLEAN NOT NULL DEFAULT false,
  created_at        TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_mhub_messages_room_id
  ON public.mhub_messages (room_id, id DESC);

CREATE INDEX IF NOT EXISTS idx_mhub_messages_dedup
  ON public.mhub_messages (room_id, kakao_log_id)
  WHERE kakao_log_id <> '';

-- 7. Unified Messenger Hub HTTP packet & event logs (secrets always redacted before write)
CREATE TABLE IF NOT EXISTS public.mhub_packet_logs (
  id           BIGSERIAL PRIMARY KEY,
  direction    TEXT NOT NULL,
  method       TEXT NOT NULL,
  endpoint     TEXT NOT NULL,
  status_code  INTEGER NOT NULL DEFAULT 200,
  payload_json JSONB NOT NULL DEFAULT '{}'::jsonb,
  created_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_mhub_packet_logs_id
  ON public.mhub_packet_logs (id DESC);

-- 8. Role grants (least privilege for tbox_app & read-only for tbox_backup)
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'tbox_app') THEN
    GRANT SELECT, INSERT, UPDATE, DELETE ON
      public.atlas_collector_registry,
      public.atlas_collector_runs,
      public.mhub_platforms,
      public.mhub_rooms,
      public.mhub_messages,
      public.mhub_packet_logs
    TO tbox_app;
    GRANT USAGE, SELECT, UPDATE ON SEQUENCE
      public.atlas_collector_runs_id_seq,
      public.mhub_messages_id_seq,
      public.mhub_packet_logs_id_seq
    TO tbox_app;
  END IF;
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'tbox_backup') THEN
    GRANT SELECT ON
      public.atlas_collector_registry,
      public.atlas_collector_runs,
      public.mhub_platforms,
      public.mhub_rooms,
      public.mhub_messages,
      public.mhub_packet_logs
    TO tbox_backup;
  END IF;
END $$;

COMMIT;

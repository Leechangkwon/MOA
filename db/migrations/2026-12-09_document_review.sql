-- MOA Document Review & Feedback App (/review/). Additive, repeatable.
\set ON_ERROR_STOP on
BEGIN;
SET LOCAL ROLE tbox_owner;
SET LOCAL lock_timeout = '5s';

CREATE TABLE IF NOT EXISTS public.review_documents (
    id bigserial PRIMARY KEY,
    public_id uuid NOT NULL UNIQUE DEFAULT gen_random_uuid(),
    title text NOT NULL CHECK (char_length(trim(title)) BETWEEN 1 AND 200),
    description text NOT NULL DEFAULT '' CHECK (char_length(description) <= 2000),
    visibility text NOT NULL DEFAULT 'company' CHECK (visibility IN ('private', 'team', 'company')),
    team_id bigint REFERENCES public.teams(id) ON DELETE SET NULL,
    source_kind text NOT NULL DEFAULT 'upload' CHECK (source_kind IN ('upload', 'tbox', 'community')),
    source_ref text,
    current_version integer NOT NULL DEFAULT 1 CHECK (current_version > 0),
    created_by bigint NOT NULL REFERENCES public.users(id),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    archived_at timestamptz
);

CREATE INDEX IF NOT EXISTS review_documents_active_idx
    ON public.review_documents (updated_at DESC)
    WHERE archived_at IS NULL;

CREATE TABLE IF NOT EXISTS public.review_versions (
    id bigserial PRIMARY KEY,
    doc_id bigint NOT NULL REFERENCES public.review_documents(id) ON DELETE CASCADE,
    version_no integer NOT NULL CHECK (version_no > 0),
    file_kind text NOT NULL CHECK (file_kind IN ('html', 'pdf', 'pptx', 'ppt', 'image')),
    original_name text NOT NULL CHECK (char_length(original_name) BETWEEN 1 AND 255),
    stored_rel_path text NOT NULL CHECK (char_length(stored_rel_path) BETWEEN 1 AND 512),
    sha256 text NOT NULL CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    byte_size bigint NOT NULL CHECK (byte_size > 0),
    page_count integer NOT NULL DEFAULT 1 CHECK (page_count BETWEEN 1 AND 500),
    render_status text NOT NULL DEFAULT 'ready' CHECK (render_status IN ('ready', 'partial', 'converting', 'failed')),
    render_note text NOT NULL DEFAULT '',
    change_summary text NOT NULL DEFAULT '' CHECK (char_length(change_summary) <= 1000),
    created_by bigint NOT NULL REFERENCES public.users(id),
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (doc_id, version_no)
);

CREATE TABLE IF NOT EXISTS public.review_pages (
    id bigserial PRIMARY KEY,
    public_id uuid NOT NULL UNIQUE DEFAULT gen_random_uuid(),
    version_id bigint NOT NULL REFERENCES public.review_versions(id) ON DELETE CASCADE,
    page_no integer NOT NULL CHECK (page_no BETWEEN 1 AND 500),
    label text NOT NULL DEFAULT '',
    title text NOT NULL DEFAULT '',
    width integer NOT NULL DEFAULT 1360 CHECK (width BETWEEN 64 AND 8000),
    height integer NOT NULL DEFAULT 765 CHECK (height BETWEEN 64 AND 8000),
    image_rel_path text,
    meta jsonb NOT NULL DEFAULT '{}'::jsonb,
    review_status text NOT NULL DEFAULT 'unreviewed'
        CHECK (review_status IN ('unreviewed', 'skip', 'feedback', 'changes_requested', 'approved')),
    tags jsonb NOT NULL DEFAULT '[]'::jsonb,
    last_seq bigint NOT NULL DEFAULT 0 CHECK (last_seq >= 0),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (version_id, page_no)
);

CREATE TABLE IF NOT EXISTS public.review_page_elements (
    page_id bigint NOT NULL REFERENCES public.review_pages(id) ON DELETE CASCADE,
    element_id text NOT NULL CHECK (element_id ~ '^[A-Za-z0-9_-]{1,64}$'),
    el_type text NOT NULL CHECK (el_type IN ('rectangle', 'diamond', 'ellipse', 'arrow', 'line', 'freedraw', 'text', 'frame')),
    version integer NOT NULL CHECK (version BETWEEN 1 AND 2147483646),
    version_nonce bigint NOT NULL CHECK (version_nonce BETWEEN 0 AND 4294967295),
    is_deleted boolean NOT NULL DEFAULT false,
    data jsonb NOT NULL CHECK (octet_length(data::text) <= 65536),
    created_by bigint NOT NULL REFERENCES public.users(id),
    updated_by bigint NOT NULL REFERENCES public.users(id),
    updated_seq bigint NOT NULL CHECK (updated_seq >= 0),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (page_id, element_id)
);

CREATE INDEX IF NOT EXISTS review_page_elements_seq_idx
    ON public.review_page_elements (page_id, updated_seq);

CREATE TABLE IF NOT EXISTS public.review_comments (
    id bigserial PRIMARY KEY,
    page_id bigint NOT NULL REFERENCES public.review_pages(id) ON DELETE CASCADE,
    parent_id bigint REFERENCES public.review_comments(id) ON DELETE CASCADE,
    author_id bigint NOT NULL REFERENCES public.users(id),
    body text NOT NULL CHECK (char_length(trim(body)) BETWEEN 1 AND 4000),
    tags jsonb NOT NULL DEFAULT '[]'::jsonb,
    resolved_at timestamptz,
    resolved_by bigint REFERENCES public.users(id),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS review_comments_page_idx
    ON public.review_comments (page_id, created_at ASC);

CREATE TABLE IF NOT EXISTS public.review_edit_logs (
    id bigserial PRIMARY KEY,
    doc_id bigint NOT NULL REFERENCES public.review_documents(id) ON DELETE CASCADE,
    from_version integer NOT NULL CHECK (from_version > 0),
    to_version integer NOT NULL CHECK (to_version > 0),
    page_no integer NOT NULL CHECK (page_no > 0),
    actor_id bigint NOT NULL REFERENCES public.users(id),
    diff_json jsonb NOT NULL DEFAULT '[]'::jsonb,
    summary text NOT NULL DEFAULT '' CHECK (char_length(summary) <= 1000),
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS review_edit_logs_doc_idx
    ON public.review_edit_logs (doc_id, created_at DESC);

GRANT SELECT, INSERT, UPDATE, DELETE ON
    public.review_documents,
    public.review_versions,
    public.review_pages,
    public.review_page_elements,
    public.review_comments,
    public.review_edit_logs
    TO tbox_app;

GRANT USAGE, SELECT ON SEQUENCE
    public.review_documents_id_seq,
    public.review_versions_id_seq,
    public.review_pages_id_seq,
    public.review_comments_id_seq,
    public.review_edit_logs_id_seq
    TO tbox_app;

GRANT SELECT ON
    public.review_documents,
    public.review_versions,
    public.review_pages,
    public.review_page_elements,
    public.review_comments,
    public.review_edit_logs
    TO tbox_backup;

GRANT SELECT ON SEQUENCE
    public.review_documents_id_seq,
    public.review_versions_id_seq,
    public.review_pages_id_seq,
    public.review_comments_id_seq,
    public.review_edit_logs_id_seq
    TO tbox_backup;

COMMIT;

-- db/migrations/2026-12-02_asana_work_ux.sql
-- MOA 「내 업무」 Asana 워크플로 개선 (M0 ~ M3) — 추가 전용 · 재실행 멱등 마이그레이션
-- 실행 계정: tbox_owner 또는 postgres (psql -v ON_ERROR_STOP=1 -f ...)
-- 롤백: 새 열·표·이력은 보존하고 앱 바이너리만 이전 버전으로 되돌린다.

\set ON_ERROR_STOP on

BEGIN;

-- 1. 작업 유형 · 승인 결과 · 완료 시각 (community.pages 확장)
ALTER TABLE community.pages
    ADD COLUMN IF NOT EXISTS work_item_type TEXT NOT NULL DEFAULT 'task',
    ADD COLUMN IF NOT EXISTS approval_state TEXT,
    ADD COLUMN IF NOT EXISTS completed_at   TIMESTAMPTZ;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
         WHERE conrelid = 'community.pages'::regclass
           AND conname = 'pages_work_item_type_check'
    ) THEN
        ALTER TABLE community.pages
            ADD CONSTRAINT pages_work_item_type_check
            CHECK (work_item_type IN ('task', 'milestone', 'approval'));
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
         WHERE conrelid = 'community.pages'::regclass
           AND conname = 'pages_approval_state_check'
    ) THEN
        ALTER TABLE community.pages
            ADD CONSTRAINT pages_approval_state_check
            CHECK (approval_state IS NULL OR approval_state IN ('pending', 'approved', 'changes_requested', 'rejected'));
    END IF;
END
$$;

-- 2. 작업 협업 참여자 (담당자 1명과 분리된 다수 팔로워 · 알림 대상 — 읽기/쓰기 권한 미부여)
CREATE TABLE IF NOT EXISTS community.task_collaborators (
    page_id  BIGINT      NOT NULL REFERENCES community.pages(id) ON DELETE CASCADE,
    user_id  BIGINT      NOT NULL REFERENCES public.users(id),
    added_by BIGINT      NOT NULL REFERENCES public.users(id),
    added_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (page_id, user_id)
);
CREATE INDEX IF NOT EXISTS task_collaborators_user_idx
    ON community.task_collaborators (user_id, page_id);

-- 3. 내 작업 개인 섹션 & 작업별 개인 섹션 배치 (프로젝트 섹션과 완전히 독립)
CREATE TABLE IF NOT EXISTS community.user_task_sections (
    id          BIGSERIAL   PRIMARY KEY,
    public_id   UUID        NOT NULL UNIQUE DEFAULT gen_random_uuid(),
    user_id     BIGINT      NOT NULL REFERENCES public.users(id),
    name        TEXT        NOT NULL CONSTRAINT user_task_sections_name_check
                            CHECK (char_length(btrim(name)) BETWEEN 1 AND 60),
    position    INT         NOT NULL DEFAULT 0,
    is_default  BOOLEAN     NOT NULL DEFAULT false,
    default_key TEXT,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX IF NOT EXISTS user_task_sections_user_name_uidx
    ON community.user_task_sections (user_id, lower(name));
CREATE INDEX IF NOT EXISTS user_task_sections_user_pos_idx
    ON community.user_task_sections (user_id, position, id);

CREATE TABLE IF NOT EXISTS community.user_task_placements (
    user_id    BIGINT      NOT NULL REFERENCES public.users(id),
    page_id    BIGINT      NOT NULL REFERENCES community.pages(id) ON DELETE CASCADE,
    section_id BIGINT      NOT NULL REFERENCES community.user_task_sections(id) ON DELETE CASCADE,
    position   INT         NOT NULL DEFAULT 0,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, page_id)
);
CREATE INDEX IF NOT EXISTS user_task_placements_sec_idx
    ON community.user_task_placements (user_id, section_id, position);

-- 4. 멀티홈 (단일 작업의 다중 프로젝트 배치 · 프로젝트별 독립 섹션/순서)
CREATE TABLE IF NOT EXISTS community.task_project_placements (
    page_id       BIGINT      NOT NULL REFERENCES community.pages(id) ON DELETE CASCADE,
    database_id   BIGINT      NOT NULL REFERENCES community.databases(id) ON DELETE CASCADE,
    section_value TEXT,
    position      INT         NOT NULL DEFAULT 0,
    added_by      BIGINT      NOT NULL REFERENCES public.users(id),
    added_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (page_id, database_id)
);
CREATE INDEX IF NOT EXISTS task_project_placements_db_idx
    ON community.task_project_placements (database_id, position, page_id);

-- 5. 작업 선후행 종속 관계 (FS · SS · FF · SF)
CREATE TABLE IF NOT EXISTS community.task_dependencies (
    task_id        BIGINT      NOT NULL REFERENCES community.pages(id) ON DELETE CASCADE,
    predecessor_id BIGINT      NOT NULL REFERENCES community.pages(id) ON DELETE CASCADE,
    dep_type       TEXT        NOT NULL DEFAULT 'FS' CONSTRAINT task_dependencies_type_check
                               CHECK (dep_type IN ('FS', 'SS', 'FF', 'SF')),
    lag_days       INT         NOT NULL DEFAULT 0 CONSTRAINT task_dependencies_lag_check
                               CHECK (lag_days BETWEEN -365 AND 365),
    created_by     BIGINT      NOT NULL REFERENCES public.users(id),
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (task_id, predecessor_id),
    CONSTRAINT task_dependencies_no_self CHECK (task_id <> predecessor_id)
);
CREATE INDEX IF NOT EXISTS task_dependencies_pred_idx
    ON community.task_dependencies (predecessor_id, task_id);

-- 6. 간트 기준선 (프로젝트당 1개 스냅샷)
CREATE TABLE IF NOT EXISTS community.project_baselines (
    database_id BIGINT      PRIMARY KEY REFERENCES community.databases(id) ON DELETE CASCADE,
    captured_by BIGINT      NOT NULL REFERENCES public.users(id),
    captured_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    entries     JSONB       NOT NULL DEFAULT '[]'::jsonb CONSTRAINT project_baselines_entries_check
                            CHECK (jsonb_typeof(entries) = 'array')
);

-- 7. 프로젝트 메시지 탭 (논리 삭제만 허용 · tbox_app DELETE 미부여)
CREATE TABLE IF NOT EXISTS community.project_messages (
    id          BIGSERIAL   PRIMARY KEY,
    public_id   UUID        NOT NULL UNIQUE DEFAULT gen_random_uuid(),
    database_id BIGINT      NOT NULL REFERENCES community.databases(id) ON DELETE CASCADE,
    title       TEXT        NOT NULL CONSTRAINT project_messages_title_check
                            CHECK (char_length(btrim(title)) BETWEEN 1 AND 120),
    body        TEXT        NOT NULL CONSTRAINT project_messages_body_check
                            CHECK (char_length(body) BETWEEN 1 AND 10000),
    pinned      BOOLEAN     NOT NULL DEFAULT false,
    author_id   BIGINT      NOT NULL REFERENCES public.users(id),
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at  TIMESTAMPTZ,
    deleted_by  BIGINT      REFERENCES public.users(id)
);
CREATE INDEX IF NOT EXISTS project_messages_db_idx
    ON community.project_messages (database_id, pinned DESC, created_at DESC)
    WHERE deleted_at IS NULL;

-- 8. 수신함 북마크/보관, 사용자별 마지막 방문 탭 기억, 요청 멱등성 키
ALTER TABLE community.notifications
    ADD COLUMN IF NOT EXISTS bookmarked_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS archived_at   TIMESTAMPTZ;

CREATE INDEX IF NOT EXISTS notifications_inbox_idx
    ON community.notifications (user_id, id DESC)
    WHERE archived_at IS NULL AND retracted_at IS NULL;

CREATE TABLE IF NOT EXISTS community.user_view_prefs (
    user_id      BIGINT      NOT NULL REFERENCES public.users(id),
    database_id  BIGINT      NOT NULL REFERENCES community.databases(id) ON DELETE CASCADE,
    last_view_id TEXT        NOT NULL CHECK (char_length(last_view_id) BETWEEN 1 AND 64),
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, database_id)
);

CREATE TABLE IF NOT EXISTS community.idempotency_keys (
    user_id       BIGINT      NOT NULL REFERENCES public.users(id),
    endpoint      TEXT        NOT NULL CHECK (char_length(endpoint) BETWEEN 1 AND 120),
    idem_key      UUID        NOT NULL,
    request_hash  TEXT        NOT NULL CHECK (char_length(request_hash) = 64),
    status_code   INT         NOT NULL,
    response_body JSONB       NOT NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, endpoint, idem_key)
);
CREATE INDEX IF NOT EXISTS idempotency_keys_created_idx
    ON community.idempotency_keys (created_at);

-- 9. 프로젝트 자동화 규칙 및 불변 실행 기록 (`C:S-14`: project_rule_runs 는 SELECT·INSERT 만 허용)
CREATE TABLE IF NOT EXISTS community.project_rules (
    id          BIGSERIAL   PRIMARY KEY,
    public_id   UUID        NOT NULL UNIQUE DEFAULT gen_random_uuid(),
    database_id BIGINT      NOT NULL REFERENCES community.databases(id) ON DELETE CASCADE,
    name        TEXT        NOT NULL CONSTRAINT project_rules_name_check
                            CHECK (char_length(btrim(name)) BETWEEN 1 AND 120),
    is_enabled  BOOLEAN     NOT NULL DEFAULT true,
    trigger     JSONB       NOT NULL CONSTRAINT project_rules_trigger_check
                            CHECK (jsonb_typeof(trigger) = 'object'),
    actions     JSONB       NOT NULL CONSTRAINT project_rules_actions_check
                            CHECK (jsonb_typeof(actions) = 'array' AND jsonb_array_length(actions) BETWEEN 1 AND 5),
    created_by  BIGINT      NOT NULL REFERENCES public.users(id),
    updated_by  BIGINT      NOT NULL REFERENCES public.users(id),
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at  TIMESTAMPTZ,
    deleted_by  BIGINT      REFERENCES public.users(id)
);
CREATE INDEX IF NOT EXISTS project_rules_db_active_idx
    ON community.project_rules (database_id, id ASC)
    WHERE deleted_at IS NULL;

CREATE TABLE IF NOT EXISTS community.project_rule_runs (
    id          BIGSERIAL   PRIMARY KEY,
    public_id   UUID        NOT NULL UNIQUE DEFAULT gen_random_uuid(),
    rule_id     BIGINT      NOT NULL REFERENCES community.project_rules(id) ON DELETE CASCADE,
    database_id BIGINT      NOT NULL REFERENCES community.databases(id) ON DELETE CASCADE,
    task_id     BIGINT      REFERENCES community.pages(id) ON DELETE SET NULL,
    actor_id    BIGINT      REFERENCES public.users(id),
    status      TEXT        NOT NULL CONSTRAINT project_rule_runs_status_check
                            CHECK (status IN ('ok', 'partial', 'skipped', 'failed')),
    summary     TEXT        NOT NULL CONSTRAINT project_rule_runs_summary_check
                            CHECK (char_length(summary) BETWEEN 1 AND 400),
    steps       JSONB       NOT NULL DEFAULT '[]'::jsonb CONSTRAINT project_rule_runs_steps_check
                            CHECK (jsonb_typeof(steps) = 'array'),
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS project_rule_runs_db_created_idx
    ON community.project_rule_runs (database_id, id DESC);
CREATE INDEX IF NOT EXISTS project_rule_runs_rule_created_idx
    ON community.project_rule_runs (rule_id, id DESC);

-- 10. 누적 CHECK 제약 확장 (notifications.kind · page_property_events.prop)
DO $$
DECLARE c record;
BEGIN
    FOR c IN
        SELECT conname, pg_get_constraintdef(oid) AS definition
          FROM pg_constraint
         WHERE conrelid = 'community.notifications'::regclass
           AND contype = 'c'
           AND pg_get_constraintdef(oid) LIKE '%kind%'
    LOOP
        IF position('''approval''' in c.definition) = 0
           OR position('''collaborator''' in c.definition) = 0
           OR position('''project_message''' in c.definition) = 0 THEN
            EXECUTE format('ALTER TABLE community.notifications DROP CONSTRAINT %I', c.conname);
            EXECUTE format(
                'ALTER TABLE community.notifications ADD CONSTRAINT %I CHECK ((%s) OR kind IN (''approval'',''collaborator'',''project_message''))',
                c.conname,
                substring(c.definition from 8 for length(c.definition) - 8)
            );
        END IF;
    END LOOP;

    FOR c IN
        SELECT conname, pg_get_constraintdef(oid) AS definition
          FROM pg_constraint
         WHERE conrelid = 'community.page_property_events'::regclass
           AND contype = 'c'
           AND pg_get_constraintdef(oid) LIKE '%prop%'
    LOOP
        IF position('''work_type''' in c.definition) = 0
           OR position('''approval''' in c.definition) = 0
           OR position('''multihome''' in c.definition) = 0
           OR position('''dependency''' in c.definition) = 0 THEN
            EXECUTE format('ALTER TABLE community.page_property_events DROP CONSTRAINT %I', c.conname);
            EXECUTE format(
                'ALTER TABLE community.page_property_events ADD CONSTRAINT %I CHECK ((%s) OR prop IN (''work_type'',''approval'',''multihome'',''dependency''))',
                c.conname,
                substring(c.definition from 8 for length(c.definition) - 8)
            );
        END IF;
    END LOOP;
END
$$;

-- 11. 최소 권한 부여 (grants.sql 끝 절과 동일)
DO $$
BEGIN
    REVOKE ALL ON
        community.task_collaborators,
        community.user_task_sections,
        community.user_task_placements,
        community.task_project_placements,
        community.task_dependencies,
        community.project_baselines,
        community.project_messages,
        community.user_view_prefs,
        community.idempotency_keys,
        community.project_rules,
        community.project_rule_runs
        FROM PUBLIC, tbox_app, tbox_backup;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'tbox_perm') THEN
        EXECUTE 'REVOKE ALL ON community.task_collaborators, community.user_task_sections, community.user_task_placements, community.task_project_placements, community.task_dependencies, community.project_baselines, community.project_messages, community.user_view_prefs, community.idempotency_keys, community.project_rules, community.project_rule_runs FROM tbox_perm';
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'tbox_push') THEN
        EXECUTE 'REVOKE ALL ON community.task_collaborators, community.user_task_sections, community.user_task_placements, community.task_project_placements, community.task_dependencies, community.project_baselines, community.project_messages, community.user_view_prefs, community.idempotency_keys, community.project_rules, community.project_rule_runs FROM tbox_push';
    END IF;

    GRANT SELECT, INSERT, DELETE ON community.task_collaborators, community.idempotency_keys TO tbox_app;
    GRANT SELECT, INSERT, UPDATE, DELETE ON
        community.user_task_sections,
        community.user_task_placements,
        community.task_project_placements,
        community.task_dependencies,
        community.project_baselines,
        community.user_view_prefs
        TO tbox_app;
    -- project_messages · project_rules 는 논리 삭제만 허용(DELETE 권한 미부여)
    GRANT SELECT, INSERT, UPDATE ON community.project_messages, community.project_rules TO tbox_app;
    -- project_rule_runs 는 불변 실행 기록(C:S-14): SELECT · INSERT 만 부여(UPDATE · DELETE 미부여)
    GRANT SELECT, INSERT ON community.project_rule_runs TO tbox_app;

    GRANT USAGE, SELECT ON SEQUENCE
        community.user_task_sections_id_seq,
        community.project_messages_id_seq,
        community.project_rules_id_seq,
        community.project_rule_runs_id_seq
        TO tbox_app;

    GRANT SELECT ON
        community.task_collaborators,
        community.user_task_sections,
        community.user_task_placements,
        community.task_project_placements,
        community.task_dependencies,
        community.project_baselines,
        community.project_messages,
        community.user_view_prefs,
        community.idempotency_keys,
        community.project_rules,
        community.project_rule_runs
        TO tbox_backup;
    GRANT SELECT ON SEQUENCE
        community.user_task_sections_id_seq,
        community.project_messages_id_seq,
        community.project_rules_id_seq,
        community.project_rule_runs_id_seq
        TO tbox_backup;
END
$$;

COMMIT;

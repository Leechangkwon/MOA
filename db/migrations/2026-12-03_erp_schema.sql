-- Additive ERP module schema inside unified PostgreSQL database (tbox_re).
-- Isolated from public and community schemas; zero changes to existing MOA tables.

CREATE SCHEMA IF NOT EXISTS erp;

CREATE TABLE IF NOT EXISTS erp.app_state (
  id TEXT PRIMARY KEY,
  revision INTEGER NOT NULL DEFAULT 0,
  body TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS erp.gateway_state (
  id TEXT PRIMARY KEY,
  revision INTEGER NOT NULL DEFAULT 0,
  body TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS erp.mailboxes (
  id TEXT PRIMARY KEY,
  address TEXT UNIQUE NOT NULL,
  revision INTEGER NOT NULL DEFAULT 0,
  body TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS erp.mail_messages (
  id TEXT PRIMARY KEY,
  mailbox_id TEXT NOT NULL,
  source_id TEXT,
  revision INTEGER NOT NULL DEFAULT 0,
  body TEXT NOT NULL,
  UNIQUE(mailbox_id, source_id)
);

CREATE TABLE IF NOT EXISTS erp.mail_keys (
  token_hash TEXT PRIMARY KEY,
  enabled INTEGER NOT NULL
);

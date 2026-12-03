-- Phase 1 Accounting I tables inside isolated `erp` schema of unified database `tbox_re`.
-- Strictly additive; zero changes to `public` or `community` schemas.

CREATE TABLE IF NOT EXISTS erp.acc_accounts (
  code TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  category TEXT NOT NULL CHECK (category IN ('asset','liability','equity','revenue','expense')),
  normal_side TEXT NOT NULL CHECK (normal_side IN ('debit','credit')),
  sub_type TEXT NOT NULL DEFAULT '',
  is_system INTEGER NOT NULL DEFAULT 0,
  is_active INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS erp.acc_partners (
  code TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  biz_no TEXT NOT NULL DEFAULT '',
  ceo_name TEXT NOT NULL DEFAULT '',
  kind TEXT NOT NULL DEFAULT 'both',
  email TEXT NOT NULL DEFAULT '',
  phone TEXT NOT NULL DEFAULT '',
  bank_name TEXT NOT NULL DEFAULT '',
  bank_account TEXT NOT NULL DEFAULT '',
  memo TEXT NOT NULL DEFAULT '',
  is_active INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS erp.acc_bank_accounts (
  code TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  bank_name TEXT NOT NULL DEFAULT '',
  account_no TEXT NOT NULL DEFAULT '',
  account_code TEXT NOT NULL DEFAULT '1030',
  opening_balance BIGINT NOT NULL DEFAULT 0,
  is_active INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS erp.acc_cards (
  code TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  issuer TEXT NOT NULL DEFAULT '',
  card_no_masked TEXT NOT NULL DEFAULT '',
  account_code TEXT NOT NULL DEFAULT '2530',
  settle_bank_code TEXT NOT NULL DEFAULT '',
  is_active INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS erp.acc_journals (
  id TEXT PRIMARY KEY,
  voucher_no TEXT UNIQUE NOT NULL,
  entry_date TEXT NOT NULL,
  kind TEXT NOT NULL,
  partner_code TEXT NOT NULL DEFAULT '',
  memo TEXT NOT NULL DEFAULT '',
  total_amount BIGINT NOT NULL DEFAULT 0,
  source_ref TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL DEFAULT 'posted',
  revision INTEGER NOT NULL DEFAULT 1,
  created_by TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS acc_journals_date_idx ON erp.acc_journals (entry_date, voucher_no);
CREATE INDEX IF NOT EXISTS acc_journals_source_idx ON erp.acc_journals (source_ref);

CREATE TABLE IF NOT EXISTS erp.acc_journal_lines (
  id TEXT PRIMARY KEY,
  journal_id TEXT NOT NULL REFERENCES erp.acc_journals(id) ON DELETE CASCADE,
  line_no INTEGER NOT NULL,
  side TEXT NOT NULL CHECK (side IN ('debit','credit')),
  account_code TEXT NOT NULL,
  partner_code TEXT NOT NULL DEFAULT '',
  bank_code TEXT NOT NULL DEFAULT '',
  card_code TEXT NOT NULL DEFAULT '',
  amount BIGINT NOT NULL,
  memo TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS acc_journal_lines_jid_idx ON erp.acc_journal_lines (journal_id, line_no);
CREATE INDEX IF NOT EXISTS acc_journal_lines_acct_idx ON erp.acc_journal_lines (account_code);

CREATE TABLE IF NOT EXISTS erp.acc_vat_vouchers (
  id TEXT PRIMARY KEY,
  journal_id TEXT NOT NULL REFERENCES erp.acc_journals(id) ON DELETE CASCADE,
  direction TEXT NOT NULL CHECK (direction IN ('sales','purchase')),
  entry_date TEXT NOT NULL,
  partner_code TEXT NOT NULL DEFAULT '',
  partner_name TEXT NOT NULL DEFAULT '',
  partner_biz_no TEXT NOT NULL DEFAULT '',
  vat_type TEXT NOT NULL,
  supply_amount BIGINT NOT NULL DEFAULT 0,
  tax_amount BIGINT NOT NULL DEFAULT 0,
  total_amount BIGINT NOT NULL DEFAULT 0,
  deductible INTEGER NOT NULL DEFAULT 1,
  etax_status TEXT NOT NULL DEFAULT 'unissued',
  nts_confirm_no TEXT NOT NULL DEFAULT '',
  memo TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS acc_vat_vouchers_date_idx ON erp.acc_vat_vouchers (entry_date, direction);

CREATE TABLE IF NOT EXISTS erp.acc_feeds (
  id TEXT PRIMARY KEY,
  feed_type TEXT NOT NULL,
  source_code TEXT NOT NULL DEFAULT '',
  tx_date TEXT NOT NULL,
  direction TEXT NOT NULL DEFAULT 'out',
  amount BIGINT NOT NULL DEFAULT 0,
  tax_amount BIGINT NOT NULL DEFAULT 0,
  counterparty TEXT NOT NULL DEFAULT '',
  biz_no TEXT NOT NULL DEFAULT '',
  approval_no TEXT NOT NULL DEFAULT '',
  memo TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL DEFAULT 'unmapped',
  journal_id TEXT NOT NULL DEFAULT '',
  provider TEXT NOT NULL DEFAULT 'csv',
  external_id TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS acc_feeds_lookup_idx ON erp.acc_feeds (feed_type, status, tx_date);

CREATE TABLE IF NOT EXISTS erp.acc_period_locks (
  ym TEXT PRIMARY KEY,
  locked_by TEXT NOT NULL DEFAULT '',
  locked_at TEXT NOT NULL,
  memo TEXT NOT NULL DEFAULT ''
);

CREATE TABLE IF NOT EXISTS erp.acc_api_connections (
  id TEXT PRIMARY KEY,
  category TEXT NOT NULL,
  provider TEXT NOT NULL,
  label TEXT NOT NULL DEFAULT '',
  endpoint_url TEXT NOT NULL DEFAULT '',
  env_key_prefix TEXT NOT NULL DEFAULT '',
  enabled INTEGER NOT NULL DEFAULT 0,
  last_sync_at TEXT NOT NULL DEFAULT '',
  last_status TEXT NOT NULL DEFAULT '',
  last_message TEXT NOT NULL DEFAULT '',
  config_json TEXT NOT NULL DEFAULT '{}',
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

GRANT USAGE ON SCHEMA erp TO rea_erp_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA erp TO rea_erp_app;
GRANT USAGE ON SCHEMA erp TO tbox_backup;
GRANT SELECT ON ALL TABLES IN SCHEMA erp TO tbox_backup;

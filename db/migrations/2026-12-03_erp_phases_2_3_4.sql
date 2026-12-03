-- Phases 2 (HR/Payroll), 3 (Tax), and 4 (Accounting II / Fixed Assets / Notes)
-- Additive tables inside isolated `erp` schema of unified database `tbox_re`.

CREATE TABLE IF NOT EXISTS erp.hr_employees (
  id TEXT PRIMARY KEY,
  emp_no TEXT UNIQUE NOT NULL,
  name TEXT NOT NULL,
  dept TEXT NOT NULL DEFAULT '',
  position TEXT NOT NULL DEFAULT '',
  emp_type TEXT NOT NULL DEFAULT 'regular' CHECK (emp_type IN ('regular','daily','contract')),
  hire_date TEXT NOT NULL,
  retire_date TEXT NOT NULL DEFAULT '',
  base_salary BIGINT NOT NULL DEFAULT 0,
  meal_allowance BIGINT NOT NULL DEFAULT 0,
  daily_rate BIGINT NOT NULL DEFAULT 0,
  bank_name TEXT NOT NULL DEFAULT '',
  bank_account TEXT NOT NULL DEFAULT '',
  email TEXT NOT NULL DEFAULT '',
  annual_leave_tenths INTEGER NOT NULL DEFAULT 150,
  status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active','retired')),
  memo TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS erp.hr_payroll_items (
  code TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  item_type TEXT NOT NULL CHECK (item_type IN ('pay','deduct')),
  taxable INTEGER NOT NULL DEFAULT 1,
  default_amount BIGINT NOT NULL DEFAULT 0,
  is_system INTEGER NOT NULL DEFAULT 0,
  is_active INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS erp.hr_attendance (
  id TEXT PRIMARY KEY,
  emp_id TEXT NOT NULL REFERENCES erp.hr_employees(id) ON DELETE CASCADE,
  work_date TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('work','overtime','annual_leave','half_leave','late','absent','daily_work')),
  hours_or_days BIGINT NOT NULL DEFAULT 1,
  memo TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS hr_attendance_date_idx ON erp.hr_attendance (work_date, emp_id);

CREATE TABLE IF NOT EXISTS erp.hr_payroll_runs (
  id TEXT PRIMARY KEY,
  ym TEXT NOT NULL,
  pay_type TEXT NOT NULL DEFAULT 'regular' CHECK (pay_type IN ('regular','bonus','daily')),
  title TEXT NOT NULL,
  pay_date TEXT NOT NULL,
  total_gross BIGINT NOT NULL DEFAULT 0,
  total_deduct BIGINT NOT NULL DEFAULT 0,
  total_net BIGINT NOT NULL DEFAULT 0,
  status TEXT NOT NULL DEFAULT 'draft' CHECK (status IN ('draft','confirmed','posted')),
  journal_id TEXT NOT NULL DEFAULT '',
  created_by TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS hr_payroll_runs_ym_idx ON erp.hr_payroll_runs (ym, pay_type);

CREATE TABLE IF NOT EXISTS erp.hr_payroll_lines (
  id TEXT PRIMARY KEY,
  run_id TEXT NOT NULL REFERENCES erp.hr_payroll_runs(id) ON DELETE CASCADE,
  emp_id TEXT NOT NULL,
  emp_no TEXT NOT NULL,
  emp_name TEXT NOT NULL,
  dept TEXT NOT NULL DEFAULT '',
  base_pay BIGINT NOT NULL DEFAULT 0,
  allowance_pay BIGINT NOT NULL DEFAULT 0,
  overtime_pay BIGINT NOT NULL DEFAULT 0,
  gross_pay BIGINT NOT NULL DEFAULT 0,
  taxable_pay BIGINT NOT NULL DEFAULT 0,
  np_amt BIGINT NOT NULL DEFAULT 0,
  hi_amt BIGINT NOT NULL DEFAULT 0,
  ltc_amt BIGINT NOT NULL DEFAULT 0,
  ei_amt BIGINT NOT NULL DEFAULT 0,
  income_tax BIGINT NOT NULL DEFAULT 0,
  local_tax BIGINT NOT NULL DEFAULT 0,
  other_deduct BIGINT NOT NULL DEFAULT 0,
  total_deduct BIGINT NOT NULL DEFAULT 0,
  net_pay BIGINT NOT NULL DEFAULT 0,
  detail_json TEXT NOT NULL DEFAULT '{}'
);
CREATE INDEX IF NOT EXISTS hr_payroll_lines_run_idx ON erp.hr_payroll_lines (run_id, emp_no);

CREATE TABLE IF NOT EXISTS erp.hr_insurance_filings (
  id TEXT PRIMARY KEY,
  emp_id TEXT NOT NULL REFERENCES erp.hr_employees(id) ON DELETE CASCADE,
  filing_type TEXT NOT NULL CHECK (filing_type IN ('acquire','loss','dependent')),
  base_monthly BIGINT NOT NULL DEFAULT 0,
  effective_date TEXT NOT NULL,
  reason TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL DEFAULT 'ready' CHECK (status IN ('ready','submitted')),
  created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS erp.tax_other_incomes (
  id TEXT PRIMARY KEY,
  income_type TEXT NOT NULL CHECK (income_type IN ('business_33','other_88')),
  earner_name TEXT NOT NULL,
  id_masked TEXT NOT NULL DEFAULT '',
  pay_date TEXT NOT NULL,
  gross_amount BIGINT NOT NULL DEFAULT 0,
  expense_amount BIGINT NOT NULL DEFAULT 0,
  tax_base BIGINT NOT NULL DEFAULT 0,
  income_tax BIGINT NOT NULL DEFAULT 0,
  local_tax BIGINT NOT NULL DEFAULT 0,
  net_amount BIGINT NOT NULL DEFAULT 0,
  journal_id TEXT NOT NULL DEFAULT '',
  memo TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS tax_other_incomes_date_idx ON erp.tax_other_incomes (pay_date, income_type);

CREATE TABLE IF NOT EXISTS erp.tax_returns (
  id TEXT PRIMARY KEY,
  tax_kind TEXT NOT NULL CHECK (tax_kind IN ('vat','withholding','corporate','yearend')),
  period_key TEXT NOT NULL,
  title TEXT NOT NULL,
  summary_json TEXT NOT NULL DEFAULT '{}',
  payable_tax BIGINT NOT NULL DEFAULT 0,
  status TEXT NOT NULL DEFAULT 'draft' CHECK (status IN ('draft','ready','filed')),
  created_by TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS tax_returns_kind_idx ON erp.tax_returns (tax_kind, period_key);

CREATE TABLE IF NOT EXISTS erp.tax_checklists (
  id TEXT PRIMARY KEY,
  tax_kind TEXT NOT NULL CHECK (tax_kind IN ('vat','corporate','withholding')),
  period_key TEXT NOT NULL,
  item_key TEXT NOT NULL,
  label TEXT NOT NULL,
  checked INTEGER NOT NULL DEFAULT 0,
  note TEXT NOT NULL DEFAULT '',
  updated_by TEXT NOT NULL DEFAULT '',
  updated_at TEXT NOT NULL,
  UNIQUE (tax_kind, period_key, item_key)
);

CREATE TABLE IF NOT EXISTS erp.acc_fixed_assets (
  id TEXT PRIMARY KEY,
  code TEXT UNIQUE NOT NULL,
  name TEXT NOT NULL,
  asset_account_code TEXT NOT NULL DEFAULT '2010',
  acq_date TEXT NOT NULL,
  acq_cost BIGINT NOT NULL DEFAULT 0,
  useful_months INTEGER NOT NULL DEFAULT 60,
  salvage_value BIGINT NOT NULL DEFAULT 0,
  method TEXT NOT NULL DEFAULT 'straight_line' CHECK (method IN ('straight_line','declining')),
  accum_depreciation BIGINT NOT NULL DEFAULT 0,
  last_depr_ym TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active','disposed')),
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS erp.acc_budgets (
  id TEXT PRIMARY KEY,
  ym TEXT NOT NULL,
  account_code TEXT NOT NULL,
  budget_amount BIGINT NOT NULL DEFAULT 0,
  control_mode TEXT NOT NULL DEFAULT 'warn' CHECK (control_mode IN ('none','warn','strict')),
  memo TEXT NOT NULL DEFAULT '',
  updated_at TEXT NOT NULL,
  UNIQUE (ym, account_code)
);

CREATE TABLE IF NOT EXISTS erp.acc_cash_plans (
  id TEXT PRIMARY KEY,
  plan_date TEXT NOT NULL,
  direction TEXT NOT NULL CHECK (direction IN ('in','out')),
  account_code TEXT NOT NULL DEFAULT '1030',
  partner_code TEXT NOT NULL DEFAULT '',
  amount BIGINT NOT NULL DEFAULT 0,
  memo TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL DEFAULT 'planned' CHECK (status IN ('planned','done','cancelled')),
  journal_id TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS acc_cash_plans_date_idx ON erp.acc_cash_plans (plan_date, status);

CREATE TABLE IF NOT EXISTS erp.acc_contracts (
  id TEXT PRIMARY KEY,
  code TEXT UNIQUE NOT NULL,
  title TEXT NOT NULL,
  partner_code TEXT NOT NULL DEFAULT '',
  partner_name TEXT NOT NULL DEFAULT '',
  monthly_supply BIGINT NOT NULL DEFAULT 0,
  vat_type TEXT NOT NULL DEFAULT 'tax_invoice',
  revenue_account_code TEXT NOT NULL DEFAULT '4120',
  start_ym TEXT NOT NULL,
  end_ym TEXT NOT NULL DEFAULT '',
  last_billed_ym TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active','paused','ended')),
  esign_status TEXT NOT NULL DEFAULT 'draft' CHECK (esign_status IN ('draft','sent','signed')),
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS erp.acc_notes (
  id TEXT PRIMARY KEY,
  note_kind TEXT NOT NULL CHECK (note_kind IN ('note_ar','note_ap','check_in','check_out')),
  note_no TEXT NOT NULL,
  partner_code TEXT NOT NULL DEFAULT '',
  partner_name TEXT NOT NULL DEFAULT '',
  issue_date TEXT NOT NULL,
  due_date TEXT NOT NULL,
  amount BIGINT NOT NULL DEFAULT 0,
  bank_name TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL DEFAULT 'holding' CHECK (status IN ('holding','collected','paid','endorsed','dishonored')),
  journal_id TEXT NOT NULL DEFAULT '',
  memo TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS acc_notes_due_idx ON erp.acc_notes (note_kind, status, due_date);

GRANT USAGE ON SCHEMA erp TO rea_erp_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA erp TO rea_erp_app;
GRANT USAGE ON SCHEMA erp TO tbox_backup;
GRANT SELECT ON ALL TABLES IN SCHEMA erp TO tbox_backup;

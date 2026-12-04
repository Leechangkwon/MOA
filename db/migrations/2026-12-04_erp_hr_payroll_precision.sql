-- MOA ERP HR Payroll Precision Migration (2026-12-04)
-- Target schema: erp

SET search_path TO erp, public;

ALTER TABLE erp.hr_employees
  ADD COLUMN IF NOT EXISTS fixed_overtime_pay BIGINT NOT NULL DEFAULT 0,
  ADD COLUMN IF NOT EXISTS fixed_allowance_pay BIGINT NOT NULL DEFAULT 0,
  ADD COLUMN IF NOT EXISTS dependents INTEGER NOT NULL DEFAULT 1,
  ADD COLUMN IF NOT EXISTS child_count INTEGER NOT NULL DEFAULT 0,
  ADD COLUMN IF NOT EXISTS tax_rate_pct INTEGER NOT NULL DEFAULT 100,
  ADD COLUMN IF NOT EXISTS ins_mode TEXT NOT NULL DEFAULT 'taxable',
  ADD COLUMN IF NOT EXISTS np_base_monthly BIGINT NOT NULL DEFAULT 0,
  ADD COLUMN IF NOT EXISTS hi_base_monthly BIGINT NOT NULL DEFAULT 0,
  ADD COLUMN IF NOT EXISTS ei_base_monthly BIGINT NOT NULL DEFAULT 0;

UPDATE erp.hr_payroll_items SET name = '국민연금(4.75%)' WHERE code = 'D100';
UPDATE erp.hr_payroll_items SET name = '건강보험(3.595%)' WHERE code = 'D200';
UPDATE erp.hr_payroll_items SET name = '장기요양보험(건보료의 13.14%)' WHERE code = 'D210';

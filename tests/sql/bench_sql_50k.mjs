import assert from 'node:assert/strict';
import path from 'node:path';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import { performance } from 'node:perf_hooks';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, '../..');
const require = createRequire(import.meta.url);

const Engine = require(path.join(repoRoot, 'public/assets/sql-engine.js'));

const TARGET_ROWS = 50000;
const BRANDS = ['리팅&셀팅', '플란', '다이트', '모모'];
const headers = ['기준월', '브랜드', '지점명', '병원매출', '테크랩스', '내원고객수'];

const rows = new Array(TARGET_ROWS);
for (let i = 0; i < TARGET_ROWS; i += 1) {
  const mIdx = i % 36;
  const year = 2024 + Math.floor(mIdx / 12);
  const month = (mIdx % 12) + 1;
  const branchNum = Math.floor(i / 36);
  const brand = BRANDS[branchNum % BRANDS.length];
  rows[i] = {
    기준월: `${year}-${String(month).padStart(2, '0')}`,
    브랜드: brand,
    지점명: `가상지점_${branchNum}`,
    병원매출: `${800 + (i % 900)},000,000`,
    테크랩스: `${220 + (i % 250)},000,000`,
    내원고객수: `${500 + (i % 700)}`,
  };
}

// 1. PHI scan on 50k rows
const tPhi0 = performance.now();
const phiFindings = Engine.scanPhi(headers, rows);
const msPhi = Math.round((performance.now() - tPhi0) * 10) / 10;
assert.equal(phiFindings.length, 0, 'non-PHI synthetic financial columns must not false-trigger');
assert.ok(msPhi < 500, `scanPhi took ${msPhi}ms (budget < 500ms)`);

// 2. Contract mapping + validation on 50k rows
const tMap0 = performance.now();
const sug = Engine.suggestMaestroColumnMapping('raw_maestro_hospital_monthly', headers);
assert.equal(sug.requiredMatched, sug.requiredTotal);
const mapped = Engine.applyMaestroContractMapping(headers, rows, {
  contractId: 'raw_maestro_hospital_monthly',
  columnMap: sug.columnMap,
  unitScale: 0.000001,
});
const val = Engine.validateMaestroContract('raw_maestro_hospital_monthly', mapped.headers, mapped.rows);
const msMapVal = Math.round((performance.now() - tMap0) * 10) / 10;
assert.equal(val.ok, true, `Contract validation failed: ${val.errors.join('; ')}`);
assert.equal(val.stats.rowCount, TARGET_ROWS);
assert.ok(msMapVal < 2500, `mapping+validate took ${msMapVal}ms (budget < 2500ms)`);

// 3. Formula-neutralized CSV export on 50k rows
const tCsv0 = performance.now();
const csv = Engine.rowsToCsv(mapped.headers, mapped.rows);
const msCsv = Math.round((performance.now() - tCsv0) * 10) / 10;
assert.ok(csv.length > 1_000_000);
assert.ok(msCsv < 2000, `rowsToCsv took ${msCsv}ms (budget < 2000ms)`);

// 4. What-If simulation + 4-slide HTML generation latency
const execModel = Engine.buildExecutiveReportModel({
  reportMonth: '2026-04',
  summaryRows: [
    { ord: 1, metric: '병원매출', cur_month: 209.5, prev_year_month: 201.8, yoy_pct: 3.8, ytd_cur: 859.8, ytd_prev: 772.3, ytd_yoy_pct: 11.3, annual_proj: 2579.5, bp_target: 2740.2, bp_attain_pct: 94.1, highlight: 1 },
  ],
  brandRows: [
    { period: '2026-04', brand: '리팅&셀팅', revenue: 65.1 },
    { period: '2026-04', brand: '플란', revenue: 61.2 },
  ],
  regionRows: [
    { period: '2026-04', region: '서울', revenue: 95.0 },
    { period: '2026-04', region: '서울 외', revenue: 114.5 },
  ],
  msoPlRows: [
    { entity_scope: '단순합산', brand: '전 브랜드 합계', hospital_revenue: 209.5, mso_revenue: 94.0, mso_cost: 93.4, mso_op: 0.6, mso_op_margin_pct: 0.6, fee_rate_pct: 13.2, highlight: 1 },
  ],
  growthBridgeRows: [
    { brand: '전 브랜드 합계', prev_rev_eok: 201.8, same_store_delta_eok: 4.5, new_store_rev_eok: 3.2, closed_store_delta_eok: 0.0, cur_rev_eok: 209.5, yoy_pct: 3.8, db_count: 74902, db_cpl_krw: 45000, arpu_manwon: 92.0, mkt_ratio_pct: 31.9, highlight: 1 },
  ],
  branchAlertRows: [
    { brand: '리팅&셀팅', branch: '강남본점', store_type: '기존점', cur_rev_eok: 18.3, yoy_pct: -16.6, mom_pct: -23.5, mkt_ratio_pct: 41.0, arpu_manwon: 72.0, alert_level: 'CRITICAL', alert_reason: '매출 급감 및 마케팅비 과다' },
  ],
  cashArRows: [
    { brand: '전 브랜드 합계', hospital_cash_eok: 110.2, mso_cash_eok: 56.4, total_cash_eok: 166.6, mso_ar_eok: 38.0, overdue_30d_eok: 4.8, runway_months: 3.4, next_month_bookings: 21358, booking_mom_pct: -2.1, data_status: '합성 실측', highlight: 1 },
  ],
  forecastRows: [
    { period: '2026-04', row_type: 'Actual', base_rev_eok: 209.5, bull_rev_eok: 209.5, bear_rev_eok: 209.5, bp_rev_eok: 222.0, var_vs_bp_eok: -12.5, mso_op_base_eok: 0.6 },
    { period: '2026-05', row_type: 'Forecast', base_rev_eok: 215.0, bull_rev_eok: 230.0, bear_rev_eok: 200.0, bp_rev_eok: 225.0, var_vs_bp_eok: -10.0, mso_op_base_eok: 1.2 },
    { period: '2026-06', row_type: 'Forecast', base_rev_eok: 218.0, bull_rev_eok: 234.0, bear_rev_eok: 202.0, bp_rev_eok: 228.0, var_vs_bp_eok: -10.0, mso_op_base_eok: 1.5 },
  ],
  dqResults: [{ nodeLabel: 'L1', rule: 'not_empty', passed: true, severity: 'ok', detail: 'OK' }],
});

const tRep0 = performance.now();
const wi = Engine.simulateExecutiveWhatIf(execModel, { mktDeltaPctPts: -1.5, rampBoostPct: 5, arCollectionPct: 60 });
const html = Engine.generateExecutiveReportHtml(wi);
const msRep = Math.round((performance.now() - tRep0) * 10) / 10;
assert.ok(html.includes('id="slide-4"'));
assert.ok(msRep < 100, `What-If + HTML took ${msRep}ms (budget < 100ms)`);

const heapMb = Math.round((process.memoryUsage().heapUsed / (1024 * 1024)) * 10) / 10;
console.log(
  `BENCH_50K: ALL OK | rows=${TARGET_ROWS} scanPhi=${msPhi}ms mapValidate=${msMapVal}ms rowsToCsv=${msCsv}ms reportHtml=${msRep}ms heap=${heapMb}MB`,
);

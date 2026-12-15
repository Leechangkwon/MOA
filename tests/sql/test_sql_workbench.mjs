import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, '../..');
const require = createRequire(import.meta.url);

const Engine = require(path.join(repoRoot, 'public/assets/sql-engine.js'));
const Pack = require(path.join(repoRoot, 'public/assets/sql-hospital-pack.js'));
const DentalPack = require(path.join(repoRoot, 'public/assets/sql-dental-pack.js'));

// 1. Static XSS / inline-style / eval guard on all authored SQL JS files
for (const rel of [
  'public/assets/sql-engine.js',
  'public/assets/sql-hospital-pack.js',
  'public/assets/sql-dental-pack.js',
  'public/assets/sql.js',
  'public/assets/sql-gcp-callback.js',
]) {
  const src = fs.readFileSync(path.join(repoRoot, rel), 'utf8');
  assert.equal(
    /(innerHTML|outerHTML|insertAdjacentHTML|document\.write\(|eval\(|new Function|\.style\.)/.test(src),
    false,
    `Forbidden DOM/XSS/inline-style pattern in ${rel}`,
  );
}

// 2. Synthetic hospital dataset + PHI auto-detection & masking
const datasets = Pack.buildSyntheticHospitalDatasets();
assert.equal(datasets.length, 5);
const patients = datasets.find((d) => d.tableName === 'raw_patients');
assert.equal(patients.rows.length, 120);

const phiFindings = Engine.scanPhi(patients.headers, patients.rows);
const detectedCols = new Set(phiFindings.map((f) => f.column));
assert.ok(detectedCols.has('환자명'), 'should detect 환자명');
assert.ok(detectedCols.has('주민번호'), 'should detect 주민번호');
assert.ok(detectedCols.has('연락처'), 'should detect 연락처');
assert.ok(detectedCols.has('patient_id'), 'should detect patient_id');

const decisions = {};
for (const f of phiFindings) {
  decisions[f.column] = { action: f.defaultAction, kind: f.kind };
}
const masked = Engine.applyPhiPolicy(patients.headers, patients.rows, decisions, 'test-salt');
assert.equal(masked.hasUnmaskedPhi, false);
assert.ok(masked.maskedColumns >= 4);
assert.match(masked.rows[0]['주민번호'], /^\d{4}\/[MF]$/);
assert.match(masked.rows[0]['연락처'], /^010-\*\*\*\*-\d{4}$/);
assert.match(masked.rows[0]['patient_id'], /^id_[0-9a-f]{16}$/);
assert.ok(masked.rows[0]['환자명'].includes('*'));

// Deterministic join key hash across tables
const hashA = Engine.maskValue('PT-10001', 'hash', 'same-salt');
const hashB = Engine.maskValue('PT-10001', 'hash', 'same-salt');
assert.equal(hashA, hashB);

// 3. CSV / TSV / JSON / NDJSON parsing
const csvRes = Engine.parseDelimitedText('\uFEFF"매출일","비고",금액\n2026-01-01,"강남, 본점",150000\n');
assert.deepEqual(csvRes.headers, ['매출일', '비고', '금액']);
assert.equal(csvRes.rows[0]['비고'], '강남, 본점');

const tsvRes = Engine.parseDelimitedText('branch\tamount\n강남점\t300000\n서초점\t250000');
assert.equal(tsvRes.delimiter, '\t');
assert.equal(tsvRes.rows.length, 2);

const ndjsonRes = Engine.parseJsonRecords('{"id":1,"dept":"피부과"}\n{"id":2,"dept":"치과"}\n');
assert.equal(ndjsonRes.rows.length, 2);
assert.equal(ndjsonRes.rows[1].dept, '치과');

// 4. BigQuery -> DuckDB transpiler & parameter binding
const bqSql = `
SELECT
  FORMAT_DATE('%Y-%m', bill_date) AS ym,
  DATE_TRUNC(bill_date, MONTH) AS m,
  DATE_DIFF(end_dt, start_dt, MONTH) AS diff_m,
  SAFE_DIVIDE(SUM(net_paid), COUNT(DISTINCT patient_id)) AS arpu,
  IFNULL(SAFE_CAST(discount AS INT64), 0) AS disc
FROM \`hospital-prod.emr_raw.raw_billing\`
WHERE bill_date >= DATE '{{start_date}}'
`;
const bound = Engine.bindParams(bqSql, { start_date: "2026-01-01" });
assert.ok(bound.includes("2026-01-01"));
const tr = Engine.transpileBigQueryToDuckDB(bound, { raw_billing: 'raw_billing' });
assert.ok(tr.sql.includes('"raw_billing"'), 'backtick table mapped');
assert.ok(tr.sql.includes('STRFTIME(CAST(bill_date AS DATE), \'%Y-%m\')'), 'FORMAT_DATE converted');
assert.ok(tr.sql.includes("DATE_TRUNC('month', CAST(bill_date AS DATE))"), 'DATE_TRUNC reordered');
assert.ok(tr.sql.includes("DATE_DIFF('month', CAST(start_dt AS DATE), CAST(end_dt AS DATE))"), 'DATE_DIFF reordered');
assert.ok(tr.sql.includes('CASE WHEN'), 'SAFE_DIVIDE converted');
assert.ok(tr.sql.includes('COALESCE('), 'IFNULL converted');
assert.ok(tr.sql.includes('TRY_CAST(discount AS BIGINT)'), 'SAFE_CAST & INT64 converted');
assert.ok(tr.transforms.length >= 6);

// 5. DuckDB -> BigQuery + LookML + Dataform + XSS-safe HTML report
const backToBq = Engine.transpileDuckDBToBigQuery(
  "SELECT STRFTIME(bill_date, '%Y-%m') AS ym, TRY_CAST(amt AS BIGINT) AS a FROM mart",
  'my-proj.hosp_mart',
);
assert.ok(backToBq.includes('SAFE_CAST(amt AS INT64)'));
assert.ok(backToBq.includes('FORMAT_DATE('));

const lookml = Engine.generateLookMLView('mart_kpi', '`p.d.mart_kpi`', ['bill_date', 'branch', 'net_revenue'], [
  { bill_date: '2026-01-01', branch: '강남본점', net_revenue: '1200000' },
]);
assert.ok(lookml.includes('view: mart_kpi'));
assert.ok(lookml.includes('dimension_group: bill_date'));
assert.ok(lookml.includes('measure: total_net_revenue'));

const sqlx = Engine.generateDataformSqlx(
  { id: 'mart_rev', tableName: 'mart_rev', layer: 'mart', sql: 'SELECT 1 AS a', dq: { unique_key: 'a' } },
  'p.hospital_mart',
);
assert.ok(sqlx.includes('type: "table"'));
assert.ok(sqlx.includes('uniqueKey: ["a"]'));

const reportHtml = Engine.generateStandaloneReportHtml(
  '<script>alert(1)</script>리포트',
  '테스트',
  [{ nodeLabel: 'L2', rule: 'reconcile_sum', passed: true, detail: 'OK' }],
  [{ title: '표', columns: ['c'], rows: [{ c: '<img src=x onerror=alert(1)>' }] }],
);
assert.equal(reportHtml.includes('<script>alert(1)</script>'), false);
assert.equal(reportHtml.includes('<img src=x'), false);
assert.ok(reportHtml.includes('&lt;script&gt;'));

// 6. Topological sort & cycle rejection on starter hospital DAGs
for (const p of Pack.STARTER_PIPELINES) {
  const ordered = Engine.topologicalOrder(p.dag);
  assert.equal(ordered.length, p.dag.nodes.length);
  assert.equal(ordered[0].layer, 'source');
  assert.equal(ordered[ordered.length - 1].layer, 'report');
}
assert.throws(() => {
  Engine.topologicalOrder({
    nodes: [
      { id: 'a', layer: 'staging' },
      { id: 'b', layer: 'mart' },
    ],
    edges: [
      { from: 'a', to: 'b' },
      { from: 'b', to: 'a' },
    ],
  });
});

// 7. Table name dot-preservation and 18-sheet deduplication
const normDot = Engine.normalizeTableName('플란부평_26년_9월_의약품_수불대장_v1.1_입고내역');
assert.ok(normDot.includes('입고내역'), `expected 입고내역 preserved in ${normDot}`);
const eighteenSheets = Array.from({ length: 18 }, (_, i) =>
  i < 2 ? '플란부평_26년_9월_의약품_수불대장_v1.총괄' : `시트_${i + 1}`,
);
const deduped = Engine.dedupeTableNames(eighteenSheets, new Set());
assert.equal(new Set(deduped).size, 18, 'all 18 sheets must receive unique names');

// 8. Smart recipes & guided group query builder with Korean columns
const mockTable = {
  name: '입고내역',
  headers: ['품목명', '입고수량', '원가금액'],
  profile: [
    { name: '품목명', inferredType: 'STRING', isUniqueKey: false },
    { name: '입고수량', inferredType: 'NUMERIC', isUniqueKey: false },
    { name: '원가금액', inferredType: 'NUMERIC', isUniqueKey: false },
  ],
};
const recipes = Engine.buildSmartRecipes(mockTable);
assert.equal(recipes.length, 5);
assert.ok(recipes[0].sql.includes('SELECT * FROM "입고내역" LIMIT 100'));
assert.ok(recipes[2].sql.includes('GROUP BY 1'));
assert.ok(recipes[2].sql.includes('"품목명"'));
assert.ok(recipes[2].sql.includes('"원가금액_합계"'));

const guidedSql = Engine.buildGuidedGroupQuery({
  tableName: '입고내역',
  groupCols: ['품목명'],
  aggSpec: [{ col: '원가금액', fn: 'SUM' }],
  whereCol: '품목명',
  whereVal: "리도카인'주",
  limit: 50,
});
assert.ok(guidedSql.includes('SUM(TRY_CAST'));
assert.ok(guidedSql.includes("리도카인''주"));
assert.ok(guidedSql.includes('GROUP BY 1'));

// 9. Smart XLSX header row detection (title in row 0, real headers in row 2)
const { detectHeaderRowIndex } = await import(
  new URL('../../tools/sql-vendor/entry-xlsx.mjs', import.meta.url).href
);
assert.equal(
  detectHeaderRowIndex([
    ['플란부평 26년 9월 의약품 수불대장'],
    [],
    ['품목코드', '품목명', '규격', '입고수량', '원가금액'],
    ['MED001', '리도카인', '20ml', '10', '50000'],
  ]),
  2,
);
assert.equal(
  detectHeaderRowIndex([
    ['품목코드', '품목명', '규격', '입고수량', '원가금액'],
    ['MED001', '리도카인', '20ml', '10', '50000'],
  ]),
  0,
);

// 10. Improved summary_상세-style header detection (skip top '합계'/'0'/'true' bars)
assert.equal(
  detectHeaderRowIndex([
    ['', '', '', '', '', '', '', '', 'true'],
    ['', '', '', '', '', '', '0', '0'],
    ['', '', '', '', '', '합계', '0', '0'],
    ['분류', '라인', '품목코드', '', '품목명', '단가', '구분', '기초 재고(조정)'],
    ['기공재료', 'MUA', 'AAM054', '', 'ACMUAR804817', '27830', '0', '0'],
  ]),
  3,
);

// 11. 2-row merged header extraction, wrangling (subtotals/numbers/fill-down), and multi-sheet merge
const twoRowRaw = [
  ['26년 9월 재고수불내역', '', '', '', '', ''],
  ['품목분류', '품목명', '', '기초재고', '', '출고'],
  ['', '', '', '수량', '금액', '수량'],
  ['기공재료', '리도카인', '', '10', '27,830원', '2'],
  ['', '헥사메딘', '', '5', '(1,500)', '1'],
  ['합계', '', '', '15', '26,330원', '3'],
  ['', '', '', '', '', ''],
];
const extractedTwo = Engine.extractHeadersFromMatrix(twoRowRaw, 1, true);
assert.equal(extractedTwo.dataStartIdx, 3);
assert.equal(extractedTwo.columns[0].name, '품목분류');
assert.equal(extractedTwo.columns[2].isAllEmpty, true);
assert.equal(extractedTwo.columns[3].name, '기초재고_수량');
assert.equal(extractedTwo.columns[4].name, '기초재고_금액');
assert.equal(extractedTwo.columns[5].name, '출고_수량');

const wrangled = Engine.applyPrepRecipeToMatrix(
  twoRowRaw,
  {
    headerRowIdx: 1,
    mergeTwoRowHeader: true,
    dropBlankRows: true,
    dropSubtotalRows: true,
    addSourceSheetCol: true,
    columns: [
      { index: 0, include: true, name: '품목분류', castType: 'text', fillDown: true },
      { index: 1, include: true, name: '품목명', castType: 'text', fillDown: false },
      { index: 2, include: false, name: 'col_3', castType: 'auto', fillDown: false },
      { index: 3, include: true, name: '기초재고_수량', castType: 'number', fillDown: false },
      { index: 4, include: true, name: '기초재고_금액', castType: 'number', fillDown: false },
      { index: 5, include: true, name: '출고_수량', castType: 'number', fillDown: false },
    ],
  },
  'b1f_메인의약품창고',
);
assert.equal(wrangled.removedSubtotalCount, 1);
assert.equal(wrangled.removedBlankCount, 1);
assert.deepEqual(wrangled.headers, ['시트명', '품목분류', '품목명', '기초재고_수량', '기초재고_금액', '출고_수량']);
assert.equal(wrangled.rows.length, 2);
assert.equal(wrangled.rows[0]['기초재고_금액'], '27830');
assert.equal(wrangled.rows[1]['품목분류'], '기공재료'); // filled down
assert.equal(wrangled.rows[1]['기초재고_금액'], '-1500');

const wrangled2 = Engine.applyPrepRecipeToMatrix(
  twoRowRaw,
  {
    headerRowIdx: 1,
    mergeTwoRowHeader: true,
    dropBlankRows: true,
    dropSubtotalRows: true,
    addSourceSheetCol: true,
    columns: [
      { index: 0, include: true, name: '품목분류', castType: 'text', fillDown: true },
      { index: 1, include: true, name: '품목명', castType: 'text', fillDown: false },
      { index: 2, include: false, name: 'col_3', castType: 'auto', fillDown: false },
      { index: 3, include: true, name: '기초재고_수량', castType: 'number', fillDown: false },
      { index: 4, include: true, name: '기초재고_금액', castType: 'number', fillDown: false },
      { index: 5, include: true, name: '출고_수량', castType: 'number', fillDown: false },
    ],
  },
  't_2f_공급실',
);
const mergedSheets = Engine.mergePreparedDatasets([wrangled, wrangled2]);
assert.equal(mergedSheets.rows.length, 4);
assert.equal(mergedSheets.rows[0]['시트명'], 'b1f_메인의약품창고');
assert.equal(mergedSheets.rows[2]['시트명'], 't_2f_공급실');

// 12. Wide matrix month detection & hierarchical Unpivot
const wideRaw = [
  ['Maestro Monthly KPI', '', '', '', '', ''],
  ['구분', '지역', '지점', '2025-07', '2025-08', 'Sep-25'],
  ['Revenue', '서울', '강남', '1,850', '1,920', '2,010'],
  ['', '', '청담', '620', '0', '680'],
  ['', '서울 외', '부산', '1,100', '1,180', ''],
  ['합계', '', '', '3,570', '3,100', '2,690'],
];
const detectedMonths = Engine.detectMonthColumns(wideRaw[1]);
assert.equal(detectedMonths.length, 3);
assert.deepEqual(
  detectedMonths.map((m) => m.ym),
  ['2025-07', '2025-08', '2025-09'],
);
const unpivoted = Engine.unpivotWideMatrix(wideRaw, {
  headerRowIdx: 1,
  hierarchicalFillDown: true,
  dropSubtotalRows: true,
  dropZeroOrBlank: true,
  addSourceSheetCol: true,
  sourceSheetName: 'Liting',
});
assert.deepEqual(unpivoted.headers, ['시트명', '구분', '지역', '지점', 'report_month', 'value']);
assert.equal(unpivoted.rows.length, 7); // 3 + 2 (zero skipped) + 2 (blank skipped), subtotal row dropped
assert.equal(unpivoted.rows[3]['구분'], 'Revenue');
assert.equal(unpivoted.rows[3]['지역'], '서울');
assert.equal(unpivoted.rows[3]['지점'], '청담');
assert.equal(unpivoted.rows[5]['지역'], '서울 외');
assert.equal(unpivoted.rows[5]['value'], 1100);

// 13. Synthetic Maestro Hospital & MSO datasets + DAG topology & enhanced DQ rules
const maestroSets = Pack.buildSyntheticMaestroMsoDatasets();
assert.equal(maestroSets.length, 5);
assert.ok(maestroSets.some((d) => d.tableName === 'raw_maestro_hospital_monthly'));
assert.ok(maestroSets.some((d) => d.tableName === 'raw_maestro_bp_targets'));
assert.ok(maestroSets.some((d) => d.tableName === 'raw_maestro_mso_pl'));
assert.ok(maestroSets.some((d) => d.tableName === 'raw_maestro_entity_map'));
assert.ok(maestroSets.some((d) => d.tableName === 'raw_maestro_cash_ar'));
const bpFuture = maestroSets.find((d) => d.tableName === 'raw_maestro_bp_targets');
assert.ok(bpFuture.rows.some((r) => r.report_month === '2026-07'), 'must include +3 future BP months');

const maestroPipe = Pack.STARTER_PIPELINES.find((p) => p.key === 'pipe_maestro_hospital_mso_exec');
assert.ok(maestroPipe, 'Maestro executive pipeline should exist');
const mOrdered = Engine.topologicalOrder(maestroPipe.dag);
assert.equal(mOrdered.length, maestroPipe.dag.nodes.length);
assert.ok(maestroPipe.dag.nodes.some((n) => n.tableName === 'rep_ceo_growth_bridge'));
assert.ok(maestroPipe.dag.nodes.some((n) => n.tableName === 'rep_ceo_branch_alerts'));
assert.ok(maestroPipe.dag.nodes.some((n) => n.tableName === 'rep_ceo_cash_ar'));
assert.ok(maestroPipe.dag.nodes.some((n) => n.tableName === 'rep_ceo_rolling_forecast'));
const stgMaestro = maestroPipe.dag.nodes.find((n) => n.id === 'stg_maestro_kpi_clean');
assert.ok(Array.isArray(stgMaestro.dq.formula_sanity) && stgMaestro.dq.formula_sanity.length >= 2);
const martMaestro = maestroPipe.dag.nodes.find((n) => n.id === 'mart_maestro_brand_monthly');
assert.equal(martMaestro.dq.threshold_alert.col, 'mkt_ratio_pct');

// 14. Executive 4-slide HTML/SVG report model & XSS safety
const execModel = Engine.buildExecutiveReportModel({
  title: '<script>alert(9)</script>Project Maestro 보고서',
  reportMonth: '2026-04',
  pipelineTitle: 'Maestro 표준 DAG',
  unitLabel: '억원',
  summaryRows: [
    {
      metric: '병원매출(계열사 합산)',
      cur_month: 185.2,
      prev_year_month: 158.4,
      yoy_pct: 16.9,
      ytd_cur: 710.5,
      ytd_prev: 602.1,
      ytd_yoy_pct: 18.0,
      annual_proj: 2131.5,
      bp_target: 2200.0,
      bp_attain_pct: 96.9,
      highlight: 1,
    },
  ],
  brandRows: [
    { period: '2026-03', brand: '리팅&셀팅', revenue: 52.1 },
    { period: '2026-03', brand: '플란', revenue: 64.0 },
    { period: '2026-04', brand: '리팅&셀팅', revenue: 55.4 },
    { period: '2026-04', brand: '플란', revenue: 67.8 },
  ],
  regionRows: [
    { period: '2026-03', region: '서울', revenue: 48.0 },
    { period: '2026-03', region: '서울 외', revenue: 68.1 },
    { period: '2026-04', region: '서울', revenue: 50.2 },
    { period: '2026-04', region: '서울 외', revenue: 73.0 },
  ],
  msoPlRows: [
    {
      entity_scope: '병원 별도',
      brand: '리팅&셀팅',
      hospital_revenue: 55.4,
      mso_revenue: 0,
      mso_cost: 0,
      mso_op: 0,
      mso_op_margin_pct: 0,
      fee_rate_pct: 14.5,
    },
    {
      entity_scope: 'MSO 별도',
      brand: '<img src=x onerror=alert(1)>리팅랩스',
      hospital_revenue: 0,
      mso_revenue: 24.5,
      mso_cost: 21.1,
      mso_op: 3.4,
      mso_op_margin_pct: 13.9,
      fee_rate_pct: 14.5,
    },
  ],
  growthBridgeRows: [
    {
      brand: '전 브랜드 합계',
      prev_rev_eok: 158.4,
      same_store_delta_eok: 14.2,
      new_store_rev_eok: 12.6,
      closed_store_delta_eok: 0.0,
      cur_rev_eok: 185.2,
      yoy_pct: 16.9,
      db_count: 14200,
      db_cpl_krw: 62000,
      db_to_consult_pct: 46.5,
      consult_to_visit_pct: 71.2,
      arpu_manwon: 142.3,
      mkt_ratio_pct: 29.4,
      highlight: 1,
    },
  ],
  branchAlertRows: [
    {
      brand: '리팅&셀팅',
      branch: '<svg onload=alert(2)>강남본점',
      store_type: '기존점',
      cur_rev_eok: 15.2,
      yoy_pct: -14.8,
      mom_pct: -11.2,
      mkt_ratio_pct: 39.5,
      arpu_manwon: 72.1,
      alert_level: 'CRITICAL',
      alert_reason: '매출 급감 및 마케팅비 과다',
    },
  ],
  cashArRows: [
    {
      brand: '전 브랜드 합계',
      hospital_cash_eok: 82.5,
      mso_cash_eok: 44.0,
      total_cash_eok: 126.5,
      mso_ar_eok: 31.2,
      overdue_30d_eok: 4.5,
      overdue_ratio_pct: 14.4,
      runway_months: 4.2,
      next_month_bookings: 11850,
      booking_mom_pct: 3.4,
      data_status: '합성 실측',
      highlight: 1,
    },
  ],
  forecastRows: [
    { period: '2026-04', row_type: 'Actual', base_rev_eok: 185.2, bull_rev_eok: 185.2, bear_rev_eok: 185.2, bp_rev_eok: 192.0, var_vs_bp_eok: -6.8, mso_op_base_eok: 14.8 },
    { period: '2026-05', row_type: 'Forecast', base_rev_eok: 191.0, bull_rev_eok: 206.3, bear_rev_eok: 175.7, bp_rev_eok: 196.0, var_vs_bp_eok: -5.0, mso_op_base_eok: 15.4 },
    { period: '2026-06', row_type: 'Forecast', base_rev_eok: 194.2, bull_rev_eok: 209.7, bear_rev_eok: 178.7, bp_rev_eok: 198.0, var_vs_bp_eok: -3.8, mso_op_base_eok: 15.9 },
    { period: '2026-07', row_type: 'Forecast', base_rev_eok: 197.5, bull_rev_eok: 213.3, bear_rev_eok: 181.7, bp_rev_eok: 200.0, var_vs_bp_eok: -2.5, mso_op_base_eok: 16.3 },
  ],
  dqResults: [
    { nodeLabel: 'L1', rule: 'formula_sanity', passed: true, severity: 'ok', detail: '항등식 일치' },
    { nodeLabel: 'L2', rule: 'threshold_alert', passed: true, severity: 'warn', detail: '경고 1건' },
  ],
});
const execHtml = Engine.generateExecutiveReportHtml(execModel);
assert.equal(execHtml.includes('<script>alert(9)</script>'), false);
assert.equal(execHtml.includes('<img src=x'), false);
assert.equal(execHtml.includes('<svg onload=alert(2)>'), false);
assert.ok(execHtml.includes('&lt;script&gt;'));
assert.equal((execHtml.match(/<section class="slide"/g) || []).length, 4, 'must generate 4 /review/-compatible slides');
assert.equal((execHtml.match(/<svg /g) || []).length, 4, 'must embed 4 SVG charts (Brand, Region, Bridge, Forecast)');
assert.ok(execHtml.includes('id="slide-1"'), 'must assign id="slide-1"');
assert.ok(execHtml.includes('id="slide-2"'), 'must assign id="slide-2"');
assert.ok(execHtml.includes('id="slide-3"'), 'must assign id="slide-3"');
assert.ok(execHtml.includes('id="slide-4"'), 'must assign id="slide-4"');
assert.ok(execHtml.includes('moa-review-goto'), 'must handle /review/ postMessage slide switching');
assert.ok(execHtml.includes('병원 별도'));
assert.ok(execHtml.includes('MSO 별도'));
assert.ok(execHtml.includes('기존점'));
assert.ok(execHtml.includes('신규점'));
assert.ok(execHtml.includes('CRITICAL'));
assert.ok(execHtml.includes('Runway'));
assert.ok(execHtml.includes('의사결정'));

// 15. Security Hardening: SHA-256 hash mask, late-row scanPhi, CSV formula injection, bindParams, postMessage origin guard
const hash1 = Engine.maskValue('PT-10001', 'hash', 'salt-alpha');
const hash2 = Engine.maskValue('PT-10001', 'hash', 'salt-beta');
assert.match(hash1, /^id_[0-9a-f]{16}$/);
assert.notEqual(hash1, hash2);

const largeRows = [];
for (let i = 0; i < 400; i += 1) {
  largeRows.push({
    note: i === 350 ? 'contact 010-1234-5678' : 'normal text',
    생년월일: '1988-05-01',
    사업자번호: '123-45-67890',
  });
}
const largeFindings = Engine.scanPhi(['note', '생년월일', '사업자번호'], largeRows);
const largeCols = new Set(largeFindings.map((f) => f.column));
assert.ok(largeCols.has('note'), 'must detect PHI beyond row 200');
assert.ok(largeCols.has('생년월일'), 'must detect 생년월일');
assert.ok(largeCols.has('사업자번호'), 'must detect 사업자번호');
assert.equal(Engine.maskValue('1988-05-01', 'dob', 's'), '1988-**-**');
assert.equal(Engine.maskValue('123-45-67890', 'biz_no', 's'), '123-**-*****');

const formulaCsv = Engine.rowsToCsv(['a', 'b', 'c', 'd'], [{
  a: '=CMD|calc!A0',
  b: '+SUM(1,2)',
  c: -12.5,
  d: '-2+3+cmd',
}]);
assert.ok(formulaCsv.includes("'=CMD|calc!A0"));
assert.ok(formulaCsv.includes("'+SUM(1,2)"));
assert.ok(formulaCsv.includes(',-12.5,'));
assert.ok(formulaCsv.includes("'-2+3+cmd"));

const safeBound = Engine.bindParams("SELECT '{{report_month}}', '{{note}}'", {
  report_month: "2026-04' OR '1'='1",
  note: "ok\u0000text",
});
assert.ok(safeBound.includes("'2026-04'"));
assert.equal(safeBound.includes('\u0000'), false);
assert.ok(execHtml.includes('ev.source!==window.parent'), 'generated HTML must verify parent postMessage source');

// 16. Arrow HUGEINT/Int64 TypedArray decoding & sql.js regression guards
assert.equal(Engine.decodeArrowCellValue(new Uint32Array([9258, 0, 0, 0])), 9258);
assert.equal(Engine.decodeArrowCellValue(new Uint32Array([0xffffffff, 0xffffffff, 0xffffffff, 0xffffffff])), -1);
assert.equal(Engine.decodeArrowCellValue(new Uint32Array([0, 0, 1, 0])), '18446744073709551616');
assert.equal(Engine.decodeArrowCellValue(new Int32Array([42, 0])), 42);
assert.equal(Engine.decodeArrowCellValue(123456n), 123456);
assert.equal(Engine.decodeArrowCellValue(new Date('2026-04-15T00:00:00Z')), '2026-04-15');

const sqlJsSrc = fs.readFileSync(path.join(repoRoot, 'public/assets/sql.js'), 'utf8');
const phiStart = sqlJsSrc.indexOf('function openPhiDialog(');
const phiEnd = sqlJsSrc.indexOf('async function ingestParsedDatasets(');
assert.ok(phiStart > 0 && phiEnd > phiStart);
assert.equal(
  sqlJsSrc.slice(phiStart, phiEnd).includes('model.failedNodes'),
  false,
  'openPhiDialog must not reference undefined model.failedNodes',
);
const subStart = sqlJsSrc.indexOf('async function submitExecutiveReportToReview(');
assert.ok(subStart > 0);
const subSlice = sqlJsSrc.slice(subStart, subStart + 1200);
assert.ok(subSlice.includes("'private'"), 'submitExecutiveReportToReview must fallback to private');
assert.ok(subSlice.includes('team_id'), 'submitExecutiveReportToReview must send team_id for team visibility');

const mapStart = sqlJsSrc.indexOf('async function openMaestroMappingDialog(');
const mapEnd = sqlJsSrc.indexOf('async function handleLocalFiles(');
assert.ok(mapStart > 0 && mapEnd > mapStart, 'openMaestroMappingDialog must be async');
const mapSlice = sqlJsSrc.slice(mapStart, mapEnd);
assert.equal(mapSlice.includes('sourceInfo.rows'), false, 'openMaestroMappingDialog must not read undefined sourceInfo.rows');
assert.ok(mapSlice.includes('localEngine.queryRaw'), 'openMaestroMappingDialog must load rows via localEngine.queryRaw');

// 17. Maestro Import Mapping & Pre-flight Contract Validator
assert.equal(Engine.normalizeReportMonthValue('2026.4'), '2026-04');
assert.equal(Engine.normalizeReportMonthValue('2026/04'), '2026-04');
assert.equal(Engine.normalizeReportMonthValue('26년 4월'), '2026-04');
assert.equal(Engine.normalizeReportMonthValue('202604'), '2026-04');
assert.equal(Engine.normalizeReportMonthValue('2026-04-20'), '2026-04');
assert.equal(Engine.normalizeReportMonthValue('bad'), '');

const wonHeaders = ['기준월', '브랜드', '지점명', '병원매출', '테크랩스'];
const wonRows = [
  {
    기준월: '26년 4월',
    브랜드: '리팅&셀팅',
    지점명: '강남본점',
    병원매출: '1,250,000,000',
    테크랩스: '380,000,000',
  },
];
const sugWon = Engine.suggestMaestroColumnMapping('raw_maestro_hospital_monthly', wonHeaders);
assert.equal(sugWon.requiredMatched, sugWon.requiredTotal, 'all required columns must auto-map');
const mappedWon = Engine.applyMaestroContractMapping(wonHeaders, wonRows, {
  contractId: 'raw_maestro_hospital_monthly',
  columnMap: sugWon.columnMap,
  unitScale: 0.000001,
});
assert.equal(mappedWon.rows[0].report_month, '2026-04');
assert.equal(mappedWon.rows[0].total_revenue, 1250);
assert.equal(mappedWon.rows[0].marketing_total, 380);
const valWon = Engine.validateMaestroContract('raw_maestro_hospital_monthly', mappedWon.headers, mappedWon.rows);
assert.equal(valWon.ok, true);
assert.equal(valWon.warnings.length, 0);

// Duplicate composite key detection
const dupVal = Engine.validateMaestroContract(
  'raw_maestro_hospital_monthly',
  mappedWon.headers,
  [mappedWon.rows[0], { ...mappedWon.rows[0] }],
);
assert.equal(dupVal.ok, false);
assert.ok(dupVal.errors.some((e) => e.includes('중복 키')));

// Unscaled Won-unit scale warning
const unscaledWon = Engine.applyMaestroContractMapping(wonHeaders, wonRows, {
  contractId: 'raw_maestro_hospital_monthly',
  columnMap: sugWon.columnMap,
  unitScale: 1,
});
const unscaledVal = Engine.validateMaestroContract('raw_maestro_hospital_monthly', unscaledWon.headers, unscaledWon.rows);
assert.equal(unscaledVal.ok, true);
assert.ok(unscaledVal.warnings.some((w) => w.includes('원 단위')));

// Verify every contract aligns with Maestro & Dental synthetic tables
const allSyn = [...Pack.buildSyntheticMaestroMsoDatasets(), ...DentalPack.buildSyntheticDentalClinicDatasets()];
for (const [cid, contract] of Object.entries(Engine.MAESTRO_SCHEMA_CONTRACTS)) {
  const ds = allSyn.find((d) => d.tableName === cid);
  assert.ok(ds, `Missing synthetic table for contract ${cid}`);
  const dsHeaderSet = new Set(ds.headers);
  for (const col of contract.columns) {
    assert.ok(dsHeaderSet.has(col.name), `Contract ${cid} column ${col.name} must exist in synthetic dataset`);
  }
}

// 18. CEO Report v2: What-If simulator, Snapshot Diff, Alert Markdown, HTML banner
const wiBase = execModel;
const wiZero = Engine.simulateExecutiveWhatIf(wiBase, { mktDeltaPctPts: 0, rampBoostPct: 0, arCollectionPct: 0 });
assert.equal(wiZero.whatIfMeta.active, false);

const wiSim = Engine.simulateExecutiveWhatIf(wiBase, { mktDeltaPctPts: -2, rampBoostPct: 10, arCollectionPct: 50 });
assert.equal(wiSim.whatIfMeta.active, true);
// Immutability: original model untouched
assert.equal(wiBase.forecastRows[1].base_rev_eok, 191.0);
assert.equal(wiBase.cashArRows[0].overdue_30d_eok, 4.5);
// Simulated values updated: 191 * 1.1 = 210.1, overdue 4.5 * 0.5 = 2.25 -> 2.3 collected, overdue 2.2
assert.equal(wiSim.forecastRows[1].base_rev_eok, 210.1);
assert.equal(wiSim.cashArRows[0].overdue_30d_eok, 2.2);
assert.equal(wiSim.cashArRows[0].total_cash_eok, 128.8);
assert.ok(wiSim.cashArRows[0].runway_months >= 4.2);

const snapPrev = Engine.buildExecutiveSnapshotSummary(wiBase);
const snapCur = Engine.buildExecutiveSnapshotSummary(wiSim);
const snapDiff = Engine.diffExecutiveSnapshots(snapPrev, snapCur);
assert.equal(snapDiff.hasPrev, true);
assert.equal(snapDiff.cashDeltaEok, 2.3);

const alertMd = Engine.buildExecutiveAlertMarkdown(wiSim);
assert.ok(alertMd.includes('CRITICAL'));
assert.ok(alertMd.includes('What-If'));
assert.ok(alertMd.includes('강남본점'));
assert.ok(alertMd.includes('대표 의사결정 요청'));

const wiHtml = Engine.generateExecutiveReportHtml(wiSim);
assert.ok(wiHtml.includes('What-If 민감도 시뮬레이션 적용'));

// 19. Phase 2 Browser-Only GCP BigQuery DryRun & Google Sheets Helpers
assert.equal(Engine.parseBigQueryProjectId('`Hospital-Prod.hospital_mart`'), 'hospital-prod');
assert.equal(Engine.parseBigQueryProjectId('bad'), '');

const cost1g = Engine.estimateBigQueryCost(1073741824);
assert.equal(cost1g.formattedBytes, '1.00 GB');
assert.ok(cost1g.usdEstimate > 0 && cost1g.usdEstimate < 0.02);

const drOk = Engine.parseBigQueryDryRunResponse(
  {
    statistics: {
      query: {
        totalBytesProcessed: String(2 * 1073741824),
        cacheHit: false,
        statementType: 'SELECT',
        referencedTables: [{ projectId: 'hospital-prod', datasetId: 'mart', tableId: 'daily_rev' }],
      },
    },
  },
  10,
);
assert.equal(drOk.allowed, true);
assert.equal(drOk.referencedTables[0], 'hospital-prod.mart.daily_rev');

const drOver = Engine.parseBigQueryDryRunResponse(
  { statistics: { query: { totalBytesProcessed: String(15 * 1073741824), statementType: 'SELECT' } } },
  10,
);
assert.equal(drOver.allowed, false);
assert.ok(drOver.blockReason.includes('상한(10GB)'));

const drDml = Engine.parseBigQueryDryRunResponse(
  { statistics: { query: { totalBytesProcessed: '0', statementType: 'DELETE' } } },
  10,
);
assert.equal(drDml.allowed, false);
assert.ok(drDml.blockReason.includes('SELECT'));

const bqParsed = Engine.parseBigQueryQueryResults({
  schema: {
    fields: [
      { name: 'branch', type: 'STRING' },
      { name: 'rev', type: 'INTEGER' },
      { name: 'active', type: 'BOOLEAN' },
    ],
  },
  rows: [{ f: [{ v: '강남본점' }, { v: '1830' }, { v: 'true' }] }],
});
assert.deepEqual(bqParsed.headers, ['branch', 'rev', 'active']);
assert.equal(bqParsed.rows[0].rev, 1830);
assert.equal(bqParsed.rows[0].active, 'true');

const sheetParsed = Engine.parseGoogleSheetsUrl('https://docs.google.com/spreadsheets/d/1AbCdEfGhIjKlMnOpQrStUvWxYz012345/edit#gid=42');
assert.deepEqual(sheetParsed, { spreadsheetId: '1AbCdEfGhIjKlMnOpQrStUvWxYz012345', gid: '42' });
assert.equal(Engine.parseGoogleSheetsUrl('https://evil.example/not-sheets'), null);

const sheetDs = Engine.parseGoogleSheetsValuesToDataset(
  [
    ['2026년 4월 병원 실적 리포트'],
    ['기준월', '브랜드', '병원매출'],
    ['2026-04', '리팅&셀팅', '6510'],
  ],
  '월간실적',
  'Maestro 통합',
);
assert.deepEqual(sheetDs.headers, ['기준월', '브랜드', '병원매출']);
assert.equal(sheetDs.rows.length, 1);
assert.equal(sheetDs.rows[0]['브랜드'], '리팅&셀팅');

const authUrl = Engine.buildGoogleOAuthUrl({
  clientId: '1234567890-abc123.apps.googleusercontent.com',
  redirectUri: 'https://moa.qaredi.com/sql/gcp-callback',
  state: '0123456789abcdef0123456789abcdef',
});
assert.ok(authUrl.startsWith('https://accounts.google.com/o/oauth2/v2/auth?'));
assert.ok(authUrl.includes('bigquery.readonly'));
assert.ok(authUrl.includes('spreadsheets.readonly'));
assert.throws(() => Engine.buildGoogleOAuthUrl({
  clientId: '1234567890-abc123.apps.googleusercontent.com',
  redirectUri: 'http://evil.example/cb',
  state: '0123456789abcdef',
}));

// 20. Option B (Maestro KPIs) + Option A (Single Dental Clinic 5 Contracts & 4-Slide) + Daily Flash 2-Slide Report
for (const code of ['kpi_maestro_sssg', 'kpi_maestro_cash_runway', 'kpi_maestro_ar_overdue_30d', 'kpi_maestro_forecast_bp_gap']) {
  assert.ok(Pack.STARTER_GLOSSARY.some((g) => g.code === code), `Maestro glossary missing ${code}`);
}

const dentalDatasets = DentalPack.buildSyntheticDentalClinicDatasets();
assert.equal(dentalDatasets.length, 5);
for (const tbl of ['raw_dental_billing', 'raw_dental_consult', 'raw_dental_appointments', 'raw_dental_costs', 'raw_dental_targets']) {
  assert.ok(Engine.MAESTRO_SCHEMA_CONTRACTS[tbl], `Contract missing for ${tbl}`);
  const ds = dentalDatasets.find((d) => d.tableName === tbl);
  assert.ok(ds && ds.rows.length > 0, `Synthetic dental table empty: ${tbl}`);
  const mapping = {};
  for (const h of ds.headers) mapping[h] = h;
  const applied = Engine.applyMaestroContractMapping(ds.headers, ds.rows, { contractId: tbl, columnMap: mapping, unitScale: 1 });
  const val = Engine.validateMaestroContract(tbl, applied.headers, applied.rows);
  assert.equal(val.ok, true, `Dental contract validation failed for ${tbl}: ${JSON.stringify(val)}`);
}

assert.equal(Engine.normalizeDateValue('2026.04.30'), '2026-04-30');
assert.equal(Engine.normalizeDateValue('20260430'), '2026-04-30');
assert.equal(Engine.normalizeDateValue('2026-04-30T14:20:00Z'), '2026-04-30');
assert.equal(Engine.normalizeDateValue('not-a-date'), '');

const dentalMonthlyModel = Engine.buildExecutiveReportModel({
  reportDomain: 'dental',
  title: '단일 치과병원 월간 경영실적 · 원장별 성과 보고서',
  reportMonth: '2026-04',
  unitLabel: '백만원',
  summaryRows: [
    { metric: '총 수납매출', cur_month: 285.4, prev_year_month: 262.0, yoy_pct: 8.9, ytd_cur: 1090.0, ytd_prev: 990.0, ytd_yoy_pct: 10.1, annual_proj: 3270.0, bp_target: 3360.0, bp_attain_pct: 97.3, decimals: 1, highlight: true },
    { metric: '비급여 매출', cur_month: 218.2, prev_year_month: 198.0, yoy_pct: 10.2, ytd_cur: 830.0, ytd_prev: 745.0, ytd_yoy_pct: 11.4, annual_proj: 2490.0, bp_target: 2560.0, bp_attain_pct: 97.3, decimals: 1 },
    { metric: '마케팅비율 (%)', cur_month: 8.2, prev_year_month: 8.5, yoy_pct: -0.3, ytd_cur: 8.1, ytd_prev: 8.4, ytd_yoy_pct: -0.3, annual_proj: 8.1, bp_target: 8.0, bp_attain_pct: 101.3, decimals: 1 },
    { metric: '변동원가율 (기공+재료 %)', cur_month: 14.5, prev_year_month: 14.0, yoy_pct: 0.5, ytd_cur: 14.2, ytd_prev: 13.8, ytd_yoy_pct: 0.4, annual_proj: 14.2, bp_target: 14.0, bp_attain_pct: 101.4, decimals: 1 },
  ],
  brandRows: [
    { period: '2026-04', brand: '임플란트', revenue: 120.5 },
    { period: '2026-04', brand: '보철·크라운', revenue: 65.2 },
  ],
  regionRows: [
    { period: '2026-04', region: '서울', revenue: 218.2 },
    { period: '2026-04', region: '서울 외', revenue: 67.2 },
  ],
  msoPlRows: [
    { entity_scope: '최서연 실장', brand: '김대표 원장', hospital_revenue: 162.4, mso_revenue: 148.0, mso_cost: 3.1, mso_op: 144.9, mso_op_margin_pct: 76.5, fee_rate_pct: 1.9 },
  ],
  dqResults: [{ nodeLabel: 'L1', rule: 'not_empty', passed: true, severity: 'pass', detail: 'OK' }],
});
assert.equal(dentalMonthlyModel.reportDomain, 'dental');
const dentalMonthlyHtml = Engine.generateExecutiveReportHtml(dentalMonthlyModel);
assert.ok(dentalMonthlyHtml.includes('진료항목별'));
assert.ok(dentalMonthlyHtml.includes('비급여 vs 급여'));
assert.ok(dentalMonthlyHtml.includes('상담실장'));
assert.ok(dentalMonthlyHtml.includes('id="slide-4"'));

const dailyFlashModel = Engine.buildDailyFlashReportModel({
  reportDate: '2026-04-30',
  kpiRows: [
    {
      report_date: '2026-04-30',
      today_rev_manwon: 1420.5,
      today_nonpay_manwon: 1120.0,
      today_refund_manwon: 35.0,
      mtd_rev_manwon: 28540.0,
      month_target_manwon: 29500.0,
      mtd_attain_pct: 96.7,
      elapsed_days: 26,
      total_working_days: 26,
      remain_days: 0,
      required_daily_runrate_manwon: 0,
      today_consults: 12,
      today_agreed: 9,
      today_consent_pct: 75.0,
      today_agreed_manwon: 1850.0,
      today_noshow_pct: 6.8,
      chair_util_pct: 84.5,
      today_visited: 41,
      today_new_patients: 7,
      next_day_bookings: 44,
      next_7d_bookings: 238,
      mtd_unagreed_fu: 19,
    },
  ],
  categoryRows: [
    { treatment_category: '임플란트', payer_type: '비급여', today_rev_manwon: 680.0, today_refund_manwon: 0, mtd_rev_manwon: 12100.0, today_share_pct: 47.9 },
    { treatment_category: '보철·크라운', payer_type: '비급여', today_rev_manwon: 320.0, today_refund_manwon: 35.0, mtd_rev_manwon: 6500.0, today_share_pct: 22.5 },
  ],
  staffRows: [
    { doctor_name: '김대표 원장', counselor_name: '최서연 실장', consults: 7, agreed: 6, consent_pct: 85.7, proposed_manwon: 1320.0, agreed_manwon: 1180.0 },
  ],
  exceptionRows: [
    { category: '상담 F/U', target_name: '당월 미동의', metric_value: 19, alert_level: 'WARN', alert_reason: '미동의 상담 19건 해피콜 필요' },
  ],
  dqResults: [{ nodeLabel: 'L1', rule: 'not_empty', passed: true, severity: 'pass', detail: 'OK' }],
});
assert.equal(dailyFlashModel.reportKind, 'daily_flash');
const dailyFlashHtml = Engine.generateDailyFlashReportHtml(dailyFlashModel);
assert.ok(dailyFlashHtml.includes('id="slide-1"'));
assert.ok(dailyFlashHtml.includes('id="slide-2"'));
assert.ok(dailyFlashHtml.includes('ev.source!==window.parent'));
assert.ok(dailyFlashHtml.includes('<svg'));
assert.ok(dailyFlashHtml.includes('@page{size:A4 landscape'));
assert.ok(dailyFlashHtml.includes('단일 치과병원 일일 경영 마감 보고'));

console.log('test_sql_workbench.mjs: ALL PASSED (20 suites, 0 XSS, 0 inline styles)');

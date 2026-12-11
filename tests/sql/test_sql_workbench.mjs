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

// 1. Static XSS / inline-style / eval guard on all authored SQL JS files
for (const rel of ['public/assets/sql-engine.js', 'public/assets/sql-hospital-pack.js', 'public/assets/sql.js']) {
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
assert.match(masked.rows[0]['patient_id'], /^id_[0-9a-f]{12}$/);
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

console.log('test_sql_workbench.mjs: ALL PASSED (11 suites, 0 XSS, 0 inline styles)');

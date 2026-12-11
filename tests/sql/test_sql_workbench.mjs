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

console.log('test_sql_workbench.mjs: ALL PASSED (6 suites, 0 XSS, 0 inline styles)');

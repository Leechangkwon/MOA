import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, '../..');

function runNode(args) {
  console.log(`> node ${args.join(' ')}`);
  execFileSync(process.execPath, args, { cwd: repoRoot, stdio: 'inherit' });
}

for (const rel of [
  'public/assets/sql-engine.js',
  'public/assets/sql-hospital-pack.js',
  'public/assets/sql-dental-pack.js',
  'public/assets/sql.js',
  'public/assets/sql-gcp-callback.js',
  'public/assets/review-board.js',
]) {
  runNode(['--check', rel]);
}

runNode(['tests/sql/test_sql_workbench.mjs']);

if (fs.existsSync(path.join(repoRoot, 'tests/review/test_review_ui.mjs'))) {
  runNode(['tests/review/test_review_ui.mjs']);
}

runNode(['tests/sql/bench_sql_50k.mjs']);

console.log('SQL_REGRESSION_SUITE: ALL PASSED');

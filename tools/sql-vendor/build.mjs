import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import * as esbuild from 'esbuild';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, '../..');
const outDir = path.join(repoRoot, 'public/assets/sql/vendor');
const verifyOnly = process.argv.includes('--verify');

fs.mkdirSync(outDir, { recursive: true });

const duckdbDist = path.join(__dirname, 'node_modules/@duckdb/duckdb-wasm/dist');
const tmpDir = verifyOnly ? path.join(__dirname, '.verify-tmp') : outDir;
if (verifyOnly) {
  fs.rmSync(tmpDir, { recursive: true, force: true });
  fs.mkdirSync(tmpDir, { recursive: true });
}

await esbuild.build({
  entryPoints: [path.join(__dirname, 'entry-duckdb.mjs')],
  bundle: true,
  minify: true,
  format: 'iife',
  platform: 'browser',
  target: ['es2022'],
  outfile: path.join(tmpDir, 'duckdb-bundle.js'),
});

await esbuild.build({
  entryPoints: [path.join(__dirname, 'entry-xlsx.mjs')],
  bundle: true,
  minify: true,
  format: 'iife',
  platform: 'browser',
  target: ['es2022'],
  outfile: path.join(tmpDir, 'xlsx.bundle.js'),
});

fs.copyFileSync(
  path.join(duckdbDist, 'duckdb-mvp.wasm'),
  path.join(tmpDir, 'duckdb-mvp.wasm'),
);
fs.copyFileSync(
  path.join(duckdbDist, 'duckdb-browser-mvp.worker.js'),
  path.join(tmpDir, 'duckdb-browser-mvp.worker.js'),
);

const licenseParts = [];
for (const pkg of ['@duckdb/duckdb-wasm', 'fflate']) {
  const pkgDir = path.join(__dirname, 'node_modules', pkg);
  const pkgJson = JSON.parse(fs.readFileSync(path.join(pkgDir, 'package.json'), 'utf8'));
  const licFile = ['LICENSE', 'LICENSE.txt', 'LICENSE.md'].find((f) =>
    fs.existsSync(path.join(pkgDir, f)),
  );
  licenseParts.push(
    `=== ${pkgJson.name}@${pkgJson.version} (${pkgJson.license || 'see below'}) ===\n` +
      (licFile ? fs.readFileSync(path.join(pkgDir, licFile), 'utf8') : '(no LICENSE file)'),
  );
}
fs.writeFileSync(path.join(tmpDir, 'LICENSES.txt'), `${licenseParts.join('\n\n')}\n`, 'utf8');

const tracked = [
  'duckdb-bundle.js',
  'duckdb-mvp.wasm',
  'duckdb-browser-mvp.worker.js',
  'xlsx.bundle.js',
  'LICENSES.txt',
];
const manifest = {
  generator: 'tools/sql-vendor/build.mjs',
  files: {},
};
for (const name of tracked) {
  const buf = fs.readFileSync(path.join(tmpDir, name));
  manifest.files[name] = {
    bytes: buf.length,
    sha256: crypto.createHash('sha256').update(buf).digest('hex'),
  };
}
fs.writeFileSync(
  path.join(tmpDir, 'MANIFEST.json'),
  `${JSON.stringify(manifest, null, 2)}\n`,
  'utf8',
);

if (verifyOnly) {
  for (const name of [...tracked, 'MANIFEST.json']) {
    const a = fs.readFileSync(path.join(outDir, name));
    const b = fs.readFileSync(path.join(tmpDir, name));
    if (!a.equals(b)) {
      console.error(`MISMATCH: ${name}`);
      fs.rmSync(tmpDir, { recursive: true, force: true });
      process.exit(1);
    }
  }
  fs.rmSync(tmpDir, { recursive: true, force: true });
  console.log('sql-vendor verify OK (all files byte-identical)');
} else {
  console.log('sql-vendor built:', Object.keys(manifest.files));
}

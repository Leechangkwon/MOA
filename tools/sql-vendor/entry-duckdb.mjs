import * as duckdb from '@duckdb/duckdb-wasm';

async function createLocalDuckDB(vendorBaseUrl) {
  const base = (vendorBaseUrl || '/tbox/assets/sql/vendor').replace(/\/+$/, '');
  const bundle = {
    mainModule: `${base}/duckdb-mvp.wasm`,
    mainWorker: `${base}/duckdb-browser-mvp.worker.js`,
  };
  const worker = new Worker(bundle.mainWorker);
  const logger = new duckdb.ConsoleLogger(duckdb.LogLevel.WARNING);
  const db = new duckdb.AsyncDuckDB(logger, worker);
  await db.instantiate(bundle.mainModule);
  const conn = await db.connect();
  return { db, conn, worker, duckdb };
}

export { duckdb, createLocalDuckDB };
if (typeof window !== 'undefined') {
  window.MoaDuckDB = { duckdb, createLocalDuckDB };
}

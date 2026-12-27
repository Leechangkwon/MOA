(function () {
  'use strict';

  const Engine = window.MoaSqlEngine;
  const Pack = window.MoaSqlHospitalPack;
  const DentalPack = window.MoaSqlDentalPack;

  const ALL_STARTER_PIPELINES = [
    ...Pack.STARTER_PIPELINES,
    ...(DentalPack && Array.isArray(DentalPack.DENTAL_STARTER_PIPELINES) ? DentalPack.DENTAL_STARTER_PIPELINES : []),
  ];
  const ALL_STARTER_GLOSSARY = [
    ...Pack.STARTER_GLOSSARY,
    ...(DentalPack && Array.isArray(DentalPack.DENTAL_STARTER_GLOSSARY) ? DentalPack.DENTAL_STARTER_GLOSSARY : []),
  ];
  const ALL_STARTER_SQL_TEMPLATES = [
    ...Pack.STARTER_SQL_TEMPLATES,
    ...(DentalPack && Array.isArray(DentalPack.DENTAL_STARTER_SQL_TEMPLATES) ? DentalPack.DENTAL_STARTER_SQL_TEMPLATES : []),
  ];

  const DIALECT_LABELS = {
    bigquery: 'BigQuery SQL',
    duckdb: 'DuckDB SQL',
    postgresql: 'PostgreSQL',
    mysql: 'MySQL',
    lookml: 'LookML',
    sheets_formula: 'Google Sheets 수식',
    dataform_sqlx: 'Dataform SQLX',
  };

  const CATEGORY_LABELS = {
    general: '일반',
    revenue: '매출 · 수납',
    emr: '진료 · EMR',
    appointment: '예약 · 노쇼',
    marketing: '마케팅 · 퍼널',
    cohort: '코호트 · LTV',
    looker: 'Looker · BI',
    staging: 'L1 Staging',
    mart: 'L2 Mart',
    report: 'L3 Report',
    dq: '데이터 품질(DQ)',
  };

  const VIS_LABELS = {
    private: '나만 보기',
    team: '우리 팀',
    company: '전사 공유',
  };

  function el(tag, props, children) {
    const node = document.createElement(tag);
    if (props) {
      for (const [k, v] of Object.entries(props)) {
        if (v === undefined || v === null || v === false) continue;
        if (k === 'className') node.className = v;
        else if (k === 'text') node.textContent = String(v);
        else if (k === 'dataset' && typeof v === 'object') {
          for (const [dk, dv] of Object.entries(v)) node.dataset[dk] = String(dv);
        } else if (k.startsWith('on') && typeof v === 'function') {
          node.addEventListener(k.slice(2).toLowerCase(), v);
        } else if (k === 'checked' || k === 'disabled' || k === 'hidden' || k === 'selected') {
          node[k] = Boolean(v);
        } else if (k === 'value') {
          node.value = String(v);
        } else {
          node.setAttribute(k, String(v));
        }
      }
    }
    if (children) {
      const list = Array.isArray(children) ? children : [children];
      for (const ch of list) {
        if (ch === null || ch === undefined || ch === false) continue;
        if (typeof ch === 'string' || typeof ch === 'number') {
          node.appendChild(document.createTextNode(String(ch)));
        } else {
          node.appendChild(ch);
        }
      }
    }
    return node;
  }

  function clearNode(node) {
    while (node.firstChild) node.removeChild(node.firstChild);
  }

  function downloadBlob(filename, blob) {
    const url = URL.createObjectURL(blob);
    const a = el('a', { href: url, download: filename });
    document.body.appendChild(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  }

  function initSqlWorkbench(rootEl) {
    if (!rootEl || !Engine || !Pack) return;

    const csrf = rootEl.dataset.csrf || '';
    const duckdbReadyAttr = rootEl.dataset.duckdbReady === '1';
    const localEngine = new Engine.SqlLocalEngine('/tbox/assets/sql/vendor');
    const sessionSalt = (() => {
      if (typeof crypto !== 'undefined' && typeof crypto.getRandomValues === 'function') {
        const buf = new Uint8Array(16);
        crypto.getRandomValues(buf);
        return `moa-${Array.from(buf, (b) => b.toString(16).padStart(2, '0')).join('')}`;
      }
      return `moa-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
    })();

    const state = {
      activeTab: 'workbench',
      user: null,
      teams: [],
      assets: [],
      glossaries: [],
      pipelines: [],
      statusMessage: '',
      statusIsError: false,
      engineStatus: duckdbReadyAttr ? '준비됨 (최초 실행 시 브라우저 로드)' : '벤더 미설치',
      // Editor state
      editingAssetId: null,
      editorTitle: ALL_STARTER_SQL_TEMPLATES[0].title,
      editorDesc: ALL_STARTER_SQL_TEMPLATES[0].description,
      editorDialect: 'bigquery',
      editorCategory: 'revenue',
      editorVisibility: 'private',
      editorTags: '병원매출, BigQuery',
      editorBody: ALL_STARTER_SQL_TEMPLATES[0].body,
      autoTranspile: true,
      paramValues: { start_date: '2026-01-01', end_date: '2026-03-31', branch: 'ALL', report_month: '2026-04', report_date: '2026-04-30' },
      // Query result state
      activeTableName: '',
      builderGroupCol: '',
      builderAggFn: 'SUM',
      builderValueCol: '',
      lastResult: null,
      resultFilter: '',
      resultSortCol: '',
      resultSortAsc: true,
      expandedTables: new Set(),
      // Library filters
      libSearch: '',
      libDialect: 'all',
      libCategory: 'all',
      // Pipeline state
      selectedPipelineKey: ALL_STARTER_PIPELINES[0].key,
      activePipeline: JSON.parse(JSON.stringify(ALL_STARTER_PIPELINES[0])),
      pipelineNodeStatus: {},
      pipelineRunOutput: null,
      lastSubmittedReview: null,
      pipelineRuns: [],
      // Glossary filters
      glossSearch: '',
      glossDomain: 'all',
      // GCP export & Phase 2 browser OAuth connector state (access token strictly in memory)
      gcpProjectDataset: 'hospital-prod.hospital_mart',
      gcpViewName: 'mart_hospital_daily_kpi',
      gcpSubTab: 'bigquery',
      gcpConfig: { enabled: false, client_id: '', redirect_uri_path: '/sql/gcp-callback' },
      gcpClientId: '',
      gcpAccessToken: '',
      gcpTokenExpiresAt: 0,
      gcpTokenScopes: '',
      gcpOAuthState: '',
      gcpMaxScanGb: 10,
      gcpDryRunResult: null,
      gcpBusy: false,
      gcpSheetUrl: '',
      gcpSheetMeta: null,
      gcpSelectedSheet: '',
    };

    function setStatus(msg, isError) {
      state.statusMessage = msg || '';
      state.statusIsError = Boolean(isError);
      renderStatus();
    }

    async function apiFetch(url, opts) {
      const options = Object.assign({ credentials: 'same-origin', headers: {} }, opts || {});
      if (options.method && options.method !== 'GET') {
        options.headers['X-CSRF-Token'] = csrf;
        if (options.body && typeof options.body === 'string' && !options.headers['Content-Type']) {
          options.headers['Content-Type'] = 'application/json';
        }
      }
      const res = await fetch(url, options);
      const data = await res.json().catch(() => ({}));
      if (!res.ok) {
        throw new Error(data.error || `요청 실패 (HTTP ${res.status})`);
      }
      return data;
    }

    async function loadBootstrap() {
      try {
        const data = await apiFetch('/sql/api/bootstrap');
        state.user = data.user || null;
        state.teams = data.teams || [];
        state.assets = data.assets || [];
        state.glossaries = data.glossaries || [];
        state.pipelines = data.pipelines || [];
        if (data.gcp && typeof data.gcp === 'object') {
          state.gcpConfig = {
            enabled: Boolean(data.gcp.enabled),
            client_id: String(data.gcp.client_id || ''),
            redirect_uri_path: String(data.gcp.redirect_uri_path || '/sql/gcp-callback'),
          };
          if (!state.gcpClientId && state.gcpConfig.client_id) {
            state.gcpClientId = state.gcpConfig.client_id;
          }
        }
        try {
          const runsData = await apiFetch('/sql/api/pipeline-runs');
          state.pipelineRuns = Array.isArray(runsData.runs) ? runsData.runs : [];
        } catch (_) {
          state.pipelineRuns = [];
        }
      } catch (err) {
        setStatus(`초기 데이터를 불러오지 못했습니다: ${err.message}`, true);
      }
      render();
      // Support ?import=tbox&file_id=<uuid> or ?import=atlas&asset_id=<uuid>&block=0&ref=0
      const qs = new URLSearchParams(window.location.search);
      if (qs.get('import') === 'tbox' && qs.get('file_id')) {
        await importFromTbox(qs.get('file_id'));
      } else if (qs.get('import') === 'atlas' && qs.get('asset_id')) {
        await importFromAtlas(qs.get('asset_id'), qs.get('block') || '0', qs.get('ref') || '0');
      }
    }

    async function importFromTbox(fileId) {
      try {
        setStatus('자료실 파일을 브라우저 로컬 메모리로 불러오는 중입니다…', false);
        const res = await fetch(`/sql/api/tbox-files/${encodeURIComponent(fileId)}/raw`, {
          credentials: 'same-origin',
        });
        if (!res.ok) {
          const err = await res.json().catch(() => ({}));
          throw new Error(err.error || `HTTP ${res.status}`);
        }
        const origName = res.headers.get('X-Moa-Original-Name') || 'tbox_data.csv';
        const buf = new Uint8Array(await res.arrayBuffer());
        await ingestBinaryOrTextFile(origName, buf);
      } catch (err) {
        setStatus(`자료실 불러오기 실패: ${err.message}`, true);
      }
    }

    async function importFromAtlas(assetId, blockIdx, refFlag) {
      try {
        setStatus('데이터 지도 표를 브라우저 로컬 메모리로 불러오는 중입니다…', false);
        const url = `/atlas/api/assets/${encodeURIComponent(assetId)}/export-csv?block_index=${encodeURIComponent(blockIdx)}&include_reference=${encodeURIComponent(refFlag)}`;
        const res = await fetch(url, { credentials: 'same-origin' });
        if (!res.ok) {
          const err = await res.json().catch(() => ({}));
          throw new Error(err.error || `HTTP ${res.status}`);
        }
        const buf = new Uint8Array(await res.arrayBuffer());
        const safeName = `atlas_${String(assetId).slice(0, 8)}_b${Number(blockIdx) || 0}.csv`;
        await ingestBinaryOrTextFile(safeName, buf);
      } catch (err) {
        setStatus(`데이터 지도 불러오기 실패: ${err.message}`, true);
      }
    }

    function openPhiDialog(datasetsToLoad, onConfirm) {
      const dlg = el('dialog', { className: 'sql-dialog', 'aria-label': '환자 개인정보(PHI) 감지 및 마스킹 설정' });
      const perTableDecisions = new Map();

      const body = el('div', { className: 'sql-dialog__body' });

      body.appendChild(
        el('p', {
          className: 'help',
          text: '브라우저 로컬 적재 전 민감 개인정보(PHI) 후보가 감지되었습니다. 이 데이터는 MOA 서버로 전송되지 않으며, 아래 규칙대로 비식별 처리 후 DuckDB-Wasm에 적재됩니다.',
        }),
      );

      for (const ds of datasetsToLoad) {
        if (!ds.findings || ds.findings.length === 0) continue;
        const decisions = {};
        perTableDecisions.set(ds.tableName, decisions);
        body.appendChild(el('h4', { text: `${ds.tableName} (${ds.sourceName} · ${ds.rows.length}행)` }));
        const tbl = el('table', { className: 'sql-grid' });
        tbl.appendChild(
          el('thead', null, [
            el('tr', null, [
              el('th', { text: '컬럼' }),
              el('th', { text: '감지 사유' }),
              el('th', { text: '처리 방식' }),
              el('th', { text: '변환 예시' }),
            ]),
          ]),
        );
        const tbody = el('tbody');
        for (const f of ds.findings) {
          decisions[f.column] = { action: f.defaultAction, kind: f.kind };
          const previewCell = el('td', { text: `${f.sampleBefore} → ${f.sampleAfter}` });
          const sel = el(
            'select',
            {
              className: 'sql-select',
              onChange: (e) => {
                const act = e.target.value;
                decisions[f.column] = { action: act, kind: f.kind };
                const after =
                  act === 'drop'
                    ? '(컬럼 제외)'
                    : act === 'keep'
                      ? `${f.sampleBefore} (로컬 원본)`
                      : Engine.maskValue(f.sampleBefore, act === 'hash' ? 'hash' : f.kind, 'preview');
                previewCell.textContent = `${f.sampleBefore} → ${after}`;
              },
            },
            [
              el('option', { value: 'mask', text: '마스킹 (권장)', selected: f.defaultAction === 'mask' }),
              el('option', { value: 'hash', text: 'SHA 해시 (JOIN 키 유지)', selected: f.defaultAction === 'hash' }),
              el('option', { value: 'drop', text: '컬럼 제외', selected: f.defaultAction === 'drop' }),
              el('option', { value: 'keep', text: '로컬 원본 유지 (경고 배지)', selected: f.defaultAction === 'keep' }),
            ],
          );
          tbody.appendChild(
            el('tr', null, [
              el('td', { text: f.column }),
              el('td', { text: f.reason }),
              el('td', null, [sel]),
              previewCell,
            ]),
          );
        }
        tbl.appendChild(tbody);
        body.appendChild(tbl);
      }

      const close = () => {
        if (dlg.open) dlg.close();
        dlg.remove();
      };

      dlg.appendChild(
        el('div', { className: 'sql-dialog__head' }, [
          el('h3', { className: 'sql-panel__title', text: '개인정보(PHI) 자동 감지 · 비식별 마스킹 게이트' }),
          el('button', { className: 'btn btn--quiet sql-btn-sm', type: 'button', text: '취소', onClick: close }),
        ]),
      );
      dlg.appendChild(body);
      dlg.appendChild(
        el('div', { className: 'sql-dialog__foot' }, [
          el('button', { className: 'btn btn--quiet', type: 'button', text: '취소', onClick: close }),
          el('button', {
            className: 'btn',
            type: 'button',
            text: '선택 규칙 적용 후 로컬 적재',
            onClick: async () => {
              close();
              await onConfirm(perTableDecisions);
            },
          }),
        ]),
      );
      document.body.appendChild(dlg);
      if (typeof dlg.showModal === 'function') dlg.showModal();
      else dlg.setAttribute('open', 'open');
    }


    function syncBuilderDefaults(tableInfo) {
      if (!tableInfo) return;
      const prof = Array.isArray(tableInfo.profile) ? tableInfo.profile : [];
      const strCol = prof.find((p) => p.inferredType !== 'NUMERIC' && !p.isUniqueKey)?.name || tableInfo.headers[0] || '';
      const numCol = prof.find((p) => p.inferredType === 'NUMERIC')?.name || tableInfo.headers[1] || tableInfo.headers[0] || '';
      state.builderGroupCol = strCol;
      state.builderValueCol = numCol;
    }

    async function selectActiveTableAndPreview(tableName, loadedCount) {
      const info = localEngine.tables.get(tableName);
      if (!info) return;
      state.activeTableName = tableName;
      syncBuilderDefaults(info);
      state.editingAssetId = null;
      state.editorTitle = `${tableName} 탐색 쿼리`;
      state.editorDialect = 'duckdb';
      state.editorBody = `SELECT * FROM ${Engine.quoteIdent(tableName)} LIMIT 100;`;
      await runCurrentSql(
        loadedCount
          ? `${loadedCount}개 테이블 적재 완료 · ${tableName} 미리보기`
          : `${tableName} 미리보기`,
      );
    }

    async function ingestParsedDatasets(datasets, opts) {
      const prepared = datasets.map((ds) => ({
        ...ds,
        findings: Engine.scanPhi(ds.headers, ds.rows),
      }));
      const anyPhi = prepared.some((d) => d.findings.length > 0);
      const finalize = async (decisionMap) => {
        try {
          state.engineStatus = 'DuckDB-Wasm 적재 중…';
          renderBanner();
          let loaded = 0;
          let firstTable = '';
          for (const ds of prepared) {
            const dec = decisionMap ? decisionMap.get(ds.tableName) : null;
            const applied = dec
              ? Engine.applyPhiPolicy(ds.headers, ds.rows, dec, sessionSalt)
              : {
                  headers: ds.headers,
                  rows: ds.rows,
                  hasUnmaskedPhi: false,
                  maskedColumns: 0,
                  droppedColumns: 0,
                };
            const preservedRaw =
              !dec && Array.isArray(ds.rawMatrix) && ds.rawMatrix.length > 0
                ? ds.rawMatrix
                : undefined;
            const regInfo = await localEngine.registerTableFromRows(ds.tableName, applied.headers, applied.rows, {
              sourceName: ds.sourceName,
              hasUnmaskedPhi: applied.hasUnmaskedPhi,
              maskedColumns: applied.maskedColumns,
              rawMatrix: preservedRaw,
              headerRowIndex: preservedRaw ? ds.headerRowIndex : 0,
            });
            if (!firstTable) firstTable = regInfo.name;
            loaded += 1;
          }
          state.engineStatus = `DuckDB-Wasm 활성 (${localEngine.tables.size}개 테이블)`;
          if (firstTable && !opts?.skipPreview) {
            await selectActiveTableAndPreview(firstTable, loaded);
          } else {
            setStatus(`${loaded}개 테이블을 브라우저 로컬 DuckDB에 적재했습니다 (서버 업로드 0바이트).`, false);
            render();
          }
        } catch (err) {
          state.engineStatus = '엔진 오류';
          setStatus(`DuckDB 적재 실패: ${err.message}`, true);
          render();
        }
      };

      if (anyPhi) {
        openPhiDialog(prepared, finalize);
      } else {
        await finalize(null);
      }
    }

    async function ingestBinaryOrTextFile(filename, uint8Array) {
      const lower = String(filename || '').toLowerCase();
      if (lower.endsWith('.parquet')) {
        try {
          state.engineStatus = 'DuckDB-Wasm 적재 중…';
          renderBanner();
          const info = await localEngine.registerParquetBuffer(Engine.normalizeTableName(filename), uint8Array, filename);
          state.engineStatus = `DuckDB-Wasm 활성 (${localEngine.tables.size}개 테이블)`;
          await selectActiveTableAndPreview(info.name, 1);
        } catch (err) {
          setStatus(`Parquet 적재 실패: ${err.message}`, true);
        }
        return;
      }
      if (lower.endsWith('.xlsx')) {
        try {
          const xlsxMod = await localEngine.ensureXlsxReady();
          const parsed = xlsxMod.readXlsxBuffer(uint8Array);
          const validSheets = parsed.sheets.filter((s) => s.headers.length > 0);
          if (!validSheets.length) throw new Error('읽을 수 있는 시트 데이터가 없습니다');
          const fileStem = filename.replace(/\.xlsx$/i, '');
          const rawNames = validSheets.map((s) => {
            if (validSheets.length === 1) return filename;
            return /^sheet\d+$/i.test(String(s.name || '').trim())
              ? `${fileStem}_${s.name}`
              : s.name;
          });
          const uniqueNames = Engine.dedupeTableNames(rawNames, localEngine.tables.keys());
          const datasets = validSheets.map((s, idx) => ({
            tableName: uniqueNames[idx],
            sourceName: `${filename} [${s.name}]`,
            headers: s.headers,
            rows: s.rows,
            rawMatrix: s.rawMatrix,
            headerRowIndex: s.headerRowIndex,
          }));
          await ingestParsedDatasets(datasets);
        } catch (err) {
          setStatus(`XLSX 파싱 실패: ${err.message}`, true);
        }
        return;
      }
      const text = new TextDecoder('utf-8').decode(uint8Array);
      if (lower.endsWith('.json') || lower.endsWith('.ndjson')) {
        try {
          const parsed = Engine.parseJsonRecords(text);
          if (!parsed.headers.length) throw new Error('JSON 객체 배열을 찾을 수 없습니다');
          await ingestParsedDatasets([
            {
              tableName: Engine.normalizeTableName(filename),
              sourceName: filename,
              headers: parsed.headers,
              rows: parsed.rows,
            },
          ]);
        } catch (err) {
          setStatus(`JSON 파싱 실패: ${err.message}`, true);
        }
        return;
      }
      const parsed = Engine.parseDelimitedText(text, lower.endsWith('.tsv') ? '\t' : undefined);
      if (!parsed.headers.length) {
        setStatus('표 헤더를 찾을 수 없습니다.', true);
        return;
      }
      await ingestParsedDatasets([
        {
          tableName: Engine.normalizeTableName(filename),
          sourceName: filename,
          headers: parsed.headers,
          rows: parsed.rows,
        },
      ]);
    }

    function openDataPrepDialog(targetTableName) {
      const baseInfo =
        localEngine.tables.get(targetTableName) ||
        localEngine.tables.get(state.activeTableName) ||
        Array.from(localEngine.tables.values())[0];
      if (!baseInfo) {
        setStatus('정리할 테이블이 없습니다. 먼저 파일을 올려주세요.', true);
        return;
      }

      const rawMatrix =
        Array.isArray(baseInfo.rawMatrix) && baseInfo.rawMatrix.length > 0
          ? baseInfo.rawMatrix
          : [baseInfo.headers];
      const baseRawColCount = (rawMatrix[0] || []).length;

      const prep = {
        headerRowIdx: Math.min(Math.max(Number(baseInfo.headerRowIndex || 0), 0), Math.max(rawMatrix.length - 1, 0)),
        mergeTwoRowHeader: false,
        dropBlankRows: true,
        dropSubtotalRows: true,
        requireNonEmptyCol: '',
        addSourceSheetCol: false,
        unpivotWide: false,
        unpivotHierFill: true,
        unpivotDropZero: true,
        selectedTables: new Set([baseInfo.name]),
        targetName: Engine.normalizeTableName(`stg_${baseInfo.name}`),
        columns: [],
        detectedMonths: [],
      };

      const rebuildColumnSpecs = () => {
        const extracted = Engine.extractHeadersFromMatrix(
          rawMatrix,
          prep.headerRowIdx,
          prep.mergeTwoRowHeader,
        );
        prep.detectedMonths = Engine.detectMonthColumns(extracted.columns.map((c) => c.name));
        prep.columns = extracted.columns.map((c) => ({
          index: c.index,
          include: !c.isAllEmpty,
          name: c.name,
          origName: c.name,
          isAutoCol: c.isAutoCol,
          isAllEmpty: c.isAllEmpty,
          samples: c.samples,
          castType: 'auto',
          fillDown: false,
        }));
      };
      rebuildColumnSpecs();

      const dlg = el('dialog', {
        className: 'sql-dialog sql-dialog--wide',
        'aria-label': '헤더 · 데이터 정리 (Data Prep)',
      });
      const bodyWrap = el('div', { className: 'sql-dialog__body' });
      const footWrap = el('div', { className: 'sql-prep-foot' });

      const close = () => {
        if (dlg.open) dlg.close();
        dlg.remove();
      };

      const renderDialogContents = () => {
        clearNode(bodyWrap);
        clearNode(footWrap);

        // 1. Header row selector (first 12 raw rows, first 10 columns)
        const rawSec = el('div', { className: 'sql-prep-section' }, [
          el('div', { className: 'sql-panel__head' }, [
            el('h4', {
              className: 'sql-prep-section__title',
              text: `1. 헤더 행 선택 (현재 ${prep.headerRowIdx + 1}행이 컬럼 이름 · 위쪽 행은 자동 제외)`,
            }),
            el('label', { className: 'sql-checkbox' }, [
              el('input', {
                type: 'checkbox',
                checked: prep.mergeTwoRowHeader,
                onChange: (e) => {
                  prep.mergeTwoRowHeader = e.target.checked;
                  rebuildColumnSpecs();
                  renderDialogContents();
                },
              }),
              el('span', { text: '다음 행과 2줄 병합 헤더로 합치기 (예: 기초재고 + 수량 → 기초재고_수량)' }),
            ]),
          ]),
        ]);

        const rawTbl = el('table', { className: 'sql-grid' });
        const previewColCap = Math.min(10, Math.max(baseRawColCount, 1));
        const rawHeadRow = el('tr', null, [
          el('th', { text: '행' }),
          el('th', { text: '선택' }),
          ...Array.from({ length: previewColCap }, (_, ci) => el('th', { text: `열${ci + 1}` })),
        ]);
        rawTbl.appendChild(el('thead', null, [rawHeadRow]));
        const rawTbody = el('tbody');
        const scanRows = Math.min(12, rawMatrix.length);
        for (let r = 0; r < scanRows; r += 1) {
          const isHeader =
            r === prep.headerRowIdx || (prep.mergeTwoRowHeader && r === prep.headerRowIdx + 1);
          const isSkipped = r < prep.headerRowIdx;
          const rowCls = isHeader
            ? 'sql-prep-raw-row is-selected-header'
            : isSkipped
              ? 'sql-prep-raw-row is-skipped-row'
              : 'sql-prep-raw-row';
          rawTbody.appendChild(
            el('tr', { className: rowCls }, [
              el('td', { text: `${r + 1}행` }),
              el('td', null, [
                el('button', {
                  type: 'button',
                  className: `btn ${r === prep.headerRowIdx ? '' : 'btn--quiet'} sql-btn-sm`,
                  text: r === prep.headerRowIdx ? '현재 헤더' : isSkipped ? '헤더로' : '이 행을 헤더로',
                  onClick: () => {
                    prep.headerRowIdx = r;
                    rebuildColumnSpecs();
                    renderDialogContents();
                  },
                }),
              ]),
              ...Array.from({ length: previewColCap }, (_, ci) =>
                el('td', { text: String(rawMatrix[r]?.[ci] ?? '').slice(0, 28) }),
              ),
            ]),
          );
        }
        rawTbl.appendChild(rawTbody);
        rawSec.appendChild(el('div', { className: 'sql-prep-raw-wrap' }, [rawTbl]));
        bodyWrap.appendChild(rawSec);

        // 2. Column rename / exclude / type-cast / fill-down
        const colSec = el('div', { className: 'sql-prep-section' }, [
          el('div', { className: 'sql-panel__head' }, [
            el('h4', { className: 'sql-prep-section__title', text: '2. 컬럼 이름 변경 · 빈 열 제외 · 숫자/날짜/병합셀 정제' }),
            el('div', { className: 'sql-toolbar__group' }, [
              el('button', {
                type: 'button',
                className: 'btn btn--quiet sql-btn-sm',
                text: '완전 빈 열 제외',
                onClick: () => {
                  for (const c of prep.columns) {
                    if (c.isAllEmpty) c.include = false;
                  }
                  renderDialogContents();
                },
              }),
              el('button', {
                type: 'button',
                className: 'btn btn--quiet sql-btn-sm',
                text: '이름없는 col_* 제외',
                onClick: () => {
                  for (const c of prep.columns) {
                    if (c.isAutoCol) c.include = false;
                  }
                  renderDialogContents();
                },
              }),
              el('button', {
                type: 'button',
                className: 'btn btn--quiet sql-btn-sm',
                text: '전체 선택',
                onClick: () => {
                  for (const c of prep.columns) c.include = true;
                  renderDialogContents();
                },
              }),
              el('button', {
                type: 'button',
                className: 'btn btn--quiet sql-btn-sm',
                text: '숫자열 콤마·원 자동정제',
                onClick: () => {
                  for (const c of prep.columns) {
                    if (!c.include || !c.samples.length) continue;
                    const looksNum = c.samples.every((s) =>
                      /^[\s(₩-]*[\d,]+(?:\.\d+)?[\s)원]*$/.test(String(s).trim()),
                    );
                    if (looksNum) c.castType = 'number';
                  }
                  renderDialogContents();
                },
              }),
            ]),
          ]),
        ]);

        const colTbl = el('table', { className: 'sql-grid' });
        colTbl.appendChild(
          el('thead', null, [
            el('tr', null, [
              el('th', { text: '포함' }),
              el('th', { text: '원본 열 · 샘플' }),
              el('th', { text: '새 컬럼명' }),
              el('th', { text: '타입 정제' }),
              el('th', { text: '병합셀 아래채움' }),
            ]),
          ]),
        );
        const colTbody = el('tbody');
        for (const c of prep.columns) {
          const nameIn = el('input', {
            type: 'text',
            className: 'sql-input',
            value: c.name,
            onInput: (e) => {
              c.name = e.target.value;
            },
            onBlur: () => renderPreviewOnly(),
          });
          const castSel = el(
            'select',
            {
              className: 'sql-select',
              onChange: (e) => {
                c.castType = e.target.value;
                renderPreviewOnly();
              },
            },
            [
              ['auto', '자동'],
              ['number', '숫자 (콤마·원 제거)'],
              ['text', '문자 (공백 정리)'],
              ['date', '날짜 (YYYY-MM-DD)'],
            ].map(([k, lbl]) => el('option', { value: k, text: lbl, selected: c.castType === k })),
          );
          colTbody.appendChild(
            el('tr', null, [
              el('td', null, [
                el('input', {
                  type: 'checkbox',
                  checked: c.include,
                  'aria-label': `${c.origName} 포함`,
                  onChange: (e) => {
                    c.include = e.target.checked;
                    renderPreviewOnly();
                  },
                }),
              ]),
              el('td', null, [
                el('div', { text: c.origName }),
                el('div', {
                  className: 'sql-prep-sample',
                  text: c.isAllEmpty ? '(모두 빈칸)' : c.samples.join(' / ').slice(0, 42),
                }),
              ]),
              el('td', null, [nameIn]),
              el('td', null, [castSel]),
              el('td', null, [
                el('input', {
                  type: 'checkbox',
                  checked: c.fillDown,
                  'aria-label': `${c.origName} 아래채움`,
                  onChange: (e) => {
                    c.fillDown = e.target.checked;
                    renderPreviewOnly();
                  },
                }),
              ]),
            ]),
          );
        }
        colTbl.appendChild(colTbody);
        colSec.appendChild(el('div', { className: 'sql-prep-cols-wrap' }, [colTbl]));
        bodyWrap.appendChild(colSec);

        // 3. Row cleanup & multi-sheet merge
        const includedNames = prep.columns.filter((c) => c.include).map((c) => c.name);
        const rowSec = el('div', { className: 'sql-prep-section' }, [
          el('h4', { className: 'sql-prep-section__title', text: '3. 불필요한 행 제거 · 가로형 월별 Unpivot · 같은 양식 시트 일괄 합치기' }),
          el('div', { className: 'sql-toolbar' }, [
            el('div', { className: 'sql-toolbar__group' }, [
              el('label', { className: 'sql-checkbox' }, [
                el('input', {
                  type: 'checkbox',
                  checked: prep.dropBlankRows,
                  onChange: (e) => {
                    prep.dropBlankRows = e.target.checked;
                    renderPreviewOnly();
                  },
                }),
                el('span', { text: '빈 행 자동 제거' }),
              ]),
              el('label', { className: 'sql-checkbox' }, [
                el('input', {
                  type: 'checkbox',
                  checked: prep.dropSubtotalRows,
                  onChange: (e) => {
                    prep.dropSubtotalRows = e.target.checked;
                    renderPreviewOnly();
                  },
                }),
                el('span', { text: "'합계 · 소계 · 총계' 요약 행 자동 제거" }),
              ]),
            ]),
            el('div', { className: 'sql-toolbar__group' }, [
              el('span', { className: 'sql-prep-sample', text: '필수값 기준 열:' }),
              el(
                'select',
                {
                  className: 'sql-select',
                  onChange: (e) => {
                    prep.requireNonEmptyCol = e.target.value;
                    renderPreviewOnly();
                  },
                },
                [
                  el('option', { value: '', text: '제한 없음', selected: prep.requireNonEmptyCol === '' }),
                  ...includedNames.map((nm) =>
                    el('option', { value: nm, text: nm, selected: prep.requireNonEmptyCol === nm }),
                  ),
                ],
              ),
            ]),
          ]),
          el('div', { className: 'sql-toolbar' }, [
            el('div', { className: 'sql-toolbar__group' }, [
              prep.detectedMonths.length >= 2
                ? el('span', {
                    className: 'sql-pill sql-pill--info',
                    text: `가로형 월 컬럼 ${prep.detectedMonths.length}개 감지 (${prep.detectedMonths[0].ym} ~ ${prep.detectedMonths[prep.detectedMonths.length - 1].ym})`,
                  })
                : el('span', { className: 'sql-prep-sample', text: '가로형 월 컬럼(Unpivot 대상)은 2개 이상 월 헤더 시 자동 감지됩니다.' }),
              el('label', { className: 'sql-checkbox' }, [
                el('input', {
                  type: 'checkbox',
                  checked: prep.unpivotWide,
                  disabled: prep.detectedMonths.length < 1,
                  onChange: (e) => {
                    prep.unpivotWide = e.target.checked;
                    renderDialogContents();
                  },
                }),
                el('span', { text: '가로형 월 컬럼 → 세로(report_month, value) 정규화 (Unpivot)' }),
              ]),
              prep.unpivotWide
                ? el('label', { className: 'sql-checkbox' }, [
                    el('input', {
                      type: 'checkbox',
                      checked: prep.unpivotHierFill,
                      onChange: (e) => {
                        prep.unpivotHierFill = e.target.checked;
                        renderPreviewOnly();
                      },
                    }),
                    el('span', { text: '좌측 계층 라벨 아래채움' }),
                  ])
                : null,
              prep.unpivotWide
                ? el('label', { className: 'sql-checkbox' }, [
                    el('input', {
                      type: 'checkbox',
                      checked: prep.unpivotDropZero,
                      onChange: (e) => {
                        prep.unpivotDropZero = e.target.checked;
                        renderPreviewOnly();
                      },
                    }),
                    el('span', { text: '0 · 빈 셀 제외' }),
                  ])
                : null,
            ]),
          ]),
        ]);

        if (localEngine.tables.size > 1) {
          const allTbls = Array.from(localEngine.tables.values());
          const sameColCount = allTbls.filter(
            (t) => (t.rawMatrix?.[0] || t.headers).length === baseRawColCount,
          ).length;
          rowSec.appendChild(
            el('div', { className: 'sql-toolbar' }, [
              el('div', { className: 'sql-toolbar__group' }, [
                el('button', {
                  type: 'button',
                  className: 'btn btn--quiet sql-btn-sm',
                  text: `같은 열 개수(${baseRawColCount}열) 시트 ${sameColCount}개 자동 체크`,
                  onClick: () => {
                    prep.selectedTables = new Set(
                      allTbls
                        .filter((t) => (t.rawMatrix?.[0] || t.headers).length === baseRawColCount)
                        .map((t) => t.name),
                    );
                    if (prep.selectedTables.size > 1) {
                      prep.addSourceSheetCol = true;
                      if (prep.targetName === Engine.normalizeTableName(`stg_${baseInfo.name}`)) {
                        prep.targetName = 'stg_통합_시트';
                      }
                    }
                    renderDialogContents();
                  },
                }),
                el('button', {
                  type: 'button',
                  className: 'btn btn--quiet sql-btn-sm',
                  text: '현재 시트만 선택',
                  onClick: () => {
                    prep.selectedTables = new Set([baseInfo.name]);
                    prep.addSourceSheetCol = false;
                    renderDialogContents();
                  },
                }),
              ]),
              el('label', { className: 'sql-checkbox' }, [
                el('input', {
                  type: 'checkbox',
                  checked: prep.addSourceSheetCol,
                  onChange: (e) => {
                    prep.addSourceSheetCol = e.target.checked;
                    renderPreviewOnly();
                  },
                }),
                el('span', { text: "'시트명' 구분 컬럼 자동 추가" }),
              ]),
            ]),
          );
          const sheetsGrid = el('div', { className: 'sql-prep-sheets-grid' });
          for (const t of allTbls) {
            const colCnt = (t.rawMatrix?.[0] || t.headers).length;
            sheetsGrid.appendChild(
              el('label', { className: 'sql-checkbox' }, [
                el('input', {
                  type: 'checkbox',
                  checked: prep.selectedTables.has(t.name),
                  onChange: (e) => {
                    if (e.target.checked) prep.selectedTables.add(t.name);
                    else if (prep.selectedTables.size > 1) prep.selectedTables.delete(t.name);
                    if (prep.selectedTables.size > 1) prep.addSourceSheetCol = true;
                    renderDialogContents();
                  },
                }),
                el('span', { text: `${t.name} (${t.rowCount}행 · ${colCnt}열)` }),
              ]),
            );
          }
          rowSec.appendChild(sheetsGrid);
        }
        bodyWrap.appendChild(rowSec);

        // 4. Live 5-row result preview
        const previewSec = el('div', { className: 'sql-prep-section' });
        bodyWrap.appendChild(previewSec);

        const renderPreviewOnly = () => {
          clearNode(previewSec);
          const recipe = {
            headerRowIdx: prep.headerRowIdx,
            mergeTwoRowHeader: prep.mergeTwoRowHeader,
            dropBlankRows: prep.dropBlankRows,
            dropSubtotalRows: prep.dropSubtotalRows,
            requireNonEmptyCol: prep.requireNonEmptyCol,
            addSourceSheetCol: prep.addSourceSheetCol,
            columns: prep.columns,
          };
          const selectedList = Array.from(prep.selectedTables)
            .map((nm) => localEngine.tables.get(nm))
            .filter(Boolean);
          const preparedParts = selectedList.map((tbl) =>
            prep.unpivotWide
              ? Engine.unpivotWideMatrix(tbl.rawMatrix || [tbl.headers], {
                  headerRowIdx: prep.headerRowIdx,
                  mergeTwoRowHeader: prep.mergeTwoRowHeader,
                  hierarchicalFillDown: prep.unpivotHierFill,
                  dropSubtotalRows: prep.dropSubtotalRows,
                  dropZeroOrBlank: prep.unpivotDropZero,
                  addSourceSheetCol: prep.addSourceSheetCol,
                  sourceSheetName: tbl.name,
                })
              : Engine.applyPrepRecipeToMatrix(
                  tbl.rawMatrix || [tbl.headers],
                  recipe,
                  tbl.name,
                ),
          );
          const merged =
            preparedParts.length > 1
              ? Engine.mergePreparedDatasets(preparedParts)
              : preparedParts[0] || { headers: [], rows: [], removedSubtotalCount: 0, removedBlankCount: 0 };
          const totalSub = preparedParts.reduce((s, p) => s + (p.removedSubtotalCount || 0), 0);
          const totalBlank = preparedParts.reduce((s, p) => s + (p.removedBlankCount || 0), 0);

          previewSec.appendChild(
            el('div', { className: 'sql-panel__head' }, [
              el('h4', { className: 'sql-prep-section__title', text: '4. 정제 결과 미리보기 (상위 5행)' }),
              el('span', {
                className: 'sql-pill sql-pill--ok',
                text: `${selectedList.length}개 시트 · ${merged.rows.length.toLocaleString()}행 · ${merged.headers.length}열 (합계/소계 ${totalSub}행 · 빈행 ${totalBlank}행 제거)`,
              }),
            ]),
          );
          const pTbl = el('table', { className: 'sql-grid' });
          pTbl.appendChild(
            el('thead', null, [
              el('tr', null, merged.headers.map((h) => el('th', { text: h }))),
            ]),
          );
          const pBody = el('tbody');
          for (const row of merged.rows.slice(0, 5)) {
            pBody.appendChild(
              el('tr', null, merged.headers.map((h) => el('td', { text: String(row[h] ?? '') }))),
            );
          }
          pTbl.appendChild(pBody);
          previewSec.appendChild(el('div', { className: 'sql-prep-preview-wrap' }, [pTbl]));
        };
        renderPreviewOnly();

        // Footer controls
        const targetIn = el('input', {
          type: 'text',
          className: 'sql-input',
          value: prep.targetName,
          placeholder: '새 테이블 이름',
          onInput: (e) => {
            prep.targetName = e.target.value;
          },
        });
        const executePrep = async (overwriteBase, openMappingAfter) => {
          const recipe = {
            headerRowIdx: prep.headerRowIdx,
            mergeTwoRowHeader: prep.mergeTwoRowHeader,
            dropBlankRows: prep.dropBlankRows,
            dropSubtotalRows: prep.dropSubtotalRows,
            requireNonEmptyCol: prep.requireNonEmptyCol,
            addSourceSheetCol: prep.addSourceSheetCol,
            columns: prep.columns,
          };
          const selectedList = Array.from(prep.selectedTables)
            .map((nm) => localEngine.tables.get(nm))
            .filter(Boolean);
          if (!selectedList.length) return;
          const preparedParts = selectedList.map((tbl) =>
            prep.unpivotWide
              ? Engine.unpivotWideMatrix(tbl.rawMatrix || [tbl.headers], {
                  headerRowIdx: prep.headerRowIdx,
                  mergeTwoRowHeader: prep.mergeTwoRowHeader,
                  hierarchicalFillDown: prep.unpivotHierFill,
                  dropSubtotalRows: prep.dropSubtotalRows,
                  dropZeroOrBlank: prep.unpivotDropZero,
                  addSourceSheetCol: prep.addSourceSheetCol,
                  sourceSheetName: tbl.name,
                })
              : Engine.applyPrepRecipeToMatrix(
                  tbl.rawMatrix || [tbl.headers],
                  recipe,
                  tbl.name,
                ),
          );
          const finalData =
            preparedParts.length > 1
              ? Engine.mergePreparedDatasets(preparedParts)
              : preparedParts[0];
          if (!finalData.headers.length) {
            setStatus('포함된 컬럼이 없습니다. 최소 1개 컬럼을 체크해 주세요.', true);
            return;
          }
          const destName = overwriteBase
            ? baseInfo.name
            : Engine.normalizeTableName(prep.targetName || `stg_${baseInfo.name}`);
          close();
          try {
            const regInfo = await localEngine.registerTableFromRows(
              destName,
              finalData.headers,
              finalData.rows,
              {
                sourceName:
                  selectedList.length > 1
                    ? `${selectedList.length}개 시트 통합`
                    : baseInfo.sourceName,
                rawMatrix: overwriteBase ? rawMatrix : undefined,
                headerRowIndex: overwriteBase ? prep.headerRowIdx : 0,
              },
            );
            state.engineStatus = `DuckDB-Wasm 활성 (${localEngine.tables.size}개 테이블)`;
            await selectActiveTableAndPreview(
              regInfo.name,
              overwriteBase ? 0 : selectedList.length,
            );
            setStatus(
              `데이터 정리 완료: '${regInfo.name}' (${regInfo.rowCount.toLocaleString()}행 · ${regInfo.headers.length}열) 바로 조회됨`,
              false,
            );
            if (openMappingAfter) {
              openMaestroMappingDialog(regInfo.name);
            }
          } catch (err) {
            setStatus(`정제 테이블 생성 실패: ${err.message}`, true);
          }
        };

        footWrap.appendChild(
          el('div', { className: 'sql-prep-foot__target' }, [
            el('span', { className: 'sql-prep-sample', text: '새 테이블명:' }),
            targetIn,
          ]),
        );
        footWrap.appendChild(
          el('div', { className: 'sql-toolbar__group' }, [
            el('button', { className: 'btn btn--quiet', type: 'button', text: '취소', onClick: close }),
            prep.selectedTables.size === 1
              ? el('button', {
                  className: 'btn btn--quiet',
                  type: 'button',
                  text: `'${baseInfo.name}' 덮어쓰기`,
                  onClick: () => executePrep(true),
                })
              : null,
            el('button', {
              className: 'btn btn--quiet',
              type: 'button',
              text: '🧭 생성 후 Maestro 매핑',
              onClick: () => executePrep(false, true),
            }),
            el('button', {
              className: 'btn',
              type: 'button',
              text: prep.selectedTables.size > 1 ? '선택 시트 일괄 정제 · 합쳐서 생성' : '새 정제 테이블 생성 & 조회',
              onClick: () => executePrep(false, false),
            }),
          ]),
        );
      };

      dlg.appendChild(
        el('div', { className: 'sql-dialog__head' }, [
          el('h3', { className: 'sql-panel__title', text: `🛠 헤더 · 데이터 정리 (${baseInfo.name})` }),
          el('button', { className: 'btn btn--quiet sql-btn-sm', type: 'button', text: '닫기', onClick: close }),
        ]),
      );
      dlg.appendChild(bodyWrap);
      dlg.appendChild(footWrap);
      renderDialogContents();
      document.body.appendChild(dlg);
      if (typeof dlg.showModal === 'function') dlg.showModal();
      else dlg.setAttribute('open', 'open');
    }


    function openTboxPickerDialog() {
      const dlg = el('dialog', {
        className: 'sql-dialog sql-dialog--wide',
        'aria-label': '자료실 데이터 파일 불러오기',
      });
      const close = () => {
        if (dlg.open) dlg.close();
        dlg.remove();
      };
      let searchText = '';
      let loading = false;
      let items = [];
      let errMsg = '';
      const listHost = el('div', { className: 'sql-tbox-list' });
      const metaBadge = el('span', { className: 'sql-pill', text: '불러오는 중…' });

      const fmtSize = (bytes) => {
        const n = Number(bytes || 0);
        if (n >= 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(1)} MB`;
        if (n >= 1024) return `${Math.round(n / 1024)} KB`;
        return `${n} B`;
      };

      const renderList = () => {
        clearNode(listHost);
        if (loading) {
          metaBadge.textContent = '조회 중…';
          listHost.appendChild(el('div', { className: 'sql-empty', text: '자료실 파일 목록을 불러오는 중입니다…' }));
          return;
        }
        if (errMsg) {
          metaBadge.textContent = '조회 실패';
          listHost.appendChild(el('div', { className: 'sql-status-toast is-error', text: errMsg }));
          return;
        }
        metaBadge.textContent = `${items.length}건 (clean 데이터 파일)`;
        if (!items.length) {
          listHost.appendChild(
            el('div', {
              className: 'sql-empty',
              text: '조건에 맞는 clean CSV·XLSX·JSON·Parquet 파일이 없습니다.',
            }),
          );
          return;
        }
        const tbl = el('table', { className: 'sql-grid' });
        tbl.appendChild(
          el('thead', null, [
            el('tr', null, [
              el('th', { text: '파일명' }),
              el('th', { text: '폴더' }),
              el('th', { text: '형식' }),
              el('th', { text: '크기' }),
              el('th', { text: '등록일' }),
              el('th', { text: '적재' }),
            ]),
          ]),
        );
        const tbody = el('tbody');
        for (const item of items) {
          tbody.appendChild(
            el('tr', null, [
              el('td', { text: item.name || '' }),
              el('td', { text: item.folder_name || '루트' }),
              el('td', { text: String(item.ext || '').toUpperCase() }),
              el('td', { text: fmtSize(item.size_bytes) }),
              el('td', { text: String(item.created_at || '').slice(0, 10) }),
              el('td', null, [
                el('button', {
                  type: 'button',
                  className: 'btn sql-btn-sm',
                  text: '로컬 적재',
                  onClick: async () => {
                    close();
                    await importFromTbox(item.id);
                  },
                }),
              ]),
            ]),
          );
        }
        tbl.appendChild(tbody);
        listHost.appendChild(tbl);
      };

      const fetchList = async () => {
        loading = true;
        errMsg = '';
        renderList();
        try {
          const qs = searchText.trim() ? `?q=${encodeURIComponent(searchText.trim())}` : '';
          const data = await apiFetch(`/sql/api/tbox-files${qs}`);
          items = Array.isArray(data.items) ? data.items : [];
        } catch (err) {
          errMsg = err.message || '자료실 목록 조회 오류';
        } finally {
          loading = false;
          renderList();
        }
      };

      const searchIn = el('input', {
        type: 'search',
        className: 'sql-input',
        placeholder: '파일명·설명 검색…',
        onInput: (e) => {
          searchText = e.target.value;
        },
        onKeydown: (e) => {
          if (e.key === 'Enter') {
            e.preventDefault();
            fetchList();
          }
        },
      });

      const body = el('div', { className: 'sql-dialog__body' }, [
        el('div', { className: 'sql-toolbar' }, [
          el('div', { className: 'sql-toolbar__group' }, [
            searchIn,
            el('button', {
              type: 'button',
              className: 'btn btn--quiet sql-btn-sm',
              text: '검색',
              onClick: fetchList,
            }),
          ]),
          metaBadge,
        ]),
        el('p', {
          className: 'help',
          text: '보안 검사(clean)를 통과한 50MB 이하 CSV·TSV·XLSX·JSON·Parquet 파일만 브라우저 DuckDB-Wasm으로 적재됩니다.',
        }),
        listHost,
      ]);

      dlg.appendChild(
        el('div', { className: 'sql-dialog__head' }, [
          el('h3', { className: 'sql-panel__title', text: '📁 MOA 자료실 데이터 파일 불러오기' }),
          el('button', { type: 'button', className: 'btn btn--quiet sql-btn-sm', text: '닫기', onClick: close }),
        ]),
      );
      dlg.appendChild(body);
      dlg.appendChild(
        el('div', { className: 'sql-dialog__foot' }, [
          el('button', { type: 'button', className: 'btn btn--quiet', text: '닫기', onClick: close }),
        ]),
      );
      document.body.appendChild(dlg);
      if (typeof dlg.showModal === 'function') dlg.showModal();
      else dlg.setAttribute('open', 'open');
      fetchList();
    }

    async function openMaestroMappingDialog(sourceTableName) {
      const contracts = Engine.MAESTRO_SCHEMA_CONTRACTS || {};
      const contractList = Object.values(contracts);
      const sourceInfo =
        localEngine.tables.get(sourceTableName) ||
        localEngine.tables.get(state.activeTableName) ||
        Array.from(localEngine.tables.values())[0];
      if (!sourceInfo || !contractList.length) {
        setStatus('매핑할 로컬 테이블이 없습니다. 먼저 파일을 적재해 주세요.', true);
        return;
      }

      let sourceRows = [];
      try {
        const qr = await localEngine.queryRaw(`SELECT * FROM ${Engine.quoteIdent(sourceInfo.name)}`);
        sourceRows = Array.isArray(qr.rows) ? qr.rows : [];
      } catch (_) {
        sourceRows = Array.isArray(sourceInfo.sampleRows) ? sourceInfo.sampleRows : [];
      }

      const lowerSrc = sourceInfo.name.toLowerCase();
      let initialContractId = 'raw_maestro_hospital_monthly';
      if (lowerSrc.includes('bp') || lowerSrc.includes('target')) initialContractId = 'raw_maestro_bp_targets';
      else if (lowerSrc.includes('mso')) initialContractId = 'raw_maestro_mso_pl';
      else if (lowerSrc.includes('cash') || lowerSrc.includes('ar')) initialContractId = 'raw_maestro_cash_ar';
      else if (lowerSrc.includes('entity') || lowerSrc.includes('map')) initialContractId = 'raw_maestro_entity_map';

      const mapState = {
        contractId: initialContractId,
        unitScale: 1,
        columnMap: {},
        defaultValues: {},
        presetTitle: `${initialContractId}_${sourceInfo.name}`,
        selectedPresetId: '',
      };
      const applyAutoSuggest = () => {
        const sug = Engine.suggestMaestroColumnMapping(mapState.contractId, sourceInfo.headers);
        mapState.columnMap = { ...sug.columnMap };
      };
      applyAutoSuggest();

      const extractPresetMeta = (asset) => {
        const raw = Array.isArray(asset?.params_json) ? asset.params_json[0] : asset?.params_json;
        return raw && raw.kind === 'maestro_import_mapping_v1' ? raw : null;
      };
      const mappingPresets = () => (state.assets || []).filter((a) => Boolean(extractPresetMeta(a)));

      const dlg = el('dialog', {
        className: 'sql-dialog sql-dialog--wide',
        'aria-label': 'Maestro 표준 스키마 매핑 스튜디오',
      });
      const close = () => {
        if (dlg.open) dlg.close();
        dlg.remove();
      };
      const bodyWrap = el('div', { className: 'sql-dialog__body' });
      const validationWrap = el('div');
      const footWrap = el('div', { className: 'sql-prep-foot' });

      const computeMappedAndValidation = () => {
        const mapped = Engine.applyMaestroContractMapping(sourceInfo.headers, sourceRows, {
          contractId: mapState.contractId,
          unitScale: mapState.unitScale,
          columnMap: mapState.columnMap,
          defaultValues: mapState.defaultValues,
        });
        const validation = Engine.validateMaestroContract(mapState.contractId, mapped.headers, mapped.rows);
        return { mapped, validation };
      };

      const renderValidationOnly = () => {
        clearNode(validationWrap);
        const { mapped, validation } = computeMappedAndValidation();
        const statusCls = !validation.ok
          ? 'sql-map-status sql-map-status--err'
          : validation.warnings.length > 0
            ? 'sql-map-status sql-map-status--warn'
            : 'sql-map-status sql-map-status--ok';
        const badgeText = !validation.ok
          ? `오류 ${validation.errors.length}건 (수정 필요)`
          : validation.warnings.length > 0
            ? `적재 가능 · 경고 ${validation.warnings.length}건`
            : '표준 계약 검증 통과';

        const statusChildren = [
          el('div', { className: 'sql-panel__head' }, [
            el('strong', { text: `사전 계약 검증: ${badgeText}` }),
            el('span', {
              className: 'sql-pill',
              text: `${validation.stats.rowCount.toLocaleString()}행 · 키 ${validation.stats.uniqueKeys.toLocaleString()}개 · 월 ${validation.stats.months.length}종`,
            }),
          ]),
        ];
        const msgs = [...validation.errors.map((e) => `[오류] ${e}`), ...validation.warnings.map((w) => `[주의] ${w}`)];
        if (msgs.length) {
          statusChildren.push(
            el(
              'ul',
              { className: 'sql-map-msg-list' },
              msgs.map((m) => el('li', { text: m })),
            ),
          );
        }
        validationWrap.appendChild(el('div', { className: statusCls }, statusChildren));

        const pTbl = el('table', { className: 'sql-grid' });
        pTbl.appendChild(
          el('thead', null, [
            el('tr', null, mapped.headers.map((h) => el('th', { text: h }))),
          ]),
        );
        const pBody = el('tbody');
        for (const r of mapped.rows.slice(0, 5)) {
          pBody.appendChild(
            el('tr', null, mapped.headers.map((h) => el('td', { text: String(r[h] ?? '') }))),
          );
        }
        pTbl.appendChild(pBody);
        validationWrap.appendChild(el('div', { className: 'sql-prep-preview-wrap' }, [pTbl]));

        const loadBtn = footWrap.querySelector('[data-role="maestro-ingest-btn"]');
        if (loadBtn) {
          loadBtn.disabled = !validation.ok;
        }
      };

      const renderAll = () => {
        clearNode(bodyWrap);
        clearNode(footWrap);
        const contract = contracts[mapState.contractId];
        const presets = mappingPresets();

        const contractSel = el(
          'select',
          {
            className: 'sql-select',
            onChange: (e) => {
              mapState.contractId = e.target.value;
              mapState.defaultValues = {};
              mapState.presetTitle = `${mapState.contractId}_${sourceInfo.name}`;
              applyAutoSuggest();
              renderAll();
            },
          },
          contractList.map((c) =>
            el('option', { value: c.id, text: c.label, selected: c.id === mapState.contractId }),
          ),
        );

        const unitSel = el(
          'select',
          {
            className: 'sql-select',
            onChange: (e) => {
              mapState.unitScale = Number(e.target.value) || 1;
              renderValidationOnly();
            },
          },
          [
            ['1', '백만원 (기본 · ×1)'],
            ['0.000001', '원 → 백만원 (÷1,000,000)'],
            ['0.001', '천원 → 백만원 (÷1,000)'],
            ['100', '억원 → 백만원 (×100)'],
          ].map(([val, lbl]) =>
            el('option', { value: val, text: lbl, selected: String(mapState.unitScale) === val }),
          ),
        );

        const presetSel = el(
          'select',
          {
            className: 'sql-select',
            onChange: (e) => {
              const id = e.target.value;
              mapState.selectedPresetId = id;
              const found = presets.find((p) => p.public_id === id);
              const meta = extractPresetMeta(found);
              if (meta) {
                if (contracts[meta.contractId]) mapState.contractId = meta.contractId;
                mapState.unitScale = Number(meta.unitScale) || 1;
                mapState.columnMap = { ...(meta.columnMap || {}) };
                mapState.defaultValues = { ...(meta.defaultValues || {}) };
                mapState.presetTitle = found.title || mapState.presetTitle;
                renderAll();
              }
            },
          },
          [
            el('option', { value: '', text: `저장된 매핑 프리셋 불러오기 (${presets.length}종)`, selected: !mapState.selectedPresetId }),
            ...presets.map((p) =>
              el('option', { value: p.public_id, text: p.title, selected: p.public_id === mapState.selectedPresetId }),
            ),
          ],
        );

        bodyWrap.appendChild(
          el('div', { className: 'sql-prep-section' }, [
            el('div', { className: 'sql-map-grid' }, [
              el('div', null, [
                el('div', { className: 'sql-prep-sample', text: '1. 적재할 Maestro 표준 테이블 선택' }),
                contractSel,
              ]),
              el('div', null, [
                el('div', { className: 'sql-prep-sample', text: '2. 원본 금액 단위 변환 (표준: 백만원)' }),
                unitSel,
              ]),
            ]),
            el('div', { className: 'sql-toolbar' }, [
              presetSel,
              el('button', {
                type: 'button',
                className: 'btn btn--quiet sql-btn-sm',
                text: '✨ 자동 매핑 추천',
                onClick: () => {
                  applyAutoSuggest();
                  renderAll();
                },
              }),
            ]),
          ]),
        );

        const mapTbl = el('table', { className: 'sql-grid' });
        mapTbl.appendChild(
          el('thead', null, [
            el('tr', null, [
              el('th', { text: '표준 컬럼 (필수 여부)' }),
              el('th', { text: '원본 시트 컬럼' }),
              el('th', { text: '미매핑 기본값' }),
            ]),
          ]),
        );
        const mapBody = el('tbody');
        for (const col of contract.columns) {
          const srcSel = el(
            'select',
            {
              className: 'sql-select',
              onChange: (e) => {
                if (e.target.value) mapState.columnMap[col.name] = e.target.value;
                else delete mapState.columnMap[col.name];
                renderValidationOnly();
              },
            },
            [
              el('option', { value: '', text: '(미매핑 / 기본값 사용)', selected: !mapState.columnMap[col.name] }),
              ...sourceInfo.headers.map((sh) =>
                el('option', { value: sh, text: sh, selected: mapState.columnMap[col.name] === sh }),
              ),
            ],
          );
          const defIn = el('input', {
            type: 'text',
            className: 'sql-input',
            value:
              mapState.defaultValues[col.name] !== undefined
                ? String(mapState.defaultValues[col.name])
                : String(col.defaultVal ?? ''),
            onInput: (e) => {
              mapState.defaultValues[col.name] = e.target.value;
              renderValidationOnly();
            },
          });
          mapBody.appendChild(
            el('tr', null, [
              el('td', null, [
                el('strong', { text: col.name }),
                el('span', {
                  className: col.required ? 'sql-pill sql-pill--danger' : 'sql-pill',
                  text: col.required ? ` 필수 · ${col.label}` : ` ${col.label}`,
                }),
              ]),
              el('td', null, [srcSel]),
              el('td', null, [defIn]),
            ]),
          );
        }
        mapTbl.appendChild(mapBody);
        bodyWrap.appendChild(
          el('div', { className: 'sql-prep-section' }, [
            el('h4', { className: 'sql-prep-section__title', text: '3. 컬럼 매핑 및 기본값 지정' }),
            el('div', { className: 'sql-prep-cols-wrap' }, [mapTbl]),
          ]),
        );
        bodyWrap.appendChild(validationWrap);

        const presetIn = el('input', {
          type: 'text',
          className: 'sql-input',
          value: mapState.presetTitle,
          placeholder: '매핑 프리셋 이름',
          onInput: (e) => {
            mapState.presetTitle = e.target.value;
          },
        });
        footWrap.appendChild(
          el('div', { className: 'sql-prep-foot__target' }, [
            el('span', { className: 'sql-prep-sample', text: '프리셋명:' }),
            presetIn,
          ]),
        );
        footWrap.appendChild(
          el('div', { className: 'sql-toolbar__group' }, [
            el('button', { type: 'button', className: 'btn btn--quiet', text: '닫기', onClick: close }),
            el('button', {
              type: 'button',
              className: 'btn btn--quiet',
              text: '💾 매핑 프리셋 저장',
              onClick: async () => {
                const title = String(mapState.presetTitle || '').trim() || `${mapState.contractId} 매핑 프리셋`;
                const vis =
                  state.editorVisibility === 'company'
                    ? 'company'
                    : state.editorVisibility === 'team' && state.user && state.user.team_id
                      ? 'team'
                      : 'private';
                const bodyPayload = {
                  title,
                  description: `Maestro 표준 스키마(${mapState.contractId}) 실데이터 매핑 프리셋`,
                  dialect: 'duckdb',
                  category: 'staging',
                  tags: ['maestro-mapping', mapState.contractId],
                  visibility: vis,
                  params_json: [
                    {
                      kind: 'maestro_import_mapping_v1',
                      contractId: mapState.contractId,
                      unitScale: mapState.unitScale,
                      columnMap: mapState.columnMap,
                      defaultValues: mapState.defaultValues,
                    },
                  ],
                  body: `-- MOA Maestro Import Mapping Preset\n-- Contract: ${mapState.contractId}`,
                };
                if (vis === 'team' && state.user && state.user.team_id) {
                  bodyPayload.team_id = state.user.team_id;
                }
                try {
                  const data = await apiFetch('/sql/api/assets', {
                    method: 'POST',
                    body: JSON.stringify(bodyPayload),
                  });
                  if (data.asset) {
                    state.assets.unshift(data.asset);
                    mapState.selectedPresetId = data.asset.public_id;
                  }
                  setStatus(`매핑 프리셋 저장 완료: ${title}`, false);
                  renderAll();
                } catch (err) {
                  setStatus(`매핑 프리셋 저장 실패: ${err.message}`, true);
                }
              },
            }),
            el('button', {
              type: 'button',
              className: 'btn',
              dataset: { role: 'maestro-ingest-btn' },
              text: `✅ ${mapState.contractId} 로 적재`,
              onClick: async () => {
                const { mapped, validation } = computeMappedAndValidation();
                if (!validation.ok) {
                  setStatus(validation.errors[0] || '계약 검증 오류가 있습니다.', true);
                  return;
                }
                close();
                await ingestParsedDatasets([
                  {
                    tableName: mapState.contractId,
                    sourceName: `${sourceInfo.sourceName || sourceInfo.name} → ${mapState.contractId}`,
                    headers: mapped.headers,
                    rows: mapped.rows,
                  },
                ]);
              },
            }),
          ]),
        );

        renderValidationOnly();
      };

      dlg.appendChild(
        el('div', { className: 'sql-dialog__head' }, [
          el('h3', { className: 'sql-panel__title', text: `🧭 Maestro 표준 스키마 매핑 (${sourceInfo.name})` }),
          el('button', { type: 'button', className: 'btn btn--quiet sql-btn-sm', text: '닫기', onClick: close }),
        ]),
      );
      dlg.appendChild(bodyWrap);
      dlg.appendChild(footWrap);
      renderAll();
      document.body.appendChild(dlg);
      if (typeof dlg.showModal === 'function') dlg.showModal();
      else dlg.setAttribute('open', 'open');
    }


    async function handleLocalFiles(fileList) {
      for (const file of Array.from(fileList || [])) {
        const buf = new Uint8Array(await file.arrayBuffer());
        await ingestBinaryOrTextFile(file.name, buf);
      }
    }

    function openPasteSheetsDialog() {
      const dlg = el('dialog', { className: 'sql-dialog', 'aria-label': 'Google Sheets / CSV 붙여넣기' });
      const nameInput = el('input', {
        className: 'sql-input',
        type: 'text',
        value: 'sheets_pasted_data',
        placeholder: '생성할 테이블 이름',
      });
      const area = el('textarea', {
        className: 'sql-textarea',
        placeholder: 'Google Sheets나 Excel에서 표 범위를 복사(Ctrl+C)한 뒤 여기 붙여넣으세요(Ctrl+V).\nCSV(쉼표) · TSV(탭) · JSON 모두 자동 인식합니다.',
      });
      const close = () => {
        if (dlg.open) dlg.close();
        dlg.remove();
      };
      dlg.appendChild(
        el('div', { className: 'sql-dialog__head' }, [
          el('h3', { className: 'sql-panel__title', text: 'Google Sheets · 표 데이터 바로 붙여넣기' }),
          el('button', { className: 'btn btn--quiet sql-btn-sm', type: 'button', text: '닫기', onClick: close }),
        ]),
      );
      dlg.appendChild(
        el('div', { className: 'sql-dialog__body' }, [
          el('label', { text: '로컬 테이블 이름' }),
          nameInput,
          el('label', { text: '복사한 표 / CSV / TSV / JSON 데이터' }),
          area,
        ]),
      );
      dlg.appendChild(
        el('div', { className: 'sql-dialog__foot' }, [
          el('button', { className: 'btn btn--quiet', type: 'button', text: '취소', onClick: close }),
          el('button', {
            className: 'btn',
            type: 'button',
            text: 'PHI 검사 후 로컬 적재',
            onClick: async () => {
              const raw = area.value.trim();
              if (!raw) return;
              const tName = Engine.normalizeTableName(nameInput.value || 'sheets_data');
              close();
              const isJson = raw.startsWith('[') || raw.startsWith('{');
              const parsed = isJson ? Engine.parseJsonRecords(raw) : Engine.parseDelimitedText(raw);
              if (!parsed.headers.length) {
                setStatus('인식 가능한 열 헤더가 없습니다.', true);
                return;
              }
              await ingestParsedDatasets([
                { tableName: tName, sourceName: '붙여넣기(Google Sheets/CSV)', headers: parsed.headers, rows: parsed.rows },
              ]);
            },
          }),
        ]),
      );
      document.body.appendChild(dlg);
      if (typeof dlg.showModal === 'function') dlg.showModal();
      else dlg.setAttribute('open', 'open');
    }


    async function loadHospitalSandbox() {
      const datasets = Pack.buildSyntheticHospitalDatasets();
      await ingestParsedDatasets(datasets);
    }

    async function loadMaestroHospitalSandbox(opts) {
      const datasets = Pack.buildSyntheticMaestroMsoDatasets();
      const maestroPipe = ALL_STARTER_PIPELINES.find((p) => p.key === 'pipe_maestro_hospital_mso_exec');
      if (maestroPipe) {
        state.selectedPipelineKey = maestroPipe.key;
        state.activePipeline = JSON.parse(JSON.stringify(maestroPipe));
        state.pipelineNodeStatus = {};
        state.pipelineRunOutput = null;
        state.lastSubmittedReview = null;
        state.paramValues.report_month = '2026-04';
      }
      await ingestParsedDatasets(datasets, opts);
    }

    async function loadDentalClinicSandbox(opts, preferredKey) {
      if (!DentalPack || typeof DentalPack.buildSyntheticDentalClinicDatasets !== 'function') {
        setStatus('단일 치과병원 팩(sql-dental-pack.js)이 로드되지 않았습니다.', true);
        return;
      }
      const datasets = DentalPack.buildSyntheticDentalClinicDatasets();
      const targetKey = preferredKey || 'pipe_dental_monthly_exec';
      const dentalPipe =
        ALL_STARTER_PIPELINES.find((p) => p.key === targetKey) ||
        ALL_STARTER_PIPELINES.find((p) => p.key === 'pipe_dental_daily_flash');
      if (dentalPipe) {
        state.selectedPipelineKey = dentalPipe.key;
        state.activePipeline = JSON.parse(JSON.stringify(dentalPipe));
        state.pipelineNodeStatus = {};
        state.pipelineRunOutput = null;
        state.lastSubmittedReview = null;
        state.paramValues.report_month = '2026-04';
        state.paramValues.report_date = '2026-04-30';
      }
      await ingestParsedDatasets(datasets, opts);
    }

    function renderReportHtmlForModel(model) {
      if (model && model.reportKind === 'daily_flash') {
        return Engine.generateDailyFlashReportHtml(model);
      }
      return Engine.generateExecutiveReportHtml(model);
    }

    function openReportPreviewForModel(model) {
      if (model && model.reportKind === 'daily_flash') {
        return openDailyFlashPreviewDialog(model);
      }
      return openExecutiveReportPreviewDialog(model);
    }

    function buildReportModelFromPipelineRun(pipe, runOut) {
      const nodeResults = runOut?.nodeResults || [];
      const failedNodes = nodeResults.filter((n) => n.status === 'fail' || n.status === 'dq_fail');

      // 1) Daily Flash 2-slide Dental Report
      const dailyKpiNode = nodeResults.find((n) => n.tableName === 'rep_daily_kpi_mtd');
      if (dailyKpiNode && dailyKpiNode.status === 'ok') {
        const catNode = nodeResults.find((n) => n.tableName === 'rep_daily_category_mix');
        const staffNode = nodeResults.find((n) => n.tableName === 'rep_daily_staff_perf');
        const excNode = nodeResults.find((n) => n.tableName === 'rep_daily_exceptions_next');
        const rDate = state.paramValues.report_date || dailyKpiNode.rows?.[0]?.report_date || '2026-04-30';
        const dm = Engine.buildDailyFlashReportModel({
          title: `단일 치과병원 일일 경영 마감 보고 (${rDate})`,
          pipelineTitle: pipe.title,
          reportDate: rDate,
          unitLabel: '만원',
          kpiRows: dailyKpiNode.rows || [],
          categoryRows: catNode?.rows || [],
          staffRows: staffNode?.rows || [],
          exceptionRows: excNode?.rows || [],
          dqResults: runOut?.dqResults || [],
        });
        dm.failedNodes = failedNodes;
        return dm;
      }

      // 2) Single Dental Hospital Monthly 4-slide Report
      const dentalSumNode = nodeResults.find((n) => n.tableName === 'rep_dental_summary_table');
      const dentalTrendNode = nodeResults.find((n) => n.tableName === 'rep_dental_category_trend');
      const dentalStaffNode = nodeResults.find((n) => n.tableName === 'rep_dental_staff_pl');
      if (dentalSumNode && dentalSumNode.status === 'ok' && dentalTrendNode && dentalStaffNode) {
        const dentalBridgeNode = nodeResults.find((n) => n.tableName === 'rep_dental_funnel_bridge');
        const dentalAlertNode = nodeResults.find((n) => n.tableName === 'rep_dental_alerts');
        const dentalCashNode = nodeResults.find((n) => n.tableName === 'rep_dental_pipeline_cash');
        const dentalForecastNode = nodeResults.find((n) => n.tableName === 'rep_dental_rolling_forecast');
        const byCatMap = new Map();
        const byPayerMap = new Map();
        for (const r of dentalTrendNode.rows || []) {
          const bKey = `${r.period}::${r.brand}`;
          byCatMap.set(bKey, {
            period: r.period,
            brand: r.brand,
            revenue: Number(byCatMap.get(bKey)?.revenue || 0) + Number(r.revenue || 0),
          });
          const regLabel = r.payer_type === '비급여' || r.region === '서울' ? '서울' : '서울 외';
          const rKey = `${r.period}::${regLabel}`;
          byPayerMap.set(rKey, {
            period: r.period,
            region: regLabel,
            revenue: Number(byPayerMap.get(rKey)?.revenue || 0) + Number(r.revenue || 0),
          });
        }
        const dmm = Engine.buildExecutiveReportModel({
          reportDomain: 'dental',
          title: '단일 치과병원 월간 경영실적 · 원장별 성과 보고서',
          reportMonth: state.paramValues.report_month || '2026-04',
          pipelineTitle: pipe.title,
          unitLabel: '백만원',
          summaryRows: dentalSumNode.rows || [],
          brandRows: Array.from(byCatMap.values()),
          regionRows: Array.from(byPayerMap.values()),
          msoPlRows: dentalStaffNode.rows || [],
          growthBridgeRows: dentalBridgeNode?.rows || [],
          branchAlertRows: dentalAlertNode?.rows || [],
          cashArRows: dentalCashNode?.rows || [],
          forecastRows: dentalForecastNode?.rows || [],
          dqResults: runOut?.dqResults || [],
        });
        dmm.failedNodes = failedNodes;
        return dmm;
      }

      // 3) Maestro MSO Executive 4-slide Report
      const sumNode = nodeResults.find((n) => n.tableName === 'rep_ceo_summary_table');
      const trendNode = nodeResults.find((n) => n.tableName === 'rep_ceo_brand_region_trend');
      const msoNode = nodeResults.find((n) => n.tableName === 'rep_ceo_mso_pl_summary');
      const bridgeNode = nodeResults.find((n) => n.tableName === 'rep_ceo_growth_bridge');
      const alertNode = nodeResults.find((n) => n.tableName === 'rep_ceo_branch_alerts');
      const cashNode = nodeResults.find((n) => n.tableName === 'rep_ceo_cash_ar');
      const forecastNode = nodeResults.find((n) => n.tableName === 'rep_ceo_rolling_forecast');

      if (sumNode && sumNode.status === 'ok' && trendNode && msoNode) {
        const byBrandMap = new Map();
        const byRegMap = new Map();
        for (const r of trendNode.rows || []) {
          const bKey = `${r.period}::${r.brand}`;
          byBrandMap.set(bKey, {
            period: r.period,
            brand: r.brand,
            revenue: Number(byBrandMap.get(bKey)?.revenue || 0) + Number(r.revenue || 0),
          });
          const rKey = `${r.period}::${r.region}`;
          byRegMap.set(rKey, {
            period: r.period,
            region: r.region,
            revenue: Number(byRegMap.get(rKey)?.revenue || 0) + Number(r.revenue || 0),
          });
        }
        const m = Engine.buildExecutiveReportModel({
          title: 'Project Maestro 월간 경영실적 대표 보고서',
          reportMonth: state.paramValues.report_month || '2026-04',
          pipelineTitle: pipe.title,
          unitLabel: '억원',
          summaryRows: sumNode.rows || [],
          brandRows: Array.from(byBrandMap.values()),
          regionRows: Array.from(byRegMap.values()),
          msoPlRows: msoNode.rows || [],
          growthBridgeRows: bridgeNode?.rows || [],
          branchAlertRows: alertNode?.rows || [],
          cashArRows: cashNode?.rows || [],
          forecastRows: forecastNode?.rows || [],
          dqResults: runOut?.dqResults || [],
        });
        m.failedNodes = failedNodes;
        return m;
      }

      // Generic fallback when running non-Maestro pipelines
      const fallbackNode = nodeResults.find((n) => n.layer === 'report') || nodeResults[nodeResults.length - 1];
      const fRows = (fallbackNode?.rows || []).slice(0, 10).map((r) => ({
        metric: String(Object.values(r)[0] || '항목'),
        cur_month: Number(Object.values(r)[1] || 0),
        prev_year_month: 0,
        yoy_pct: 0,
        ytd_cur: Number(Object.values(r)[1] || 0),
        ytd_prev: 0,
        ytd_yoy_pct: 0,
        annual_proj: 0,
        bp_target: 0,
        bp_attain_pct: 0,
      }));
      const fm = Engine.buildExecutiveReportModel({
        title: pipe.title || '병원 SQL 오케스트레이션 보고서',
        reportMonth: state.paramValues.report_month || state.paramValues.end_date || '2026-04',
        pipelineTitle: pipe.title,
        unitLabel: '단위',
        summaryRows: fRows,
        brandRows: [],
        regionRows: [],
        msoPlRows: [],
        dqResults: runOut?.dqResults || [],
      });
      fm.failedNodes = failedNodes;
      return fm;
    }

    function svgEl(tag, attrs, children) {
      const node = document.createElementNS('http://www.w3.org/2000/svg', tag);
      if (attrs) {
        for (const [k, v] of Object.entries(attrs)) {
          if (v !== undefined && v !== null) node.setAttribute(k, String(v));
        }
      }
      if (children) {
        for (const ch of Array.isArray(children) ? children : [children]) {
          if (ch !== null && ch !== undefined) node.appendChild(ch);
        }
      }
      return node;
    }

    function renderStackedBarSvgDom(spec) {
      const labels = spec?.labels || [];
      const series = spec?.series || [];
      const w = 520;
      const h = 232;
      const padL = 44;
      const padR = 16;
      const padT = 34;
      const padB = 34;
      const plotW = w - padL - padR;
      const plotH = h - padT - padB;

      const totals = labels.map((_, idx) =>
        series.reduce((sum, s) => sum + Math.max(0, Number(s.values?.[idx] || 0)), 0),
      );
      const maxTotal = Math.max(1, ...totals) * 1.16;

      const svg = svgEl('svg', {
        viewBox: `0 0 ${w} ${h}`,
        width: '100%',
        role: 'img',
        'aria-label': spec?.title || '누적 막대 차트',
      });
      svg.appendChild(svgEl('rect', { x: 0, y: 0, width: w, height: h, rx: 6, fill: '#ffffff' }));

      let legX = 12;
      for (const s of series) {
        svg.appendChild(svgEl('rect', { x: legX, y: 9, width: 10, height: 10, rx: 2, fill: s.color || '#132f54' }));
        const lt = svgEl('text', {
          x: legX + 14,
          y: 18,
          'font-size': '10.5',
          'font-weight': '600',
          fill: '#1f2937',
        });
        lt.textContent = String(s.name || '');
        svg.appendChild(lt);
        legX += Math.max(58, (String(s.name || '').length * 10) + 26);
      }

      for (let g = 0; g <= 3; g += 1) {
        const y = padT + (plotH * g) / 3;
        const tickVal = Math.round(maxTotal * (1 - g / 3));
        svg.appendChild(
          svgEl('line', { x1: padL, y1: y.toFixed(1), x2: w - padR, y2: y.toFixed(1), stroke: '#e5e7eb', 'stroke-width': '1' }),
        );
        const tt = svgEl('text', {
          x: padL - 6,
          y: (y + 3.5).toFixed(1),
          'text-anchor': 'end',
          'font-size': '9.5',
          fill: '#6b7280',
        });
        tt.textContent = tickVal.toLocaleString('ko-KR');
        svg.appendChild(tt);
      }

      const n = Math.max(1, labels.length);
      const slotW = plotW / n;
      const barW = Math.min(34, Math.max(14, slotW * 0.56));

      for (let i = 0; i < labels.length; i += 1) {
        const bx = padL + i * slotW + (slotW - barW) / 2;
        let curY = padT + plotH;
        for (const s of series) {
          const val = Math.max(0, Number(s.values?.[i] || 0));
          const segH = (val / maxTotal) * plotH;
          curY -= segH;
          if (segH > 0.5) {
            svg.appendChild(
              svgEl('rect', { x: bx.toFixed(1), y: curY.toFixed(1), width: barW.toFixed(1), height: segH.toFixed(1), fill: s.color || '#132f54' }),
            );
            if (segH >= 15 && val > 0) {
              const vt = svgEl('text', {
                x: (bx + barW / 2).toFixed(1),
                y: (curY + segH / 2 + 3.5).toFixed(1),
                'text-anchor': 'middle',
                'font-size': '9',
                'font-weight': '700',
                fill: s.textColor || '#ffffff',
              });
              vt.textContent = val.toFixed(1);
              svg.appendChild(vt);
            }
          }
        }
        const tot = totals[i] || 0;
        const totTxt = svgEl('text', {
          x: (bx + barW / 2).toFixed(1),
          y: Math.max(padT - 2, curY - 4).toFixed(1),
          'text-anchor': 'middle',
          'font-size': '10',
          'font-weight': '700',
          fill: '#111827',
        });
        totTxt.textContent = tot.toFixed(1);
        svg.appendChild(totTxt);

        const lblTxt = svgEl('text', {
          x: (bx + barW / 2).toFixed(1),
          y: h - 14,
          'text-anchor': 'middle',
          'font-size': '10',
          'font-weight': '600',
          fill: '#374151',
        });
        lblTxt.textContent = String(labels[i] || '');
        svg.appendChild(lblTxt);
      }
      return svg;
    }

    function renderIbcsVarianceSvgDom(spec) {
      const items = Array.isArray(spec?.items) ? spec.items : [];
      const w = 520;
      const h = 232;
      const padL = 44;
      const padR = 16;
      const padT = 34;
      const padB = 42;
      const plotW = w - padL - padR;
      const plotH = h - padT - padB;
      const svg = svgEl('svg', { viewBox: `0 0 ${w} ${h}`, width: '100%', role: 'img', 'aria-label': spec?.title || 'IBCS 성장 브릿지' });
      svg.appendChild(svgEl('rect', { x: 0, y: 0, width: w, height: h, rx: 6, fill: '#ffffff' }));
      if (!items.length) {
        const emp = svgEl('text', { x: w / 2, y: h / 2, 'text-anchor': 'middle', 'font-size': '12', fill: '#64748b' });
        emp.textContent = '성장 분해 데이터 대기';
        svg.appendChild(emp);
        return svg;
      }

      let running = 0;
      const bars = [];
      let maxVal = 1;
      let minVal = 0;
      for (const it of items) {
        const val = Number(it.value || 0);
        if (it.kind === 'total') {
          bars.push({ label: it.label || '', val, start: 0, end: val, kind: 'total' });
          running = val;
          maxVal = Math.max(maxVal, val, 0);
          minVal = Math.min(minVal, val, 0);
        } else {
          const nextRun = running + val;
          bars.push({ label: it.label || '', val, start: running, end: nextRun, kind: val >= 0 ? 'pos' : 'neg' });
          running = nextRun;
          maxVal = Math.max(maxVal, running, bars[bars.length - 1].start);
          minVal = Math.min(minVal, running, bars[bars.length - 1].start);
        }
      }
      const span = Math.max(1, (maxVal - minVal) * 1.18);
      const topVal = maxVal + (maxVal - minVal) * 0.12;
      const yOf = (v) => padT + ((topVal - v) / span) * plotH;

      const legs = [
        [12, '#132f54', '기준/합계'],
        [92, '#15803d', '성장 (+)'],
        [164, '#b91c1c', '감소 (-)'],
      ];
      for (const [lx, lc, ltText] of legs) {
        svg.appendChild(svgEl('rect', { x: lx, y: 9, width: 10, height: 10, rx: 2, fill: lc }));
        const lt = svgEl('text', { x: lx + 14, y: 18, 'font-size': '10', 'font-weight': '600', fill: '#1f2937' });
        lt.textContent = ltText;
        svg.appendChild(lt);
      }

      for (let g = 0; g <= 3; g += 1) {
        const y = padT + (plotH * g) / 3;
        const tickVal = Math.round(topVal - (span * g) / 3);
        svg.appendChild(svgEl('line', { x1: padL, y1: y.toFixed(1), x2: w - padR, y2: y.toFixed(1), stroke: '#e5e7eb', 'stroke-width': '1' }));
        const tt = svgEl('text', { x: padL - 6, y: (y + 3.5).toFixed(1), 'text-anchor': 'end', 'font-size': '9.5', fill: '#6b7280' });
        tt.textContent = tickVal.toLocaleString('ko-KR');
        svg.appendChild(tt);
      }

      const zeroY = yOf(0);
      svg.appendChild(svgEl('line', { x1: padL, y1: zeroY.toFixed(1), x2: w - padR, y2: zeroY.toFixed(1), stroke: '#64748b', 'stroke-width': '1' }));

      const slotW = plotW / Math.max(1, bars.length);
      const barW = Math.min(44, Math.max(18, slotW * 0.56));
      for (let i = 0; i < bars.length; i += 1) {
        const b = bars[i];
        const bx = padL + i * slotW + (slotW - barW) / 2;
        const y1 = yOf(Math.max(b.start, b.end));
        const y2 = yOf(Math.min(b.start, b.end));
        const bh = Math.max(2, y2 - y1);
        const fill = b.kind === 'total' ? '#132f54' : b.kind === 'pos' ? '#15803d' : '#b91c1c';
        svg.appendChild(svgEl('rect', { x: bx.toFixed(1), y: y1.toFixed(1), width: barW.toFixed(1), height: bh.toFixed(1), rx: 2, fill }));
        if (i < bars.length - 1) {
          const nextBx = padL + (i + 1) * slotW + (slotW - barW) / 2;
          const connY = yOf(b.end);
          svg.appendChild(svgEl('line', { x1: (bx + barW).toFixed(1), y1: connY.toFixed(1), x2: nextBx.toFixed(1), y2: connY.toFixed(1), stroke: '#94a3b8', 'stroke-dasharray': '3 2', 'stroke-width': '1' }));
        }
        const valTxt = b.kind === 'total' ? b.val.toFixed(1) : `${b.val >= 0 ? '+' : ''}${b.val.toFixed(1)}`;
        const lblY = b.kind === 'neg' ? Math.min(padT + plotH + 10, y2 + 11) : Math.max(padT - 2, y1 - 4);
        const vt = svgEl('text', { x: (bx + barW / 2).toFixed(1), y: lblY.toFixed(1), 'text-anchor': 'middle', 'font-size': '10', 'font-weight': '700', fill: b.kind === 'neg' ? '#b91c1c' : b.kind === 'pos' ? '#15803d' : '#111827' });
        vt.textContent = valTxt;
        svg.appendChild(vt);
        const xl = svgEl('text', { x: (bx + barW / 2).toFixed(1), y: h - 10, 'text-anchor': 'middle', 'font-size': '9.5', 'font-weight': '600', fill: '#374151' });
        xl.textContent = String(b.label || '');
        svg.appendChild(xl);
      }
      return svg;
    }

    function renderRollingForecastSvgDom(spec) {
      const rows = Array.isArray(spec?.rows) ? spec.rows : [];
      const w = 520;
      const h = 240;
      const padL = 44;
      const padR = 16;
      const padT = 36;
      const padB = 46;
      const plotW = w - padL - padR;
      const plotH = h - padT - padB;
      const svg = svgEl('svg', { viewBox: `0 0 ${w} ${h}`, width: '100%', role: 'img', 'aria-label': spec?.title || 'IBCS 3개월 예측 vs BP' });
      const pat = svgEl('pattern', { id: 'sql-dom-ibcs-hatch', width: 6, height: 6, patternTransform: 'rotate(45 0 0)', patternUnits: 'userSpaceOnUse' }, [
        svgEl('rect', { width: 6, height: 6, fill: '#eff6ff' }),
        svgEl('line', { x1: 0, y1: 0, x2: 0, y2: 6, stroke: '#1d4ed8', 'stroke-width': '2.2' }),
      ]);
      svg.appendChild(svgEl('defs', null, [pat]));
      svg.appendChild(svgEl('rect', { x: 0, y: 0, width: w, height: h, rx: 6, fill: '#ffffff' }));
      if (!rows.length) {
        const emp = svgEl('text', { x: w / 2, y: h / 2, 'text-anchor': 'middle', 'font-size': '12', fill: '#64748b' });
        emp.textContent = '예측 데이터 대기';
        svg.appendChild(emp);
        return svg;
      }

      const maxV = Math.max(1, ...rows.map((r) => Math.max(Number(r.bull_rev_eok || 0), Number(r.bp_rev_eok || 0), Number(r.base_rev_eok || 0)))) * 1.16;
      const yOf = (v) => padT + plotH - (Math.max(0, v) / maxV) * plotH;

      svg.appendChild(svgEl('rect', { x: 12, y: 9, width: 10, height: 10, rx: 2, fill: '#132f54' }));
      const l1 = svgEl('text', { x: 26, y: 18, 'font-size': '10', 'font-weight': '600', fill: '#1f2937' });
      l1.textContent = '실적 (AC)';
      svg.appendChild(l1);
      svg.appendChild(svgEl('rect', { x: 94, y: 9, width: 10, height: 10, rx: 2, fill: 'url(#sql-dom-ibcs-hatch)', stroke: '#1d4ed8' }));
      const l2 = svgEl('text', { x: 108, y: 18, 'font-size': '10', 'font-weight': '600', fill: '#1f2937' });
      l2.textContent = '예측 (FC · Bull/Bear)';
      svg.appendChild(l2);
      svg.appendChild(svgEl('rect', { x: 228, y: 11, width: 10, height: 6, fill: '#ffffff', stroke: '#0f172a', 'stroke-width': '1.5' }));
      const l3 = svgEl('text', { x: 242, y: 18, 'font-size': '10', 'font-weight': '600', fill: '#1f2937' });
      l3.textContent = '계획 (BP)';
      svg.appendChild(l3);

      for (let g = 0; g <= 3; g += 1) {
        const y = padT + (plotH * g) / 3;
        const tickVal = Math.round(maxV * (1 - g / 3));
        svg.appendChild(svgEl('line', { x1: padL, y1: y.toFixed(1), x2: w - padR, y2: y.toFixed(1), stroke: '#e5e7eb', 'stroke-width': '1' }));
        const tt = svgEl('text', { x: padL - 6, y: (y + 3.5).toFixed(1), 'text-anchor': 'end', 'font-size': '9.5', fill: '#6b7280' });
        tt.textContent = tickVal.toLocaleString('ko-KR');
        svg.appendChild(tt);
      }

      const slotW = plotW / Math.max(1, rows.length);
      const barW = Math.min(34, Math.max(16, slotW * 0.52));
      for (let i = 0; i < rows.length; i += 1) {
        const r = rows[i];
        const bx = padL + i * slotW + (slotW - barW) / 2;
        const baseV = Number(r.base_rev_eok || 0);
        const bpV = Number(r.bp_rev_eok || 0);
        const bullV = Number(r.bull_rev_eok || baseV);
        const bearV = Number(r.bear_rev_eok || baseV);
        const isFc = String(r.row_type || '') === 'Forecast';
        const baseY = yOf(baseV);
        const baseH = Math.max(1, padT + plotH - baseY);
        if (isFc) {
          svg.appendChild(svgEl('rect', { x: bx.toFixed(1), y: baseY.toFixed(1), width: barW.toFixed(1), height: baseH.toFixed(1), fill: 'url(#sql-dom-ibcs-hatch)', stroke: '#1d4ed8', 'stroke-width': '1.2' }));
          const cx = bx + barW / 2;
          const yBull = yOf(bullV);
          const yBear = yOf(bearV);
          svg.appendChild(svgEl('line', { x1: cx.toFixed(1), y1: yBull.toFixed(1), x2: cx.toFixed(1), y2: yBear.toFixed(1), stroke: '#1e3a8a', 'stroke-width': '1.5' }));
          svg.appendChild(svgEl('line', { x1: (cx - 5).toFixed(1), y1: yBull.toFixed(1), x2: (cx + 5).toFixed(1), y2: yBull.toFixed(1), stroke: '#1e3a8a', 'stroke-width': '1.5' }));
          svg.appendChild(svgEl('line', { x1: (cx - 5).toFixed(1), y1: yBear.toFixed(1), x2: (cx + 5).toFixed(1), y2: yBear.toFixed(1), stroke: '#1e3a8a', 'stroke-width': '1.5' }));
        } else {
          svg.appendChild(svgEl('rect', { x: bx.toFixed(1), y: baseY.toFixed(1), width: barW.toFixed(1), height: baseH.toFixed(1), fill: '#132f54' }));
        }
        if (bpV > 0) {
          const bpY = yOf(bpV);
          svg.appendChild(svgEl('rect', { x: (bx - 3).toFixed(1), y: (bpY - 2.5).toFixed(1), width: (barW + 6).toFixed(1), height: 5, fill: '#ffffff', stroke: '#0f172a', 'stroke-width': '1.5' }));
        }
        const topTxtY = Math.max(padT - 2, (isFc ? yOf(bullV) : baseY) - 4);
        const tv = svgEl('text', { x: (bx + barW / 2).toFixed(1), y: topTxtY.toFixed(1), 'text-anchor': 'middle', 'font-size': '10', 'font-weight': '700', fill: '#111827' });
        tv.textContent = baseV.toFixed(1);
        svg.appendChild(tv);
        const pl = svgEl('text', { x: (bx + barW / 2).toFixed(1), y: h - 22, 'text-anchor': 'middle', 'font-size': '9.5', 'font-weight': '600', fill: '#374151' });
        pl.textContent = `${String(r.period || '').slice(2)}${isFc ? '(E)' : ''}`;
        svg.appendChild(pl);
        if (bpV > 0) {
          const diff = Number(r.var_vs_bp_eok ?? (baseV - bpV));
          const dv = svgEl('text', { x: (bx + barW / 2).toFixed(1), y: h - 8, 'text-anchor': 'middle', 'font-size': '9', 'font-weight': '700', fill: diff >= 0 ? '#15803d' : '#b91c1c' });
          dv.textContent = `${diff >= 0 ? '+' : ''}${diff.toFixed(1)}`;
          svg.appendChild(dv);
        }
      }
      return svg;
    }

    async function recordPipelineRunAudit(pipe, runOut, reviewDocPublicId) {
      if (!pipe && !reviewDocPublicId) return null;
      try {
        const dqs = runOut?.dqResults || [];
        const nodes = runOut?.nodeResults || [];
        const errNodes = nodes.filter((n) => n.status === 'fail').length;
        const dqFailed = dqs.filter((d) => !d.passed).length;
        const dqWarned = dqs.filter((d) => d.severity === 'warn').length;
        const dqPassed = dqs.filter((d) => d.passed && d.severity !== 'warn').length;
        const status = errNodes > 0 || dqFailed > 0 ? 'fail' : dqWarned > 0 ? 'warn' : 'ok';
        const hadUnmasked = Array.from(localEngine.tables.values()).some((t) => Boolean(t.hasUnmaskedPhi));
        const sourcesJson = Array.from(localEngine.tables.values())
          .slice(0, 30)
          .map((t) => ({
            table: t.name,
            rows: Number(t.rowCount || 0),
            phi_unmasked: Boolean(t.hasUnmaskedPhi),
          }));
        const summaryJson = runOut && pipe
          ? Engine.buildExecutiveSnapshotSummary(buildReportModelFromPipelineRun(pipe, runOut))
          : {};
        const vis =
          state.editorVisibility === 'company'
            ? 'company'
            : state.editorVisibility === 'team' && state.user && state.user.team_id
              ? 'team'
              : 'private';
        const payload = {
          pipeline_public_id: pipe?.public_id || null,
          pipeline_key: String(pipe?.key || '').slice(0, 120),
          pipeline_title: String(pipe?.title || 'Maestro 대표 보고 파이프라인').slice(0, 200),
          report_month: String(
            pipe?.reportKind === 'daily_flash'
              ? (state.paramValues?.report_date || state.paramValues?.report_month || '')
              : (state.paramValues?.report_month || ''),
          ).slice(0, 20),
          status,
          node_count: Math.min(nodes.length || (pipe?.dag?.nodes || []).length || 0, 200),
          dq_passed: dqPassed,
          dq_warned: dqWarned,
          dq_failed: dqFailed,
          had_unmasked_phi: hadUnmasked,
          sources_json: sourcesJson,
          summary_json: summaryJson,
          review_doc_public_id: reviewDocPublicId || null,
          visibility: vis,
        };
        if (vis === 'team' && state.user && state.user.team_id) {
          payload.team_id = state.user.team_id;
        }
        const data = await apiFetch('/sql/api/pipeline-runs', {
          method: 'POST',
          body: JSON.stringify(payload),
        });
        if (data.run) {
          state.pipelineRuns.unshift(data.run);
          if (state.pipelineRuns.length > 50) state.pipelineRuns.length = 50;
          return data.run;
        }
      } catch (_) {
        // Non-blocking audit log
      }
      return null;
    }

    async function submitExecutiveReportToReview(model) {
      if (!checkUnmaskedExportWarning({ hardBlock: true })) return null;
      try {
        setStatus('대표 보고서를 문서 리뷰(/review/)로 상신하는 중…', false);
        const html = renderReportHtmlForModel(model);
        const fd = new FormData();
        const periodTag = model.reportDate || model.reportMonth || 'latest';
        const safeMonth = String(periodTag).replace(/[^0-9A-Za-z_-]/g, '_');
        const filePrefix = model.reportKind === 'daily_flash'
          ? 'dental_daily_flash'
          : (model.reportDomain === 'dental' ? 'dental_monthly_report' : 'maestro_ceo_report');
        fd.append('file', new Blob([html], { type: 'text/html;charset=utf-8' }), `${filePrefix}_${safeMonth}.html`);
        fd.append('title', `${model.title} (${periodTag})`);
        fd.append('description', `MOA SQL 오케스트레이션 자동 생성 보고서 · 파이프라인: ${model.pipelineTitle}`);
        const vis = state.editorVisibility === 'company'
          ? 'company'
          : (state.editorVisibility === 'team' && state.user && state.user.team_id ? 'team' : 'private');
        fd.append('visibility', vis);
        if (vis === 'team' && state.user && state.user.team_id) {
          fd.append('team_id', String(state.user.team_id));
        }

        const res = await fetch('/review/api/docs', {
          method: 'POST',
          credentials: 'same-origin',
          headers: { 'X-CSRF-Token': csrf },
          body: fd,
        });
        const data = await res.json().catch(() => ({}));
        if (!res.ok) {
          throw new Error(data.error || `상신 실패 (HTTP ${res.status})`);
        }
        const doc = data.doc || {};
        state.lastSubmittedReview = { public_id: doc.public_id, title: doc.title };
        if (doc.public_id) {
          await recordPipelineRunAudit(state.activePipeline, state.pipelineRunOutput, doc.public_id);
        }
        setStatus(`문서 리뷰 상신 완료! /review/${doc.public_id} 에서 대표님 검토 및 Excalidraw 피드백을 받을 수 있습니다.`, false);
        render();
        return doc;
      } catch (err) {
        setStatus(`문서 리뷰 상신 실패: ${err.message}`, true);
        return null;
      }
    }

    function openExecutiveReportPreviewDialog(model) {
      const baseModel = JSON.parse(JSON.stringify(model));
      const whatIfState = { mktDeltaPctPts: 0, rampBoostPct: 0, arCollectionPct: 0 };
      let editingAsks = false;
      const getActiveModel = () => Engine.simulateExecutiveWhatIf(baseModel, whatIfState);

      const dlg = el('dialog', { className: 'sql-dialog sql-dialog--wide', 'aria-label': '대표 보고서 미리보기' });
      const close = () => {
        if (dlg.open) dlg.close();
        dlg.remove();
      };

      const body = el('div', { className: 'sql-dialog__body' });

      if (Array.isArray(model.failedNodes) && model.failedNodes.length > 0) {
        const firstFail = model.failedNodes[0];
        body.appendChild(
          el('div', { className: 'sql-status-toast is-error' }, [
            el('strong', { text: `주의: 파이프라인 실행이 '${firstFail.label || firstFail.id}' 단계에서 중단되었습니다. ` }),
            el('span', { text: firstFail.error || 'DQ 검증 실패' }),
          ]),
        );
      }

      const slide1Wrap = el('div', { className: 'sql-report-slide-pane' });
      const slide2Wrap = el('div', { className: 'sql-report-slide-pane' });
      const slide3Wrap = el('div', { className: 'sql-report-slide-pane' });
      const slide4Wrap = el('div', { className: 'sql-report-slide-pane' });

      const tab1Btn = el('button', { className: 'sql-report-slide-tab', type: 'button', text: 'Slide 1 · 경영실적' });
      const tab2Btn = el('button', { className: 'sql-report-slide-tab', type: 'button', text: 'Slide 2 · MSO·DQ' });
      const tab3Btn = el('button', { className: 'sql-report-slide-tab', type: 'button', text: 'Slide 3 · 성장분해·경보' });
      const tab4Btn = el('button', { className: 'sql-report-slide-tab', type: 'button', text: 'Slide 4 · 현금·예측·결정' });
      const tabAllBtn = el('button', { className: 'sql-report-slide-tab', type: 'button', text: '전체 보기 (1~4)' });
      const prevBtn = el('button', { className: 'btn btn--quiet sql-btn-sm', type: 'button', text: '← 이전 슬라이드' });
      const nextBtn = el('button', { className: 'btn btn--quiet sql-btn-sm', type: 'button', text: '다음 슬라이드 →' });

      const slideOrder = ['1', '2', '3', '4'];
      const panes = { '1': slide1Wrap, '2': slide2Wrap, '3': slide3Wrap, '4': slide4Wrap };
      const tabBtns = { '1': tab1Btn, '2': tab2Btn, '3': tab3Btn, '4': tab4Btn, all: tabAllBtn };

      let activeSlide = '1';
      function setActiveSlide(mode) {
        activeSlide = slideOrder.includes(mode) || mode === 'all' ? mode : '1';
        for (const k of slideOrder) {
          panes[k].classList.toggle('is-hidden', activeSlide !== 'all' && activeSlide !== k);
        }
        for (const [k, btn] of Object.entries(tabBtns)) {
          const isAct = activeSlide === k;
          btn.classList.toggle('is-active', isAct);
          btn.setAttribute('aria-pressed', isAct ? 'true' : 'false');
        }
        prevBtn.disabled = activeSlide === '1';
        nextBtn.disabled = activeSlide === '4';
        body.scrollTop = 0;
      }

      tab1Btn.addEventListener('click', () => setActiveSlide('1'));
      tab2Btn.addEventListener('click', () => setActiveSlide('2'));
      tab3Btn.addEventListener('click', () => setActiveSlide('3'));
      tab4Btn.addEventListener('click', () => setActiveSlide('4'));
      tabAllBtn.addEventListener('click', () => setActiveSlide('all'));
      prevBtn.addEventListener('click', () => {
        const idx = slideOrder.indexOf(activeSlide);
        setActiveSlide(idx > 0 ? slideOrder[idx - 1] : '1');
      });
      nextBtn.addEventListener('click', () => {
        const idx = slideOrder.indexOf(activeSlide);
        setActiveSlide(idx >= 0 && idx < slideOrder.length - 1 ? slideOrder[idx + 1] : '4');
      });

      body.appendChild(el('div', { className: 'sql-report-slide-tabs' }, [tab1Btn, tab2Btn, tab3Btn, tab4Btn, tabAllBtn]));

      // Slide 1 Header & Lineage / Snapshot Diff Bar & KPI cards
      const dqPassCount = (model.dqResults || []).filter((d) => d.passed).length;
      const dqTotalCount = (model.dqResults || []).length;
      slide1Wrap.appendChild(
        el('div', { className: 'sql-report-slide-head' }, [
          el('h4', { className: 'sql-prep-section__title', text: `Slide 1 · ${model.title} (${model.reportMonth} · 단위: ${model.unitLabel})` }),
          el('div', { className: 'sql-toolbar__group' }, [
            el('span', { className: 'sql-pill sql-pill--ok', text: `DQ ${dqPassCount}/${dqTotalCount} · 로컬 테이블 ${localEngine.tables.size}종` }),
            el('span', { className: 'sql-pill sql-pill--info', text: `생성 ${model.generatedAt}` }),
          ]),
        ]),
      );

      const diffBarHost = el('div', { className: 'sql-diff-bar' });
      const SNAPSHOT_KEY = 'moa_sql_exec_snapshot_v1';
      const renderDiffBar = () => {
        clearNode(diffBarHost);
        let prevSnap = null;
        try {
          const raw = localStorage.getItem(SNAPSHOT_KEY);
          if (raw) prevSnap = JSON.parse(raw);
        } catch (_) {}
        const curSnap = Engine.buildExecutiveSnapshotSummary(getActiveModel());
        const diff = Engine.diffExecutiveSnapshots(prevSnap, curSnap);
        const leftGroup = el('div', { className: 'sql-toolbar__group' });
        if (diff.hasPrev) {
          leftGroup.appendChild(el('strong', { text: `이전 스냅샷(${diff.prevReportMonth || '직전'}) 대비:` }));
          leftGroup.appendChild(
            el('span', {
              className: `sql-pill ${diff.revDeltaEok >= 0 ? 'sql-pill--ok' : 'sql-pill--warn'}`,
              text: `매출 ${diff.revDeltaEok >= 0 ? '+' : ''}${diff.revDeltaEok}${model.unitLabel}`,
            }),
          );
          leftGroup.appendChild(
            el('span', {
              className: `sql-pill ${diff.cashDeltaEok >= 0 ? 'sql-pill--ok' : 'sql-pill--warn'}`,
              text: `총현금 ${diff.cashDeltaEok >= 0 ? '+' : ''}${diff.cashDeltaEok}${model.unitLabel}`,
            }),
          );
          if (diff.newCritical.length > 0) {
            leftGroup.appendChild(el('span', { className: 'sql-pill sql-pill--danger', text: `신규 CRITICAL: ${diff.newCritical.join(', ')}` }));
          }
          if (diff.resolvedCritical.length > 0) {
            leftGroup.appendChild(el('span', { className: 'sql-pill sql-pill--ok', text: `해소: ${diff.resolvedCritical.join(', ')}` }));
          }
        } else {
          leftGroup.appendChild(el('span', { className: 'sql-prep-sample', text: '전월/직전 스냅샷 비교를 위해 현재 보고 수치를 브라우저 스냅샷으로 저장할 수 있습니다.' }));
        }
        diffBarHost.appendChild(leftGroup);
        diffBarHost.appendChild(
          el('button', {
            type: 'button',
            className: 'btn btn--quiet sql-btn-sm',
            text: '📌 현재 스냅샷 저장',
            onClick: () => {
              try {
                localStorage.setItem(SNAPSHOT_KEY, JSON.stringify(Engine.buildExecutiveSnapshotSummary(getActiveModel())));
                setStatus('현재 보고서 스냅샷을 저장했습니다 (다음 실행 시 변동 비교 표시).', false);
                renderDiffBar();
              } catch (err) {
                setStatus(`스냅샷 저장 실패: ${err.message}`, true);
              }
            },
          }),
        );
      };
      renderDiffBar();
      slide1Wrap.appendChild(diffBarHost);

      const kpiGrid = el('div', { className: 'sql-report-kpi-grid' });
      for (const k of model.kpis || []) {
        kpiGrid.appendChild(
          el('div', { className: `sql-report-kpi tone-${k.tone || 'up'}` }, [
            el('div', { className: 'sql-report-kpi__lbl', text: k.label }),
            el('div', { className: 'sql-report-kpi__val', text: k.value }),
            el('div', { className: 'sql-report-kpi__sub', text: k.delta }),
          ]),
        );
      }
      slide1Wrap.appendChild(kpiGrid);

      // Summary table
      const sumTbl = el('table', { className: 'sql-grid' });
      sumTbl.appendChild(
        el('thead', null, [
          el('tr', null, [
            el('th', { text: '항목' }),
            el('th', { text: '당월' }),
            el('th', { text: '전년동월' }),
            el('th', { text: 'YoY%' }),
            el('th', { text: '당년 YTD' }),
            el('th', { text: '전년 YTD' }),
            el('th', { text: 'YTD YoY%' }),
            el('th', { text: '연환산' }),
            el('th', { text: 'BP 목표' }),
            el('th', { text: '달성률%' }),
          ]),
        ]),
      );
      const sumTb = el('tbody');
      for (const r of model.summaryRows || []) {
        const d = r.decimals ?? 1;
        sumTb.appendChild(
          el('tr', { className: r.highlight ? 'sql-report-row-hi' : '' }, [
            el('td', { text: r.metric || '' }),
            el('td', { text: Number(r.cur_month || 0).toFixed(d) }),
            el('td', { text: Number(r.prev_year_month || 0).toFixed(d) }),
            el('td', { text: `${Number(r.yoy_pct || 0).toFixed(1)}%` }),
            el('td', { text: Number(r.ytd_cur || 0).toFixed(d) }),
            el('td', { text: Number(r.ytd_prev || 0).toFixed(d) }),
            el('td', { text: `${Number(r.ytd_yoy_pct || 0).toFixed(1)}%` }),
            el('td', { text: Number(r.annual_proj || 0).toFixed(d) }),
            el('td', { text: Number(r.bp_target || 0).toFixed(d) }),
            el('td', { text: `${Number(r.bp_attain_pct || 0).toFixed(1)}%` }),
          ]),
        );
      }
      sumTbl.appendChild(sumTb);
      slide1Wrap.appendChild(el('div', { className: 'sql-prep-preview-wrap' }, [sumTbl]));

      // Two SVG charts (pure DOM createElementNS)
      const chartGrid = el('div', { className: 'sql-report-charts' }, [
        el('div', { className: 'sql-report-chart-box' }, [
          el('h5', { className: 'sql-report-chart-box__title', text: model.brandChart?.title || 'By Brand' }),
          renderStackedBarSvgDom(model.brandChart),
        ]),
        el('div', { className: 'sql-report-chart-box' }, [
          el('h5', { className: 'sql-report-chart-box__title', text: model.regionChart?.title || 'Seoul vs. Non-Seoul' }),
          renderStackedBarSvgDom(model.regionChart),
        ]),
      ]);
      slide1Wrap.appendChild(chartGrid);

      // Commentaries
      const commGrid = el('div', { className: 'sql-report-charts' });
      for (const c of model.commentaries || []) {
        const ul = el('ul', { className: 'sql-report-comm-list' });
        for (const b of c.bullets || []) ul.appendChild(el('li', { text: b }));
        commGrid.appendChild(
          el('div', { className: 'sql-card' }, [
            el('h5', { className: 'sql-card__title', text: c.heading }),
            ul,
          ]),
        );
      }
      slide1Wrap.appendChild(commGrid);

      // Slide 2: MSO Separation / Dental Staff & DQ
      slide2Wrap.appendChild(
        el('div', { className: 'sql-report-slide-head' }, [
          el('h4', {
            className: 'sql-prep-section__title',
            text: model.labels?.slide2Heading || 'Slide 2 · 병원 별도 / MSO 별도 손익 및 DQ 검증',
          }),
        ]),
      );
      if ((model.msoPlRows || []).length > 0) {
        const msoTbl = el('table', { className: 'sql-grid' });
        const s2Headers = model.reportDomain === 'dental'
          ? ['상담실장', '담당원장', '수납매출', '상담동의액', '환불액', '순성과', '동의율', '환불률']
          : ['구분', '브랜드/법인', '병원매출', 'MSO 영업매출', 'MSO 영업비용', 'MSO 영업이익', '영업이익률', '수수료율'];
        msoTbl.appendChild(
          el('thead', null, [
            el('tr', null, s2Headers.map((h) => el('th', { text: h }))),
          ]),
        );
        const mtb = el('tbody');
        for (const r of model.msoPlRows) {
          mtb.appendChild(
            el('tr', { className: r.highlight ? 'sql-report-row-hi' : '' }, [
              el('td', { text: r.entity_scope || '' }),
              el('td', { text: r.brand || '' }),
              el('td', { text: Number(r.hospital_revenue || 0).toFixed(1) }),
              el('td', { text: Number(r.mso_revenue || 0).toFixed(1) }),
              el('td', { text: Number(r.mso_cost || 0).toFixed(1) }),
              el('td', { text: Number(r.mso_op || 0).toFixed(1) }),
              el('td', { text: `${Number(r.mso_op_margin_pct || 0).toFixed(1)}%` }),
              el('td', { text: `${Number(r.fee_rate_pct || 0).toFixed(1)}%` }),
            ]),
          );
        }
        msoTbl.appendChild(mtb);
        slide2Wrap.appendChild(el('div', { className: 'sql-prep-preview-wrap' }, [msoTbl]));
      }

      if ((model.dqResults || []).length > 0) {
        slide2Wrap.appendChild(
          el('h5', { className: 'sql-card__title', text: '오케스트레이션 데이터 품질(DQ) · Sanity Check 결과' }),
        );
        const dqTbl = el('table', { className: 'sql-grid' });
        dqTbl.appendChild(
          el('thead', null, [
            el('tr', null, [
              el('th', { text: '파이프라인 노드' }),
              el('th', { text: '검증 규칙' }),
              el('th', { text: '판정' }),
              el('th', { text: '검증 상세' }),
            ]),
          ]),
        );
        const dtb = el('tbody');
        for (const d of model.dqResults) {
          const badge = !d.passed ? 'FAIL' : d.severity === 'warn' ? 'WARN' : 'PASS';
          const pillCls = !d.passed ? 'sql-pill--danger' : d.severity === 'warn' ? 'sql-pill--warn' : 'sql-pill--ok';
          dtb.appendChild(
            el('tr', null, [
              el('td', { text: d.nodeLabel || '' }),
              el('td', { text: d.rule || '' }),
              el('td', null, [el('span', { className: `sql-pill ${pillCls}`, text: badge })]),
              el('td', { text: d.detail || '' }),
            ]),
          );
        }
        dqTbl.appendChild(dtb);
        slide2Wrap.appendChild(el('div', { className: 'sql-prep-preview-wrap' }, [dqTbl]));
      }

      // Slide 3: Same-Store vs New-Store Growth Bridge + Funnel + Branch Anomaly Alerts
      slide3Wrap.appendChild(
        el('div', { className: 'sql-report-slide-head' }, [
          el('h4', { className: 'sql-prep-section__title', text: 'Slide 3 · 성장 원인 분해 · 퍼널 효율 & 이상 지점 경보' }),
        ]),
      );
      const slide3TopGrid = el('div', { className: 'sql-report-charts' }, [
        el('div', { className: 'sql-report-chart-box' }, [
          el('h5', { className: 'sql-report-chart-box__title', text: model.growthBridgeChart?.title || 'IBCS 성장 Bridge' }),
          renderIbcsVarianceSvgDom(model.growthBridgeChart),
        ]),
      ]);
      if ((model.growthBridgeRows || []).length > 0) {
        const gbTbl = el('table', { className: 'sql-grid' });
        gbTbl.appendChild(
          el('thead', null, [
            el('tr', null, [
              el('th', { text: '브랜드' }),
              el('th', { text: '전년' }),
              el('th', { text: '기존점' }),
              el('th', { text: '신규점' }),
              el('th', { text: '당월' }),
              el('th', { text: 'YoY%' }),
              el('th', { text: 'DB수' }),
              el('th', { text: 'CPL(원)' }),
              el('th', { text: '객단가(만)' }),
              el('th', { text: '마케팅%' }),
            ]),
          ]),
        );
        const gtb = el('tbody');
        for (const r of model.growthBridgeRows) {
          const ss = Number(r.same_store_delta_eok || 0);
          const ns = Number(r.new_store_rev_eok || 0);
          gtb.appendChild(
            el('tr', { className: r.highlight ? 'sql-report-row-hi' : '' }, [
              el('td', { text: r.brand || '' }),
              el('td', { text: Number(r.prev_rev_eok || 0).toFixed(1) }),
              el('td', { text: `${ss >= 0 ? '+' : ''}${ss.toFixed(1)}` }),
              el('td', { text: `${ns >= 0 ? '+' : ''}${ns.toFixed(1)}` }),
              el('td', { text: Number(r.cur_rev_eok || 0).toFixed(1) }),
              el('td', { text: `${Number(r.yoy_pct || 0).toFixed(1)}%` }),
              el('td', { text: Number(r.db_count || 0).toLocaleString('ko-KR') }),
              el('td', { text: Math.round(Number(r.db_cpl_krw || 0)).toLocaleString('ko-KR') }),
              el('td', { text: Number(r.arpu_manwon || 0).toFixed(1) }),
              el('td', { text: `${Number(r.mkt_ratio_pct || 0).toFixed(1)}%` }),
            ]),
          );
        }
        gbTbl.appendChild(gtb);
        slide3TopGrid.appendChild(el('div', { className: 'sql-prep-preview-wrap' }, [gbTbl]));
      }
      slide3Wrap.appendChild(slide3TopGrid);

      const branchDrillHost = el('div');
      const runBranchDrilldown = async (r) => {
        clearNode(branchDrillHost);
        if (!localEngine.tables.has('stg_maestro_kpi_clean')) {
          branchDrillHost.appendChild(
            el('div', { className: 'sql-drilldown-box' }, [
              el('strong', { text: `${r.brand} · ${r.branch} 드릴다운 불가: stg_maestro_kpi_clean 테이블이 필요합니다.` }),
            ]),
          );
          return;
        }
        const escSql = (s) => String(s || '').replace(/'/g, "''");
        const q = `SELECT report_month, ROUND(SUM(total_revenue) / 100.0, 1) AS rev_eok, ROUND(SUM(marketing_total) / NULLIF(SUM(total_revenue), 0) * 100, 1) AS mkt_pct, ROUND(SUM(total_customers), 0) AS cust_cnt, ROUND(SUM(db_count), 0) AS db_cnt FROM stg_maestro_kpi_clean WHERE brand = '${escSql(r.brand)}' AND branch = '${escSql(r.branch)}' GROUP BY 1 ORDER BY 1 DESC LIMIT 6`;
        try {
          const res = await localEngine.runQuery(q, { transpileBigQuery: false });
          const tbl = el('table', { className: 'sql-grid' });
          tbl.appendChild(
            el('thead', null, [
              el('tr', null, [
                el('th', { text: '기준월' }),
                el('th', { text: '매출(억)' }),
                el('th', { text: '마케팅비율(%)' }),
                el('th', { text: '내원고객(명)' }),
                el('th', { text: 'DB수(건)' }),
              ]),
            ]),
          );
          const tb = el('tbody');
          for (const row of res.rows || []) {
            tb.appendChild(
              el('tr', null, [
                el('td', { text: row.report_month || '' }),
                el('td', { text: Number(row.rev_eok || 0).toFixed(1) }),
                el('td', { text: `${Number(row.mkt_pct || 0).toFixed(1)}%` }),
                el('td', { text: Number(row.cust_cnt || 0).toLocaleString('ko-KR') }),
                el('td', { text: Number(row.db_cnt || 0).toLocaleString('ko-KR') }),
              ]),
            );
          }
          tbl.appendChild(tb);
          branchDrillHost.appendChild(
            el('div', { className: 'sql-drilldown-box' }, [
              el('div', { className: 'sql-panel__head' }, [
                el('strong', { text: `🔍 ${r.brand} · ${r.branch} 최근 6개월 추이 드릴다운` }),
                el('button', {
                  type: 'button',
                  className: 'btn btn--quiet sql-btn-sm',
                  text: '닫기',
                  onClick: () => clearNode(branchDrillHost),
                }),
              ]),
              el('div', { className: 'sql-prep-preview-wrap' }, [tbl]),
            ]),
          );
        } catch (err) {
          branchDrillHost.appendChild(
            el('div', { className: 'sql-status-toast is-error', text: `지점 드릴다운 오류: ${err.message}` }),
          );
        }
      };

      if ((model.branchAlertRows || []).length > 0) {
        slide3Wrap.appendChild(el('h5', { className: 'sql-card__title', text: '지점별 이상 징후 자동 탐지 (YoY -10%+ · 마케팅 38%+ 경보)' }));
        const abTbl = el('table', { className: 'sql-grid' });
        abTbl.appendChild(
          el('thead', null, [
            el('tr', null, [
              el('th', { text: '등급' }),
              el('th', { text: '브랜드·지점' }),
              el('th', { text: '구분' }),
              el('th', { text: '당월(억)' }),
              el('th', { text: 'YoY%' }),
              el('th', { text: 'MoM%' }),
              el('th', { text: '마케팅%' }),
              el('th', { text: '객단가(만)' }),
              el('th', { text: '이상 원인 요약' }),
              el('th', { text: '드릴다운' }),
            ]),
          ]),
        );
        const atb = el('tbody');
        for (const r of model.branchAlertRows.slice(0, 10)) {
          const lvl = String(r.alert_level || 'OK');
          const pCls = lvl === 'CRITICAL' ? 'sql-pill--danger' : lvl === 'WARN' ? 'sql-pill--warn' : 'sql-pill--ok';
          atb.appendChild(
            el('tr', null, [
              el('td', null, [el('span', { className: `sql-pill ${pCls}`, text: lvl })]),
              el('td', { text: `${r.brand || ''} · ${r.branch || ''}` }),
              el('td', { text: r.store_type || '' }),
              el('td', { text: Number(r.cur_rev_eok || 0).toFixed(1) }),
              el('td', { text: `${Number(r.yoy_pct || 0).toFixed(1)}%` }),
              el('td', { text: `${Number(r.mom_pct || 0).toFixed(1)}%` }),
              el('td', { text: `${Number(r.mkt_ratio_pct || 0).toFixed(1)}%` }),
              el('td', { text: Number(r.arpu_manwon || 0).toFixed(1) }),
              el('td', { text: r.alert_reason || '' }),
              el('td', null, [
                el('button', {
                  type: 'button',
                  className: 'btn btn--quiet sql-btn-sm',
                  text: '추이',
                  onClick: () => runBranchDrilldown(r),
                }),
              ]),
            ]),
          );
        }
        abTbl.appendChild(atb);
        slide3Wrap.appendChild(el('div', { className: 'sql-prep-preview-wrap' }, [abTbl]));
        slide3Wrap.appendChild(branchDrillHost);
      }

      // Slide 4: Cash, AR, Rolling 3M Forecast (IBCS), What-If Simulator, and CEO Decision Asks
      slide4Wrap.appendChild(
        el('div', { className: 'sql-report-slide-head' }, [
          el('h4', { className: 'sql-prep-section__title', text: 'Slide 4 · 현금·미수 · 향후 3개월 예측 & 대표 의사결정 안건' }),
        ]),
      );

      const mktLbl = el('span', { text: '0.0%p' });
      const rampLbl = el('span', { text: '0%' });
      const arLbl = el('span', { text: '0%' });
      const slide4DynHost = el('div');

      const renderSlide4Dynamic = () => {
        clearNode(slide4DynHost);
        const curModel = getActiveModel();
        if (curModel.whatIfMeta?.active) {
          slide4DynHost.appendChild(
            el('div', { className: 'sql-report-gap-note', text: `What-If 시뮬레이션 반영: ${curModel.whatIfMeta.summary}` }),
          );
        }
        if ((curModel.dataGapNotes || []).length > 0) {
          slide4DynHost.appendChild(
            el('div', { className: 'sql-report-gap-note', text: `원천 연동 Gap 안내: ${curModel.dataGapNotes.join(' · ')}` }),
          );
        }
        const cashKpiGrid = el('div', { className: 'sql-report-kpi-grid' });
        for (const k of curModel.cashKpis || []) {
          cashKpiGrid.appendChild(
            el('div', { className: `sql-report-kpi tone-${k.tone || 'up'}` }, [
              el('div', { className: 'sql-report-kpi__lbl', text: k.label }),
              el('div', { className: 'sql-report-kpi__val', text: k.value }),
              el('div', { className: 'sql-report-kpi__sub', text: k.delta }),
            ]),
          );
        }
        slide4DynHost.appendChild(cashKpiGrid);

        const fcGrid = el('div', { className: 'sql-report-charts' }, [
          el('div', { className: 'sql-report-chart-box' }, [
            el('h5', { className: 'sql-report-chart-box__title', text: curModel.forecastChart?.title || 'IBCS 3개월 예측 vs BP' }),
            renderRollingForecastSvgDom(curModel.forecastChart),
          ]),
        ]);
        if ((curModel.forecastRows || []).length > 0) {
          const fcTbl = el('table', { className: 'sql-grid' });
          fcTbl.appendChild(
            el('thead', null, [
              el('tr', null, [
                el('th', { text: '월' }),
                el('th', { text: '구분' }),
                el('th', { text: 'Base(억)' }),
                el('th', { text: 'Bear~Bull' }),
                el('th', { text: 'BP목표' }),
                el('th', { text: 'BP편차' }),
                el('th', { text: 'MSO OP(E)' }),
              ]),
            ]),
          );
          const ftb = el('tbody');
          for (const r of curModel.forecastRows) {
            const dv = Number(r.var_vs_bp_eok || 0);
            ftb.appendChild(
              el('tr', { className: String(r.row_type) === 'Forecast' ? 'sql-report-row-hi' : '' }, [
                el('td', { text: r.period || '' }),
                el('td', { text: r.row_type || '' }),
                el('td', { text: Number(r.base_rev_eok || 0).toFixed(1) }),
                el('td', { text: `${Number(r.bear_rev_eok || 0).toFixed(1)}~${Number(r.bull_rev_eok || 0).toFixed(1)}` }),
                el('td', { text: Number(r.bp_rev_eok || 0).toFixed(1) }),
                el('td', { text: `${dv >= 0 ? '+' : ''}${dv.toFixed(1)}` }),
                el('td', { text: Number(r.mso_op_base_eok || 0).toFixed(1) }),
              ]),
            );
          }
          fcTbl.appendChild(ftb);
          fcGrid.appendChild(el('div', { className: 'sql-prep-preview-wrap' }, [fcTbl]));
        }
        slide4DynHost.appendChild(fcGrid);

        if ((curModel.cashArRows || []).length > 0) {
          slide4DynHost.appendChild(el('h5', { className: 'sql-card__title', text: '브랜드별 가용현금 · MSO 미수금 · 익월 예약 선행지표' }));
          const caTbl = el('table', { className: 'sql-grid' });
          caTbl.appendChild(
            el('thead', null, [
              el('tr', null, [
                el('th', { text: '브랜드' }),
                el('th', { text: '병원현금' }),
                el('th', { text: 'MSO현금' }),
                el('th', { text: '총현금' }),
                el('th', { text: 'MSO미수' }),
                el('th', { text: '30일연체' }),
                el('th', { text: 'Runway(월)' }),
                el('th', { text: '익월예약(건)' }),
                el('th', { text: '상태' }),
              ]),
            ]),
          );
          const ctb = el('tbody');
          for (const r of curModel.cashArRows) {
            ctb.appendChild(
              el('tr', { className: r.highlight ? 'sql-report-row-hi' : '' }, [
                el('td', { text: r.brand || '' }),
                el('td', { text: Number(r.hospital_cash_eok || 0).toFixed(1) }),
                el('td', { text: Number(r.mso_cash_eok || 0).toFixed(1) }),
                el('td', { text: Number(r.total_cash_eok || 0).toFixed(1) }),
                el('td', { text: Number(r.mso_ar_eok || 0).toFixed(1) }),
                el('td', { text: Number(r.overdue_30d_eok || 0).toFixed(1) }),
                el('td', { text: Number(r.runway_months || 0).toFixed(1) }),
                el('td', { text: Number(r.next_month_bookings || 0).toLocaleString('ko-KR') }),
                el('td', { text: r.data_status || '' }),
              ]),
            );
          }
          caTbl.appendChild(ctb);
          slide4DynHost.appendChild(el('div', { className: 'sql-prep-preview-wrap' }, [caTbl]));
        }

        if ((baseModel.decisionAsks || []).length > 0) {
          slide4DynHost.appendChild(
            el('div', { className: 'sql-panel__head' }, [
              el('h5', { className: 'sql-card__title', text: '대표 의사결정 요청 (Decision Ask · Minto 결론 우선)' }),
              el('button', {
                type: 'button',
                className: 'btn btn--quiet sql-btn-sm',
                text: editingAsks ? '✓ 안건 편집 완료' : '✏️ 안건 편집',
                onClick: () => {
                  editingAsks = !editingAsks;
                  renderSlide4Dynamic();
                },
              }),
            ]),
          );
          const decGrid = el('div', { className: 'sql-report-decision-grid' });
          for (let i = 0; i < baseModel.decisionAsks.length; i += 1) {
            const d = baseModel.decisionAsks[i];
            if (editingAsks) {
              decGrid.appendChild(
                el('div', { className: 'sql-report-decision-card' }, [
                  el('label', { text: '우선순위' }),
                  el('input', {
                    type: 'text',
                    className: 'sql-input',
                    value: d.priority || '',
                    onInput: (e) => { d.priority = e.target.value; },
                  }),
                  el('label', { text: '안건 제목' }),
                  el('input', {
                    type: 'text',
                    className: 'sql-input',
                    value: d.topic || '',
                    onInput: (e) => { d.topic = e.target.value; },
                  }),
                  el('label', { text: '담당 부서/책임자' }),
                  el('input', {
                    type: 'text',
                    className: 'sql-input',
                    value: d.owner || '',
                    onInput: (e) => { d.owner = e.target.value; },
                  }),
                  el('label', { text: '대표 결정 요청사항' }),
                  el('input', {
                    type: 'text',
                    className: 'sql-input',
                    value: d.ask || '',
                    onInput: (e) => { d.ask = e.target.value; },
                  }),
                ]),
              );
            } else {
              const pr = String(d.priority || '');
              const pCls = /긴급|P1/.test(pr) ? 'sql-pill--danger' : /주의|P2/.test(pr) ? 'sql-pill--warn' : 'sql-pill--ok';
              decGrid.appendChild(
                el('div', { className: 'sql-report-decision-card' }, [
                  el('div', { className: 'sql-report-decision-head' }, [
                    el('span', { className: `sql-pill ${pCls}`, text: pr }),
                    el('strong', { text: d.topic || '' }),
                  ]),
                  el('p', { className: 'sql-report-decision-line', text: `현황: ${d.situation || ''}` }),
                  el('p', { className: 'sql-report-decision-line', text: `검토안: ${d.options || ''}` }),
                  el('p', { className: 'sql-report-decision-ask', text: `요청 (${d.owner || ''}): ${d.ask || ''}` }),
                ]),
              );
            }
          }
          slide4DynHost.appendChild(decGrid);
        }
      };

      const mktRange = el('input', {
        type: 'range',
        min: '-4',
        max: '4',
        step: '0.5',
        value: '0',
        onInput: (e) => {
          whatIfState.mktDeltaPctPts = Number(e.target.value) || 0;
          mktLbl.textContent = `${whatIfState.mktDeltaPctPts >= 0 ? '+' : ''}${whatIfState.mktDeltaPctPts.toFixed(1)}%p`;
          renderSlide4Dynamic();
        },
      });
      const rampRange = el('input', {
        type: 'range',
        min: '-15',
        max: '25',
        step: '1',
        value: '0',
        onInput: (e) => {
          whatIfState.rampBoostPct = Number(e.target.value) || 0;
          rampLbl.textContent = `${whatIfState.rampBoostPct >= 0 ? '+' : ''}${whatIfState.rampBoostPct.toFixed(0)}%`;
          renderSlide4Dynamic();
        },
      });
      const arRange = el('input', {
        type: 'range',
        min: '0',
        max: '100',
        step: '10',
        value: '0',
        onInput: (e) => {
          whatIfState.arCollectionPct = Number(e.target.value) || 0;
          arLbl.textContent = `${whatIfState.arCollectionPct.toFixed(0)}%`;
          renderSlide4Dynamic();
        },
      });

      slide4Wrap.appendChild(
        el('div', { className: 'sql-whatif-box' }, [
          el('div', { className: 'sql-panel__head' }, [
            el('strong', { text: '🎛 경영진 What-If 민감도 시뮬레이터 (예측·MSO 이익·Runway 실시간 반영)' }),
            el('button', {
              type: 'button',
              className: 'btn btn--quiet sql-btn-sm',
              text: '초기화',
              onClick: () => {
                whatIfState.mktDeltaPctPts = 0;
                whatIfState.rampBoostPct = 0;
                whatIfState.arCollectionPct = 0;
                mktRange.value = '0';
                rampRange.value = '0';
                arRange.value = '0';
                mktLbl.textContent = '0.0%p';
                rampLbl.textContent = '0%';
                arLbl.textContent = '0%';
                renderSlide4Dynamic();
              },
            }),
          ]),
          el('div', { className: 'sql-whatif-grid' }, [
            el('div', { className: 'sql-whatif-item' }, [
              el('label', null, ['마케팅비율 변동: ', mktLbl]),
              mktRange,
            ]),
            el('div', { className: 'sql-whatif-item' }, [
              el('label', null, ['신규점 램프업 속도: ', rampLbl]),
              rampRange,
            ]),
            el('div', { className: 'sql-whatif-item' }, [
              el('label', null, ['30일+ 연체 회수율: ', arLbl]),
              arRange,
            ]),
          ]),
        ]),
      );
      renderSlide4Dynamic();
      slide4Wrap.appendChild(slide4DynHost);

      body.appendChild(slide1Wrap);
      body.appendChild(slide2Wrap);
      body.appendChild(slide3Wrap);
      body.appendChild(slide4Wrap);
      setActiveSlide('1');

      dlg.appendChild(
        el('div', { className: 'sql-dialog__head' }, [
          el('h3', { className: 'sql-panel__title', text: `📊 대표 보고서 4슬라이드 미리보기 (${model.reportMonth})` }),
          el('button', { className: 'btn btn--quiet sql-btn-sm', type: 'button', text: '닫기', onClick: close }),
        ]),
      );
      dlg.appendChild(body);
      dlg.appendChild(
        el('div', { className: 'sql-dialog__foot' }, [
          prevBtn,
          nextBtn,
          el('button', {
            className: 'btn btn--quiet',
            type: 'button',
            text: '새 탭에서 전체 보기 (인쇄/PDF)',
            onClick: () => {
              if (!checkUnmaskedExportWarning()) return;
              const active = getActiveModel();
              const html = renderReportHtmlForModel(active);
              const url = URL.createObjectURL(new Blob([html], { type: 'text/html;charset=utf-8' }));
              window.open(url, '_blank', 'noopener');
              setTimeout(() => URL.revokeObjectURL(url), 10000);
            },
          }),
          el('button', {
            className: 'btn btn--quiet',
            type: 'button',
            text: 'HTML 내려받기',
            onClick: () => {
              if (!checkUnmaskedExportWarning()) return;
              const active = getActiveModel();
              const html = renderReportHtmlForModel(active);
              const prefix = active.reportDomain === 'dental' ? 'dental_monthly_report' : 'maestro_ceo_report';
              downloadBlob(
                `${prefix}_${active.reportMonth || 'latest'}.html`,
                new Blob([html], { type: 'text/html;charset=utf-8' }),
              );
            },
          }),
          el('button', {
            className: 'btn btn--quiet',
            type: 'button',
            text: '📋 경보·안건 요약 복사',
            onClick: async () => {
              if (!checkUnmaskedExportWarning({ hardBlock: true })) return;
              const md = Engine.buildExecutiveAlertMarkdown(getActiveModel());
              try {
                await navigator.clipboard.writeText(md);
                setStatus('이상 경보 및 의사결정 요약 마크다운을 클립보드에 복사했습니다 (MOA 업무·메신저 공유용).', false);
              } catch (_) {
                setStatus('클립보드 복사에 실패했습니다. 브라우저 권한을 확인하세요.', true);
              }
            },
          }),
          el('button', {
            className: 'btn',
            type: 'button',
            text: '📤 문서 리뷰(/review/)로 제출',
            onClick: async () => {
              const doc = await submitExecutiveReportToReview(getActiveModel());
              if (doc) close();
            },
          }),
        ]),
      );

      document.body.appendChild(dlg);
      if (typeof dlg.showModal === 'function') dlg.showModal();
      else dlg.setAttribute('open', 'open');
    }

    function openDailyFlashPreviewDialog(model) {
      const m = model && model.reportKind === 'daily_flash' ? model : Engine.buildDailyFlashReportModel(model || {});
      const dlg = el('dialog', { className: 'sql-dialog sql-dialog--wide', 'aria-label': '일일 마감 보고서 미리보기' });
      const close = () => {
        if (dlg.open) dlg.close();
        dlg.remove();
      };
      const body = el('div', { className: 'sql-dialog__body' });

      if (Array.isArray(m.failedNodes) && m.failedNodes.length > 0) {
        const firstFail = m.failedNodes[0];
        body.appendChild(
          el('div', { className: 'sql-status-toast is-error' }, [
            el('strong', { text: `주의: 파이프라인 실행이 '${firstFail.label || firstFail.id}' 단계에서 중단되었습니다. ` }),
            el('span', { text: firstFail.error || 'DQ 검증 실패' }),
          ]),
        );
      }

      const slide1Wrap = el('div', { className: 'sql-report-slide-pane' });
      const slide2Wrap = el('div', { className: 'sql-report-slide-pane' });
      const tab1Btn = el('button', { className: 'sql-report-slide-tab', type: 'button', text: 'Slide 1 · 당일 마감 & MTD' });
      const tab2Btn = el('button', { className: 'sql-report-slide-tab', type: 'button', text: 'Slide 2 · 원장 · 경보 · D+1' });
      const tabAllBtn = el('button', { className: 'sql-report-slide-tab', type: 'button', text: '전체 보기 (1~2)' });
      const prevBtn = el('button', { className: 'btn btn--quiet sql-btn-sm', type: 'button', text: '← 이전 슬라이드' });
      const nextBtn = el('button', { className: 'btn btn--quiet sql-btn-sm', type: 'button', text: '다음 슬라이드 →' });

      const panes = { '1': slide1Wrap, '2': slide2Wrap };
      const tabBtns = { '1': tab1Btn, '2': tab2Btn, all: tabAllBtn };
      let activeSlide = '1';
      function setActiveSlide(mode) {
        activeSlide = mode === '1' || mode === '2' || mode === 'all' ? mode : '1';
        panes['1'].classList.toggle('is-hidden', activeSlide !== 'all' && activeSlide !== '1');
        panes['2'].classList.toggle('is-hidden', activeSlide !== 'all' && activeSlide !== '2');
        for (const [k, btn] of Object.entries(tabBtns)) {
          const isAct = activeSlide === k;
          btn.classList.toggle('is-active', isAct);
          btn.setAttribute('aria-pressed', isAct ? 'true' : 'false');
        }
        prevBtn.disabled = activeSlide === '1';
        nextBtn.disabled = activeSlide === '2';
        body.scrollTop = 0;
      }
      tab1Btn.addEventListener('click', () => setActiveSlide('1'));
      tab2Btn.addEventListener('click', () => setActiveSlide('2'));
      tabAllBtn.addEventListener('click', () => setActiveSlide('all'));
      prevBtn.addEventListener('click', () => setActiveSlide('1'));
      nextBtn.addEventListener('click', () => setActiveSlide('2'));

      body.appendChild(el('div', { className: 'sql-report-slide-tabs' }, [tab1Btn, tab2Btn, tabAllBtn]));

      const dqPass = (m.dqResults || []).filter((d) => d.passed).length;
      const dqTotal = (m.dqResults || []).length;
      slide1Wrap.appendChild(
        el('div', { className: 'sql-report-slide-head' }, [
          el('h4', { className: 'sql-prep-section__title', text: `Slide 1 · ${m.title} (단위: ${m.unitLabel || '만원'})` }),
          el('div', { className: 'sql-toolbar__group' }, [
            el('span', { className: 'sql-pill sql-pill--ok', text: `DQ ${dqPass}/${dqTotal} · 일일 마감` }),
            el('span', { className: 'sql-pill sql-pill--info', text: `생성 ${m.generatedAt}` }),
          ]),
        ]),
      );

      const kpiGrid = el('div', { className: 'sql-report-kpi-grid' });
      for (const k of m.kpis || []) {
        kpiGrid.appendChild(
          el('div', { className: `sql-report-kpi tone-${k.tone || 'up'}` }, [
            el('div', { className: 'sql-report-kpi__lbl', text: k.label }),
            el('div', { className: 'sql-report-kpi__val', text: k.value }),
            el('div', { className: 'sql-report-kpi__sub', text: k.delta }),
          ]),
        );
      }
      slide1Wrap.appendChild(kpiGrid);

      const catTbl = el('table', { className: 'sql-grid' });
      catTbl.appendChild(
        el('thead', null, [
          el('tr', null, ['진료항목', '구분', '당일(만)', '환불(만)', 'MTD누적(만)', '당일비중'].map((h) => el('th', { text: h }))),
        ]),
      );
      const catTb = el('tbody');
      for (const r of m.categoryRows || []) {
        catTb.appendChild(
          el('tr', null, [
            el('td', { text: r.treatment_category || '' }),
            el('td', { text: r.payer_type || '' }),
            el('td', { text: Number(r.today_rev_manwon || 0).toFixed(1) }),
            el('td', { text: Number(r.today_refund_manwon || 0).toFixed(1) }),
            el('td', { text: Number(r.mtd_rev_manwon || 0).toFixed(1) }),
            el('td', { text: `${Number(r.today_share_pct || 0).toFixed(1)}%` }),
          ]),
        );
      }
      catTbl.appendChild(catTb);

      slide1Wrap.appendChild(
        el('div', { className: 'sql-report-charts' }, [
          el('div', { className: 'sql-report-chart-box' }, [
            el('h5', { className: 'sql-report-chart-box__title', text: m.categoryChart?.title || '당일 vs 일평균 수납 (만원)' }),
            renderStackedBarSvgDom(m.categoryChart),
          ]),
          el('div', { className: 'sql-prep-preview-wrap' }, [catTbl]),
        ]),
      );

      const commGrid = el('div', { className: 'sql-report-charts' });
      for (const c of m.commentaries || []) {
        const ul = el('ul', { className: 'sql-report-comm-list' });
        for (const b of c.bullets || []) ul.appendChild(el('li', { text: b }));
        commGrid.appendChild(el('div', { className: 'sql-card' }, [el('h5', { className: 'sql-card__title', text: c.heading }), ul]));
      }
      slide1Wrap.appendChild(commGrid);

      // Slide 2: Staff Perf + Exceptions & Next-Day
      slide2Wrap.appendChild(
        el('div', { className: 'sql-report-slide-head' }, [
          el('h4', { className: 'sql-prep-section__title', text: `Slide 2 · 원장·상담실장 일일 성과 · 당일 경보 & 익일(D+1) (${m.reportDate})` }),
        ]),
      );
      const nd = m.nextDaySummary || {};
      slide2Wrap.appendChild(
        el('div', { className: 'sql-toolbar__group' }, [
          el('span', { className: 'sql-pill sql-pill--info', text: `익일(D+1) 확정 예약 ${nd.nextDayBook || 0}건` }),
          el('span', { className: 'sql-pill sql-pill--info', text: `향후 7일 예약 ${nd.next7dBook || 0}건` }),
          el('span', { className: 'sql-pill sql-pill--warn', text: `당월 미동의 F/U 대기 ${nd.mtdUnagreed || 0}건` }),
          el('span', { className: 'sql-pill', text: `잔여 ${nd.remainDays || 0}일 필요 일매출 ${Number(nd.reqRunrate || 0).toFixed(1)}만원` }),
        ]),
      );

      slide2Wrap.appendChild(el('h5', { className: 'sql-card__title', text: '1. 원장 · 상담실장별 당일 상담 · 동의 성과' }));
      const stTbl = el('table', { className: 'sql-grid' });
      stTbl.appendChild(
        el('thead', null, [
          el('tr', null, ['원장', '상담실장', '상담건', '동의건', '동의율', '제시액(만)', '동의액(만)'].map((h) => el('th', { text: h }))),
        ]),
      );
      const stTb = el('tbody');
      for (const r of m.staffRows || []) {
        stTb.appendChild(
          el('tr', null, [
            el('td', { text: r.doctor_name || '' }),
            el('td', { text: r.counselor_name || '' }),
            el('td', { text: String(Math.round(Number(r.consults || 0))) }),
            el('td', { text: String(Math.round(Number(r.agreed || 0))) }),
            el('td', { text: `${Number(r.consent_pct || 0).toFixed(1)}%` }),
            el('td', { text: Number(r.proposed_manwon || 0).toFixed(1) }),
            el('td', { text: Number(r.agreed_manwon || 0).toFixed(1) }),
          ]),
        );
      }
      stTbl.appendChild(stTb);
      slide2Wrap.appendChild(el('div', { className: 'sql-prep-preview-wrap' }, [stTbl]));

      slide2Wrap.appendChild(el('h5', { className: 'sql-card__title', text: '2. 당일 이상 경보(고액 환불 · 노쇼 급증) & 익일 준비 현황' }));
      const exTbl = el('table', { className: 'sql-grid' });
      exTbl.appendChild(
        el('thead', null, [
          el('tr', null, ['구분', '대상', '수치', '상태', '세부 내용 및 조치'].map((h) => el('th', { text: h }))),
        ]),
      );
      const exTb = el('tbody');
      for (const e of m.exceptionRows || []) {
        const pillCls = e.alert_level === 'CRITICAL' ? 'sql-pill--danger' : e.alert_level === 'WARN' ? 'sql-pill--warn' : 'sql-pill--ok';
        exTb.appendChild(
          el('tr', null, [
            el('td', { text: e.scope || e.category || '' }),
            el('td', { text: e.target_name || '' }),
            el('td', { text: `${Number(e.metric_val ?? e.metric_value ?? 0).toFixed(1)}${e.unit || ''}` }),
            el('td', null, [el('span', { className: `sql-pill ${pillCls}`, text: e.alert_level || 'OK' })]),
            el('td', { text: e.alert_reason || '' }),
          ]),
        );
      }
      exTbl.appendChild(exTb);
      slide2Wrap.appendChild(el('div', { className: 'sql-prep-preview-wrap' }, [exTbl]));

      body.appendChild(slide1Wrap);
      body.appendChild(slide2Wrap);
      setActiveSlide('1');

      dlg.appendChild(
        el('div', { className: 'sql-dialog__head' }, [
          el('h3', { className: 'sql-panel__title', text: `🦷 일일 마감 2슬라이드 미리보기 (${m.reportDate})` }),
          el('button', { className: 'btn btn--quiet sql-btn-sm', type: 'button', text: '닫기', onClick: close }),
        ]),
      );
      dlg.appendChild(body);
      dlg.appendChild(
        el('div', { className: 'sql-dialog__foot' }, [
          prevBtn,
          nextBtn,
          el('button', {
            className: 'btn btn--quiet',
            type: 'button',
            text: '새 탭에서 전체 보기 (인쇄/PDF)',
            onClick: () => {
              if (!checkUnmaskedExportWarning()) return;
              const html = Engine.generateDailyFlashReportHtml(m);
              const url = URL.createObjectURL(new Blob([html], { type: 'text/html;charset=utf-8' }));
              window.open(url, '_blank', 'noopener');
              setTimeout(() => URL.revokeObjectURL(url), 10000);
            },
          }),
          el('button', {
            className: 'btn btn--quiet',
            type: 'button',
            text: 'HTML 내려받기',
            onClick: () => {
              if (!checkUnmaskedExportWarning()) return;
              const html = Engine.generateDailyFlashReportHtml(m);
              downloadBlob(
                `dental_daily_flash_${m.reportDate || 'latest'}.html`,
                new Blob([html], { type: 'text/html;charset=utf-8' }),
              );
            },
          }),
          el('button', {
            className: 'btn',
            type: 'button',
            text: '📤 문서 리뷰(/review/)로 제출',
            onClick: async () => {
              const doc = await submitExecutiveReportToReview(m);
              if (doc) close();
            },
          }),
        ]),
      );

      document.body.appendChild(dlg);
      if (typeof dlg.showModal === 'function') dlg.showModal();
      else dlg.setAttribute('open', 'open');
    }

    async function runCurrentSql(prefixMsg) {
      if (!state.editorBody.trim()) {
        setStatus('실행할 SQL을 입력하세요.', true);
        return;
      }
      if (state.editorDialect === 'lookml' || state.editorDialect === 'sheets_formula') {
        setStatus('LookML 및 Google Sheets 수식은 저장·관리·복사용 형식입니다. SQL 실행은 BigQuery/DuckDB 형식을 선택하세요.', true);
        return;
      }
      try {
        state.engineStatus = '쿼리 실행 중…';
        renderBanner();
        const res = await localEngine.runQuery(state.editorBody, {
          params: state.paramValues,
          transpileBigQuery: state.autoTranspile,
        });
        state.lastResult = res;
        state.resultFilter = '';
        state.resultSortCol = '';
        state.engineStatus = `DuckDB-Wasm 활성 (${localEngine.tables.size}개 테이블)`;
        const label = prefixMsg ? `${prefixMsg}: ` : '실행 완료: ';
        setStatus(`${label}${res.rowCount}행 (${res.durationMs}ms)`, false);
        render();
      } catch (err) {
        state.engineStatus = `DuckDB-Wasm 활성 (${localEngine.tables.size}개 테이블)`;
        setStatus(`SQL 실행 오류: ${err.message}`, true);
        render();
      }
    }

    async function saveCurrentAsset() {
      const title = state.editorTitle.trim();
      if (!title) {
        setStatus('SQL 자산 제목을 입력하세요.', true);
        return;
      }
      const tags = state.editorTags
        .split(',')
        .map((t) => t.trim())
        .filter(Boolean);
      const paramNames = Engine.extractParams(state.editorBody);
      const paramsJson = paramNames.map((name) => ({
        name,
        default: state.paramValues[name] || '',
      }));
      const payload = {
        title,
        description: state.editorDesc,
        dialect: state.editorDialect,
        category: state.editorCategory,
        body: state.editorBody,
        params_json: paramsJson,
        tags,
        visibility: state.editorVisibility,
        change_summary: state.editingAssetId ? '워크벤치에서 수정' : '워크벤치에서 생성',
      };
      try {
        if (state.editingAssetId) {
          const data = await apiFetch(`/sql/api/assets/${encodeURIComponent(state.editingAssetId)}`, {
            method: 'PATCH',
            body: JSON.stringify(payload),
          });
          const idx = state.assets.findIndex((a) => a.public_id === state.editingAssetId);
          if (idx >= 0) state.assets[idx] = data.asset;
          setStatus(`저장 완료: ${data.asset.title} (v${data.asset.current_version})`, false);
        } else {
          const data = await apiFetch('/sql/api/assets', {
            method: 'POST',
            body: JSON.stringify(payload),
          });
          state.assets.unshift(data.asset);
          state.editingAssetId = data.asset.public_id;
          setStatus(`라이브러리에 등록됨: ${data.asset.title} (v1)`, false);
        }
        render();
      } catch (err) {
        setStatus(`저장 실패: ${err.message}`, true);
      }
    }

    async function openVersionsDialog(asset) {
      try {
        const data = await apiFetch(`/sql/api/assets/${encodeURIComponent(asset.public_id)}/versions`);
        const dlg = el('dialog', { className: 'sql-dialog', 'aria-label': '버전 이력' });
        const close = () => {
          if (dlg.open) dlg.close();
          dlg.remove();
        };
        const body = el('div', { className: 'sql-dialog__body' });

        for (const v of data.versions || []) {
          body.appendChild(
            el('div', { className: 'sql-card' }, [
              el('div', { className: 'sql-card__head' }, [
                el('strong', { text: `v${v.version_no} · ${DIALECT_LABELS[v.dialect] || v.dialect}` }),
                el('span', { className: 'sql-pill', text: `${v.creator_name} · ${String(v.created_at).slice(0, 16).replace('T', ' ')}` }),
              ]),
              el('p', { className: 'sql-card__desc', text: v.change_summary || '변경 기록 없음' }),
              el('pre', { className: 'sql-card__code', text: v.body.slice(0, 400) }),
              el('div', { className: 'sql-card__actions' }, [
                el('button', {
                  className: 'btn btn--quiet sql-btn-sm',
                  type: 'button',
                  text: '이 버전으로 복원',
                  onClick: async () => {
                    try {
                      const restored = await apiFetch(
                        `/sql/api/assets/${encodeURIComponent(asset.public_id)}/restore/${v.version_no}`,
                        { method: 'POST' },
                      );
                      const idx = state.assets.findIndex((a) => a.public_id === asset.public_id);
                      if (idx >= 0) state.assets[idx] = restored.asset;
                      close();
                      setStatus(`v${v.version_no} 내용으로 복원 완료 (현재 v${restored.asset.current_version})`, false);
                      render();
                    } catch (err) {
                      setStatus(`복원 실패: ${err.message}`, true);
                    }
                  },
                }),
              ]),
            ]),
          );
        }
        dlg.appendChild(
          el('div', { className: 'sql-dialog__head' }, [
            el('h3', { className: 'sql-panel__title', text: `${asset.title} — 버전 이력` }),
            el('button', { className: 'btn btn--quiet sql-btn-sm', type: 'button', text: '닫기', onClick: close }),
          ]),
        );
        dlg.appendChild(body);
        document.body.appendChild(dlg);
        if (typeof dlg.showModal === 'function') dlg.showModal();
        else dlg.setAttribute('open', 'open');
      } catch (err) {
        setStatus(`버전 이력 조회 실패: ${err.message}`, true);
      }
    }

    function openInWorkbench(item, isSaved) {
      state.editingAssetId = isSaved ? item.public_id : null;
      state.editorTitle = item.title;
      state.editorDesc = item.description || '';
      state.editorDialect = item.dialect || 'bigquery';
      state.editorCategory = item.category || 'general';
      state.editorVisibility = item.visibility || 'private';
      state.editorTags = Array.isArray(item.tags) ? item.tags.join(', ') : '';
      state.editorBody = item.body || '';
      const defs = Array.isArray(item.params_json) ? item.params_json : Array.isArray(item.params) ? item.params : [];
      for (const p of defs) {
        if (p && p.name && p.default !== undefined) {
          state.paramValues[p.name] = String(p.default);
        }
      }
      state.activeTab = 'workbench';
      render();
    }

    function checkUnmaskedExportWarning(opts) {
      const unmasked = Array.from(localEngine.tables.values()).filter((t) => t.hasUnmaskedPhi);
      if (unmasked.length > 0) {
        if (opts && opts.hardBlock) {
          setStatus(
            `보안 차단: 미마스킹 로컬 PHI 테이블(${unmasked.map((t) => t.name).join(', ')})이 적재된 상태에서는 문서 리뷰(/review/)로 제출할 수 없습니다. PHI를 마스킹·제외한 뒤 다시 적재하세요.`,
            true,
          );
          return false;
        }
        return window.confirm(
          `주의: 로컬 원본 PHI가 포함된 테이블(${unmasked.map((t) => t.name).join(', ')})이 적재되어 있습니다. 결과에 환자 개인정보가 포함되지 않았는지 확인한 뒤 내보내시겠습니까?`,
        );
      }
      return true;
    }

    function renderBanner() {
      const slot = rootEl.querySelector('#sql-banner-slot');
      if (!slot) return;
      clearNode(slot);
      const hasUnmasked = Array.from(localEngine.tables.values()).some((t) => t.hasUnmaskedPhi);
      slot.appendChild(
        el('div', { className: 'sql-banner' }, [
          el('div', { className: 'sql-banner__left' }, [
            el('span', { className: 'sql-pill sql-pill--ok', text: '로컬 DuckDB-Wasm 격리 · 실데이터 서버 미전송' }),
            el('span', { className: 'sql-pill sql-pill--info', text: state.engineStatus }),
            hasUnmasked
              ? el('span', { className: 'sql-pill sql-pill--danger', text: '경고: 미마스킹 로컬 PHI 테이블 존재' })
              : el('span', { className: 'sql-pill', text: 'PHI 보호 게이트 활성' }),
          ]),
          el('div', { className: 'sql-banner__actions' }, [
            el('button', {
              className: 'btn sql-btn-sm',
              type: 'button',
              text: '병원·MSO(Maestro) 팩 적재',
              onClick: () => loadMaestroHospitalSandbox(),
            }),
            el('button', {
              className: 'btn btn--quiet sql-btn-sm',
              type: 'button',
              text: '🦷 단일 치과병원 팩 적재',
              onClick: () => loadDentalClinicSandbox(null, 'pipe_dental_daily_flash'),
            }),
            el('button', {
              className: 'btn btn--quiet sql-btn-sm',
              type: 'button',
              text: '가상 병원 5종 적재',
              onClick: loadHospitalSandbox,
            }),
            el('button', {
              className: 'btn btn--quiet sql-btn-sm',
              type: 'button',
              text: '📁 자료실 불러오기',
              onClick: openTboxPickerDialog,
            }),
            el('button', {
              className: 'btn btn--quiet sql-btn-sm',
              type: 'button',
              text: 'Google Sheets 붙여넣기',
              onClick: openPasteSheetsDialog,
            }),
          ]),
        ]),
      );
    }

    function renderStatus() {
      const slot = rootEl.querySelector('#sql-status-slot');
      if (!slot) return;
      clearNode(slot);
      if (!state.statusMessage) return;
      slot.appendChild(
        el('div', {
          className: `sql-status-toast${state.statusIsError ? ' is-error' : ''}`,
          text: state.statusMessage,
        }),
      );
    }

    function renderWorkbenchView() {
      const fileInput = el('input', {
        type: 'file',
        multiple: 'multiple',
        accept: '.csv,.tsv,.xlsx,.json,.ndjson,.parquet,.txt',
        className: 'sql-hidden-input',
        onChange: (e) => {
          if (e.target.files?.length) handleLocalFiles(e.target.files);
          e.target.value = '';
        },
      });

      const dropzone = el(
        'div',
        {
          className: 'sql-dropzone',
          role: 'button',
          tabindex: '0',
          onClick: () => fileInput.click(),
          onKeydown: (e) => {
            if (e.key === 'Enter' || e.key === ' ') {
              e.preventDefault();
              fileInput.click();
            }
          },
          onDragover: (e) => {
            e.preventDefault();
            dropzone.classList.add('is-dragover');
          },
          onDragleave: () => dropzone.classList.remove('is-dragover'),
          onDrop: (e) => {
            e.preventDefault();
            dropzone.classList.remove('is-dragover');
            if (e.dataTransfer?.files?.length) handleLocalFiles(e.dataTransfer.files);
          },
        },
        [
          el('p', { className: 'sql-dropzone__title', text: 'CSV · XLSX · TSV · JSON · Parquet 드롭' }),
          el('p', { className: 'sql-dropzone__sub', text: '클릭하거나 파일을 끌어다 놓으면 브라우저에만 적재됩니다' }),
          fileInput,
        ],
      );

      const tableList = el('div', { className: 'sql-table-list' });
      if (localEngine.tables.size === 0) {
        tableList.appendChild(
          el('div', {
            className: 'sql-empty',
            text: '적재된 테이블이 없습니다. 위에서 파일을 올리거나 「가상 병원 데이터 5종 적재」를 눌러 바로 SQL을 실행해 보세요.',
          }),
        );
      } else {
        for (const info of localEngine.tables.values()) {
          const expanded = state.expandedTables.has(info.name);
          const card = el('div', { className: 'sql-table-card' }, [
            el('div', { className: 'sql-table-card__head' }, [
              el('span', { className: 'sql-table-card__name', text: info.name }),
              el('div', { className: 'sql-toolbar__group' }, [
                el('button', {
                  className: 'btn btn--quiet sql-btn-sm',
                  type: 'button',
                  text: '보기',
                  onClick: () => selectActiveTableAndPreview(info.name),
                }),
                el('button', {
                  className: 'btn btn--quiet sql-btn-sm',
                  type: 'button',
                  text: '정리',
                  onClick: () => openDataPrepDialog(info.name),
                }),
                el('button', {
                  className: 'btn btn--quiet sql-btn-sm',
                  type: 'button',
                  text: '매핑',
                  onClick: () => openMaestroMappingDialog(info.name),
                }),
                el('button', {
                  className: 'btn btn--quiet sql-btn-sm',
                  type: 'button',
                  text: expanded ? '접기' : '컬럼',
                  onClick: () => {
                    if (expanded) state.expandedTables.delete(info.name);
                    else state.expandedTables.add(info.name);
                    render();
                  },
                }),
                el('button', {
                  className: 'btn btn--quiet sql-btn-sm',
                  type: 'button',
                  text: '×',
                  'aria-label': `${info.name} 삭제`,
                  onClick: async () => {
                    await localEngine.dropTable(info.name);
                    if (state.activeTableName === info.name) {
                      const nextFirst = Array.from(localEngine.tables.keys())[0] || '';
                      state.activeTableName = nextFirst;
                      if (nextFirst) syncBuilderDefaults(localEngine.tables.get(nextFirst));
                    }
                    state.engineStatus = `DuckDB-Wasm 활성 (${localEngine.tables.size}개 테이블)`;
                    render();
                  },
                }),
              ]),
            ]),
            el('div', { className: 'sql-table-card__meta' }, [
              el('span', { text: `${info.rowCount.toLocaleString()}행 · ${info.headers.length}열` }),
              info.maskedColumns > 0
                ? el('span', { className: 'sql-pill sql-pill--ok', text: `PHI ${info.maskedColumns}열 비식별` })
                : null,
              info.hasUnmaskedPhi
                ? el('span', { className: 'sql-pill sql-pill--danger', text: '원본 PHI' })
                : null,
            ]),
          ]);
          if (expanded) {
            const colsWrap = el('div', { className: 'sql-table-card__cols' });
            for (const prof of info.profile || []) {
              colsWrap.appendChild(
                el('button', {
                  type: 'button',
                  className: 'sql-col-chip',
                  title: `${prof.inferredType} · NULL ${prof.nullPct}% · 고유 ${prof.distinctCount}`,
                  text: `${prof.name} (${prof.inferredType})`,
                  onClick: () => {
                    state.editorBody = `${state.editorBody} ${Engine.quoteIdent(prof.name)}`;
                    render();
                  },
                }),
              );
            }
            card.appendChild(colsWrap);
          }
          tableList.appendChild(card);
        }
      }

      const leftPanel = el('div', { className: 'sql-panel' }, [
        el('div', { className: 'sql-panel__head' }, [
          el('h3', { className: 'sql-panel__title', text: '로컬 데이터 소스 (DuckDB)' }),
        ]),
        dropzone,
        el('div', { className: 'sql-quick-btns' }, [
          el('button', {
            className: 'btn sql-btn-sm',
            type: 'button',
            text: 'Maestro MSO 팩',
            onClick: () => loadMaestroHospitalSandbox(),
          }),
          el('button', {
            className: 'btn btn--quiet sql-btn-sm',
            type: 'button',
            text: '🦷 단일 치과 팩',
            onClick: () => loadDentalClinicSandbox(null, 'pipe_dental_daily_flash'),
          }),
          el('button', {
            className: 'btn btn--quiet sql-btn-sm',
            type: 'button',
            text: '가상 병원 5종',
            onClick: loadHospitalSandbox,
          }),
          el('button', {
            className: 'btn btn--quiet sql-btn-sm',
            type: 'button',
            text: 'Sheets 붙여넣기',
            onClick: openPasteSheetsDialog,
          }),
        ]),
        tableList,
      ]);

      // Right editor + results panel
      const titleInput = el('input', {
        className: 'sql-input',
        type: 'text',
        placeholder: 'SQL 자산 제목',
        value: state.editorTitle,
        onInput: (e) => {
          state.editorTitle = e.target.value;
        },
      });
      const dialectSelect = el(
        'select',
        {
          className: 'sql-select',
          onChange: (e) => {
            state.editorDialect = e.target.value;
            render();
          },
        },
        Object.entries(DIALECT_LABELS).map(([k, lbl]) =>
          el('option', { value: k, text: lbl, selected: state.editorDialect === k }),
        ),
      );
      const catSelect = el(
        'select',
        {
          className: 'sql-select',
          onChange: (e) => {
            state.editorCategory = e.target.value;
          },
        },
        Object.entries(CATEGORY_LABELS).map(([k, lbl]) =>
          el('option', { value: k, text: lbl, selected: state.editorCategory === k }),
        ),
      );
      const visSelect = el(
        'select',
        {
          className: 'sql-select',
          onChange: (e) => {
            state.editorVisibility = e.target.value;
          },
        },
        Object.entries(VIS_LABELS).map(([k, lbl]) =>
          el('option', { value: k, text: lbl, selected: state.editorVisibility === k }),
        ),
      );

      const detectedParams = Engine.extractParams(state.editorBody);
      let paramsBar = null;
      if (detectedParams.length > 0) {
        paramsBar = el('div', { className: 'sql-params-bar' });
        for (const pname of detectedParams) {
          paramsBar.appendChild(
            el('div', { className: 'sql-param-field' }, [
              el('label', { text: `{{${pname}}}` }),
              el('input', {
                type: 'text',
                value: state.paramValues[pname] || '',
                placeholder: pname,
                onInput: (e) => {
                  state.paramValues[pname] = e.target.value;
                },
              }),
            ]),
          );
        }
      }

      const editorArea = el('textarea', {
        className: 'sql-textarea',
        spellcheck: 'false',
        'aria-label': 'SQL 편집기',
        value: state.editorBody,
        onInput: (e) => {
          const prevParams = Engine.extractParams(state.editorBody).join(',');
          state.editorBody = e.target.value;
          const nextParams = Engine.extractParams(state.editorBody).join(',');
          if (prevParams !== nextParams) render();
        },
        onKeydown: (e) => {
          if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') {
            e.preventDefault();
            runCurrentSql();
          }
        },
      });

      const activeTable =
        localEngine.tables.get(state.activeTableName) ||
        Array.from(localEngine.tables.values())[0] ||
        null;
      if (activeTable && state.activeTableName !== activeTable.name) {
        state.activeTableName = activeTable.name;
        syncBuilderDefaults(activeTable);
      }

      let guideBox = null;
      if (!activeTable) {
        guideBox = el('div', { className: 'sql-guide-box' }, [
          el('div', { className: 'sql-guide-box__head' }, [
            el('strong', { text: '처음 쓰는 3단계 사용법 (엑셀 · CSV · BigQuery 통합)' }),
          ]),
          el('div', { className: 'sql-guide-steps' }, [
            el('div', { className: 'sql-guide-step' }, [
              el('strong', { text: '1. 자료 올리기' }),
              '왼쪽에 엑셀(.xlsx)·CSV·시트 복사 데이터를 올리면 시트별로 테이블이 자동 생성됩니다.',
            ]),
            el('div', { className: 'sql-guide-step' }, [
              el('strong', { text: '2. 버튼으로 분석 SQL 자동 생성' }),
              'SQL을 외워 쓰지 않아도 추천 분석 버튼이나 클릭 집계 빌더로 합계·TOP 20·이상치를 바로 뽑습니다.',
            ]),
            el('div', { className: 'sql-guide-step' }, [
              el('strong', { text: '3. 재사용 · 내보내기' }),
              '자주 쓰는 쿼리는 라이브러리 저장(다음 달 파일에 재사용)하거나 XLSX·CSV·BigQuery SQL·LookML로 꺼냅니다.',
            ]),
          ]),
        ]);
      } else {
        const recipes = Engine.buildSmartRecipes(activeTable);
        const sheetChips = el(
          'div',
          { className: 'sql-sheet-chips' },
          Array.from(localEngine.tables.values()).map((t) =>
            el('button', {
              type: 'button',
              className: `sql-sheet-chip${t.name === activeTable.name ? ' is-active' : ''}`,
              text: `${t.name} (${t.rowCount.toLocaleString()})`,
              onClick: () => selectActiveTableAndPreview(t.name),
            }),
          ),
        );
        const recipeRow = el(
          'div',
          { className: 'sql-recipe-row' },
          recipes.map((rec) =>
            el('button', {
              type: 'button',
              className: 'btn btn--quiet sql-btn-sm',
              text: rec.label,
              onClick: () => {
                state.editingAssetId = null;
                state.editorTitle = `${activeTable.name} — ${rec.label}`;
                state.editorDialect = 'duckdb';
                state.editorBody = rec.sql;
                runCurrentSql(rec.label);
              },
            }),
          ),
        );

        const groupSel = el(
          'select',
          {
            className: 'sql-select',
            'aria-label': '기준 컬럼 (GROUP BY)',
            onChange: (e) => {
              state.builderGroupCol = e.target.value;
            },
          },
          activeTable.headers.map((h) =>
            el('option', { value: h, text: `기준: ${h}`, selected: state.builderGroupCol === h }),
          ),
        );
        const aggFnSel = el(
          'select',
          {
            className: 'sql-select',
            'aria-label': '집계 방식',
            onChange: (e) => {
              state.builderAggFn = e.target.value;
            },
          },
          [
            ['SUM', '합계 (SUM)'],
            ['AVG', '평균 (AVG)'],
            ['COUNT', '건수 (COUNT)'],
            ['MAX', '최대 (MAX)'],
            ['MIN', '최소 (MIN)'],
          ].map(([k, lbl]) =>
            el('option', { value: k, text: lbl, selected: state.builderAggFn === k }),
          ),
        );
        const valSel = el(
          'select',
          {
            className: 'sql-select',
            'aria-label': '계산할 숫자 컬럼',
            onChange: (e) => {
              state.builderValueCol = e.target.value;
            },
          },
          activeTable.headers.map((h) =>
            el('option', { value: h, text: `대상: ${h}`, selected: state.builderValueCol === h }),
          ),
        );
        const builderRow = el('div', { className: 'sql-builder-row' }, [
          groupSel,
          aggFnSel,
          valSel,
          el('button', {
            type: 'button',
            className: 'btn sql-btn-sm',
            text: '집계 SQL 생성 & 실행',
            onClick: () => {
              const sql = Engine.buildGuidedGroupQuery({
                tableName: activeTable.name,
                groupCols: [state.builderGroupCol || activeTable.headers[0]],
                aggSpec: [{ col: state.builderValueCol || activeTable.headers[0], fn: state.builderAggFn }],
                limit: 100,
              });
              state.editingAssetId = null;
              state.editorTitle = `${activeTable.name} — ${state.builderGroupCol}별 ${state.builderAggFn}`;
              state.editorDialect = 'duckdb';
              state.editorBody = sql;
              runCurrentSql('클릭 집계 실행');
            },
          }),
        ]);

        guideBox = el('div', { className: 'sql-guide-box' }, [
          el('div', { className: 'sql-guide-box__head' }, [
            el('strong', { text: `선택된 테이블: ${activeTable.name} (${activeTable.rowCount.toLocaleString()}행 · ${activeTable.headers.length}열)` }),
            el('div', { className: 'sql-toolbar__group' }, [
              el('button', {
                type: 'button',
                className: 'btn sql-btn-sm',
                text: '🛠 헤더 · 데이터 정리 (시트 통합)',
                onClick: () => openDataPrepDialog(activeTable.name),
              }),
              el('button', {
                type: 'button',
                className: 'btn btn--quiet sql-btn-sm',
                text: '🧭 Maestro 표준 매핑',
                onClick: () => openMaestroMappingDialog(activeTable.name),
              }),
              el('span', { className: 'sql-pill sql-pill--info', text: '다른 시트·분석 버튼을 눌러 바로 조회하세요' }),
            ]),
          ]),
          sheetChips,
          recipeRow,
          builderRow,
        ]);
      }

      const rightPanel = el('div', { className: 'sql-panel' }, [
        guideBox,
        el('div', { className: 'sql-panel__head' }, [
          el('h3', {
            className: 'sql-panel__title',
            text: state.editingAssetId ? 'SQL 편집기 (저장된 자산 편집 중)' : 'SQL 편집기 (새 작업)',
          }),
          el('button', {
            className: 'btn btn--quiet sql-btn-sm',
            type: 'button',
            text: '새 빈 쿼리',
            onClick: () => {
              state.editingAssetId = null;
              state.editorTitle = '새 병원 분석 쿼리';
              state.editorDesc = '';
              state.editorBody = activeTable
                ? `SELECT * FROM ${Engine.quoteIdent(activeTable.name)} LIMIT 50;`
                : 'SELECT * FROM raw_billing LIMIT 20;';
              render();
            },
          }),
        ]),
        el('div', { className: 'sql-editor-meta' }, [titleInput, dialectSelect, catSelect, visSelect]),
        el('div', { className: 'sql-toolbar' }, [
          el('div', { className: 'sql-toolbar__group' }, [
            el('button', {
              className: 'btn',
              type: 'button',
              text: '▶ 로컬 실행 (Ctrl+Enter)',
              onClick: runCurrentSql,
            }),
            el('button', {
              className: 'btn btn--quiet',
              type: 'button',
              text: state.editingAssetId ? '버전 저장' : '라이브러리 저장',
              onClick: saveCurrentAsset,
            }),
            el('button', {
              className: 'btn btn--quiet',
              type: 'button',
              text: 'BigQuery SQL 복사',
              onClick: async () => {
                const bound = Engine.bindParams(state.editorBody, state.paramValues);
                const bq = Engine.transpileDuckDBToBigQuery(bound, state.gcpProjectDataset);
                await navigator.clipboard?.writeText(bq).catch(() => {});
                setStatus('파라미터 치환된 BigQuery Standard SQL을 클립보드에 복사했습니다.', false);
              },
            }),
          ]),
          el('label', { className: 'sql-checkbox' }, [
            el('input', {
              type: 'checkbox',
              checked: state.autoTranspile,
              onChange: (e) => {
                state.autoTranspile = e.target.checked;
              },
            }),
            el('span', { text: 'BigQuery 문법 → DuckDB 자동 변환' }),
          ]),
        ]),
        paramsBar,
        editorArea,
      ]);

      // Result block
      if (state.lastResult) {
        const res = state.lastResult;
        if (res.transforms?.length || res.warnings?.length) {
          const note = el('div', { className: 'sql-transform-note' });
          for (const t of res.transforms || []) {
            note.appendChild(el('span', { className: 'sql-pill sql-pill--info', text: t }));
          }
          for (const w of res.warnings || []) {
            note.appendChild(el('span', { className: 'sql-pill sql-pill--warn', text: w }));
          }
          rightPanel.appendChild(note);
        }

        const filterInput = el('input', {
          className: 'sql-input',
          type: 'search',
          placeholder: '결과 내 필터 검색…',
          value: state.resultFilter,
          onInput: (e) => {
            state.resultFilter = e.target.value;
            render();
          },
        });

        let filtered = res.rows;
        if (state.resultFilter.trim()) {
          const q = state.resultFilter.trim().toLowerCase();
          filtered = filtered.filter((r) =>
            res.columns.some((c) => String(r[c] ?? '').toLowerCase().includes(q)),
          );
        }
        if (state.resultSortCol) {
          const col = state.resultSortCol;
          const dir = state.resultSortAsc ? 1 : -1;
          filtered = [...filtered].sort((a, b) => {
            const av = a[col];
            const bv = b[col];
            if (typeof av === 'number' && typeof bv === 'number') return (av - bv) * dir;
            return String(av ?? '').localeCompare(String(bv ?? ''), 'ko') * dir;
          });
        }

        rightPanel.appendChild(
          el('div', { className: 'sql-toolbar' }, [
            el('span', {
              className: 'sql-pill sql-pill--ok',
              text: `결과 ${filtered.length} / ${res.rowCount}행 · ${res.durationMs}ms`,
            }),
            el('div', { className: 'sql-toolbar__group' }, [
              el('button', {
                className: 'btn btn--quiet sql-btn-sm',
                type: 'button',
                text: 'CSV 내려받기',
                onClick: () => {
                  if (!checkUnmaskedExportWarning()) return;
                  const csv = '\uFEFF' + Engine.rowsToCsv(res.columns, filtered);
                  downloadBlob('moa_sql_result.csv', new Blob([csv], { type: 'text/csv;charset=utf-8' }));
                },
              }),
              el('button', {
                className: 'btn btn--quiet sql-btn-sm',
                type: 'button',
                text: 'XLSX 내려받기',
                onClick: async () => {
                  if (!checkUnmaskedExportWarning()) return;
                  try {
                    const xlsxMod = await localEngine.ensureXlsxReady();
                    const bytes = xlsxMod.buildXlsxBytes('SQL_Result', res.columns, filtered);
                    downloadBlob(
                      'moa_sql_result.xlsx',
                      new Blob([bytes], {
                        type: 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet',
                      }),
                    );
                  } catch (err) {
                    setStatus(`XLSX 내보내기 실패: ${err.message}`, true);
                  }
                },
              }),
              el('button', {
                className: 'btn btn--quiet sql-btn-sm',
                type: 'button',
                text: 'HTML 리포트',
                onClick: () => {
                  if (!checkUnmaskedExportWarning()) return;
                  const html = Engine.generateStandaloneReportHtml(
                    state.editorTitle,
                    `실행 결과 ${filtered.length}행`,
                    [],
                    [{ title: state.editorTitle, columns: res.columns, rows: filtered }],
                  );
                  downloadBlob('moa_sql_report.html', new Blob([html], { type: 'text/html;charset=utf-8' }));
                },
              }),
              el('button', {
                className: 'btn btn--quiet sql-btn-sm',
                type: 'button',
                text: 'LookML 생성 ↗',
                onClick: () => {
                  state.gcpSubTab = 'lookml';
                  state.activeTab = 'gcp';
                  render();
                },
              }),
            ]),
          ]),
        );
        rightPanel.appendChild(filterInput);

        const tbl = el('table', { className: 'sql-grid' });
        tbl.appendChild(
          el(
            'thead',
            null,
            el(
              'tr',
              null,
              res.columns.map((c) =>
                el('th', {
                  text: state.resultSortCol === c ? `${c} ${state.resultSortAsc ? '▲' : '▼'}` : c,
                  onClick: () => {
                    if (state.resultSortCol === c) state.resultSortAsc = !state.resultSortAsc;
                    else {
                      state.resultSortCol = c;
                      state.resultSortAsc = true;
                    }
                    render();
                  },
                }),
              ),
            ),
          ),
        );
        const tbody = el('tbody');
        for (const r of filtered.slice(0, 200)) {
          tbody.appendChild(
            el(
              'tr',
              null,
              res.columns.map((c) => el('td', { text: r[c] === undefined ? '' : String(r[c]) })),
            ),
          );
        }
        tbl.appendChild(tbody);
        rightPanel.appendChild(el('div', { className: 'sql-result-wrap' }, [tbl]));
      }

      return el('div', { className: 'sql-workbench' }, [leftPanel, rightPanel]);
    }

    function renderLibraryView() {
      const wrap = el('div', { className: 'sql-panel' });
      const searchIn = el('input', {
        className: 'sql-input',
        type: 'search',
        placeholder: '제목 · 설명 · SQL 본문 · 태그 검색…',
        value: state.libSearch,
        onInput: (e) => {
          state.libSearch = e.target.value;
          render();
        },
      });
      const dialSel = el(
        'select',
        {
          className: 'sql-select',
          onChange: (e) => {
            state.libDialect = e.target.value;
            render();
          },
        },
        [
          el('option', { value: 'all', text: '모든 형식', selected: state.libDialect === 'all' }),
          ...Object.entries(DIALECT_LABELS).map(([k, v]) =>
            el('option', { value: k, text: v, selected: state.libDialect === k }),
          ),
        ],
      );
      const catSel = el(
        'select',
        {
          className: 'sql-select',
          onChange: (e) => {
            state.libCategory = e.target.value;
            render();
          },
        },
        [
          el('option', { value: 'all', text: '모든 카테고리', selected: state.libCategory === 'all' }),
          ...Object.entries(CATEGORY_LABELS).map(([k, v]) =>
            el('option', { value: k, text: v, selected: state.libCategory === k }),
          ),
        ],
      );
      wrap.appendChild(
        el('div', { className: 'sql-editor-meta' }, [searchIn, dialSel, catSel]),
      );

      const q = state.libSearch.trim().toLowerCase();
      const matchItem = (item) => {
        if (state.libDialect !== 'all' && item.dialect !== state.libDialect) return false;
        if (state.libCategory !== 'all' && item.category !== state.libCategory) return false;
        if (!q) return true;
        const hay = `${item.title} ${item.description || ''} ${item.body || ''} ${(item.tags || []).join(' ')}`.toLowerCase();
        return hay.includes(q);
      };

      wrap.appendChild(el('h3', { className: 'sql-panel__title', text: `내 저장 SQL 자산 (${state.assets.length})` }));
      const myGrid = el('div', { className: 'sql-cards-grid' });
      const filteredSaved = state.assets.filter(matchItem);
      if (!filteredSaved.length) {
        myGrid.appendChild(
          el('div', {
            className: 'sql-empty',
            text: '저장된 SQL 자산이 없습니다. 워크벤치에서 작성하거나 아래 병원 스타터 템플릿을 열어 저장해 보세요.',
          }),
        );
      } else {
        for (const a of filteredSaved) {
          myGrid.appendChild(
            el('div', { className: 'sql-card' }, [
              el('div', { className: 'sql-card__head' }, [
                el('h4', { className: 'sql-card__title', text: `${a.is_starred ? '★ ' : ''}${a.title}` }),
                el('span', { className: 'sql-pill sql-pill--info', text: DIALECT_LABELS[a.dialect] || a.dialect }),
              ]),
              el('div', { className: 'sql-toolbar__group' }, [
                el('span', { className: 'sql-pill', text: CATEGORY_LABELS[a.category] || a.category }),
                el('span', { className: 'sql-pill', text: `v${a.current_version}` }),
                el('span', { className: 'sql-pill', text: VIS_LABELS[a.visibility] || a.visibility }),
              ]),
              el('p', { className: 'sql-card__desc', text: a.description || '설명 없음' }),
              el('pre', { className: 'sql-card__code', text: (a.body || '').slice(0, 260) }),
              el('div', { className: 'sql-card__actions' }, [
                el('button', {
                  className: 'btn sql-btn-sm',
                  type: 'button',
                  text: '워크벤치에서 열기',
                  onClick: () => openInWorkbench(a, true),
                }),
                el('button', {
                  className: 'btn btn--quiet sql-btn-sm',
                  type: 'button',
                  text: '버전 이력',
                  onClick: () => openVersionsDialog(a),
                }),
                el('button', {
                  className: 'btn btn--quiet sql-btn-sm',
                  type: 'button',
                  text: '복사',
                  onClick: async () => {
                    await navigator.clipboard?.writeText(a.body || '').catch(() => {});
                    setStatus(`'${a.title}' 본문을 클립보드에 복사했습니다.`, false);
                  },
                }),
                el('button', {
                  className: 'btn btn--quiet sql-btn-sm',
                  type: 'button',
                  text: '보관',
                  onClick: async () => {
                    if (!window.confirm(`'${a.title}' 자산을 보관(삭제)할까요?`)) return;
                    try {
                      await apiFetch(`/sql/api/assets/${encodeURIComponent(a.public_id)}`, { method: 'DELETE' });
                      state.assets = state.assets.filter((x) => x.public_id !== a.public_id);
                      setStatus('SQL 자산을 보관 처리했습니다.', false);
                      render();
                    } catch (err) {
                      setStatus(`보관 실패: ${err.message}`, true);
                    }
                  },
                }),
              ]),
            ]),
          );
        }
      }
      wrap.appendChild(myGrid);

      wrap.appendChild(el('h3', { className: 'sql-panel__title', text: `병원 실무 SQL · LookML 스타터 템플릿 (${ALL_STARTER_SQL_TEMPLATES.length}종)` }));
      const tplGrid = el('div', { className: 'sql-cards-grid' });
      for (const t of ALL_STARTER_SQL_TEMPLATES.filter(matchItem)) {
        tplGrid.appendChild(
          el('div', { className: 'sql-card' }, [
            el('div', { className: 'sql-card__head' }, [
              el('h4', { className: 'sql-card__title', text: t.title }),
              el('span', { className: 'sql-pill sql-pill--info', text: DIALECT_LABELS[t.dialect] || t.dialect }),
            ]),
            el('p', { className: 'sql-card__desc', text: t.description }),
            el('pre', { className: 'sql-card__code', text: t.body.slice(0, 260) }),
            el('div', { className: 'sql-card__actions' }, [
              el('button', {
                className: 'btn sql-btn-sm',
                type: 'button',
                text: '워크벤치로 불러오기',
                onClick: () => openInWorkbench(t, false),
              }),
              el('button', {
                className: 'btn btn--quiet sql-btn-sm',
                type: 'button',
                text: '내 라이브러리에 복제 저장',
                onClick: () => {
                  openInWorkbench(t, false);
                  saveCurrentAsset();
                },
              }),
            ]),
          ]),
        );
      }
      wrap.appendChild(tplGrid);
      return wrap;
    }

    function renderPipelinesView() {
      const wrap = el('div', { className: 'sql-panel' });
      const pipe = state.activePipeline;
      const dag = pipe.dag || pipe.dag_json || { nodes: [], edges: [], params: [] };

      const allChoices = [
        ...ALL_STARTER_PIPELINES.map((p) => ({ key: p.key, label: `[스타터] ${p.title}`, obj: p, saved: false })),
        ...state.pipelines.map((p) => ({
          key: p.public_id,
          label: `[저장됨] ${p.title}`,
          obj: { public_id: p.public_id, title: p.title, description: p.description, dag: p.dag_json },
          saved: true,
        })),
      ];

      const pipeSelect = el(
        'select',
        {
          className: 'sql-select',
          onChange: (e) => {
            const found = allChoices.find((c) => c.key === e.target.value);
            if (found) {
              state.selectedPipelineKey = found.key;
              state.activePipeline = JSON.parse(JSON.stringify(found.obj));
              state.pipelineNodeStatus = {};
              state.pipelineRunOutput = null;
              render();
            }
          },
        },
        allChoices.map((c) =>
          el('option', { value: c.key, text: c.label, selected: state.selectedPipelineKey === c.key }),
        ),
      );

      wrap.appendChild(
        el('div', { className: 'sql-toolbar' }, [
          el('div', { className: 'sql-toolbar__group' }, [
            pipeSelect,
            el('button', {
              className: 'btn',
              type: 'button',
              text: '▶ 전체 DAG 순차 실행 (DQ 검증 포함)',
              onClick: async () => {
                const sourceNodes = (dag.nodes || []).filter((n) => n.layer === 'source');
                const missingSources = sourceNodes.filter(
                  (n) => !localEngine.tables.has(Engine.normalizeTableName(n.tableName || n.id)),
                );
                if (missingSources.length > 0) {
                  const needsMaestro = missingSources.some((n) =>
                    String(n.tableName || n.id).startsWith('raw_maestro_'),
                  );
                  const needsDental = missingSources.some((n) =>
                    String(n.tableName || n.id).startsWith('raw_dental_'),
                  );
                  setStatus(
                    needsMaestro
                      ? '원천 테이블이 없어 병원·MSO(Maestro) 합성 팩을 먼저 적재하고 실행합니다…'
                      : needsDental
                        ? '원천 테이블이 없어 단일 치과병원 합성 팩을 먼저 적재하고 실행합니다…'
                        : '원천 테이블이 없어 가상 병원 데이터 5종을 먼저 적재하고 실행합니다…',
                    false,
                  );
                  if (needsMaestro) {
                    await loadMaestroHospitalSandbox({ skipPreview: true });
                  } else if (needsDental) {
                    await loadDentalClinicSandbox({ skipPreview: true }, pipe.key);
                  } else {
                    await ingestParsedDatasets(Pack.buildSyntheticHospitalDatasets(), { skipPreview: true });
                  }
                }
                state.pipelineNodeStatus = {};
                state.lastSubmittedReview = null;
                setStatus('4계층 오케스트레이션 파이프라인을 실행 중입니다…', false);
                const out = await localEngine.runPipeline(dag, state.paramValues, (nid, st) => {
                  state.pipelineNodeStatus[nid] = st;
                  render();
                });
                state.pipelineRunOutput = out;
                const errNodes = out.nodeResults.filter((n) => n.status === 'fail');
                const failCount = out.dqResults.filter((d) => !d.passed).length;
                const warnCount = out.dqResults.filter((d) => d.severity === 'warn').length;
                if (errNodes.length > 0) {
                  const firstErr = errNodes[0];
                  setStatus(
                    `파이프라인 오류 (${firstErr.label || firstErr.id}): ${firstErr.error || 'SQL 실행 실패'}`,
                    true,
                  );
                } else {
                  setStatus(
                    failCount === 0
                      ? `파이프라인 성공! DQ ${out.dqResults.length}건 점검 완료${warnCount ? ` (경고 ${warnCount}건)` : ''}`
                      : `파이프라인 중단: DQ 검증 ${failCount}건 실패`,
                    failCount > 0,
                  );
                }
                await recordPipelineRunAudit(pipe, out, null);
                render();
              },
            }),
            el('button', {
              className: 'btn btn--quiet',
              type: 'button',
              text: 'MOA에 파이프라인 저장',
              onClick: async () => {
                try {
                  const data = await apiFetch('/sql/api/pipelines', {
                    method: 'POST',
                    body: JSON.stringify({
                      title: pipe.title,
                      description: pipe.description || '',
                      visibility: 'private',
                      dag_json: dag,
                    }),
                  });
                  state.pipelines.unshift(data.pipeline);
                  state.selectedPipelineKey = data.pipeline.public_id;
                  setStatus(`파이프라인 저장 완료: ${data.pipeline.title}`, false);
                  render();
                } catch (err) {
                  setStatus(`파이프라인 저장 실패: ${err.message}`, true);
                }
              },
            }),
            state.pipelineRunOutput
              ? el('button', {
                  className: 'btn',
                  type: 'button',
                  text: '📊 대표 보고서 미리보기',
                  onClick: () => {
                    const model = buildReportModelFromPipelineRun(pipe, state.pipelineRunOutput);
                    openReportPreviewForModel(model);
                  },
                })
              : null,
            state.pipelineRunOutput
              ? el('button', {
                  className: 'btn btn--quiet',
                  type: 'button',
                  text: '대표 보고서 HTML(인쇄/PDF)',
                  onClick: () => {
                    if (!checkUnmaskedExportWarning()) return;
                    const model = buildReportModelFromPipelineRun(pipe, state.pipelineRunOutput);
                    const html = renderReportHtmlForModel(model);
                    const prefix = model.reportKind === 'daily_flash'
                      ? 'dental_daily_flash'
                      : (model.reportDomain === 'dental' ? 'dental_monthly_report' : 'maestro_ceo_report');
                    downloadBlob(
                      `${prefix}_${model.reportDate || model.reportMonth || 'latest'}.html`,
                      new Blob([html], { type: 'text/html;charset=utf-8' }),
                    );
                  },
                })
              : null,
            state.pipelineRunOutput
              ? el('button', {
                  className: 'btn btn--quiet',
                  type: 'button',
                  text: '📤 문서 리뷰(/review/)로 제출',
                  onClick: () => {
                    const model = buildReportModelFromPipelineRun(pipe, state.pipelineRunOutput);
                    submitExecutiveReportToReview(model);
                  },
                })
              : null,
          ]),
        ]),
      );

      if (Array.isArray(dag.params) && dag.params.length > 0) {
        const pBar = el('div', { className: 'sql-params-bar' });
        for (const p of dag.params) {
          if (!p?.name) continue;
          if (state.paramValues[p.name] === undefined && p.default !== undefined) {
            state.paramValues[p.name] = String(p.default);
          }
          pBar.appendChild(
            el('div', { className: 'sql-param-field' }, [
              el('label', { text: p.label || `{{${p.name}}}` }),
              el('input', {
                type: 'text',
                value: state.paramValues[p.name] ?? '',
                placeholder: p.default || p.name,
                onInput: (e) => {
                  state.paramValues[p.name] = e.target.value;
                },
              }),
            ]),
          );
        }
        wrap.appendChild(pBar);
      }

      if (state.lastSubmittedReview?.public_id) {
        wrap.appendChild(
          el('div', { className: 'sql-review-banner' }, [
            el('span', {
              className: 'sql-pill sql-pill--ok',
              text: `상신 완료: ${state.lastSubmittedReview.title || '대표 보고서'}`,
            }),
            el('a', {
              className: 'btn sql-btn-sm',
              href: `/review/${encodeURIComponent(state.lastSubmittedReview.public_id)}`,
              text: '문서 리뷰(/review/)에서 열기 ↗',
            }),
          ]),
        );
      }

      wrap.appendChild(el('p', { className: 'sql-card__desc', text: pipe.description || '' }));

      // 월말 마감 5단계 체크리스트
      const srcNodesAll = (dag.nodes || []).filter((n) => n.layer === 'source');
      const srcLoadedAll =
        srcNodesAll.length > 0 &&
        srcNodesAll.every((n) => localEngine.tables.has(Engine.normalizeTableName(n.tableName || n.id)));
      const anyUnmaskedPhi = Array.from(localEngine.tables.values()).some((t) => Boolean(t.hasUnmaskedPhi));
      const runOut = state.pipelineRunOutput;
      const runFailCnt = runOut
        ? runOut.nodeResults.filter((n) => n.status === 'fail').length +
          runOut.dqResults.filter((d) => !d.passed).length
        : -1;
      const closingSteps = [
        {
          step: '1. 원천 데이터 적재',
          done: srcLoadedAll,
          warn: false,
          desc: srcLoadedAll ? `L0 ${srcNodesAll.length}종 준비 완료` : `필요 테이블 ${srcNodesAll.length}종 적재 대기`,
        },
        {
          step: '2. PHI 비식별 확인',
          done: localEngine.tables.size > 0 && !anyUnmaskedPhi,
          warn: anyUnmaskedPhi,
          desc: anyUnmaskedPhi ? '미마스킹 PHI 경고 — 수정 필요' : localEngine.tables.size > 0 ? '미마스킹 0건 (안전)' : '적재 대기',
        },
        {
          step: '3. DAG · DQ 검증',
          done: Boolean(runOut) && runFailCnt === 0,
          warn: Boolean(runOut) && runFailCnt > 0,
          desc: !runOut
            ? '실행 전'
            : runFailCnt === 0
              ? `DQ ${runOut.dqResults.length}건 통과`
              : `오류/실패 ${runFailCnt}건`,
        },
        {
          step: '4. 대표 보고서 확인',
          done: Boolean(runOut) && runFailCnt === 0,
          warn: false,
          desc: Boolean(runOut) && runFailCnt === 0 ? '4슬라이드 미리보기·What-If 가능' : 'DAG 통과 후 활성화',
        },
        {
          step: '5. /review/ 상신 · 이력',
          done: Boolean(state.lastSubmittedReview?.public_id),
          warn: false,
          desc: state.lastSubmittedReview?.public_id ? '상신 및 감사 기록 완료' : '미제출',
        },
      ];
      wrap.appendChild(
        el(
          'div',
          { className: 'sql-closing-grid', 'aria-label': '월말 마감 5단계 체크리스트' },
          closingSteps.map((cs) =>
            el('div', { className: `sql-closing-item${cs.done ? ' is-done' : cs.warn ? ' is-warn' : ''}` }, [
              el('strong', { text: cs.step }),
              el('div', { className: 'sql-prep-sample', text: cs.desc }),
            ]),
          ),
        ),
      );

      const layers = [
        { key: 'source', title: 'L0. Source (원천)' },
        { key: 'staging', title: 'L1. Staging (정제)' },
        { key: 'mart', title: 'L2. Mart (집계 마트)' },
        { key: 'report', title: 'L3. Report (보고서)' },
      ];
      const cols = el('div', { className: 'sql-dag-columns' });
      for (const layer of layers) {
        const col = el('div', { className: 'sql-dag-col' }, [
          el('h4', { className: 'sql-dag-col__title', text: layer.title }),
        ]);
        for (const node of (dag.nodes || []).filter((n) => n.layer === layer.key)) {
          const st = state.pipelineNodeStatus[node.id] || 'idle';
          const runNode = state.pipelineRunOutput?.nodeResults?.find((r) => r.id === node.id);
          const statusLabel =
            st === 'ok'
              ? `통과 (${runNode?.rowCount ?? 0}행 · ${runNode?.durationMs ?? 0}ms)`
              : st === 'dq_fail'
                ? 'DQ 실패'
                : st === 'fail'
                  ? '실행 오류'
                  : st === 'running'
                    ? '실행 중…'
                    : '대기';
          col.appendChild(
            el('div', { className: `sql-dag-node is-${st}` }, [
              el('p', { className: 'sql-dag-node__title', text: node.label || node.id }),
              el('span', { className: 'sql-dag-node__sub', text: node.tableName || node.id }),
              el('span', {
                className: `sql-pill ${st === 'ok' ? 'sql-pill--ok' : st === 'fail' || st === 'dq_fail' ? 'sql-pill--danger' : ''}`,
                text: statusLabel,
              }),
              runNode?.error ? el('p', { className: 'sql-card__desc', text: runNode.error }) : null,
              node.sql
                ? el('button', {
                    className: 'btn btn--quiet sql-btn-sm',
                    type: 'button',
                    text: 'SQL 워크벤치에서 보기',
                    onClick: () => {
                      state.editingAssetId = null;
                      state.editorTitle = node.label || node.id;
                      state.editorBody = node.sql;
                      state.editorDialect = 'bigquery';
                      state.activeTab = 'workbench';
                      render();
                    },
                  })
                : null,
            ]),
          );
        }
        cols.appendChild(col);
      }
      wrap.appendChild(cols);

      if (state.pipelineRunOutput) {
        wrap.appendChild(el('h4', { className: 'sql-panel__title', text: '데이터 품질(DQ) 검증 · 합계 대사 결과' }));
        const dqTbl = el('table', { className: 'sql-grid' });
        dqTbl.appendChild(
          el('thead', null, [
            el('tr', null, [
              el('th', { text: '노드' }),
              el('th', { text: '검증 규칙' }),
              el('th', { text: '판정' }),
              el('th', { text: '상세 결과' }),
            ]),
          ]),
        );
        const tb = el('tbody');
        for (const d of state.pipelineRunOutput.dqResults || []) {
          tb.appendChild(
            el('tr', null, [
              el('td', { text: d.nodeLabel }),
              el('td', { text: d.rule }),
              el('td', null, [
                el('span', {
                  className: `sql-pill ${!d.passed ? 'sql-pill--danger' : d.severity === 'warn' ? 'sql-pill--warn' : 'sql-pill--ok'}`,
                  text: !d.passed ? 'FAIL' : d.severity === 'warn' ? 'WARN' : 'PASS',
                }),
              ]),
              el('td', { text: d.detail }),
            ]),
          );
        }
        dqTbl.appendChild(tb);
        wrap.appendChild(el('div', { className: 'sql-result-wrap' }, [dqTbl]));
      }

      wrap.appendChild(el('h4', { className: 'sql-panel__title', text: `최근 파이프라인 실행 감사 이력 (${state.pipelineRuns.length})` }));
      if (!state.pipelineRuns.length) {
        wrap.appendChild(
          el('div', {
            className: 'sql-empty',
            text: '기록된 파이프라인 실행 이력이 없습니다. DAG를 실행하면 원시 데이터 없이 기준월·DQ·요약 메타만 자동 기록됩니다.',
          }),
        );
      } else {
        const rTbl = el('table', { className: 'sql-grid' });
        rTbl.appendChild(
          el('thead', null, [
            el('tr', null, [
              el('th', { text: '실행일시' }),
              el('th', { text: '기준월' }),
              el('th', { text: '파이프라인' }),
              el('th', { text: '판정 / DQ' }),
              el('th', { text: 'PHI' }),
              el('th', { text: '실행자' }),
              el('th', { text: '문서 리뷰' }),
            ]),
          ]),
        );
        const rtb = el('tbody');
        for (const run of state.pipelineRuns.slice(0, 20)) {
          const stCls = run.status === 'fail' ? 'sql-pill--danger' : run.status === 'warn' ? 'sql-pill--warn' : 'sql-pill--ok';
          rtb.appendChild(
            el('tr', null, [
              el('td', { text: String(run.executed_at || '').slice(0, 16).replace('T', ' ') }),
              el('td', { text: run.report_month || '-' }),
              el('td', { text: run.pipeline_title || '' }),
              el('td', null, [
                el('span', {
                  className: `sql-pill ${stCls}`,
                  text: `${String(run.status || 'ok').toUpperCase()} (PASS ${run.dq_passed ?? 0} / WARN ${run.dq_warned ?? 0} / FAIL ${run.dq_failed ?? 0})`,
                }),
              ]),
              el('td', null, [
                el('span', {
                  className: `sql-pill ${run.had_unmasked_phi ? 'sql-pill--danger' : 'sql-pill--ok'}`,
                  text: run.had_unmasked_phi ? '미마스킹 경고' : '안전',
                }),
              ]),
              el('td', { text: run.executor_name || '' }),
              el('td', null, [
                run.review_doc_public_id
                  ? el('a', {
                      className: 'btn btn--quiet sql-btn-sm',
                      href: `/review/${encodeURIComponent(run.review_doc_public_id)}`,
                      text: '리뷰 열기 ↗',
                    })
                  : el('span', { className: 'sql-prep-sample', text: '-' }),
              ]),
            ]),
          );
        }
        rTbl.appendChild(rtb);
        wrap.appendChild(el('div', { className: 'sql-result-wrap' }, [rTbl]));
      }
      return wrap;
    }

    function renderGlossaryView() {
      const wrap = el('div', { className: 'sql-panel' });
      const termIn = el('input', { className: 'sql-input', type: 'text', placeholder: '지표 이름 (예: 순수납 매출)' });
      const codeIn = el('input', { className: 'sql-input', type: 'text', placeholder: '코드 (예: kpi_net_rev)' });
      const defIn = el('input', { className: 'sql-input', type: 'text', placeholder: '비즈니스 정의 및 주의사항' });
      const formulaIn = el('input', { className: 'sql-input', type: 'text', placeholder: '표준 SQL 계산식' });

      wrap.appendChild(
        el('div', { className: 'sql-panel__head' }, [
          el('h3', { className: 'sql-panel__title', text: '병원 KPI · 데이터 용어 사전' }),
        ]),
      );
      wrap.appendChild(
        el('div', { className: 'sql-editor-meta' }, [
          termIn,
          codeIn,
          defIn,
          el('button', {
            className: 'btn',
            type: 'button',
            text: '+ 새 KPI 등록',
            onClick: async () => {
              if (!termIn.value.trim()) {
                setStatus('지표 이름을 입력하세요.', true);
                return;
              }
              try {
                const data = await apiFetch('/sql/api/glossaries', {
                  method: 'POST',
                  body: JSON.stringify({
                    term: termIn.value.trim(),
                    code: codeIn.value.trim(),
                    domain: 'hospital',
                    definition: defIn.value.trim(),
                    formula_sql: formulaIn.value.trim(),
                    visibility: 'private',
                  }),
                });
                state.glossaries.unshift(data.glossary);
                termIn.value = '';
                codeIn.value = '';
                defIn.value = '';
                formulaIn.value = '';
                setStatus(`KPI 등록 완료: ${data.glossary.term}`, false);
                render();
              } catch (err) {
                setStatus(`KPI 등록 실패: ${err.message}`, true);
              }
            },
          }),
        ]),
      );
      wrap.appendChild(formulaIn);

      const grid = el('div', { className: 'sql-cards-grid' });
      const combined = [
        ...state.glossaries.map((g) => ({ ...g, saved: true })),
        ...ALL_STARTER_GLOSSARY.map((g) => ({ ...g, saved: false })),
      ];
      for (const g of combined) {
        grid.appendChild(
          el('div', { className: 'sql-card' }, [
            el('div', { className: 'sql-card__head' }, [
              el('h4', { className: 'sql-card__title', text: g.term }),
              el('span', { className: 'sql-pill', text: g.code || g.domain }),
            ]),
            el('p', { className: 'sql-card__desc', text: g.definition }),
            g.formula_sql ? el('pre', { className: 'sql-card__code', text: g.formula_sql }) : null,
            el('div', { className: 'sql-card__actions' }, [
              el('button', {
                className: 'btn btn--quiet sql-btn-sm',
                type: 'button',
                text: '워크벤치에 삽입',
                onClick: () => {
                  state.editorBody = `${state.editorBody}\n-- ${g.term}\n${g.formula_sql}`;
                  state.activeTab = 'workbench';
                  render();
                },
              }),
              g.saved
                ? el('button', {
                    className: 'btn btn--quiet sql-btn-sm',
                    type: 'button',
                    text: '삭제',
                    onClick: async () => {
                      await apiFetch(`/sql/api/glossaries/${encodeURIComponent(g.public_id)}`, { method: 'DELETE' });
                      state.glossaries = state.glossaries.filter((x) => x.public_id !== g.public_id);
                      render();
                    },
                  })
                : null,
            ]),
          ]),
        );
      }
      wrap.appendChild(grid);
      return wrap;
    }

    function hasValidGcpToken() {
      return Boolean(state.gcpAccessToken) && Date.now() < Number(state.gcpTokenExpiresAt || 0);
    }

    function generateOAuthStateToken() {
      if (window.crypto && typeof window.crypto.getRandomValues === 'function') {
        const bytes = new Uint8Array(16);
        window.crypto.getRandomValues(bytes);
        return Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
      }
      return `${Date.now().toString(16)}${Math.random().toString(16).slice(2)}00000000`.slice(0, 32);
    }

    function startGoogleOAuthConnect() {
      if (!state.gcpConfig.enabled) {
        setStatus('서버 환경변수 MOA_SQL_GCP_ENABLED=1 설정 후 Google 직접 연결을 사용할 수 있습니다.', true);
        return;
      }
      try {
        const oauthState = generateOAuthStateToken();
        state.gcpOAuthState = oauthState;
        const redirectUri = `${window.location.origin}${state.gcpConfig.redirect_uri_path || '/sql/gcp-callback'}`;
        const url = Engine.buildGoogleOAuthUrl({
          clientId: state.gcpClientId,
          redirectUri,
          state: oauthState,
        });
        const pop = window.open(url, 'moa_gcp_oauth', 'width=520,height=640');
        if (!pop) {
          setStatus('브라우저 팝업이 차단되었습니다. 팝업 허용 후 다시 시도해 주세요.', true);
        } else {
          setStatus('Google 읽기 전용 인증 창을 열었습니다. 승인 완료 시 자동 연결됩니다.', false);
        }
      } catch (err) {
        setStatus(`Google OAuth 시작 실패: ${err.message}`, true);
      }
    }

    async function disconnectGoogleOAuth() {
      const tok = state.gcpAccessToken;
      state.gcpAccessToken = '';
      state.gcpTokenExpiresAt = 0;
      state.gcpTokenScopes = '';
      state.gcpDryRunResult = null;
      state.gcpSheetMeta = null;
      if (tok) {
        await fetch('https://oauth2.googleapis.com/revoke', {
          method: 'POST',
          headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
          body: `token=${encodeURIComponent(tok)}`,
        }).catch(() => {});
      }
      setStatus('Google OAuth 연결을 해제하고 메모리 토큰을 폐기했습니다.', false);
      render();
    }

    async function runBigQueryDryRun(bqSql) {
      if (!hasValidGcpToken()) {
        setStatus('먼저 Google 읽기 전용 OAuth 연결을 완료해 주세요.', true);
        return;
      }
      const projectId = Engine.parseBigQueryProjectId(state.gcpProjectDataset);
      if (!projectId) {
        setStatus('올바른 BigQuery 프로젝트 ID(gcp-project.dataset 형식)를 입력해 주세요.', true);
        return;
      }
      state.gcpBusy = true;
      render();
      try {
        const res = await fetch(
          `https://bigquery.googleapis.com/bigquery/v2/projects/${encodeURIComponent(projectId)}/queries`,
          {
            method: 'POST',
            headers: {
              Authorization: `Bearer ${state.gcpAccessToken}`,
              'Content-Type': 'application/json',
            },
            body: JSON.stringify({
              query: bqSql,
              useLegacySql: false,
              dryRun: true,
            }),
          },
        );
        const data = await res.json().catch(() => ({}));
        if (!res.ok) {
          throw new Error(data.error?.message || `BigQuery DryRun 실패 (HTTP ${res.status})`);
        }
        state.gcpDryRunResult = Engine.parseBigQueryDryRunResponse(data, state.gcpMaxScanGb);
        setStatus(
          state.gcpDryRunResult.allowed
            ? `DryRun 확인 완료: 예상 스캔량 ${state.gcpDryRunResult.cost.formattedBytes} (${state.gcpDryRunResult.cost.formattedUsd})`
            : `DryRun 차단: ${state.gcpDryRunResult.blockReason}`,
          !state.gcpDryRunResult.allowed,
        );
      } catch (err) {
        setStatus(`BigQuery DryRun 오류: ${err.message}`, true);
      } finally {
        state.gcpBusy = false;
        render();
      }
    }

    async function executeBigQueryToDuckDb(bqSql) {
      if (!hasValidGcpToken()) {
        setStatus('먼저 Google 읽기 전용 OAuth 연결을 완료해 주세요.', true);
        return;
      }
      if (!state.gcpDryRunResult || !state.gcpDryRunResult.allowed) {
        setStatus('먼저 DryRun으로 스캔량과 상한 내 실행 가능 여부를 확인해 주세요.', true);
        return;
      }
      const projectId = Engine.parseBigQueryProjectId(state.gcpProjectDataset);
      if (!projectId) {
        setStatus('올바른 BigQuery 프로젝트 ID를 입력해 주세요.', true);
        return;
      }
      state.gcpBusy = true;
      render();
      try {
        const res = await fetch(
          `https://bigquery.googleapis.com/bigquery/v2/projects/${encodeURIComponent(projectId)}/queries`,
          {
            method: 'POST',
            headers: {
              Authorization: `Bearer ${state.gcpAccessToken}`,
              'Content-Type': 'application/json',
            },
            body: JSON.stringify({
              query: bqSql,
              useLegacySql: false,
              dryRun: false,
              maximumBytesBilled: String(state.gcpDryRunResult.maxBytesBilled),
              maxResults: 50000,
            }),
          },
        );
        const data = await res.json().catch(() => ({}));
        if (!res.ok) {
          throw new Error(data.error?.message || `BigQuery 실행 실패 (HTTP ${res.status})`);
        }
        const parsed = Engine.parseBigQueryQueryResults(data);
        if (!parsed.headers.length) {
          setStatus('BigQuery 반환 스키마에 컬럼이 없습니다.', true);
          return;
        }
        const tName = Engine.normalizeTableName(state.gcpViewName || 'bq_query_result');
        state.activeTab = 'workbench';
        await ingestParsedDatasets([
          {
            tableName: tName,
            sourceName: `BigQuery (${projectId})`,
            headers: parsed.headers,
            rows: parsed.rows,
          },
        ]);
      } catch (err) {
        setStatus(`BigQuery 실행 오류: ${err.message}`, true);
      } finally {
        state.gcpBusy = false;
        render();
      }
    }

    async function fetchGoogleSheetsMeta() {
      if (!hasValidGcpToken()) {
        setStatus('먼저 Google 읽기 전용 OAuth 연결을 완료해 주세요.', true);
        return;
      }
      const parsed = Engine.parseGoogleSheetsUrl(state.gcpSheetUrl);
      if (!parsed) {
        setStatus('올바른 Google Sheets URL 또는 스프레드시트 ID를 입력해 주세요.', true);
        return;
      }
      state.gcpBusy = true;
      render();
      try {
        const res = await fetch(
          `https://sheets.googleapis.com/v4/spreadsheets/${encodeURIComponent(parsed.spreadsheetId)}?fields=properties.title,sheets.properties(sheetId,title)`,
          {
            headers: { Authorization: `Bearer ${state.gcpAccessToken}` },
          },
        );
        const data = await res.json().catch(() => ({}));
        if (!res.ok) {
          throw new Error(data.error?.message || `Sheets 메타 조회 실패 (HTTP ${res.status})`);
        }
        const sheets = (data.sheets || []).map((s) => s.properties).filter(Boolean);
        state.gcpSheetMeta = {
          spreadsheetId: parsed.spreadsheetId,
          title: data.properties?.title || 'Google Sheets',
          sheets,
        };
        const byGid = parsed.gid ? sheets.find((s) => String(s.sheetId) === parsed.gid) : null;
        state.gcpSelectedSheet = (byGid || sheets[0] || {}).title || '';
        setStatus(`스프레드시트 '${state.gcpSheetMeta.title}' 시트 ${sheets.length}개 확인 완료`, false);
      } catch (err) {
        setStatus(`Google Sheets 조회 오류: ${err.message}`, true);
      } finally {
        state.gcpBusy = false;
        render();
      }
    }

    async function importGoogleSheetToDuckDb() {
      if (!hasValidGcpToken() || !state.gcpSheetMeta || !state.gcpSelectedSheet) {
        setStatus('먼저 시트 목록 조회 후 가져올 시트를 선택해 주세요.', true);
        return;
      }
      state.gcpBusy = true;
      render();
      try {
        const range = `${state.gcpSelectedSheet}!A1:ZZ50000`;
        const res = await fetch(
          `https://sheets.googleapis.com/v4/spreadsheets/${encodeURIComponent(state.gcpSheetMeta.spreadsheetId)}/values/${encodeURIComponent(range)}`,
          {
            headers: { Authorization: `Bearer ${state.gcpAccessToken}` },
          },
        );
        const data = await res.json().catch(() => ({}));
        if (!res.ok) {
          throw new Error(data.error?.message || `Sheets 데이터 읽기 실패 (HTTP ${res.status})`);
        }
        const ds = Engine.parseGoogleSheetsValuesToDataset(
          data.values || [],
          state.gcpSelectedSheet,
          state.gcpSheetMeta.title,
        );
        if (!ds.headers.length) {
          setStatus('선택한 시트에 읽을 수 있는 헤더/데이터가 없습니다.', true);
          return;
        }
        state.activeTab = 'workbench';
        await ingestParsedDatasets([ds]);
      } catch (err) {
        setStatus(`Google Sheets 불러오기 오류: ${err.message}`, true);
      } finally {
        state.gcpBusy = false;
        render();
      }
    }

    function renderGcpView() {
      const wrap = el('div', { className: 'sql-panel' });
      const projIn = el('input', {
        className: 'sql-input',
        type: 'text',
        value: state.gcpProjectDataset,
        placeholder: 'gcp-project.dataset',
        onInput: (e) => {
          state.gcpProjectDataset = e.target.value;
          render();
        },
      });
      const viewIn = el('input', {
        className: 'sql-input',
        type: 'text',
        value: state.gcpViewName,
        placeholder: 'view / table 이름',
        onInput: (e) => {
          state.gcpViewName = e.target.value;
          render();
        },
      });

      const bound = Engine.bindParams(state.editorBody, state.paramValues);
      const bqText = Engine.transpileDuckDBToBigQuery(bound, state.gcpProjectDataset);
      const cols = state.lastResult?.columns || ['bill_date', 'branch', 'dept', 'net_revenue'];
      const sampleRows = state.lastResult?.rows || [];
      const lookmlText = Engine.generateLookMLView(
        state.gcpViewName,
        `\`${state.gcpProjectDataset}.${Engine.normalizeTableName(state.gcpViewName)}\``,
        cols,
        sampleRows,
      );
      const sqlxText = Engine.generateDataformSqlx(
        {
          id: state.gcpViewName,
          tableName: state.gcpViewName,
          layer: 'mart',
          sql: bound,
          dq: { not_null: cols[0] || '' },
        },
        state.gcpProjectDataset,
      );
      const sheetsText = Engine.generateSheetsGuide(cols, state.gcpViewName);

      const outMap = {
        bigquery: bqText,
        lookml: lookmlText,
        dataform: sqlxText,
        sheets: sheetsText,
      };
      const activeText = outMap[state.gcpSubTab] || bqText;

      wrap.appendChild(
        el('div', { className: 'sql-panel__head' }, [
          el('h3', { className: 'sql-panel__title', text: 'GCP BigQuery · Looker(LookML) · Dataform · Google Sheets 커넥터' }),
          el('span', {
            className: `sql-pill ${hasValidGcpToken() ? 'sql-pill--ok' : state.gcpConfig.enabled ? 'sql-pill--info' : 'sql-pill--warn'}`,
            text: hasValidGcpToken()
              ? 'Google 읽기 전용 연결됨 (메모리 토큰)'
              : state.gcpConfig.enabled
                ? 'Phase 2 브라우저 OAuth 준비됨'
                : '서버 GCP CSP 비활성 (코드 변환 모드)',
          }),
        ]),
      );

      // Phase 2 Live Connector Cards (OAuth + BigQuery DryRun + Sheets Pull)
      const redirectUri = `${window.location.origin}${state.gcpConfig.redirect_uri_path || '/sql/gcp-callback'}`;
      const projectId = Engine.parseBigQueryProjectId(state.gcpProjectDataset);
      const tokenValid = hasValidGcpToken();
      const dr = state.gcpDryRunResult;

      const dryRunBox = dr
        ? el(
            'div',
            { className: `sql-gcp-dryrun ${dr.allowed ? 'is-ok' : 'is-blocked'}` },
            [
              el('strong', {
                text: dr.allowed
                  ? `실행 허용 (${dr.statementType}${dr.cacheHit ? ' · 캐시 적중 $0' : ''})`
                  : `실행 차단: ${dr.blockReason}`,
              }),
              el('div', {
                text: `예상 스캔량: ${dr.cost.formattedBytes} · 예상 비용: ${dr.cost.formattedUsd} ($6.25/TiB 기준)`,
              }),
              dr.referencedTables.length
                ? el('div', { text: `참조 테이블: ${dr.referencedTables.slice(0, 4).join(', ')}` })
                : null,
            ],
          )
        : el('div', {
            className: 'sql-gcp-dryrun',
            text: 'DryRun을 먼저 실행해야 예상 스캔량·과금 상한 검증 후 BigQuery 조회가 열립니다.',
          });

      const sheetSelect = state.gcpSheetMeta?.sheets?.length
        ? el(
            'select',
            {
              className: 'sql-select',
              onChange: (e) => {
                state.gcpSelectedSheet = e.target.value;
              },
            },
            state.gcpSheetMeta.sheets.map((sh) =>
              el('option', {
                value: sh.title,
                text: sh.title,
                selected: sh.title === state.gcpSelectedSheet,
              }),
            ),
          )
        : null;

      wrap.appendChild(
        el('div', { className: 'sql-gcp-grid' }, [
          // Card 1: OAuth
          el('div', { className: 'sql-gcp-card' }, [
            el('h4', { className: 'sql-card__title', text: '1. Google OAuth 읽기 전용 연결' }),
            el('p', {
              className: 'sql-card__desc',
              text: state.gcpConfig.enabled
                ? '브라우저 메모리에만 readonly 토큰을 보관하며 MOA 서버로는 전송하지 않습니다.'
                : '활성화하려면 MOA 서버 .env에 MOA_SQL_GCP_ENABLED=1 및 MOA_GCP_OAUTH_CLIENT_ID를 설정하세요.',
            }),
            el('input', {
              type: 'text',
              className: 'sql-input',
              value: state.gcpClientId,
              placeholder: '123456-xxx.apps.googleusercontent.com',
              onInput: (e) => {
                state.gcpClientId = e.target.value;
              },
            }),
            el('div', { className: 'sql-toolbar__group' }, [
              el('button', {
                type: 'button',
                className: 'btn btn--quiet sql-btn-sm',
                text: 'Redirect URI 복사',
                onClick: async () => {
                  await navigator.clipboard?.writeText(redirectUri).catch(() => {});
                  setStatus(`Google Cloud Console 등록용 Redirect URI 복사됨: ${redirectUri}`, false);
                },
              }),
              tokenValid
                ? el('button', {
                    type: 'button',
                    className: 'btn btn--quiet sql-btn-sm',
                    text: '연결 해제 (토큰 폐기)',
                    onClick: disconnectGoogleOAuth,
                  })
                : el('button', {
                    type: 'button',
                    className: 'btn sql-btn-sm',
                    disabled: !state.gcpConfig.enabled,
                    text: '🔐 Google 읽기 전용 연결',
                    onClick: startGoogleOAuthConnect,
                  }),
            ]),
          ]),
          // Card 2: BigQuery DryRun -> Execute -> DuckDB
          el('div', { className: 'sql-gcp-card' }, [
            el('h4', { className: 'sql-card__title', text: '2. BigQuery DryRun 비용 가드 · 적재' }),
            el('div', { className: 'sql-toolbar__group' }, [
              el('span', { className: 'sql-prep-sample', text: `프로젝트: ${projectId || '미지정'}` }),
              el('span', { className: 'sql-prep-sample', text: '스캔 상한(GB):' }),
              el('input', {
                type: 'number',
                className: 'sql-input',
                min: '0.1',
                max: '500',
                step: '0.5',
                value: String(state.gcpMaxScanGb),
                onInput: (e) => {
                  state.gcpMaxScanGb = Number(e.target.value) || 10;
                  state.gcpDryRunResult = null;
                },
              }),
            ]),
            dryRunBox,
            el('div', { className: 'sql-toolbar__group' }, [
              el('button', {
                type: 'button',
                className: 'btn btn--quiet sql-btn-sm',
                disabled: !tokenValid || state.gcpBusy,
                text: '🧪 1. DryRun 스캔량 확인',
                onClick: () => runBigQueryDryRun(bqText),
              }),
              el('button', {
                type: 'button',
                className: 'btn sql-btn-sm',
                disabled: !tokenValid || !dr?.allowed || state.gcpBusy,
                text: '▶ 2. BigQuery 실행 → 로컬 적재',
                onClick: () => executeBigQueryToDuckDb(bqText),
              }),
            ]),
          ]),
          // Card 3: Google Sheets URL Direct Pull
          el('div', { className: 'sql-gcp-card' }, [
            el('h4', { className: 'sql-card__title', text: '3. Google Sheets URL 직접 불러오기' }),
            el('input', {
              type: 'url',
              className: 'sql-input',
              value: state.gcpSheetUrl,
              placeholder: 'https://docs.google.com/spreadsheets/d/.../edit#gid=0',
              onInput: (e) => {
                state.gcpSheetUrl = e.target.value;
              },
            }),
            sheetSelect,
            el('div', { className: 'sql-toolbar__group' }, [
              el('button', {
                type: 'button',
                className: 'btn btn--quiet sql-btn-sm',
                disabled: !tokenValid || state.gcpBusy,
                text: '📋 시트 목록 조회',
                onClick: fetchGoogleSheetsMeta,
              }),
              el('button', {
                type: 'button',
                className: 'btn sql-btn-sm',
                disabled: !tokenValid || !state.gcpSelectedSheet || state.gcpBusy,
                text: '📥 시트 로컬 적재 (PHI 게이트)',
                onClick: importGoogleSheetToDuckDb,
              }),
            ]),
          ]),
        ]),
      );
      wrap.appendChild(el('div', { className: 'sql-editor-meta' }, [projIn, viewIn]));
      wrap.appendChild(
        el('div', { className: 'sql-toolbar' }, [
          el('div', { className: 'sql-toolbar__group' }, [
            ['bigquery', 'BigQuery Standard SQL'],
            ['lookml', 'Looker view.lkml'],
            ['dataform', 'Dataform .sqlx'],
            ['sheets', 'Google Sheets QUERY()'],
          ].map(([k, lbl]) =>
            el('button', {
              type: 'button',
              className: `btn ${state.gcpSubTab === k ? '' : 'btn--quiet'} sql-btn-sm`,
              text: lbl,
              onClick: () => {
                state.gcpSubTab = k;
                render();
              },
            }),
          )),
          el('button', {
            type: 'button',
            className: 'btn sql-btn-sm',
            text: '결과 코드 복사',
            onClick: async () => {
              await navigator.clipboard?.writeText(activeText).catch(() => {});
              setStatus('변환된 GCP/Looker 코드를 클립보드에 복사했습니다.', false);
            },
          }),
        ]),
      );
      wrap.appendChild(el('pre', { className: 'sql-pre', text: activeText }));
      wrap.appendChild(
        el('div', { className: 'sql-card' }, [
          el('h4', { className: 'sql-card__title', text: 'BigQuery 실무 투입 전 안전 체크리스트' }),
          el('p', {
            className: 'sql-card__desc',
            text: '1) SELECT * 금지 — 필요한 컬럼만 명시해 스캔 바이트 절감 · 2) 파티션 필터(WHERE bill_date BETWEEN ...) 필수 · 3) 실행 전 DryRun으로 예상 스캔 용량 확인 · 4) 환자 식별자(성명·주민번호)는 Looker 마트 뷰에서 제외하고 해시 키만 유지.',
          }),
        ]),
      );
      return wrap;
    }

    function syncSidebarActive() {
      document.querySelectorAll('[data-sql-tab]').forEach((a) => {
        a.classList.toggle('is-active', a.dataset.sqlTab === state.activeTab);
      });
    }

    function render() {
      clearNode(rootEl);
      const bannerSlot = el('div', { id: 'sql-banner-slot' });
      const statusSlot = el('div', { id: 'sql-status-slot' });
      const tabBar = el(
        'div',
        { className: 'sql-tabs', role: 'tablist' },
        [
          ['workbench', 'SQL 워크벤치'],
          ['library', `SQL 라이브러리 (${state.assets.length})`],
          ['pipelines', '오케스트레이션 DAG'],
          ['glossary', '병원 KPI 사전'],
          ['gcp', 'GCP · Looker 출력'],
        ].map(([key, label]) =>
          el('button', {
            type: 'button',
            role: 'tab',
            className: `sql-tab${state.activeTab === key ? ' is-active' : ''}`,
            'aria-selected': state.activeTab === key ? 'true' : 'false',
            text: label,
            onClick: () => {
              state.activeTab = key;
              render();
            },
          }),
        ),
      );

      rootEl.appendChild(bannerSlot);
      rootEl.appendChild(tabBar);
      rootEl.appendChild(statusSlot);

      if (state.activeTab === 'workbench') rootEl.appendChild(renderWorkbenchView());
      else if (state.activeTab === 'library') rootEl.appendChild(renderLibraryView());
      else if (state.activeTab === 'pipelines') rootEl.appendChild(renderPipelinesView());
      else if (state.activeTab === 'glossary') rootEl.appendChild(renderGlossaryView());
      else if (state.activeTab === 'gcp') rootEl.appendChild(renderGcpView());

      renderBanner();
      renderStatus();
      syncSidebarActive();
    }

    // Wire MOA left sidebar clicks
    document.addEventListener('click', (e) => {
      const tabLink = e.target.closest?.('[data-sql-tab]');
      if (tabLink) {
        e.preventDefault();
        state.activeTab = tabLink.dataset.sqlTab;
        render();
        return;
      }
      const actBtn = e.target.closest?.('[data-sql-action]');
      if (actBtn) {
        e.preventDefault();
        if (actBtn.dataset.sqlAction === 'new-asset') {
          state.editingAssetId = null;
          state.editorTitle = '새 SQL 자산';
          state.editorBody = '';
          state.activeTab = 'workbench';
          render();
        } else if (actBtn.dataset.sqlAction === 'load-hospital-sandbox') {
          state.activeTab = 'workbench';
          loadHospitalSandbox();
        }
      }
    });

    window.addEventListener('message', (ev) => {
      if (ev.origin !== window.location.origin) return;
      const d = ev.data;
      if (!d || d.type !== 'moa-sql-gcp-oauth') return;
      const expectedState = state.gcpOAuthState;
      state.gcpOAuthState = '';
      if (!expectedState || d.state !== expectedState) {
        setStatus('Google OAuth state 검증에 실패했습니다. 다시 연결해 주세요.', true);
        return;
      }
      if (d.error || !d.accessToken) {
        setStatus(`Google OAuth 연결 취소/오류: ${d.errorDescription || d.error || '토큰 없음'}`, true);
        return;
      }
      state.gcpAccessToken = String(d.accessToken);
      state.gcpTokenExpiresAt = Date.now() + Math.max(60, Number(d.expiresIn || 3600)) * 1000;
      state.gcpTokenScopes = String(d.scope || '');
      state.gcpDryRunResult = null;
      setStatus('Google 읽기 전용 OAuth 연결이 완료되었습니다 (브라우저 메모리에만 보관).', false);
      render();
    });

    loadBootstrap();
  }

  if (typeof document !== 'undefined') {
    document.addEventListener('DOMContentLoaded', () => {
      const rootEl = document.getElementById('sql-workbench-app');
      if (rootEl) initSqlWorkbench(rootEl);
    });
  }
})();

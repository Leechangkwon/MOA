(function () {
  'use strict';

  const Engine = window.MoaSqlEngine;
  const Pack = window.MoaSqlHospitalPack;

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
    const sessionSalt = `moa-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;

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
      editorTitle: Pack.STARTER_SQL_TEMPLATES[0].title,
      editorDesc: Pack.STARTER_SQL_TEMPLATES[0].description,
      editorDialect: 'bigquery',
      editorCategory: 'revenue',
      editorVisibility: 'private',
      editorTags: '병원매출, BigQuery',
      editorBody: Pack.STARTER_SQL_TEMPLATES[0].body,
      autoTranspile: true,
      paramValues: { start_date: '2026-01-01', end_date: '2026-03-31', branch: 'ALL' },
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
      selectedPipelineKey: Pack.STARTER_PIPELINES[0].key,
      activePipeline: JSON.parse(JSON.stringify(Pack.STARTER_PIPELINES[0])),
      pipelineNodeStatus: {},
      pipelineRunOutput: null,
      // Glossary filters
      glossSearch: '',
      glossDomain: 'all',
      // GCP export state
      gcpProjectDataset: 'hospital-prod.hospital_mart',
      gcpViewName: 'mart_hospital_daily_kpi',
      gcpSubTab: 'bigquery',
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
      } catch (err) {
        setStatus(`초기 데이터를 불러오지 못했습니다: ${err.message}`, true);
      }
      render();
      // Support ?import=tbox&file_id=<uuid>
      const qs = new URLSearchParams(window.location.search);
      if (qs.get('import') === 'tbox' && qs.get('file_id')) {
        await importFromTbox(qs.get('file_id'));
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

    async function ingestParsedDatasets(datasets) {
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
          if (firstTable) {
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
        selectedTables: new Set([baseInfo.name]),
        targetName: Engine.normalizeTableName(`stg_${baseInfo.name}`),
        columns: [],
      };

      const rebuildColumnSpecs = () => {
        const extracted = Engine.extractHeadersFromMatrix(
          rawMatrix,
          prep.headerRowIdx,
          prep.mergeTwoRowHeader,
        );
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
          el('h4', { className: 'sql-prep-section__title', text: '3. 불필요한 행 제거 & 같은 양식 시트 일괄 합치기' }),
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
            Engine.applyPrepRecipeToMatrix(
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
        const executePrep = async (overwriteBase) => {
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
            Engine.applyPrepRecipeToMatrix(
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
              className: 'btn',
              type: 'button',
              text: prep.selectedTables.size > 1 ? '선택 시트 일괄 정제 · 합쳐서 생성' : '새 정제 테이블 생성 & 조회',
              onClick: () => executePrep(false),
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

    function checkUnmaskedExportWarning() {
      const unmasked = Array.from(localEngine.tables.values()).filter((t) => t.hasUnmaskedPhi);
      if (unmasked.length > 0) {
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
              className: 'btn btn--quiet sql-btn-sm',
              type: 'button',
              text: '가상 병원 데이터 5종 적재',
              onClick: loadHospitalSandbox,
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

      wrap.appendChild(el('h3', { className: 'sql-panel__title', text: '병원 실무 SQL · LookML 스타터 템플릿 (5종)' }));
      const tplGrid = el('div', { className: 'sql-cards-grid' });
      for (const t of Pack.STARTER_SQL_TEMPLATES.filter(matchItem)) {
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
        ...Pack.STARTER_PIPELINES.map((p) => ({ key: p.key, label: `[스타터] ${p.title}`, obj: p, saved: false })),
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
                if (localEngine.tables.size === 0) {
                  setStatus('원천 테이블이 없어 가상 병원 데이터 5종을 먼저 적재한 뒤 실행합니다…', false);
                  await loadHospitalSandbox();
                  return;
                }
                state.pipelineNodeStatus = {};
                setStatus('4계층 오케스트레이션 파이프라인을 실행 중입니다…', false);
                const out = await localEngine.runPipeline(dag, state.paramValues, (nid, st) => {
                  state.pipelineNodeStatus[nid] = st;
                  render();
                });
                state.pipelineRunOutput = out;
                const failCount = out.dqResults.filter((d) => !d.passed).length;
                setStatus(
                  failCount === 0
                    ? `파이프라인 성공! 모든 DQ 검증 통과 (${out.dqResults.length}/${out.dqResults.length})`
                    : `파이프라인 중단: DQ 검증 ${failCount}건 실패`,
                  failCount > 0,
                );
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
                  className: 'btn btn--quiet',
                  type: 'button',
                  text: '종합 HTML 리포트 내려받기',
                  onClick: () => {
                    if (!checkUnmaskedExportWarning()) return;
                    const tables = state.pipelineRunOutput.nodeResults
                      .filter((n) => n.layer === 'report' || n.layer === 'mart')
                      .map((n) => ({ title: n.label, columns: n.columns, rows: n.rows }));
                    const html = Engine.generateStandaloneReportHtml(
                      pipe.title,
                      pipe.description,
                      state.pipelineRunOutput.dqResults,
                      tables,
                    );
                    downloadBlob('hospital_orchestration_report.html', new Blob([html], { type: 'text/html;charset=utf-8' }));
                  },
                })
              : null,
          ]),
        ]),
      );

      wrap.appendChild(el('p', { className: 'sql-card__desc', text: pipe.description || '' }));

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
                  className: `sql-pill ${d.passed ? 'sql-pill--ok' : 'sql-pill--danger'}`,
                  text: d.passed ? 'PASS' : 'FAIL',
                }),
              ]),
              el('td', { text: d.detail }),
            ]),
          );
        }
        dqTbl.appendChild(tb);
        wrap.appendChild(el('div', { className: 'sql-result-wrap' }, [dqTbl]));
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
        ...Pack.STARTER_GLOSSARY.map((g) => ({ ...g, saved: false })),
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
          el('h3', { className: 'sql-panel__title', text: 'GCP BigQuery · Looker(LookML) · Dataform · Google Sheets 변환기' }),
          el('span', { className: 'sql-pill sql-pill--info', text: '2단계: 브라우저 OAuth 직접 연동 예정' }),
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

    loadBootstrap();
  }

  if (typeof document !== 'undefined') {
    document.addEventListener('DOMContentLoaded', () => {
      const rootEl = document.getElementById('sql-workbench-app');
      if (rootEl) initSqlWorkbench(rootEl);
    });
  }
})();

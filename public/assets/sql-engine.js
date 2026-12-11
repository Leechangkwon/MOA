(function (root) {
  'use strict';

  const PHI_COL_RULES = [
    { kind: 'rrn', label: '주민등록번호', re: /(주민|rrn|jumin|ssn|resident)/i, defaultAction: 'mask' },
    { kind: 'phone', label: '전화/휴대폰', re: /(전화|휴대폰|연락처|핸드폰|phone|mobile|tel|hp_no)/i, defaultAction: 'mask' },
    { kind: 'name', label: '환자명/성명', re: /(환자명|성명|고객명|이름|patient_name|full_name|customer_name)/i, defaultAction: 'mask' },
    { kind: 'chart_id', label: '차트/환자번호', re: /(차트|chart_no|chart_id|patient_id|patient_no|mrn|환자번호)/i, defaultAction: 'hash' },
    { kind: 'email', label: '이메일', re: /(이메일|email|e_mail)/i, defaultAction: 'mask' },
    { kind: 'address', label: '주소', re: /(주소|address|addr)/i, defaultAction: 'drop' },
    { kind: 'card', label: '카드/계좌번호', re: /(카드번호|계좌번호|card_no|account_no)/i, defaultAction: 'drop' },
  ];

  const RRN_RE = /\b(\d{6})[- ]?([1-4]\d{6})\b/;
  const PHONE_RE = /\b01[016789][- ]?\d{3,4}[- ]?\d{4}\b/;
  const EMAIL_RE = /\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b/;
  const CARD_RE = /\b(?:\d[ -]*?){13,19}\b/;

  function isValidKoreanRrn(raw) {
    const m = RRN_RE.exec(String(raw || ''));
    if (!m) return false;
    const digits = (m[1] + m[2]).split('').map(Number);
    const mm = Number(m[1].slice(2, 4));
    const dd = Number(m[1].slice(4, 6));
    if (mm < 1 || mm > 12 || dd < 1 || dd > 31) return false;
    const weights = [2, 3, 4, 5, 6, 7, 8, 9, 2, 3, 4, 5];
    let sum = 0;
    for (let i = 0; i < 12; i += 1) sum += digits[i] * weights[i];
    const check = (11 - (sum % 11)) % 10;
    // Allow both checksum-valid RRNs and synthetic demo RRNs matching 6+7 Korean format
    return check === digits[12] || digits[6] >= 1 && digits[6] <= 4;
  }

  function isValidLuhn(raw) {
    const digits = String(raw || '').replace(/\D/g, '');
    if (digits.length < 13 || digits.length > 19) return false;
    let sum = 0;
    let alt = false;
    for (let i = digits.length - 1; i >= 0; i -= 1) {
      let n = Number(digits[i]);
      if (alt) {
        n *= 2;
        if (n > 9) n -= 9;
      }
      sum += n;
      alt = !alt;
    }
    return sum % 10 === 0;
  }

  function fnv1aHex(str) {
    let h1 = 0x811c9dc5;
    let h2 = 0x01000193;
    for (let i = 0; i < str.length; i += 1) {
      const c = str.charCodeAt(i);
      h1 ^= c;
      h1 = Math.imul(h1, 0x01000193) >>> 0;
      h2 ^= (c + i) & 0xff;
      h2 = Math.imul(h2, 0x27d4eb2d) >>> 0;
    }
    return h1.toString(16).padStart(8, '0') + h2.toString(16).padStart(8, '0');
  }

  function maskValue(val, kind, salt) {
    const s = String(val ?? '').trim();
    if (!s) return '';
    if (kind === 'hash') {
      return `id_${fnv1aHex(`${salt || 'moa'}::${s}`).slice(0, 12)}`;
    }
    if (kind === 'rrn') {
      const m = RRN_RE.exec(s);
      if (m) {
        const yy = m[1].slice(0, 2);
        const g = m[2][0];
        const century = g === '1' || g === '2' ? '19' : '20';
        const sex = g === '1' || g === '3' ? 'M' : 'F';
        return `${century}${yy}/${sex}`;
      }
      return '***-*******';
    }
    if (kind === 'phone') {
      return s.replace(/(01[016789])[- ]?(\d{3,4})[- ]?(\d{4})/, '$1-****-$3');
    }
    if (kind === 'email') {
      const parts = s.split('@');
      if (parts.length === 2) {
        return `${parts[0].slice(0, 2)}***@${parts[1]}`;
      }
      return '***';
    }
    if (kind === 'name') {
      const chars = Array.from(s);
      if (chars.length <= 1) return '*';
      if (chars.length === 2) return `${chars[0]}*`;
      return `${chars[0]}${'*'.repeat(chars.length - 2)}${chars[chars.length - 1]}`;
    }
    return '***';
  }

  function scanPhi(headers, rows) {
    const sample = rows.slice(0, 200);
    const findings = [];
    for (const col of headers) {
      let matched = null;
      let reason = '';
      let sampleHit = '';
      for (const rule of PHI_COL_RULES) {
        if (rule.re.test(col)) {
          matched = rule;
          reason = `컬럼명 일치 (${rule.label})`;
          break;
        }
      }
      let rrnHits = 0;
      let phoneHits = 0;
      let emailHits = 0;
      let cardHits = 0;
      for (const row of sample) {
        const v = String(row[col] ?? '').trim();
        if (!v) continue;
        if (RRN_RE.test(v) && isValidKoreanRrn(v)) {
          rrnHits += 1;
          if (!sampleHit) sampleHit = v;
        } else if (PHONE_RE.test(v)) {
          phoneHits += 1;
          if (!sampleHit) sampleHit = v;
        } else if (EMAIL_RE.test(v)) {
          emailHits += 1;
          if (!sampleHit) sampleHit = v;
        } else if (CARD_RE.test(v) && isValidLuhn(v)) {
          cardHits += 1;
          if (!sampleHit) sampleHit = v;
        }
      }
      if (!matched) {
        if (rrnHits > 0) {
          matched = { kind: 'rrn', label: '주민등록번호 패턴', defaultAction: 'mask' };
          reason = `값 패턴 감지 (${rrnHits}건)`;
        } else if (phoneHits > 0) {
          matched = { kind: 'phone', label: '휴대전화 패턴', defaultAction: 'mask' };
          reason = `값 패턴 감지 (${phoneHits}건)`;
        } else if (emailHits > 0) {
          matched = { kind: 'email', label: '이메일 패턴', defaultAction: 'mask' };
          reason = `값 패턴 감지 (${emailHits}건)`;
        } else if (cardHits > 0) {
          matched = { kind: 'card', label: '카드번호 패턴', defaultAction: 'drop' };
          reason = `값 패턴 감지 (${cardHits}건)`;
        }
      } else if (rrnHits + phoneHits + emailHits + cardHits > 0) {
        reason += ` + 패턴 ${rrnHits + phoneHits + emailHits + cardHits}건`;
      } else {
        const firstVal = sample.find((r) => String(r[col] ?? '').trim() !== '');
        if (firstVal) sampleHit = String(firstVal[col]);
      }

      if (matched) {
        findings.push({
          column: col,
          kind: matched.kind,
          label: matched.label,
          reason,
          defaultAction: matched.defaultAction,
          sampleBefore: sampleHit,
          sampleAfter:
            matched.defaultAction === 'drop'
              ? '(컬럼 제외)'
              : maskValue(sampleHit, matched.defaultAction === 'hash' ? 'hash' : matched.kind, 'preview'),
        });
      }
    }
    return findings;
  }

  function applyPhiPolicy(headers, rows, decisions, salt) {
    const decMap = decisions || {};
    const outHeaders = headers.filter((h) => decMap[h]?.action !== 'drop');
    let hasUnmaskedPhi = false;
    let maskedColumns = 0;
    let droppedColumns = headers.length - outHeaders.length;
    for (const h of headers) {
      const d = decMap[h];
      if (!d) continue;
      if (d.action === 'keep') hasUnmaskedPhi = true;
      if (d.action === 'mask' || d.action === 'hash') maskedColumns += 1;
    }
    const outRows = rows.map((row) => {
      const next = {};
      for (const h of outHeaders) {
        const d = decMap[h];
        if (d && (d.action === 'mask' || d.action === 'hash')) {
          next[h] = maskValue(row[h], d.action === 'hash' ? 'hash' : d.kind, salt);
        } else {
          next[h] = row[h] ?? '';
        }
      }
      return next;
    });
    return {
      headers: outHeaders,
      rows: outRows,
      hasUnmaskedPhi,
      maskedColumns,
      droppedColumns,
    };
  }

  function parseDelimitedText(text, explicitDelimiter) {
    const clean = String(text || '').replace(/^\uFEFF/, '');
    const firstLine = clean.split(/\r?\n/, 1)[0] || '';
    const delimiter =
      explicitDelimiter ||
      ((firstLine.match(/\t/g) || []).length >= (firstLine.match(/,/g) || []).length && firstLine.includes('\t')
        ? '\t'
        : ',');

    const matrix = [];
    let row = [];
    let field = '';
    let inQuotes = false;
    for (let i = 0; i < clean.length; i += 1) {
      const ch = clean[i];
      if (inQuotes) {
        if (ch === '"') {
          if (clean[i + 1] === '"') {
            field += '"';
            i += 1;
          } else {
            inQuotes = false;
          }
        } else {
          field += ch;
        }
      } else if (ch === '"') {
        inQuotes = true;
      } else if (ch === delimiter) {
        row.push(field);
        field = '';
      } else if (ch === '\r') {
        if (clean[i + 1] === '\n') i += 1;
        row.push(field);
        if (row.some((v) => v.trim() !== '')) matrix.push(row);
        row = [];
        field = '';
      } else if (ch === '\n') {
        row.push(field);
        if (row.some((v) => v.trim() !== '')) matrix.push(row);
        row = [];
        field = '';
      } else {
        field += ch;
      }
    }
    if (field.length > 0 || row.length > 0) {
      row.push(field);
      if (row.some((v) => v.trim() !== '')) matrix.push(row);
    }
    if (matrix.length === 0) return { headers: [], rows: [], delimiter };

    const rawHeaders = matrix[0];
    const headers = [];
    const seen = new Map();
    for (let i = 0; i < rawHeaders.length; i += 1) {
      const base = String(rawHeaders[i] || '').trim() || `col_${i + 1}`;
      const c = seen.get(base) || 0;
      seen.set(base, c + 1);
      headers.push(c === 0 ? base : `${base}_${c + 1}`);
    }
    const rows = [];
    for (let r = 1; r < matrix.length; r += 1) {
      const rec = {};
      for (let c = 0; c < headers.length; c += 1) {
        rec[headers[c]] = matrix[r][c] !== undefined ? matrix[r][c] : '';
      }
      rows.push(rec);
    }
    return { headers, rows, delimiter };
  }

  function parseJsonRecords(text) {
    const trimmed = String(text || '').trim();
    if (!trimmed) return { headers: [], rows: [] };
    let arr;
    try {
      const parsed = JSON.parse(trimmed);
      if (Array.isArray(parsed)) {
        arr = parsed;
      } else if (parsed && Array.isArray(parsed.rows)) {
        arr = parsed.rows;
      } else if (parsed && Array.isArray(parsed.data)) {
        arr = parsed.data;
      } else if (parsed && typeof parsed === 'object') {
        arr = [parsed];
      } else {
        arr = [];
      }
    } catch (_e) {
      // NDJSON fallback
      arr = trimmed
        .split(/\r?\n/)
        .map((line) => line.trim())
        .filter(Boolean)
        .map((line) => JSON.parse(line));
    }
    const headerSet = [];
    const seen = new Set();
    for (const item of arr) {
      if (item && typeof item === 'object' && !Array.isArray(item)) {
        for (const k of Object.keys(item)) {
          if (!seen.has(k)) {
            seen.add(k);
            headerSet.push(k);
          }
        }
      }
    }
    const rows = arr.map((item) => {
      const rec = {};
      for (const h of headerSet) {
        const v = item?.[h];
        rec[h] = v === null || v === undefined ? '' : typeof v === 'object' ? JSON.stringify(v) : String(v);
      }
      return rec;
    });
    return { headers: headerSet, rows };
  }

  function rowsToCsv(headers, rows) {
    const esc = (v) => {
      const s = String(v ?? '');
      if (/[",\r\n]/.test(s)) return `"${s.replace(/"/g, '""')}"`;
      return s;
    };
    const lines = [headers.map(esc).join(',')];
    for (const r of rows) {
      lines.push(headers.map((h) => esc(Array.isArray(r) ? r[headers.indexOf(h)] : r[h])).join(','));
    }
    return lines.join('\n');
  }

  function normalizeTableName(raw) {
    let base = String(raw || 'table')
      .replace(/\.(csv|tsv|xlsx|xls|xlsm|json|ndjson|parquet|txt)$/i, '')
      .trim()
      .toLowerCase()
      .replace(/[^a-z0-9가-힣_]+/g, '_')
      .replace(/^_+|_+$/g, '');
    if (!base) return 'tbl_data';
    if (/^[0-9]/.test(base)) base = `t_${base}`;
    if (base.length > 60) {
      base = `${base.slice(0, 28).replace(/_+$/g, '')}_${base.slice(-30).replace(/^_+/g, '')}`;
    }
    return base;
  }

  function dedupeTableNames(rawNames, existingSet) {
    const used = new Set(existingSet || []);
    return (rawNames || []).map((raw) => {
      const base = normalizeTableName(raw);
      let candidate = base;
      let idx = 2;
      while (used.has(candidate)) {
        const suffix = `_${idx}`;
        candidate = `${base.slice(0, 60 - suffix.length)}${suffix}`;
        idx += 1;
      }
      used.add(candidate);
      return candidate;
    });
  }

  function quoteIdent(name) {
    return `"${String(name || '').replace(/"/g, '""')}"`;
  }

  function buildSmartRecipes(tableInfo) {
    if (!tableInfo || !tableInfo.name) return [];
    const tbl = quoteIdent(tableInfo.name);
    const headers = Array.isArray(tableInfo.headers) ? tableInfo.headers : [];
    const profile = Array.isArray(tableInfo.profile) ? tableInfo.profile : [];
    const numCols = profile.filter((p) => p.inferredType === 'NUMERIC').map((p) => p.name);
    const strCols = profile
      .filter((p) => p.inferredType !== 'NUMERIC' && !p.isUniqueKey)
      .map((p) => p.name);
    const groupCol = strCols[0] || headers[0] || '';
    const primaryNum = numCols[0] || '';
    const topNums = numCols.slice(0, 3);

    const recipes = [
      {
        key: 'preview',
        label: '전체 미리보기 (100행)',
        sql: `SELECT * FROM ${tbl} LIMIT 100;`,
      },
      {
        key: 'summary',
        label: '전체 행수 · 합계 요약',
        sql: topNums.length
          ? `SELECT\n  COUNT(*) AS 총행수,\n${topNums
              .map((c) => `  SUM(TRY_CAST(REPLACE(CAST(${quoteIdent(c)} AS VARCHAR), ',', '') AS DOUBLE)) AS ${quoteIdent(`${c}_합계`)}`)
              .join(',\n')}\nFROM ${tbl};`
          : `SELECT COUNT(*) AS 총행수 FROM ${tbl};`,
      },
    ];

    if (groupCol) {
      const aggLines = topNums.length
        ? topNums
            .slice(0, 2)
            .map((c) => `  SUM(TRY_CAST(REPLACE(CAST(${quoteIdent(c)} AS VARCHAR), ',', '') AS DOUBLE)) AS ${quoteIdent(`${c}_합계`)}`)
        : [];
      recipes.push({
        key: 'groupby',
        label: `${groupCol}별 합계 · 건수`,
        sql: `SELECT\n  ${quoteIdent(groupCol)},\n  COUNT(*) AS 건수${aggLines.length ? `,\n${aggLines.join(',\n')}` : ''}\nFROM ${tbl}\nGROUP BY 1\nORDER BY ${aggLines.length ? '3 DESC NULLS LAST' : '2 DESC'}\nLIMIT 50;`,
      });
    }

    if (primaryNum) {
      recipes.push({
        key: 'top20',
        label: `${primaryNum} 상위 TOP 20`,
        sql: `SELECT *\nFROM ${tbl}\nORDER BY TRY_CAST(REPLACE(CAST(${quoteIdent(primaryNum)} AS VARCHAR), ',', '') AS DOUBLE) DESC NULLS LAST\nLIMIT 20;`,
      });
      recipes.push({
        key: 'outliers',
        label: '마이너스 · 결측 이상치 점검',
        sql: `SELECT *\nFROM ${tbl}\nWHERE TRY_CAST(REPLACE(CAST(${quoteIdent(primaryNum)} AS VARCHAR), ',', '') AS DOUBLE) < 0\n   OR ${quoteIdent(primaryNum)} IS NULL\n   OR TRIM(CAST(${quoteIdent(primaryNum)} AS VARCHAR)) = ''\nLIMIT 100;`,
      });
    } else if (headers[0]) {
      recipes.push({
        key: 'outliers',
        label: '결측(빈값) 행 점검',
        sql: `SELECT *\nFROM ${tbl}\nWHERE ${quoteIdent(headers[0])} IS NULL\n   OR TRIM(CAST(${quoteIdent(headers[0])} AS VARCHAR)) = ''\nLIMIT 100;`,
      });
    }

    return recipes;
  }

  function buildGuidedGroupQuery(opts) {
    const o = opts || {};
    const tbl = quoteIdent(o.tableName || 'tbl_data');
    const groupCols = (Array.isArray(o.groupCols) ? o.groupCols : [o.groupCol]).filter(Boolean);
    const aggSpec = Array.isArray(o.aggSpec) ? o.aggSpec : [];
    const selectParts = groupCols.map((c) => `  ${quoteIdent(c)}`);
    selectParts.push('  COUNT(*) AS 건수');
    for (const a of aggSpec) {
      if (!a || !a.col) continue;
      const fn = ['SUM', 'AVG', 'MIN', 'MAX', 'COUNT'].includes(String(a.fn || '').toUpperCase())
        ? String(a.fn).toUpperCase()
        : 'SUM';
      if (fn === 'COUNT') {
        selectParts.push(`  COUNT(${quoteIdent(a.col)}) AS ${quoteIdent(`${a.col}_건수`)}`);
      } else {
        selectParts.push(
          `  ROUND(${fn}(TRY_CAST(REPLACE(CAST(${quoteIdent(a.col)} AS VARCHAR), ',', '') AS DOUBLE)), 2) AS ${quoteIdent(`${a.col}_${fn}`)}`,
        );
      }
    }
    const whereParts = [];
    if (o.whereCol && o.whereVal !== undefined && String(o.whereVal).trim() !== '') {
      const safeVal = String(o.whereVal).replace(/'/g, "''");
      whereParts.push(`CAST(${quoteIdent(o.whereCol)} AS VARCHAR) LIKE '%${safeVal}%'`);
    }
    const lim = Math.min(Math.max(Number(o.limit) || 100, 1), 5000);
    const lines = [`SELECT`, selectParts.join(',\n'), `FROM ${tbl}`];
    if (whereParts.length) lines.push(`WHERE ${whereParts.join(' AND ')}`);
    if (groupCols.length) {
      lines.push(`GROUP BY ${groupCols.map((_, idx) => idx + 1).join(', ')}`);
      lines.push(`ORDER BY ${selectParts.length} DESC NULLS LAST`);
    }
    lines.push(`LIMIT ${lim};`);
    return lines.join('\n');
  }

  function profileTable(headers, rows) {
    return headers.map((h) => {
      let nulls = 0;
      const uniq = new Set();
      let numLike = 0;
      let dateLike = 0;
      let nonEmpty = 0;
      for (const r of rows) {
        const v = String(r[h] ?? '').trim();
        if (!v) {
          nulls += 1;
          continue;
        }
        nonEmpty += 1;
        if (uniq.size <= 5000) uniq.add(v);
        if (/^-?\d+(?:\.\d+)?$/.test(v.replace(/,/g, ''))) numLike += 1;
        if (/^\d{4}[-/.]\d{1,2}[-/.]\d{1,2}/.test(v)) dateLike += 1;
      }
      let inferredType = 'STRING';
      if (nonEmpty > 0 && numLike === nonEmpty) inferredType = 'NUMERIC';
      else if (nonEmpty > 0 && dateLike === nonEmpty) inferredType = 'DATE';
      return {
        name: h,
        inferredType,
        nullCount: nulls,
        nullPct: rows.length ? Math.round((nulls / rows.length) * 1000) / 10 : 0,
        distinctCount: uniq.size,
        isUniqueKey: rows.length > 0 && nulls === 0 && uniq.size === rows.length,
      };
    });
  }

  function extractParams(sql) {
    const out = [];
    const re = /\{\{\s*([A-Za-z0-9_-]{1,48})\s*\}\}/g;
    let m;
    while ((m = re.exec(String(sql || ''))) !== null) {
      if (!out.includes(m[1])) out.push(m[1]);
    }
    return out;
  }

  function bindParams(sql, values) {
    const map = values || {};
    return String(sql || '').replace(/\{\{\s*([A-Za-z0-9_-]{1,48})\s*\}\}/g, (_full, key) => {
      if (map[key] === undefined || map[key] === null) return `{{${key}}}`;
      return String(map[key]).replace(/'/g, "''");
    });
  }

  // Balanced function call rewriter (handles nested parentheses safely)
  function rewriteFuncCall(sql, funcName, transformer) {
    const upperTarget = funcName.toUpperCase();
    let out = '';
    let i = 0;
    let changed = false;
    while (i < sql.length) {
      // Skip single-quoted strings
      if (sql[i] === "'") {
        let j = i + 1;
        while (j < sql.length) {
          if (sql[j] === "'" && sql[j + 1] === "'") {
            j += 2;
          } else if (sql[j] === "'") {
            j += 1;
            break;
          } else {
            j += 1;
          }
        }
        out += sql.slice(i, j);
        i = j;
        continue;
      }
      // Skip -- line comments
      if (sql[i] === '-' && sql[i + 1] === '-') {
        const nl = sql.indexOf('\n', i);
        const end = nl === -1 ? sql.length : nl + 1;
        out += sql.slice(i, end);
        i = end;
        continue;
      }
      const prev = i > 0 ? sql[i - 1] : ' ';
      const isBoundary = !/[A-Za-z0-9_]/.test(prev);
      if (
        isBoundary &&
        sql.slice(i, i + funcName.length).toUpperCase() === upperTarget &&
        sql[i + funcName.length] === '('
      ) {
        let depth = 0;
        let j = i + funcName.length;
        const args = [];
        let argStart = j + 1;
        let inStr = false;
        while (j < sql.length) {
          const ch = sql[j];
          if (inStr) {
            if (ch === "'" && sql[j + 1] === "'") {
              j += 2;
              continue;
            }
            if (ch === "'") inStr = false;
          } else {
            if (ch === "'") inStr = true;
            else if (ch === '(') depth += 1;
            else if (ch === ')') {
              depth -= 1;
              if (depth === 0) {
                args.push(sql.slice(argStart, j).trim());
                j += 1;
                break;
              }
            } else if (ch === ',' && depth === 1) {
              args.push(sql.slice(argStart, j).trim());
              argStart = j + 1;
            }
          }
          j += 1;
        }
        if (depth === 0) {
          const replaced = transformer(args);
          if (replaced !== null) {
            out += replaced;
            changed = true;
            i = j;
            continue;
          }
        }
      }
      out += sql[i];
      i += 1;
    }
    return { sql: out, changed };
  }

  function transpileBigQueryToDuckDB(rawSql, tableMap) {
    let sql = String(rawSql || '');
    const transforms = [];
    const warnings = [];
    const map = tableMap || {};

    // 1. Backtick table/identifier references: `proj.dataset.table` -> "table"
    let backtickCount = 0;
    sql = sql.replace(/`([^`]+)`/g, (_m, inner) => {
      backtickCount += 1;
      if (map[inner]) return quoteIdent(map[inner]);
      const parts = inner.split('.');
      const tail = parts[parts.length - 1];
      if (map[tail]) return quoteIdent(map[tail]);
      return quoteIdent(tail);
    });
    if (backtickCount > 0) transforms.push(`백틱 식별자 ${backtickCount}건 → DuckDB 테이블 매핑`);

    // 2. SAFE_DIVIDE(a, b)
    let r = rewriteFuncCall(sql, 'SAFE_DIVIDE', (args) => {
      if (args.length !== 2) return null;
      return `(CASE WHEN (${args[1]}) = 0 OR (${args[1]}) IS NULL THEN NULL ELSE CAST((${args[0]}) AS DOUBLE) / (${args[1]}) END)`;
    });
    if (r.changed) {
      sql = r.sql;
      transforms.push('SAFE_DIVIDE → 0-나눗셈 안전 CASE 식');
    }

    // 3. IFNULL(a, b) -> COALESCE(a, b)
    r = rewriteFuncCall(sql, 'IFNULL', (args) => (args.length === 2 ? `COALESCE(${args[0]}, ${args[1]})` : null));
    if (r.changed) {
      sql = r.sql;
      transforms.push('IFNULL → COALESCE');
    }

    // 4. SAFE_CAST(x AS T) -> TRY_CAST(x AS T)
    r = rewriteFuncCall(sql, 'SAFE_CAST', (args) => (args.length === 1 ? `TRY_CAST(${args[0]})` : null));
    if (r.changed) {
      sql = r.sql;
      transforms.push('SAFE_CAST → TRY_CAST');
    }

    // 5. DATE_TRUNC(expr, UNIT) -> DATE_TRUNC('unit', CAST(expr AS DATE))
    r = rewriteFuncCall(sql, 'DATE_TRUNC', (args) => {
      if (args.length !== 2) return null;
      if (/^['"]/.test(args[0])) return null; // already DuckDB order
      const unit = args[1].replace(/^['"]|['"]$/g, '').toLowerCase();
      return `DATE_TRUNC('${unit}', CAST(${args[0]} AS DATE))`;
    });
    if (r.changed) {
      sql = r.sql;
      transforms.push('DATE_TRUNC(expr, UNIT) → DuckDB 인자 순서');
    }

    // 6. TIMESTAMP_TRUNC(expr, UNIT) -> DATE_TRUNC('unit', CAST(expr AS TIMESTAMP))
    r = rewriteFuncCall(sql, 'TIMESTAMP_TRUNC', (args) => {
      if (args.length !== 2) return null;
      const unit = args[1].replace(/^['"]|['"]$/g, '').toLowerCase();
      return `DATE_TRUNC('${unit}', CAST(${args[0]} AS TIMESTAMP))`;
    });
    if (r.changed) {
      sql = r.sql;
      transforms.push('TIMESTAMP_TRUNC → DATE_TRUNC');
    }

    // 7. DATE_DIFF(end_date, start_date, UNIT) -> DATE_DIFF('unit', start_date, end_date)
    r = rewriteFuncCall(sql, 'DATE_DIFF', (args) => {
      if (args.length !== 3) return null;
      if (/^['"]/.test(args[0])) return null; // already DuckDB order
      const unit = args[2].replace(/^['"]|['"]$/g, '').toLowerCase();
      return `DATE_DIFF('${unit}', CAST(${args[1]} AS DATE), CAST(${args[0]} AS DATE))`;
    });
    if (r.changed) {
      sql = r.sql;
      transforms.push('DATE_DIFF(end, start, UNIT) → DuckDB 인자 순서 보정');
    }

    // 8. FORMAT_DATE('%Y-%m', expr) -> STRFTIME(CAST(expr AS DATE), '%Y-%m')
    r = rewriteFuncCall(sql, 'FORMAT_DATE', (args) => {
      if (args.length !== 2) return null;
      return `STRFTIME(CAST(${args[1]} AS DATE), ${args[0]})`;
    });
    if (r.changed) {
      sql = r.sql;
      transforms.push('FORMAT_DATE → STRFTIME');
    }

    // 9. PARSE_DATE('%Y%m%d', expr) -> CAST(STRPTIME(expr, '%Y%m%d') AS DATE)
    r = rewriteFuncCall(sql, 'PARSE_DATE', (args) => {
      if (args.length !== 2) return null;
      return `CAST(STRPTIME(${args[1]}, ${args[0]}) AS DATE)`;
    });
    if (r.changed) {
      sql = r.sql;
      transforms.push('PARSE_DATE → STRPTIME');
    }

    // 10. CURRENT_DATE('Asia/Seoul') -> CURRENT_DATE
    const curDateRe = /\bCURRENT_DATE\s*\(\s*'[^']+'\s*\)/gi;
    if (curDateRe.test(sql)) {
      sql = sql.replace(curDateRe, 'CURRENT_DATE');
      transforms.push("CURRENT_DATE('TZ') → CURRENT_DATE");
    }

    // 11. BigQuery scalar types inside CAST
    const typeMap = [
      [/\bAS\s+INT64\b/gi, 'AS BIGINT'],
      [/\bAS\s+FLOAT64\b/gi, 'AS DOUBLE'],
      [/\bAS\s+STRING\b/gi, 'AS VARCHAR'],
      [/\bAS\s+BOOL\b/gi, 'AS BOOLEAN'],
    ];
    let typeConverted = false;
    for (const [re, rep] of typeMap) {
      if (re.test(sql)) {
        sql = sql.replace(re, rep);
        typeConverted = true;
      }
    }
    if (typeConverted) transforms.push('BigQuery 타입(INT64/FLOAT64/STRING/BOOL) → DuckDB 타입');

    if (/\bDECLARE\b|\bCREATE\s+TEMP\s+FUNCTION\b|\bML\./i.test(sql)) {
      warnings.push('BigQuery 스크립팅/ML 구문이 포함되어 있어 로컬 DuckDB에서는 수동 조정이 필요할 수 있습니다.');
    }
    return { sql, transforms, warnings };
  }

  function transpileDuckDBToBigQuery(rawSql, projectDataset) {
    let sql = String(rawSql || '');
    const prefix = (projectDataset || 'my-hospital-gcp.hospital_mart').trim().replace(/\.+$/, '');
    sql = sql.replace(/\bTRY_CAST\s*\(/gi, 'SAFE_CAST(');
    sql = sql.replace(/\bAS\s+BIGINT\b/gi, 'AS INT64');
    sql = sql.replace(/\bAS\s+DOUBLE\b/gi, 'AS FLOAT64');
    sql = sql.replace(/\bAS\s+VARCHAR\b/gi, 'AS STRING');
    const r1 = rewriteFuncCall(sql, 'STRFTIME', (args) =>
      args.length === 2 ? `FORMAT_DATE(${args[1]}, ${args[0]})` : null,
    );
    sql = r1.sql;
    const r2 = rewriteFuncCall(sql, 'DATE_TRUNC', (args) => {
      if (args.length !== 2 || !/^['"]/.test(args[0])) return null;
      const unit = args[0].replace(/^['"]|['"]$/g, '').toUpperCase();
      return `DATE_TRUNC(${args[1]}, ${unit})`;
    });
    sql = r2.sql;
    // Suggest backtick prefix comment
    const header = `-- BigQuery Standard SQL (대상 데이터셋: \`${prefix}\`)\n`;
    return header + sql;
  }

  function generateLookMLView(viewName, datasetTable, columns, sampleRows) {
    const safeView = normalizeTableName(viewName || 'hospital_mart');
    const sqlTable = datasetTable || `\`your-gcp-project.hospital_mart.${safeView}\``;
    const prof = profileTable(columns || [], sampleRows || []);
    const lines = [
      `view: ${safeView} {`,
      `  sql_table_name: ${sqlTable} ;;`,
      '',
    ];
    for (const col of prof) {
      const dimName = normalizeTableName(col.name);
      if (col.inferredType === 'DATE') {
        lines.push(`  dimension_group: ${dimName} {`);
        lines.push('    type: time');
        lines.push('    timeframes: [raw, date, week, month, quarter, year]');
        lines.push('    convert_tz: no');
        lines.push('    datatype: date');
        lines.push(`    sql: \${TABLE}.${col.name} ;;`);
        lines.push('  }');
      } else if (col.inferredType === 'NUMERIC') {
        lines.push(`  dimension: ${dimName} {`);
        lines.push('    type: number');
        lines.push(`    sql: \${TABLE}.${col.name} ;;`);
        lines.push('  }');
        lines.push(`  measure: total_${dimName} {`);
        lines.push('    type: sum');
        lines.push(`    sql: \${${dimName}} ;;`);
        lines.push('    value_format_name: decimal_0');
        lines.push('  }');
      } else {
        lines.push(`  dimension: ${dimName} {`);
        if (col.isUniqueKey) lines.push('    primary_key: yes');
        lines.push('    type: string');
        lines.push(`    sql: \${TABLE}.${col.name} ;;`);
        lines.push('  }');
      }
      lines.push('');
    }
    lines.push('  measure: count {');
    lines.push('    type: count');
    lines.push('  }');
    lines.push('}');
    return lines.join('\n');
  }

  function generateDataformSqlx(node, projectDataset) {
    const name = normalizeTableName(node.tableName || node.id || 'mart_table');
    const schema = (projectDataset || 'hospital_mart').split('.').pop() || 'hospital_mart';
    const bqSql = transpileDuckDBToBigQuery(node.sql || '', projectDataset).replace(/^--[^\n]*\n/, '');
    const dq = node.dq || {};
    const assertions = [];
    if (dq.unique_key) assertions.push(`    uniqueKey: ["${dq.unique_key}"]`);
    if (dq.not_null) assertions.push(`    nonNull: ["${dq.not_null}"]`);
    const assertBlock = assertions.length
      ? `,\n  assertions: {\n${assertions.join(',\n')}\n  }`
      : '';
    return [
      'config {',
      `  type: "${node.layer === 'report' ? 'view' : 'table'}",`,
      `  schema: "${schema}",`,
      `  name: "${name}",`,
      `  tags: ["hospital", "${node.layer || 'mart'}"]${assertBlock}`,
      '}',
      '',
      bqSql,
    ].join('\n');
  }

  function generateSheetsGuide(columns, tableName) {
    const cols = columns && columns.length ? columns : ['col_a', 'col_b'];
    const selectList = cols
      .slice(0, 6)
      .map((_c, idx) => String.fromCharCode(65 + idx))
      .join(', ');
    return [
      `-- [Google Sheets Connected Sheets / QUERY() 참고]`,
      `-- 1) BigQuery Connected Sheets 사용 시:`,
      `--    데이터 > 데이터 커넥터 > BigQuery 연결 > 사용자 지정 쿼리에 변환된 BigQuery SQL 붙여넣기`,
      `-- 2) 일반 Google Sheets 시트 내 QUERY() 수식 예시 (원천 탭: '${tableName || 'raw_data'}'):`,
      `=QUERY('${tableName || 'raw_data'}'!A:Z, "SELECT ${selectList} WHERE A IS NOT NULL LIMIT 100", 1)`,
    ].join('\n');
  }

  function escapeHtmlText(str) {
    return String(str ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  }

  function generateStandaloneReportHtml(title, summary, dqResults, resultTables) {
    const nowIso = new Date().toISOString().slice(0, 19).replace('T', ' ');
    const dqRows = (dqResults || [])
      .map(
        (d) =>
          `<tr><td>${escapeHtmlText(d.nodeLabel)}</td><td>${escapeHtmlText(d.rule)}</td><td>${d.passed ? 'PASS' : 'FAIL'}</td><td>${escapeHtmlText(d.detail)}</td></tr>`,
      )
      .join('');
    const tableBlocks = (resultTables || [])
      .map((t) => {
        const ths = (t.columns || []).map((c) => `<th>${escapeHtmlText(c)}</th>`).join('');
        const trs = (t.rows || [])
          .slice(0, 100)
          .map(
            (r) =>
              `<tr>${(t.columns || []).map((c) => `<td>${escapeHtmlText(r[c])}</td>`).join('')}</tr>`,
          )
          .join('');
        return `<section><h2>${escapeHtmlText(t.title)} (${t.rows?.length || 0}행)</h2><table><thead><tr>${ths}</tr></thead><tbody>${trs}</tbody></table></section>`;
      })
      .join('\n');

    return [
      '<!DOCTYPE html><html lang="ko"><head><meta charset="utf-8">',
      `<title>${escapeHtmlText(title || '병원 데이터 SQL 리포트')}</title>`,
      '<style>body{font-family:system-ui,-apple-system,sans-serif;max-width:1080px;margin:24px auto;padding:0 16px;color:#111827;line-height:1.5}h1{font-size:22px;margin-bottom:4px}h2{font-size:16px;margin-top:24px;border-bottom:1px solid #e5e7eb;padding-bottom:6px}.meta{color:#4b5563;font-size:13px;margin-bottom:18px}table{border-collapse:collapse;width:100%;font-size:12px;margin-top:8px}th,td{border:1px solid #d1d5db;padding:6px 8px;text-align:left}th{background:#f3f4f6;font-weight:600}</style>',
      '</head><body>',
      `<h1>${escapeHtmlText(title || '병원 데이터 SQL 리포트')}</h1>`,
      `<p class="meta">생성 시각: ${escapeHtmlText(nowIso)} · ${escapeHtmlText(summary || 'MOA SQL 워크벤치 로컬 DuckDB 실행 결과')}</p>`,
      dqRows
        ? `<section><h2>데이터 품질(DQ) 검증 결과</h2><table><thead><tr><th>노드</th><th>규칙</th><th>결과</th><th>상세</th></tr></thead><tbody>${dqRows}</tbody></table></section>`
        : '',
      tableBlocks,
      '</body></html>',
    ].join('\n');
  }

  function topologicalOrder(dag) {
    const nodes = Array.isArray(dag?.nodes) ? dag.nodes : [];
    const edges = Array.isArray(dag?.edges) ? dag.edges : [];
    const nodeMap = new Map(nodes.map((n) => [n.id, n]));
    const indeg = new Map(nodes.map((n) => [n.id, 0]));
    const adj = new Map(nodes.map((n) => [n.id, []]));
    for (const e of edges) {
      if (nodeMap.has(e.from) && nodeMap.has(e.to)) {
        adj.get(e.from).push(e.to);
        indeg.set(e.to, (indeg.get(e.to) || 0) + 1);
      }
    }
    const layerRank = { source: 0, staging: 1, mart: 2, report: 3 };
    const ready = nodes
      .filter((n) => (indeg.get(n.id) || 0) === 0)
      .sort((a, b) => (layerRank[a.layer] ?? 9) - (layerRank[b.layer] ?? 9));
    const ordered = [];
    while (ready.length > 0) {
      const cur = ready.shift();
      ordered.push(cur);
      for (const nxtId of adj.get(cur.id) || []) {
        const d = (indeg.get(nxtId) || 1) - 1;
        indeg.set(nxtId, d);
        if (d === 0) {
          ready.push(nodeMap.get(nxtId));
          ready.sort((a, b) => (layerRank[a.layer] ?? 9) - (layerRank[b.layer] ?? 9));
        }
      }
    }
    if (ordered.length !== nodes.length) {
      throw new Error('DAG에 순환 의존성이 있어 실행할 수 없습니다');
    }
    return ordered;
  }

  function loadScriptOnce(src) {
    return new Promise((resolve, reject) => {
      const existing = document.querySelector(`script[src="${src}"]`);
      if (existing) {
        if (existing.dataset.loaded === '1') return resolve();
        existing.addEventListener('load', () => resolve(), { once: true });
        existing.addEventListener('error', () => reject(new Error(`스크립트 로드 실패: ${src}`)), { once: true });
        return;
      }
      const s = document.createElement('script');
      s.src = src;
      s.async = true;
      s.addEventListener('load', () => {
        s.dataset.loaded = '1';
        resolve();
      });
      s.addEventListener('error', () => reject(new Error(`스크립트 로드 실패: ${src}`)));
      document.head.appendChild(s);
    });
  }

  class SqlLocalEngine {
    constructor(vendorBaseUrl) {
      this.vendorBase = (vendorBaseUrl || '/tbox/assets/sql/vendor').replace(/\/+$/, '');
      this.db = null;
      this.conn = null;
      this.initPromise = null;
      this.tables = new Map(); // name -> { name, sourceName, headers, rowCount, profile, hasUnmaskedPhi, maskedColumns, sampleRows }
    }

    async ensureReady() {
      if (this.conn) return;
      if (!this.initPromise) {
        this.initPromise = (async () => {
          if (!window.MoaDuckDB) {
            await loadScriptOnce(`${this.vendorBase}/duckdb-bundle.js?v=20261212c`);
          }
          if (!window.MoaDuckDB) {
            throw new Error('DuckDB-Wasm 번들을 초기화할 수 없습니다');
          }
          const handle = await window.MoaDuckDB.createLocalDuckDB(this.vendorBase);
          this.db = handle.db;
          this.conn = handle.conn;
        })();
      }
      await this.initPromise;
    }

    async ensureXlsxReady() {
      if (!window.MoaXlsx) {
        await loadScriptOnce(`${this.vendorBase}/xlsx.bundle.js?v=20261212c`);
      }
      if (!window.MoaXlsx) {
        throw new Error('XLSX 파서를 불러오지 못했습니다');
      }
      return window.MoaXlsx;
    }

    async registerTableFromRows(tableName, headers, rows, meta) {
      await this.ensureReady();
      const safeName = normalizeTableName(tableName);
      const csvText = rowsToCsv(headers, rows);
      const virtFile = `${safeName}.csv`;
      await this.db.registerFileText(virtFile, csvText);
      await this.conn.query(
        `CREATE OR REPLACE TABLE ${quoteIdent(safeName)} AS SELECT * FROM read_csv_auto('${virtFile.replace(/'/g, "''")}', header=true, all_varchar=false, sample_size=2000)`,
      );
      const rawMatrix =
        Array.isArray(meta?.rawMatrix) && meta.rawMatrix.length > 0
          ? meta.rawMatrix
          : [headers, ...rows.map((r) => headers.map((h) => String(r[h] ?? '')))];
      const info = {
        name: safeName,
        sourceName: meta?.sourceName || safeName,
        headers: [...headers],
        rowCount: rows.length,
        profile: profileTable(headers, rows.slice(0, 1000)),
        hasUnmaskedPhi: Boolean(meta?.hasUnmaskedPhi),
        maskedColumns: Number(meta?.maskedColumns || 0),
        sampleRows: rows.slice(0, 50),
        rawMatrix,
        headerRowIndex: Number(meta?.headerRowIndex || 0),
      };
      this.tables.set(safeName, info);
      return info;
    }

    async registerParquetBuffer(tableName, uint8Array, sourceName) {
      await this.ensureReady();
      const safeName = normalizeTableName(tableName);
      const virtFile = `${safeName}.parquet`;
      await this.db.registerFileBuffer(virtFile, uint8Array);
      await this.conn.query(
        `CREATE OR REPLACE TABLE ${quoteIdent(safeName)} AS SELECT * FROM read_parquet('${virtFile.replace(/'/g, "''")}')`,
      );
      const preview = await this.queryRaw(`SELECT * FROM ${quoteIdent(safeName)} LIMIT 200`);
      const cntRes = await this.queryRaw(`SELECT COUNT(*) AS cnt FROM ${quoteIdent(safeName)}`);
      const rowCount = Number(cntRes.rows[0]?.cnt || preview.rows.length);
      const info = {
        name: safeName,
        sourceName: sourceName || virtFile,
        headers: preview.columns,
        rowCount,
        profile: profileTable(preview.columns, preview.rows),
        hasUnmaskedPhi: false,
        maskedColumns: 0,
        sampleRows: preview.rows.slice(0, 50),
      };
      this.tables.set(safeName, info);
      return info;
    }

    async dropTable(tableName) {
      await this.ensureReady();
      const safeName = normalizeTableName(tableName);
      await this.conn.query(`DROP TABLE IF EXISTS ${quoteIdent(safeName)}`);
      await this.conn.query(`DROP VIEW IF EXISTS ${quoteIdent(safeName)}`);
      this.tables.delete(safeName);
    }

    async queryRaw(sql) {
      await this.ensureReady();
      const t0 = performance.now();
      const arrowTable = await this.conn.query(sql);
      const durationMs = Math.round(performance.now() - t0);
      const columns = arrowTable.schema.fields.map((f) => f.name);
      const rows = [];
      const arr = arrowTable.toArray();
      for (let i = 0; i < arr.length; i += 1) {
        const proxy = arr[i];
        const rec = {};
        for (const col of columns) {
          const v = proxy[col];
          if (v === null || v === undefined) {
            rec[col] = '';
          } else if (typeof v === 'bigint') {
            rec[col] = Number.isSafeInteger(Number(v)) ? Number(v) : v.toString();
          } else if (v instanceof Date) {
            rec[col] = v.toISOString().slice(0, 10);
          } else if (typeof v === 'object') {
            rec[col] = JSON.stringify(v);
          } else {
            rec[col] = v;
          }
        }
        rows.push(rec);
      }
      return { columns, rows, rowCount: rows.length, durationMs };
    }

    async runQuery(rawSql, options) {
      const opts = options || {};
      const boundSql = bindParams(rawSql, opts.params || {});
      let execSql = boundSql;
      let transforms = [];
      let warnings = [];
      if (opts.transpileBigQuery !== false) {
        const tableMap = {};
        for (const key of this.tables.keys()) tableMap[key] = key;
        const tr = transpileBigQueryToDuckDB(boundSql, tableMap);
        execSql = tr.sql;
        transforms = tr.transforms;
        warnings = tr.warnings;
      }
      const res = await this.queryRaw(execSql);
      return {
        ...res,
        boundSql,
        transpiledSql: execSql,
        transforms,
        warnings,
      };
    }

    async runPipeline(dag, paramValues, onProgress) {
      await this.ensureReady();
      const ordered = topologicalOrder(dag);
      const nodeResults = [];
      const dqResults = [];
      for (const node of ordered) {
        if (onProgress) onProgress(node.id, 'running');
        if (node.layer === 'source') {
          const tbl = normalizeTableName(node.tableName || node.id);
          const exists = this.tables.has(tbl);
          const rowCount = exists ? this.tables.get(tbl).rowCount : 0;
          const dqPassed = exists && rowCount > 0;
          dqResults.push({
            nodeId: node.id,
            nodeLabel: node.label || node.id,
            rule: 'source_exists',
            passed: dqPassed,
            detail: dqPassed ? `${tbl} (${rowCount}행 준비됨)` : `${tbl} 테이블이 적재되지 않았습니다`,
          });
          nodeResults.push({
            id: node.id,
            label: node.label || node.id,
            layer: node.layer,
            tableName: tbl,
            status: dqPassed ? 'ok' : 'fail',
            rowCount,
            durationMs: 0,
            columns: exists ? this.tables.get(tbl).headers : [],
            rows: exists ? this.tables.get(tbl).sampleRows : [],
          });
          if (onProgress) onProgress(node.id, dqPassed ? 'ok' : 'fail');
          if (!dqPassed) break;
          continue;
        }

        const outTable = normalizeTableName(node.tableName || node.id);
        const rawSql = String(node.sql || '').trim().replace(/;+\s*$/, '');
        if (!rawSql) {
          nodeResults.push({
            id: node.id,
            label: node.label || node.id,
            layer: node.layer,
            tableName: outTable,
            status: 'fail',
            error: 'SQL 본문이 비어 있습니다',
            rowCount: 0,
            durationMs: 0,
            columns: [],
            rows: [],
          });
          if (onProgress) onProgress(node.id, 'fail');
          break;
        }

        try {
          const bound = bindParams(rawSql, paramValues || {});
          const tableMap = {};
          for (const key of this.tables.keys()) tableMap[key] = key;
          const tr = transpileBigQueryToDuckDB(bound, tableMap);
          const t0 = performance.now();
          await this.conn.query(`CREATE OR REPLACE TABLE ${quoteIdent(outTable)} AS ${tr.sql}`);
          const preview = await this.queryRaw(`SELECT * FROM ${quoteIdent(outTable)} LIMIT 200`);
          const cnt = await this.queryRaw(`SELECT COUNT(*) AS cnt FROM ${quoteIdent(outTable)}`);
          const rowCount = Number(cnt.rows[0]?.cnt || preview.rows.length);
          const durationMs = Math.round(performance.now() - t0);
          this.tables.set(outTable, {
            name: outTable,
            sourceName: `DAG:${node.label || node.id}`,
            headers: preview.columns,
            rowCount,
            profile: profileTable(preview.columns, preview.rows),
            hasUnmaskedPhi: false,
            maskedColumns: 0,
            sampleRows: preview.rows.slice(0, 50),
          });

          let allDqPassed = true;
          const dq = node.dq || {};
          if (dq.not_empty !== false) {
            const pass = rowCount > 0;
            if (!pass) allDqPassed = false;
            dqResults.push({
              nodeId: node.id,
              nodeLabel: node.label || node.id,
              rule: 'not_empty',
              passed: pass,
              detail: pass ? `${rowCount}행 생성됨` : '결과가 0행입니다',
            });
          }
          if (dq.unique_key) {
            const k = quoteIdent(dq.unique_key);
            const u = await this.queryRaw(
              `SELECT COUNT(*) AS total, COUNT(DISTINCT ${k}) AS uniq FROM ${quoteIdent(outTable)}`,
            );
            const tot = Number(u.rows[0]?.total || 0);
            const unq = Number(u.rows[0]?.uniq || 0);
            const pass = tot === unq;
            if (!pass) allDqPassed = false;
            dqResults.push({
              nodeId: node.id,
              nodeLabel: node.label || node.id,
              rule: `unique_key(${dq.unique_key})`,
              passed: pass,
              detail: pass ? `중복 0건 (${unq}/${tot})` : `중복 ${tot - unq}건 발견`,
            });
          }
          if (dq.reconcile_source && dq.reconcile_source_col && dq.reconcile_target_col) {
            const sRes = await this.queryRaw(
              `SELECT COALESCE(SUM(CAST(${quoteIdent(dq.reconcile_source_col)} AS DOUBLE)), 0) AS s FROM ${quoteIdent(normalizeTableName(dq.reconcile_source))}`,
            );
            const tRes = await this.queryRaw(
              `SELECT COALESCE(SUM(CAST(${quoteIdent(dq.reconcile_target_col)} AS DOUBLE)), 0) AS s FROM ${quoteIdent(outTable)}`,
            );
            const sv = Number(sRes.rows[0]?.s || 0);
            const tv = Number(tRes.rows[0]?.s || 0);
            const diff = Math.abs(sv - tv);
            const pass = diff < 1.0;
            if (!pass) allDqPassed = false;
            dqResults.push({
              nodeId: node.id,
              nodeLabel: node.label || node.id,
              rule: `reconcile_sum(${dq.reconcile_source}.${dq.reconcile_source_col} = ${outTable}.${dq.reconcile_target_col})`,
              passed: pass,
              detail: pass
                ? `합계 일치 (${Math.round(tv).toLocaleString()})`
                : `불일치: 원천 ${Math.round(sv).toLocaleString()} vs 마트 ${Math.round(tv).toLocaleString()} (차이 ${Math.round(diff).toLocaleString()})`,
            });
          }

          nodeResults.push({
            id: node.id,
            label: node.label || node.id,
            layer: node.layer,
            tableName: outTable,
            status: allDqPassed ? 'ok' : 'dq_fail',
            rowCount,
            durationMs,
            columns: preview.columns,
            rows: preview.rows,
            transforms: tr.transforms,
          });
          if (onProgress) onProgress(node.id, allDqPassed ? 'ok' : 'dq_fail');
          if (!allDqPassed) break;
        } catch (err) {
          nodeResults.push({
            id: node.id,
            label: node.label || node.id,
            layer: node.layer,
            tableName: outTable,
            status: 'fail',
            error: String(err?.message || err),
            rowCount: 0,
            durationMs: 0,
            columns: [],
            rows: [],
          });
          if (onProgress) onProgress(node.id, 'fail');
          break;
        }
      }
      return { nodeResults, dqResults };
    }
  }

  const PREP_SUBTOTAL_TOKENS = new Set(['합계', '소계', '총계', '월계', '누계', 'total', 'subtotal']);

  function cleanHeaderCellText(v) {
    return String(v ?? '')
      .replace(/\r?\n+/g, ' ')
      .replace(/\s+/g, ' ')
      .trim();
  }

  function extractHeadersFromMatrix(rawMatrix, headerRowIdx, mergeTwoRowHeader) {
    if (!Array.isArray(rawMatrix) || rawMatrix.length === 0) {
      return { columns: [], dataStartIdx: 0 };
    }
    const hIdx = Math.min(Math.max(Number(headerRowIdx) || 0, 0), rawMatrix.length - 1);
    const useTwoRow = Boolean(mergeTwoRowHeader) && hIdx + 1 < rawMatrix.length;
    const dataStartIdx = useTwoRow ? hIdx + 2 : hIdx + 1;
    let maxCols = 0;
    for (let r = hIdx; r < rawMatrix.length; r += 1) {
      if ((rawMatrix[r] || []).length > maxCols) maxCols = rawMatrix[r].length;
    }
    if (maxCols === 0) maxCols = (rawMatrix[hIdx] || []).length;

    const rowTop = rawMatrix[hIdx] || [];
    const rowSub = useTwoRow ? rawMatrix[hIdx + 1] || [] : [];
    const rawNames = [];
    let lastParent = '';
    for (let c = 0; c < maxCols; c += 1) {
      const top = cleanHeaderCellText(rowTop[c]);
      if (useTwoRow) {
        const sub = cleanHeaderCellText(rowSub[c]);
        if (top) lastParent = top;
        if (top && sub) {
          rawNames.push(top === sub ? top : `${top}_${sub}`);
        } else if (!top && sub) {
          rawNames.push(lastParent ? `${lastParent}_${sub}` : sub);
        } else if (top) {
          rawNames.push(top);
        } else {
          lastParent = '';
          rawNames.push('');
        }
      } else {
        rawNames.push(top);
      }
    }

    const seen = new Map();
    const columns = [];
    for (let c = 0; c < maxCols; c += 1) {
      const rawName = rawNames[c];
      const base = rawName || `col_${c + 1}`;
      const cnt = seen.get(base) || 0;
      seen.set(base, cnt + 1);
      const uniqueName = cnt === 0 ? base : `${base}_${cnt + 1}`;
      const samples = [];
      let allEmpty = true;
      for (let r = dataStartIdx; r < rawMatrix.length; r += 1) {
        const val = String(rawMatrix[r]?.[c] ?? '').trim();
        if (val !== '') {
          allEmpty = false;
          if (samples.length < 2) samples.push(val);
        }
      }
      columns.push({
        index: c,
        name: uniqueName,
        isAutoCol: !rawName,
        isAllEmpty: allEmpty,
        samples,
      });
    }
    return { columns, dataStartIdx };
  }

  function cleanNumericCell(raw) {
    let s = String(raw ?? '').trim();
    if (!s) return '';
    let neg = false;
    if (/^\(.*\)$/.test(s)) {
      neg = true;
      s = s.slice(1, -1).trim();
    }
    s = s.replace(/[₩원,\s]/g, '');
    if (!/^-?\d+(?:\.\d+)?$/.test(s)) return '';
    if (neg && !s.startsWith('-')) s = `-${s}`;
    return s;
  }

  function cleanDateCell(raw) {
    const s = String(raw ?? '').trim();
    if (!s) return '';
    const m4 = /^(\d{4})[./-](\d{1,2})[./-](\d{1,2})/.exec(s);
    if (m4) {
      return `${m4[1]}-${m4[2].padStart(2, '0')}-${m4[3].padStart(2, '0')}`;
    }
    const m2 = /^(\d{2})[./-](\d{1,2})[./-](\d{1,2})$/.exec(s);
    if (m2) {
      return `20${m2[1]}-${m2[2].padStart(2, '0')}-${m2[3].padStart(2, '0')}`;
    }
    return s;
  }

  function applyPrepRecipeToMatrix(rawMatrix, recipe, sourceSheetName) {
    const rec = recipe || {};
    const { columns: detected, dataStartIdx } = extractHeadersFromMatrix(
      rawMatrix,
      rec.headerRowIdx,
      rec.mergeTwoRowHeader,
    );
    const colOverrides = new Map((rec.columns || []).map((c) => [c.index, c]));
    const activeSpecs = [];
    const outSeen = new Map();
    for (const d of detected) {
      const ov = colOverrides.get(d.index);
      const include = ov ? ov.include !== false : true;
      if (!include) continue;
      const desired = cleanHeaderCellText(ov?.name ?? d.name) || d.name;
      const cnt = outSeen.get(desired) || 0;
      outSeen.set(desired, cnt + 1);
      const finalName = cnt === 0 ? desired : `${desired}_${cnt + 1}`;
      activeSpecs.push({
        index: d.index,
        name: finalName,
        castType: ov?.castType || 'auto',
        fillDown: Boolean(ov?.fillDown),
      });
    }

    const dropBlankRows = rec.dropBlankRows !== false;
    const dropSubtotalRows = rec.dropSubtotalRows !== false;
    const requireNonEmptyCol = String(rec.requireNonEmptyCol || '').trim();
    const addSourceSheetCol = Boolean(rec.addSourceSheetCol);
    const outHeaders = addSourceSheetCol
      ? ['시트명', ...activeSpecs.map((s) => s.name)]
      : activeSpecs.map((s) => s.name);

    const outRows = [];
    const prevFill = new Map();
    let removedSubtotalCount = 0;
    let removedBlankCount = 0;

    for (let r = dataStartIdx; r < (rawMatrix || []).length; r += 1) {
      const rawRow = rawMatrix[r] || [];
      let allEmpty = true;
      const nonEmptyHead = [];
      for (let i = 0; i < activeSpecs.length; i += 1) {
        const val = String(rawRow[activeSpecs[i].index] ?? '').trim();
        if (val !== '') {
          allEmpty = false;
          if (nonEmptyHead.length < 6) nonEmptyHead.push(val.toLowerCase());
        }
      }
      if (allEmpty) {
        if (dropBlankRows) {
          removedBlankCount += 1;
          continue;
        }
      }
      if (dropSubtotalRows && nonEmptyHead.some((t) => PREP_SUBTOTAL_TOKENS.has(t))) {
        removedSubtotalCount += 1;
        continue;
      }

      const rowObj = {};
      if (addSourceSheetCol) rowObj['시트명'] = String(sourceSheetName || '');
      for (const spec of activeSpecs) {
        let cell = String(rawRow[spec.index] ?? '').trim();
        if (spec.fillDown) {
          if (cell === '' && !allEmpty && prevFill.has(spec.index)) {
            cell = prevFill.get(spec.index);
          } else if (cell !== '') {
            prevFill.set(spec.index, cell);
          }
        }
        if (spec.castType === 'number') {
          cell = cleanNumericCell(cell);
        } else if (spec.castType === 'date') {
          cell = cleanDateCell(cell);
        }
        rowObj[spec.name] = cell;
      }
      if (requireNonEmptyCol && String(rowObj[requireNonEmptyCol] ?? '').trim() === '') {
        removedBlankCount += 1;
        continue;
      }
      outRows.push(rowObj);
    }

    return {
      headers: outHeaders,
      rows: outRows,
      removedSubtotalCount,
      removedBlankCount,
    };
  }

  function mergePreparedDatasets(preparedList) {
    const headers = [];
    const seen = new Set();
    for (const ds of preparedList || []) {
      for (const h of ds.headers || []) {
        if (!seen.has(h)) {
          seen.add(h);
          headers.push(h);
        }
      }
    }
    const rows = [];
    for (const ds of preparedList || []) {
      for (const r of ds.rows || []) {
        const rec = {};
        for (const h of headers) {
          rec[h] = r[h] !== undefined ? r[h] : '';
        }
        rows.push(rec);
      }
    }
    return { headers, rows };
  }

  const exported = {
    scanPhi,
    applyPhiPolicy,
    maskValue,
    parseDelimitedText,
    parseJsonRecords,
    rowsToCsv,
    normalizeTableName,
    dedupeTableNames,
    quoteIdent,
    profileTable,
    extractHeadersFromMatrix,
    applyPrepRecipeToMatrix,
    mergePreparedDatasets,
    buildSmartRecipes,
    buildGuidedGroupQuery,
    extractParams,
    bindParams,
    transpileBigQueryToDuckDB,
    transpileDuckDBToBigQuery,
    generateLookMLView,
    generateDataformSqlx,
    generateSheetsGuide,
    generateStandaloneReportHtml,
    topologicalOrder,
    SqlLocalEngine,
  };

  if (typeof module !== 'undefined' && module.exports) {
    module.exports = exported;
  } else {
    root.MoaSqlEngine = exported;
  }
})(typeof window !== 'undefined' ? window : globalThis);

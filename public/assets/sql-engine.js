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
    { kind: 'dob', label: '생년월일', re: /(생년월일|출생일|birth|dob)/i, defaultAction: 'mask' },
    { kind: 'biz_no', label: '사업자등록번호', re: /(사업자번호|사업자등록번호|biz_no|business_no)/i, defaultAction: 'mask' },
    { kind: 'clinical', label: '진단/처방정보', re: /(진단명|상병|처방|병명|diagnosis|prescription)/i, defaultAction: 'drop' },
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

  const SHA256_K = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
  ];

  function utf8Bytes(str) {
    if (typeof TextEncoder !== 'undefined') return Array.from(new TextEncoder().encode(String(str)));
    const unescaped = unescape(encodeURIComponent(String(str)));
    const bytes = [];
    for (let i = 0; i < unescaped.length; i += 1) bytes.push(unescaped.charCodeAt(i));
    return bytes;
  }

  function sha256Hex(str) {
    const bytes = utf8Bytes(str);
    const bitLen = bytes.length * 8;
    bytes.push(0x80);
    while (bytes.length % 64 !== 56) bytes.push(0);
    const hiLen = Math.floor(bitLen / 0x100000000);
    const loLen = bitLen >>> 0;
    for (let s = 24; s >= 0; s -= 8) bytes.push((hiLen >>> s) & 0xff);
    for (let s = 24; s >= 0; s -= 8) bytes.push((loLen >>> s) & 0xff);

    const h = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    const w = new Array(64);
    const rotr = (n, x) => (x >>> n) | (x << (32 - n));

    for (let i = 0; i < bytes.length; i += 64) {
      for (let t = 0; t < 16; t += 1) {
        w[t] = (bytes[i + t * 4] << 24) | (bytes[i + t * 4 + 1] << 16) | (bytes[i + t * 4 + 2] << 8) | bytes[i + t * 4 + 3];
      }
      for (let t = 16; t < 64; t += 1) {
        const s0 = rotr(7, w[t - 15]) ^ rotr(18, w[t - 15]) ^ (w[t - 15] >>> 3);
        const s1 = rotr(17, w[t - 2]) ^ rotr(19, w[t - 2]) ^ (w[t - 2] >>> 10);
        w[t] = (w[t - 16] + s0 + w[t - 7] + s1) | 0;
      }
      let [a, b, c, d, e, f, g, hh] = h;
      for (let t = 0; t < 64; t += 1) {
        const S1 = rotr(6, e) ^ rotr(11, e) ^ rotr(25, e);
        const ch = (e & f) ^ (~e & g);
        const temp1 = (hh + S1 + ch + SHA256_K[t] + w[t]) | 0;
        const S0 = rotr(2, a) ^ rotr(13, a) ^ rotr(22, a);
        const maj = (a & b) ^ (a & c) ^ (b & c);
        const temp2 = (S0 + maj) | 0;
        hh = g;
        g = f;
        f = e;
        e = (d + temp1) | 0;
        d = c;
        c = b;
        b = a;
        a = (temp1 + temp2) | 0;
      }
      h[0] = (h[0] + a) | 0;
      h[1] = (h[1] + b) | 0;
      h[2] = (h[2] + c) | 0;
      h[3] = (h[3] + d) | 0;
      h[4] = (h[4] + e) | 0;
      h[5] = (h[5] + f) | 0;
      h[6] = (h[6] + g) | 0;
      h[7] = (h[7] + hh) | 0;
    }
    return h.map((v) => (v >>> 0).toString(16).padStart(8, '0')).join('');
  }

  function maskValue(val, kind, salt) {
    const s = String(val ?? '').trim();
    if (!s) return '';
    if (kind === 'hash') {
      return `id_${sha256Hex(`${salt || 'moa'}::${s}`).slice(0, 16)}`;
    }
    if (kind === 'dob') {
      const m = /^(\d{4})/.exec(s.replace(/\D/g, ''));
      return m ? `${m[1]}-**-**` : '****-**-**';
    }
    if (kind === 'biz_no') {
      const digits = s.replace(/\D/g, '');
      return digits.length >= 3 ? `${digits.slice(0, 3)}-**-*****` : '***-**-*****';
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
    let sample;
    if (rows.length <= 2000) {
      sample = rows;
    } else {
      const picked = rows.slice(0, 500);
      const midStart = 500;
      const midEnd = rows.length - 200;
      const stride = Math.max(1, Math.floor((midEnd - midStart) / 1300));
      for (let idx = midStart; idx < midEnd; idx += stride) picked.push(rows[idx]);
      picked.push(...rows.slice(rows.length - 200));
      sample = picked;
    }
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

  function sanitizeCsvCell(v) {
    let s = String(v ?? '');
    if (/^[=@\t\r]/.test(s) || (/^[+-]/.test(s) && !/^[+-]?\d+(?:\.\d+)?$/.test(s.trim()))) {
      s = `'${s}`;
    }
    return s;
  }

  function rowsToCsv(headers, rows) {
    const esc = (v) => {
      const s = sanitizeCsvCell(v);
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
      let clean = String(map[key]).replace(/[\u0000-\u001F\u007F]/g, '');
      if (/(^|_)(month|ym)$/i.test(key)) {
        const m = /^\d{4}-\d{2}$/.exec(clean.trim());
        clean = m ? m[0] : clean.replace(/[^0-9-]/g, '').slice(0, 7);
      } else if (/(^|_)date$/i.test(key)) {
        const d = /^\d{4}-\d{2}-\d{2}$/.exec(clean.trim());
        clean = d ? d[0] : clean.replace(/[^0-9-]/g, '').slice(0, 10);
      }
      return clean.replace(/'/g, "''");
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

  function decodeArrowCellValue(v) {
    if (v === null || v === undefined) {
      return '';
    }
    if (typeof v === 'bigint') {
      return v >= -9007199254740991n && v <= 9007199254740991n ? Number(v) : v.toString();
    }
    if (ArrayBuffer.isView(v) && !(v instanceof DataView) && v.byteLength === 16) {
      const dv = new DataView(v.buffer, v.byteOffset, 16);
      const bi = (dv.getBigInt64(8, true) * 18446744073709551616n) + dv.getBigUint64(0, true);
      return bi >= -9007199254740991n && bi <= 9007199254740991n ? Number(bi) : bi.toString();
    }
    if (
      ArrayBuffer.isView(v) &&
      !(v instanceof DataView) &&
      v.byteLength === 8 &&
      (v instanceof Int32Array || v instanceof Uint32Array)
    ) {
      const dv = new DataView(v.buffer, v.byteOffset, 8);
      const bi = v instanceof Uint32Array ? dv.getBigUint64(0, true) : dv.getBigInt64(0, true);
      return bi >= -9007199254740991n && bi <= 9007199254740991n ? Number(bi) : bi.toString();
    }
    if (v instanceof Date) {
      return v.toISOString().slice(0, 10);
    }
    if (typeof v === 'object') {
      return JSON.stringify(v);
    }
    return v;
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
          rec[col] = decodeArrowCellValue(proxy[col]);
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
              severity: pass ? 'ok' : 'fail',
            });
          }

          const formulaList = Array.isArray(dq.formula_sanity)
            ? dq.formula_sanity
            : dq.formula_sanity
              ? [dq.formula_sanity]
              : [];
          for (const fsRule of formulaList) {
            if (!fsRule?.expr_sql) continue;
            const tol = Number.isFinite(Number(fsRule.tolerance)) ? Number(fsRule.tolerance) : 1.0;
            const fRes = await this.queryRaw(
              `SELECT COUNT(*) AS fail_cnt, COALESCE(MAX(ABS(${fsRule.expr_sql})), 0) AS max_diff FROM ${quoteIdent(outTable)} WHERE ABS(${fsRule.expr_sql}) > ${tol}`,
            );
            const failCnt = Number(fRes.rows[0]?.fail_cnt || 0);
            const maxDiff = Number(fRes.rows[0]?.max_diff || 0);
            const pass = failCnt === 0;
            if (!pass) allDqPassed = false;
            dqResults.push({
              nodeId: node.id,
              nodeLabel: node.label || node.id,
              rule: `formula_sanity(${fsRule.label || fsRule.expr_sql})`,
              passed: pass,
              severity: pass ? 'ok' : 'fail',
              detail: pass
                ? `항등식 일치 (허용오차 ≤ ${tol})`
                : `불일치 ${failCnt}건 (최대 오차 ${Math.round(maxDiff * 100) / 100})`,
            });
          }

          const threshList = Array.isArray(dq.threshold_alert)
            ? dq.threshold_alert
            : dq.threshold_alert
              ? [dq.threshold_alert]
              : [];
          for (const th of threshList) {
            if (!th?.col) continue;
            const conds = [];
            const colExpr = `TRY_CAST(${quoteIdent(th.col)} AS DOUBLE)`;
            if (th.min_val !== undefined && th.min_val !== null && Number.isFinite(Number(th.min_val))) {
              conds.push(`${colExpr} < ${Number(th.min_val)}`);
            }
            if (th.max_val !== undefined && th.max_val !== null && Number.isFinite(Number(th.max_val))) {
              conds.push(`${colExpr} > ${Number(th.max_val)}`);
            }
            if (!conds.length) continue;
            const tRes = await this.queryRaw(
              `SELECT COUNT(*) AS hit_cnt FROM ${quoteIdent(outTable)} WHERE ${conds.join(' OR ')}`,
            );
            const hitCnt = Number(tRes.rows[0]?.hit_cnt || 0);
            const warnOnly = th.warn_only !== false;
            const pass = hitCnt === 0 || warnOnly;
            if (!pass) allDqPassed = false;
            dqResults.push({
              nodeId: node.id,
              nodeLabel: node.label || node.id,
              rule: `threshold_alert(${th.label || th.col})`,
              passed: pass,
              severity: hitCnt === 0 ? 'ok' : warnOnly ? 'warn' : 'fail',
              detail:
                hitCnt === 0
                  ? '임계치 정상 범위'
                  : `${th.label || th.col}: 임계치 이탈 ${hitCnt}건${warnOnly ? ' (경고)' : ' (중단)'}`,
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

  const MONTH_ABBR_MAP = {
    jan: '01', feb: '02', mar: '03', apr: '04', may: '05', jun: '06',
    jul: '07', aug: '08', sep: '09', oct: '10', nov: '11', dec: '12',
  };

  function excelSerialToYm(serial) {
    const baseMs = Date.UTC(1899, 11, 30);
    const dt = new Date(baseMs + Math.floor(serial) * 86400000);
    if (Number.isNaN(dt.getTime())) return null;
    const y = dt.getUTCFullYear();
    const m = dt.getUTCMonth() + 1;
    if (y < 1990 || y > 2100) return null;
    return `${y}-${String(m).padStart(2, '0')}`;
  }

  function parseMonthHeaderToken(raw) {
    const s = cleanHeaderCellText(raw);
    if (!s) return null;
    if (/^\d{5}(?:\.\d+)?$/.test(s)) {
      const n = Number(s);
      if (n >= 40000 && n <= 60000) return excelSerialToYm(n);
    }
    const iso = /^(\d{4})[./-](\d{1,2})(?:[./-]\d{1,2}(?:\s+\d{2}:\d{2}:\d{2})?)?$/.exec(s);
    if (iso) {
      const y = Number(iso[1]);
      const m = Number(iso[2]);
      if (y >= 1990 && y <= 2100 && m >= 1 && m <= 12) return `${y}-${String(m).padStart(2, '0')}`;
    }
    const kr = /^(\d{4})\s*년\s*(\d{1,2})\s*월$/.exec(s);
    if (kr) {
      const y = Number(kr[1]);
      const m = Number(kr[2]);
      if (y >= 1990 && y <= 2100 && m >= 1 && m <= 12) return `${y}-${String(m).padStart(2, '0')}`;
    }
    const en = /^(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[-_/ ](\d{2}|\d{4})$/i.exec(s);
    if (en) {
      const mm = MONTH_ABBR_MAP[en[1].toLowerCase()];
      const yy = en[2].length === 2 ? `20${en[2]}` : en[2];
      return `${yy}-${mm}`;
    }
    return null;
  }

  function detectMonthColumns(headers) {
    const out = [];
    for (let i = 0; i < (headers || []).length; i += 1) {
      const ym = parseMonthHeaderToken(headers[i]);
      if (ym) {
        out.push({ colIndex: i, rawHeader: cleanHeaderCellText(headers[i]), ym });
      }
    }
    return out;
  }

  function unpivotWideMatrix(rawMatrix, opts) {
    const o = opts || {};
    const { columns, dataStartIdx } = extractHeadersFromMatrix(
      rawMatrix,
      o.headerRowIdx,
      o.mergeTwoRowHeader,
    );
    const monthCols = detectMonthColumns(columns.map((c) => c.name));
    if (!monthCols.length) {
      return {
        headers: [],
        rows: [],
        detectedMonths: [],
        sourceRowCount: Math.max(0, (rawMatrix || []).length - dataStartIdx),
        outputRowCount: 0,
      };
    }

    const firstMonthIdx = monthCols[0].colIndex;
    const monthIndexSet = new Set(monthCols.map((m) => m.colIndex));
    const chosenIdIndices = Array.isArray(o.idColIndices) && o.idColIndices.length
      ? o.idColIndices
      : columns
          .filter((c) => c.index < firstMonthIdx && !monthIndexSet.has(c.index) && !c.isAllEmpty)
          .map((c) => c.index);

    const idCols = chosenIdIndices
      .map((idx) => columns.find((c) => c.index === idx))
      .filter(Boolean);

    const hierFill = o.hierarchicalFillDown !== false;
    const dropSubtotal = o.dropSubtotalRows !== false;
    const dropZeroOrBlank = o.dropZeroOrBlank !== false;
    const addSourceSheetCol = Boolean(o.addSourceSheetCol);
    const sourceSheetName = String(o.sourceSheetName || '');

    const idNames = idCols.map((c, idx) => (c.isAutoCol ? `dim_${idx + 1}` : c.name));
    const outHeaders = addSourceSheetCol
      ? ['시트명', ...idNames, 'report_month', 'value']
      : [...idNames, 'report_month', 'value'];

    const lastHierarchy = idCols.map(() => '');
    const outRows = [];
    let sourceRowCount = 0;

    for (let r = dataStartIdx; r < (rawMatrix || []).length; r += 1) {
      const rawRow = rawMatrix[r] || [];
      sourceRowCount += 1;
      const rawIdVals = idCols.map((c) => cleanHeaderCellText(rawRow[c.index]));
      const hasAnyId = rawIdVals.some((v) => v !== '');
      const hasAnyMonthVal = monthCols.some((m) => cleanHeaderCellText(rawRow[m.colIndex]) !== '');
      if (!hasAnyId && !hasAnyMonthVal) continue;

      if (dropSubtotal && rawIdVals.some((v) => v && PREP_SUBTOTAL_TOKENS.has(v.toLowerCase()))) {
        continue;
      }

      const resolvedIds = [...rawIdVals];
      if (hierFill) {
        for (let k = 0; k < idCols.length; k += 1) {
          if (resolvedIds[k]) {
            lastHierarchy[k] = resolvedIds[k];
            for (let m = k + 1; m < idCols.length; m += 1) {
              if (!resolvedIds[m]) lastHierarchy[m] = '';
            }
          } else if (hasAnyMonthVal && lastHierarchy[k]) {
            resolvedIds[k] = lastHierarchy[k];
          }
        }
      }

      for (const mCol of monthCols) {
        const rawCell = cleanHeaderCellText(rawRow[mCol.colIndex]);
        if (!rawCell) continue;
        const cleanedNum = cleanNumericCell(rawCell);
        const val = cleanedNum !== '' ? cleanedNum : rawCell;
        if (dropZeroOrBlank && (cleanedNum === '' || Number(cleanedNum) === 0)) continue;

        const rec = {};
        if (addSourceSheetCol) rec['시트명'] = sourceSheetName;
        for (let k = 0; k < idNames.length; k += 1) {
          rec[idNames[k]] = resolvedIds[k];
        }
        rec.report_month = mCol.ym;
        rec.value = cleanedNum !== '' ? Number(cleanedNum) : val;
        outRows.push(rec);
      }
    }

    return {
      headers: outHeaders,
      rows: outRows,
      detectedMonths: monthCols.map((m) => m.ym),
      sourceRowCount,
      outputRowCount: outRows.length,
    };
  }

  const MAESTRO_SCHEMA_CONTRACTS = {
    raw_maestro_hospital_monthly: {
      id: 'raw_maestro_hospital_monthly',
      label: '병원 월간 실적 (raw_maestro_hospital_monthly)',
      uniqueKey: ['report_month', 'brand', 'branch'],
      columns: [
        { name: 'report_month', label: '기준월 (YYYY-MM)', type: 'month', required: true, defaultVal: '', aliases: ['기준월', '년월', '연월', '월', 'month', 'ym', 'period', 'report_month'] },
        { name: 'brand', label: '브랜드', type: 'text', required: true, defaultVal: '', aliases: ['브랜드', '계열사', '법인', 'brand'] },
        { name: 'branch', label: '지점명', type: 'text', required: true, defaultVal: '', aliases: ['지점', '지점명', '의원', '병원명', 'branch', 'store'] },
        { name: 'region', label: '권역/지역', type: 'text', required: false, defaultVal: '미분류', aliases: ['지역', '권역', '시도', 'region'] },
        { name: 'total_revenue', label: '병원매출 (백만원)', type: 'currency', required: true, defaultVal: 0, aliases: ['병원매출', '총매출', '매출액', '매출', '합계매출', 'total_revenue', 'revenue'] },
        { name: 'inbound_revenue', label: '인바운드 매출 (백만원)', type: 'currency', required: false, defaultVal: 0, aliases: ['인바운드매출', 'inbound매출', 'inbound_revenue'] },
        { name: 'outbound_revenue', label: '아웃바운드 매출 (백만원)', type: 'currency', required: false, defaultVal: 0, aliases: ['아웃바운드매출', 'outbound매출', 'outbound_revenue'] },
        { name: 'others_revenue', label: '기타 매출 (백만원)', type: 'currency', required: false, defaultVal: 0, aliases: ['기타매출', 'others_revenue'] },
        { name: 'product_revenue', label: '제품/상품 매출 (백만원)', type: 'currency', required: false, defaultVal: 0, aliases: ['제품매출', '상품매출', 'product_revenue'] },
        { name: 'total_customers', label: '내원 고객 수 (명)', type: 'count', required: false, defaultVal: 0, aliases: ['내원고객수', '총고객수', '내원수', '환자수', 'total_customers'] },
        { name: 'inbound_customers', label: '인바운드 고객 수 (명)', type: 'count', required: false, defaultVal: 0, aliases: ['인바운드고객', 'inbound고객수', 'inbound_customers'] },
        { name: 'outbound_customers', label: '아웃바운드 고객 수 (명)', type: 'count', required: false, defaultVal: 0, aliases: ['아웃바운드고객', 'outbound고객수', 'outbound_customers'] },
        { name: 'marketing_total', label: '마케팅비 합계 (백만원)', type: 'currency', required: false, defaultVal: 0, aliases: ['마케팅비', '마케팅총비용', '광고비', '테크랩스', 'marketing_total', 'marketing'] },
        { name: 'cpa_cost', label: 'CPA 비용 (백만원)', type: 'currency', required: false, defaultVal: 0, aliases: ['cpa', 'cpa비용', 'db광고비', 'cpa_cost'] },
        { name: 'cpc_cost', label: 'CPC 비용 (백만원)', type: 'currency', required: false, defaultVal: 0, aliases: ['cpc', 'cpc비용', '검색광고', 'cpc_cost'] },
        { name: 'brand_cost', label: '브랜드 광고비 (백만원)', type: 'currency', required: false, defaultVal: 0, aliases: ['브랜드광고', '브랜딩비', 'brand_cost'] },
        { name: 'tm_cost', label: 'TM/콜센터 비용 (백만원)', type: 'currency', required: false, defaultVal: 0, aliases: ['tm비', '콜센터비', 'tm_cost'] },
        { name: 'db_count', label: '인정 DB 수 (건)', type: 'count', required: false, defaultVal: 0, aliases: ['db수', '인정db', '리드수', 'db_count'] },
        { name: 'consult_count', label: '상담 수 (건)', type: 'count', required: false, defaultVal: 0, aliases: ['상담수', '상담건수', '내원상담', 'consult_count'] },
      ],
    },
    raw_maestro_bp_targets: {
      id: 'raw_maestro_bp_targets',
      label: '사업계획 BP 목표 (raw_maestro_bp_targets)',
      uniqueKey: ['report_month', 'brand'],
      columns: [
        { name: 'report_month', label: '기준월 (YYYY-MM)', type: 'month', required: true, defaultVal: '', aliases: ['기준월', '년월', '연월', '월', 'month', 'ym', 'period', 'report_month'] },
        { name: 'brand', label: '브랜드', type: 'text', required: true, defaultVal: '', aliases: ['브랜드', '계열사', '법인', 'brand'] },
        { name: 'bp_revenue', label: 'BP 목표매출 (백만원)', type: 'currency', required: true, defaultVal: 0, aliases: ['bp매출', '목표매출', '사업계획매출', 'bp_revenue', 'target_revenue'] },
        { name: 'bp_customers', label: 'BP 목표고객 (명)', type: 'count', required: false, defaultVal: 0, aliases: ['bp고객', '목표고객', 'bp_customers'] },
        { name: 'bp_marketing', label: 'BP 마케팅예산 (백만원)', type: 'currency', required: false, defaultVal: 0, aliases: ['bp마케팅', '마케팅예산', 'bp_marketing'] },
      ],
    },
    raw_maestro_mso_pl: {
      id: 'raw_maestro_mso_pl',
      label: 'MSO 손익·수수료 (raw_maestro_mso_pl)',
      uniqueKey: ['report_month', 'brand'],
      columns: [
        { name: 'report_month', label: '기준월 (YYYY-MM)', type: 'month', required: true, defaultVal: '', aliases: ['기준월', '년월', '연월', '월', 'month', 'ym', 'period', 'report_month'] },
        { name: 'brand', label: '브랜드', type: 'text', required: true, defaultVal: '', aliases: ['브랜드', '계열사', '법인', 'brand'] },
        { name: 'net_mso_fee', label: '순 MSO 수수료 (백만원)', type: 'currency', required: true, defaultVal: 0, aliases: ['순mso수수료', 'mso수수료', '순수수료', 'net_mso_fee'] },
        { name: 'meta_pharma_rev', label: '메타약품 매출 (백만원)', type: 'currency', required: false, defaultVal: 0, aliases: ['메타약품', '약품매출', 'meta_pharma_rev'] },
        { name: 'mso_operating_revenue', label: 'MSO 영업수익 (백만원)', type: 'currency', required: true, defaultVal: 0, aliases: ['mso매출', 'mso영업수익', 'mso_operating_revenue'] },
        { name: 'mso_labor_cost', label: 'MSO 인건비 (백만원)', type: 'currency', required: false, defaultVal: 0, aliases: ['mso인건비', '인건비', 'mso_labor_cost'] },
        { name: 'mso_sga_cost', label: 'MSO 판관비 (백만원)', type: 'currency', required: false, defaultVal: 0, aliases: ['mso판관비', '판관비', 'mso_sga_cost'] },
        { name: 'mso_operating_cost', label: 'MSO 영업비용 (백만원)', type: 'currency', required: true, defaultVal: 0, aliases: ['mso비용', 'mso영업비용', 'mso_operating_cost'] },
        { name: 'mso_operating_profit', label: 'MSO 영업이익 (백만원)', type: 'currency', required: true, defaultVal: 0, aliases: ['mso영업이익', 'mso이익', 'mso_operating_profit'] },
      ],
    },
    raw_maestro_cash_ar: {
      id: 'raw_maestro_cash_ar',
      label: '현금·미수금·예약 선행 (raw_maestro_cash_ar)',
      uniqueKey: ['report_month', 'brand'],
      columns: [
        { name: 'report_month', label: '기준월 (YYYY-MM)', type: 'month', required: true, defaultVal: '', aliases: ['기준월', '년월', '연월', '월', 'month', 'ym', 'period', 'report_month'] },
        { name: 'brand', label: '브랜드', type: 'text', required: true, defaultVal: '', aliases: ['브랜드', '계열사', '법인', 'brand'] },
        { name: 'hospital_cash_balance', label: '병원 가용현금 (백만원)', type: 'currency', required: true, defaultVal: 0, aliases: ['병원현금', '병원가용현금', 'hospital_cash_balance'] },
        { name: 'mso_cash_balance', label: 'MSO 가용현금 (백만원)', type: 'currency', required: true, defaultVal: 0, aliases: ['mso현금', 'mso가용현금', 'mso_cash_balance'] },
        { name: 'mso_ar_balance', label: 'MSO 미수금 (백만원)', type: 'currency', required: true, defaultVal: 0, aliases: ['mso미수금', '미수금', 'mso_ar_balance'] },
        { name: 'mso_ar_overdue_30d', label: '30일 초과 연체금 (백만원)', type: 'currency', required: false, defaultVal: 0, aliases: ['30일연체', '장기연체', '연체미수', 'mso_ar_overdue_30d'] },
        { name: 'monthly_fixed_burn', label: '월 고정비 지출 (백만원)', type: 'currency', required: true, defaultVal: 0, aliases: ['월고정비', '고정비지출', 'burn', 'monthly_fixed_burn'] },
        { name: 'next_month_bookings', label: '익월 확정 예약 (건)', type: 'count', required: false, defaultVal: 0, aliases: ['익월예약', '다음달예약', '예약건수', 'next_month_bookings'] },
      ],
    },
    raw_maestro_entity_map: {
      id: 'raw_maestro_entity_map',
      label: '지점 마스터 (raw_maestro_entity_map)',
      uniqueKey: ['brand', 'branch'],
      columns: [
        { name: 'brand', label: '브랜드', type: 'text', required: true, defaultVal: '', aliases: ['브랜드', '계열사', '법인', 'brand'] },
        { name: 'branch', label: '지점명', type: 'text', required: true, defaultVal: '', aliases: ['지점', '지점명', '의원', '병원명', 'branch', 'store'] },
        { name: 'region', label: '권역/지역', type: 'text', required: false, defaultVal: '서울', aliases: ['지역', '권역', '시도', 'region'] },
        { name: 'open_month', label: '개원월 (YYYY-MM)', type: 'month', required: true, defaultVal: '', aliases: ['개원월', '오픈월', 'open_month'] },
        { name: 'closed_month', label: '폐원월 (선택)', type: 'month', required: false, defaultVal: '', aliases: ['폐원월', '종료월', 'closed_month'] },
      ],
    },
    raw_dental_billing: {
      id: 'raw_dental_billing',
      label: '[치과] 수납 · 매출 내역 (raw_dental_billing)',
      nativeUnit: 'krw',
      uniqueKey: ['tx_date', 'treatment_category', 'doctor_name', 'payer_type'],
      columns: [
        { name: 'tx_date', label: '진료/수납일 (YYYY-MM-DD)', type: 'date', required: true, defaultVal: '', aliases: ['진료일', '수납일', '일자', 'tx_date', 'date'] },
        { name: 'report_month', label: '기준월 (YYYY-MM)', type: 'month', required: true, defaultVal: '', aliases: ['기준월', '년월', 'report_month', 'ym'] },
        { name: 'treatment_category', label: '진료항목', type: 'text', required: true, defaultVal: '', aliases: ['진료항목', '시술명', '치료항목', 'treatment_category', 'category'] },
        { name: 'doctor_name', label: '담당 원장', type: 'text', required: true, defaultVal: '', aliases: ['담당원장', '원장명', '의사', 'doctor_name', 'doctor'] },
        { name: 'payer_type', label: '급여/비급여 구분', type: 'text', required: true, defaultVal: '비급여', aliases: ['급여구분', '급여비급여', '결제구분', 'payer_type'] },
        { name: 'recognized_rev_krw', label: '발생 매출액 (원)', type: 'currency', required: false, defaultVal: 0, aliases: ['발생매출', '수가합계', '진료비총액', 'recognized_rev_krw'] },
        { name: 'collected_cash_krw', label: '실수납 금액 (원)', type: 'currency', required: true, defaultVal: 0, aliases: ['실수납', '수납액', '총수납', '수납합계', 'collected_cash_krw'] },
        { name: 'prepayment_delta_krw', label: '선수금 순증감 (원)', type: 'currency', required: false, defaultVal: 0, aliases: ['선수금', '선수금증감', '선납변동', 'prepayment_delta_krw'] },
        { name: 'refund_krw', label: '환불액 (원)', type: 'currency', required: false, defaultVal: 0, aliases: ['환불액', '환불', '차액', 'refund_krw'] },
        { name: 'unpaid_ar_krw', label: '미수금 (원)', type: 'currency', required: false, defaultVal: 0, aliases: ['미수금', '외상', 'unpaid_ar_krw'] },
      ],
    },
    raw_dental_consult: {
      id: 'raw_dental_consult',
      label: '[치과] 상담 · 치료계획 (raw_dental_consult)',
      nativeUnit: 'krw',
      uniqueKey: ['consult_date', 'doctor_name', 'counselor_name', 'treatment_category', 'patient_type'],
      columns: [
        { name: 'consult_date', label: '상담일 (YYYY-MM-DD)', type: 'date', required: true, defaultVal: '', aliases: ['상담일', '일자', 'consult_date'] },
        { name: 'report_month', label: '기준월 (YYYY-MM)', type: 'month', required: true, defaultVal: '', aliases: ['기준월', '년월', 'report_month'] },
        { name: 'doctor_name', label: '담당 원장', type: 'text', required: true, defaultVal: '', aliases: ['담당원장', '원장명', 'doctor_name'] },
        { name: 'counselor_name', label: '상담실장', type: 'text', required: true, defaultVal: '', aliases: ['상담실장', '실장명', '상담자', 'counselor_name'] },
        { name: 'treatment_category', label: '진료항목', type: 'text', required: true, defaultVal: '', aliases: ['진료항목', '치료항목', 'treatment_category'] },
        { name: 'patient_type', label: '신환/구환', type: 'text', required: false, defaultVal: '신환', aliases: ['신환구분', '초재진', 'patient_type'] },
        { name: 'consult_count', label: '상담 건수', type: 'count', required: true, defaultVal: 0, aliases: ['상담건수', '상담수', 'consult_count'] },
        { name: 'agreed_count', label: '동의 건수', type: 'count', required: true, defaultVal: 0, aliases: ['동의건수', '동의수', '확정건수', 'agreed_count'] },
        { name: 'proposed_amt_krw', label: '제시 견적액 (원)', type: 'currency', required: false, defaultVal: 0, aliases: ['제시액', '견적금액', 'proposed_amt_krw'] },
        { name: 'agreed_amt_krw', label: '동의 금액 (원)', type: 'currency', required: true, defaultVal: 0, aliases: ['동의액', '확정금액', 'agreed_amt_krw'] },
        { name: 'remaining_pipeline_krw', label: '잔여 시술 파이프라인 (원)', type: 'currency', required: false, defaultVal: 0, aliases: ['잔여파이프라인', '미수납치료계획', 'remaining_pipeline_krw'] },
      ],
    },
    raw_dental_appointments: {
      id: 'raw_dental_appointments',
      label: '[치과] 예약 · 노쇼 · 리콜 · 체어 (raw_dental_appointments)',
      uniqueKey: ['appt_date', 'acq_channel', 'visit_type'],
      columns: [
        { name: 'appt_date', label: '예약/내원일 (YYYY-MM-DD)', type: 'date', required: true, defaultVal: '', aliases: ['예약일', '내원일', 'appt_date'] },
        { name: 'report_month', label: '기준월 (YYYY-MM)', type: 'month', required: true, defaultVal: '', aliases: ['기준월', 'report_month'] },
        { name: 'acq_channel', label: '유입 경로', type: 'text', required: true, defaultVal: '', aliases: ['유입경로', '매체', '내원경로', 'acq_channel'] },
        { name: 'visit_type', label: '내원 구분', type: 'text', required: true, defaultVal: '초진(신환)', aliases: ['내원구분', '초진재진', 'visit_type'] },
        { name: 'booked_count', label: '예약 건수', type: 'count', required: true, defaultVal: 0, aliases: ['예약건수', 'booked_count'] },
        { name: 'visited_count', label: '실내원 건수', type: 'count', required: true, defaultVal: 0, aliases: ['내원건수', '방문수', 'visited_count'] },
        { name: 'no_show_count', label: '노쇼 건수', type: 'count', required: false, defaultVal: 0, aliases: ['노쇼', '미내원', 'no_show_count'] },
        { name: 'canceled_count', label: '취소 건수', type: 'count', required: false, defaultVal: 0, aliases: ['취소건수', 'canceled_count'] },
        { name: 'recall_due_count', label: '리콜 대상수', type: 'count', required: false, defaultVal: 0, aliases: ['리콜대상', 'recall_due_count'] },
        { name: 'recall_visited_count', label: '리콜 내원수', type: 'count', required: false, defaultVal: 0, aliases: ['리콜내원', 'recall_visited_count'] },
        { name: 'next_day_booked_count', label: '익일 예약건수', type: 'count', required: false, defaultVal: 0, aliases: ['익일예약', 'next_day_booked_count'] },
        { name: 'next_7d_booked_count', label: '향후 7일 예약건수', type: 'count', required: false, defaultVal: 0, aliases: ['7일예약', 'next_7d_booked_count'] },
        { name: 'chair_slots_total', label: '총 체어 슬롯', type: 'count', required: false, defaultVal: 0, aliases: ['가용슬롯', 'chair_slots_total'] },
        { name: 'chair_slots_used', label: '사용 체어 슬롯', type: 'count', required: false, defaultVal: 0, aliases: ['사용슬롯', 'chair_slots_used'] },
      ],
    },
    raw_dental_costs: {
      id: 'raw_dental_costs',
      label: '[치과] 월간 원가 · 현금 · 미수 (raw_dental_costs)',
      nativeUnit: 'krw',
      uniqueKey: ['report_month'],
      columns: [
        { name: 'report_month', label: '기준월 (YYYY-MM)', type: 'month', required: true, defaultVal: '', aliases: ['기준월', '년월', 'report_month'] },
        { name: 'lab_fee_krw', label: '기공료 (원)', type: 'currency', required: true, defaultVal: 0, aliases: ['기공료', '치과기공료', 'lab_fee_krw'] },
        { name: 'material_cost_krw', label: '재료비 (원)', type: 'currency', required: true, defaultVal: 0, aliases: ['재료비', '치과재료비', 'material_cost_krw'] },
        { name: 'labor_cost_krw', label: '인건비 (원)', type: 'currency', required: false, defaultVal: 0, aliases: ['인건비', '급여총액', 'labor_cost_krw'] },
        { name: 'marketing_cost_krw', label: '마케팅비 (원)', type: 'currency', required: false, defaultVal: 0, aliases: ['마케팅비', '광고비', 'marketing_cost_krw'] },
        { name: 'other_opex_krw', label: '임차/기타고정비 (원)', type: 'currency', required: false, defaultVal: 0, aliases: ['고정비', '임차료', '관리비', 'other_opex_krw'] },
        { name: 'active_chairs', label: '가동 체어 수 (대)', type: 'count', required: false, defaultVal: 8, aliases: ['체어수', '유니트수', 'active_chairs'] },
        { name: 'cash_balance_krw', label: '가용 현금 (원)', type: 'currency', required: false, defaultVal: 0, aliases: ['가용현금', '현금잔액', 'cash_balance_krw'] },
        { name: 'prepayment_liability_krw', label: '선수금 잔액 (원)', type: 'currency', required: false, defaultVal: 0, aliases: ['선수금잔액', 'prepayment_liability_krw'] },
        { name: 'ar_balance_krw', label: '미수금 잔액 (원)', type: 'currency', required: false, defaultVal: 0, aliases: ['미수금잔액', 'ar_balance_krw'] },
        { name: 'ar_overdue_30d_krw', label: '30일 초과 연체금 (원)', type: 'currency', required: false, defaultVal: 0, aliases: ['연체미수', 'ar_overdue_30d_krw'] },
      ],
    },
    raw_dental_targets: {
      id: 'raw_dental_targets',
      label: '[치과] 월간 목표 · 영업일 (raw_dental_targets)',
      nativeUnit: 'krw',
      uniqueKey: ['report_month'],
      columns: [
        { name: 'report_month', label: '기준월 (YYYY-MM)', type: 'month', required: true, defaultVal: '', aliases: ['기준월', 'report_month'] },
        { name: 'target_revenue_krw', label: '월 목표 매출 (원)', type: 'currency', required: true, defaultVal: 0, aliases: ['목표매출', 'target_revenue_krw'] },
        { name: 'target_consent_pct', label: '목표 동의율 (%)', type: 'currency', required: false, defaultVal: 72, aliases: ['목표동의율', 'target_consent_pct'] },
        { name: 'target_new_patients', label: '목표 신환 수 (명)', type: 'count', required: false, defaultVal: 200, aliases: ['목표신환', 'target_new_patients'] },
        { name: 'working_days', label: '월 진료일수 (일)', type: 'count', required: false, defaultVal: 26, aliases: ['진료일수', '영업일수', 'working_days'] },
        { name: 'target_noshow_max_pct', label: '노쇼 상한 목표 (%)', type: 'currency', required: false, defaultVal: 8, aliases: ['노쇼상한', 'target_noshow_max_pct'] },
      ],
    },
  };

  function normalizeDateValue(raw) {
    const s = cleanHeaderCellText(raw);
    if (!s) return '';
    const iso = /^(\d{4})[./-](\d{1,2})[./-](\d{1,2})(?:[T\s].*)?$/.exec(s);
    if (iso) {
      const y = Number(iso[1]);
      const m = Number(iso[2]);
      const d = Number(iso[3]);
      if (y >= 1990 && y <= 2100 && m >= 1 && m <= 12 && d >= 1 && d <= 31) {
        return `${y}-${String(m).padStart(2, '0')}-${String(d).padStart(2, '0')}`;
      }
    }
    const compact = /^(\d{4})(0[1-9]|1[0-2])(0[1-9]|[12]\d|3[01])$/.exec(s);
    if (compact) return `${compact[1]}-${compact[2]}-${compact[3]}`;
    const kr = /^(\d{4})\s*년\s*(\d{1,2})\s*월\s*(\d{1,2})\s*일?$/.exec(s);
    if (kr) {
      const y = Number(kr[1]);
      const m = Number(kr[2]);
      const d = Number(kr[3]);
      if (y >= 1990 && y <= 2100 && m >= 1 && m <= 12 && d >= 1 && d <= 31) {
        return `${y}-${String(m).padStart(2, '0')}-${String(d).padStart(2, '0')}`;
      }
    }
    return '';
  }

  function normalizeReportMonthValue(raw) {
    const s = cleanHeaderCellText(raw);
    if (!s) return '';
    const tok = parseMonthHeaderToken(s);
    if (tok) return tok;
    const compact = /^(\d{4})(0[1-9]|1[0-2])$/.exec(s);
    if (compact) return `${compact[1]}-${compact[2]}`;
    const krShort = /^(\d{2})\s*년\s*(\d{1,2})\s*월?$/.exec(s);
    if (krShort) {
      const m = Number(krShort[2]);
      if (m >= 1 && m <= 12) return `20${krShort[1]}-${String(m).padStart(2, '0')}`;
    }
    const ymWol = /^(\d{4})[./-](\d{1,2})\s*월$/.exec(s);
    if (ymWol) {
      const y = Number(ymWol[1]);
      const m = Number(ymWol[2]);
      if (y >= 1990 && y <= 2100 && m >= 1 && m <= 12) return `${y}-${String(m).padStart(2, '0')}`;
    }
    return '';
  }

  function normalizeContractToken(s) {
    return String(s || '').toLowerCase().replace(/[\s_()[\]\-./·:]/g, '');
  }

  function suggestMaestroColumnMapping(contractId, sourceHeaders) {
    const contract = MAESTRO_SCHEMA_CONTRACTS[contractId];
    if (!contract) return { columnMap: {}, matchedCount: 0, requiredTotal: 0, requiredMatched: 0 };
    const headers = Array.isArray(sourceHeaders) ? sourceHeaders : [];
    const normSrc = headers.map((h) => ({ raw: h, norm: normalizeContractToken(h) }));
    const columnMap = {};
    const used = new Set();

    // Pass 1: exact normalized match against name or aliases
    for (const col of contract.columns) {
      const candidates = [col.name, ...(col.aliases || [])].map(normalizeContractToken).filter(Boolean);
      const exact = normSrc.find((s) => !used.has(s.raw) && candidates.includes(s.norm));
      if (exact) {
        columnMap[col.name] = exact.raw;
        used.add(exact.raw);
      }
    }

    // Pass 2: substring match for unmatched columns
    for (const col of contract.columns) {
      if (columnMap[col.name]) continue;
      const candidates = [col.name, ...(col.aliases || [])].map(normalizeContractToken).filter((c) => c.length >= 2);
      const fuzzy = normSrc.find(
        (s) => !used.has(s.raw) && candidates.some((cand) => s.norm.includes(cand) || (s.norm.length >= 2 && cand.includes(s.norm))),
      );
      if (fuzzy) {
        columnMap[col.name] = fuzzy.raw;
        used.add(fuzzy.raw);
      }
    }

    const reqCols = contract.columns.filter((c) => c.required);
    return {
      columnMap,
      matchedCount: Object.keys(columnMap).length,
      requiredTotal: reqCols.length,
      requiredMatched: reqCols.filter((c) => Boolean(columnMap[c.name])).length,
    };
  }

  function applyMaestroContractMapping(sourceHeaders, sourceRows, profile) {
    const p = profile || {};
    const contract = MAESTRO_SCHEMA_CONTRACTS[p.contractId];
    if (!contract) {
      return { contractId: p.contractId || '', headers: [], rows: [], invalidMonthCount: 0 };
    }
    const columnMap = p.columnMap || {};
    const defaultValues = p.defaultValues || {};
    const scaleRaw = Number(p.unitScale);
    const unitScale = Number.isFinite(scaleRaw) && scaleRaw > 0 ? scaleRaw : 1;
    const outHeaders = contract.columns.map((c) => c.name);
    const outRows = [];
    let invalidMonthCount = 0;

    for (const srcRow of sourceRows || []) {
      const hasAnyMapped = contract.columns.some((col) => {
        const srcCol = columnMap[col.name];
        return srcCol && cleanHeaderCellText(srcRow[srcCol]) !== '';
      });
      if (!hasAnyMapped) continue;

      const rec = {};
      for (const col of contract.columns) {
        const srcCol = columnMap[col.name];
        const hasSrcVal = srcCol && cleanHeaderCellText(srcRow[srcCol]) !== '';
        const fallbackDef =
          defaultValues[col.name] !== undefined && String(defaultValues[col.name]).trim() !== ''
            ? defaultValues[col.name]
            : col.defaultVal;
        const rawVal = hasSrcVal ? srcRow[srcCol] : fallbackDef;

        if (col.type === 'month') {
          const rawStr = cleanHeaderCellText(rawVal);
          if (!rawStr) {
            rec[col.name] = '';
          } else {
            const normYm = normalizeReportMonthValue(rawStr);
            if (!normYm) invalidMonthCount += 1;
            rec[col.name] = normYm;
          }
        } else if (col.type === 'date') {
          const rawStr = cleanHeaderCellText(rawVal);
          if (!rawStr) {
            rec[col.name] = '';
          } else {
            const normDt = normalizeDateValue(rawStr);
            if (!normDt) invalidMonthCount += 1;
            rec[col.name] = normDt;
          }
        } else if (col.type === 'currency') {
          const cleaned = cleanNumericCell(rawVal);
          if (cleaned === '') {
            rec[col.name] = col.required ? '' : 0;
          } else {
            const scaled = Number(cleaned) * (hasSrcVal ? unitScale : 1);
            rec[col.name] = Math.round(scaled * 100) / 100;
          }
        } else if (col.type === 'count') {
          const cleaned = cleanNumericCell(rawVal);
          rec[col.name] = cleaned === '' ? (col.required ? '' : 0) : Math.round(Number(cleaned));
        } else {
          rec[col.name] = cleanHeaderCellText(rawVal);
        }
      }
      outRows.push(rec);
    }

    return {
      contractId: contract.id,
      headers: outHeaders,
      rows: outRows,
      invalidMonthCount,
    };
  }

  function validateMaestroContract(contractId, headers, rows) {
    const contract = MAESTRO_SCHEMA_CONTRACTS[contractId];
    if (!contract) {
      return {
        ok: false,
        errors: [`알 수 없는 Maestro 표준 계약: ${contractId}`],
        warnings: [],
        stats: { rowCount: 0, uniqueKeys: 0, months: [] },
      };
    }

    const errors = [];
    const warnings = [];
    const hSet = new Set(headers || []);
    const list = Array.isArray(rows) ? rows : [];
    if (list.length === 0) {
      errors.push('매핑 결과 행이 0건입니다. 필수 열과 데이터를 확인하세요.');
    }

    for (const col of contract.columns) {
      if (col.required && !hSet.has(col.name)) {
        errors.push(`필수 표준 컬럼 누락: ${col.name} (${col.label})`);
      }
    }

    for (const col of contract.columns) {
      if (col.required) {
        let missing = 0;
        for (const r of list) {
          const v = r[col.name];
          if (v === '' || v === null || v === undefined) missing += 1;
        }
        if (missing > 0) {
          errors.push(`필수 값 누락 (${col.label}): ${missing}행`);
        }
      }
      if (col.type === 'month') {
        let badMonth = 0;
        for (const r of list) {
          const v = String(r[col.name] || '').trim();
          if ((col.required || v !== '') && !/^\d{4}-(0[1-9]|1[0-2])$/.test(v)) {
            badMonth += 1;
          }
        }
        if (badMonth > 0) {
          errors.push(`연월 형식 오류 (${col.label}): ${badMonth}행이 YYYY-MM 형식이 아닙니다.`);
        }
      }
      if (col.type === 'date') {
        let badDate = 0;
        for (const r of list) {
          const v = String(r[col.name] || '').trim();
          if ((col.required || v !== '') && !/^\d{4}-(0[1-9]|1[0-2])-(0[1-9]|[12]\d|3[01])$/.test(v)) {
            badDate += 1;
          }
        }
        if (badDate > 0) {
          errors.push(`날짜 형식 오류 (${col.label}): ${badDate}행이 YYYY-MM-DD 형식이 아닙니다.`);
        }
      }
    }

    const seenKeys = new Set();
    const dupSamples = [];
    let dupCount = 0;
    const monthSet = new Set();
    for (const r of list) {
      if (r.report_month && /^\d{4}-\d{2}$/.test(String(r.report_month))) {
        monthSet.add(String(r.report_month));
      }
      const key = (contract.uniqueKey || []).map((k) => String(r[k] ?? '').trim()).join(' | ');
      if (seenKeys.has(key)) {
        dupCount += 1;
        if (dupSamples.length < 3) dupSamples.push(key);
      } else {
        seenKeys.add(key);
      }
    }
    if (dupCount > 0) {
      errors.push(`중복 키(${contract.uniqueKey.join('+')}) ${dupCount}건 발견: ${dupSamples.join(', ')}`);
    }

    // Scale anomaly & negative revenue checks
    const primaryCurCol = contract.columns.find((c) => c.type === 'currency' && c.required);
    if (primaryCurCol && list.length > 0) {
      const absVals = list
        .map((r) => Number(r[primaryCurCol.name]))
        .filter((n) => Number.isFinite(n) && n !== 0)
        .map((n) => Math.abs(n))
        .sort((a, b) => a - b);
      if (absVals.length > 0) {
        const median = absVals[Math.floor(absVals.length / 2)];
        if (contract.nativeUnit === 'krw') {
          if (median > 0 && median < 1000) {
            warnings.push('치과 표준 계약은 원(KRW) 단위입니다. 수치가 매우 작으니 만원/백만원 단위라면 ×10,000 또는 ×1,000,000 변환을 확인하세요.');
          }
        } else if (median >= 50000) {
          warnings.push('수치가 매우 큽니다(원 단위 데이터 의심). 단위 변환을 원→백만원(÷1,000,000)으로 설정해 주세요.');
        } else if (median > 0 && median < 1) {
          warnings.push('수치가 매우 작습니다(억원 단위 의심). 단위 변환을 억원→백만원(×100)으로 확인해 주세요.');
        }
      }
    }

    if (hSet.has('total_revenue')) {
      const negCount = list.filter((r) => Number(r.total_revenue) < 0).length;
      if (negCount > 0) {
        warnings.push(`병원매출(total_revenue)이 음수인 행이 ${negCount}건 있습니다.`);
      }
    }

    return {
      ok: errors.length === 0,
      errors,
      warnings,
      stats: {
        rowCount: list.length,
        uniqueKeys: seenKeys.size,
        months: Array.from(monthSet).sort(),
      },
    };
  }

  function fmtNum(v, decimals) {
    const n = Number(v);
    if (!Number.isFinite(n)) return '-';
    const d = decimals || 0;
    return n.toLocaleString('ko-KR', { minimumFractionDigits: d, maximumFractionDigits: d });
  }

  function fmtPct(v, decimals) {
    const n = Number(v);
    if (!Number.isFinite(n)) return '-';
    const d = decimals ?? 1;
    const sign = n < 0 ? '' : '';
    return `${sign}${n.toFixed(d)}%`;
  }

  function renderStackedBarSvgString(spec) {
    const labels = spec?.labels || [];
    const series = spec?.series || [];
    const chartTitle = spec?.title || '';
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

    const parts = [
      `<svg viewBox="0 0 ${w} ${h}" width="100%" role="img" aria-label="${escapeHtmlText(chartTitle)}" xmlns="http://www.w3.org/2000/svg">`,
      `<rect x="0" y="0" width="${w}" height="${h}" rx="6" fill="#ffffff"/>`,
    ];

    // Legend across top
    let legX = 12;
    for (const s of series) {
      parts.push(`<rect x="${legX}" y="9" width="10" height="10" rx="2" fill="${escapeHtmlText(s.color || '#1e3a5f')}"/>`);
      parts.push(
        `<text x="${legX + 14}" y="18" font-size="10.5" font-weight="600" fill="#1f2937" font-family="system-ui,sans-serif">${escapeHtmlText(s.name)}</text>`,
      );
      legX += Math.max(58, (String(s.name || '').length * 10) + 26);
    }

    // Horizontal gridlines
    for (let g = 0; g <= 3; g += 1) {
      const y = padT + (plotH * g) / 3;
      const tickVal = Math.round(maxTotal * (1 - g / 3));
      parts.push(`<line x1="${padL}" y1="${y.toFixed(1)}" x2="${w - padR}" y2="${y.toFixed(1)}" stroke="#e5e7eb" stroke-width="1"/>`);
      parts.push(
        `<text x="${padL - 6}" y="${(y + 3.5).toFixed(1)}" text-anchor="end" font-size="9.5" fill="#6b7280" font-family="system-ui,sans-serif">${fmtNum(tickVal, 0)}</text>`,
      );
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
          parts.push(
            `<rect x="${bx.toFixed(1)}" y="${curY.toFixed(1)}" width="${barW.toFixed(1)}" height="${segH.toFixed(1)}" fill="${escapeHtmlText(s.color || '#1e3a5f')}"/>`,
          );
          if (segH >= 15 && val > 0) {
            parts.push(
              `<text x="${(bx + barW / 2).toFixed(1)}" y="${(curY + segH / 2 + 3.5).toFixed(1)}" text-anchor="middle" font-size="9" font-weight="700" fill="${escapeHtmlText(s.textColor || '#ffffff')}" font-family="system-ui,sans-serif">${fmtNum(val, 1)}</text>`,
            );
          }
        }
      }
      const tot = totals[i] || 0;
      parts.push(
        `<text x="${(bx + barW / 2).toFixed(1)}" y="${Math.max(padT - 2, curY - 4).toFixed(1)}" text-anchor="middle" font-size="10" font-weight="700" fill="#111827" font-family="system-ui,sans-serif">${fmtNum(tot, 1)}</text>`,
      );
      parts.push(
        `<text x="${(bx + barW / 2).toFixed(1)}" y="${h - 14}" text-anchor="middle" font-size="10" font-weight="600" fill="#374151" font-family="system-ui,sans-serif">${escapeHtmlText(labels[i])}</text>`,
      );
    }

    parts.push('</svg>');
    return parts.join('');
  }

  function renderIbcsVarianceSvgString(spec) {
    const items = Array.isArray(spec?.items) ? spec.items : [];
    const chartTitle = spec?.title || 'IBCS 성장 브릿지';
    const w = 520;
    const h = 232;
    const padL = 44;
    const padR = 16;
    const padT = 34;
    const padB = 42;
    const plotW = w - padL - padR;
    const plotH = h - padT - padB;

    if (!items.length) {
      return `<svg viewBox="0 0 ${w} ${h}" width="100%" role="img" aria-label="${escapeHtmlText(chartTitle)}" xmlns="http://www.w3.org/2000/svg"><rect x="0" y="0" width="${w}" height="${h}" rx="6" fill="#ffffff"/><text x="${w / 2}" y="${h / 2}" text-anchor="middle" font-size="12" fill="#64748b" font-family="system-ui,sans-serif">성장 분해 데이터 대기</text></svg>`;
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

    const parts = [
      `<svg viewBox="0 0 ${w} ${h}" width="100%" role="img" aria-label="${escapeHtmlText(chartTitle)}" xmlns="http://www.w3.org/2000/svg">`,
      `<rect x="0" y="0" width="${w}" height="${h}" rx="6" fill="#ffffff"/>`,
      `<rect x="12" y="9" width="10" height="10" rx="2" fill="#132f54"/><text x="26" y="18" font-size="10" font-weight="600" fill="#1f2937" font-family="system-ui,sans-serif">기준/합계</text>`,
      `<rect x="92" y="9" width="10" height="10" rx="2" fill="#15803d"/><text x="106" y="18" font-size="10" font-weight="600" fill="#1f2937" font-family="system-ui,sans-serif">성장 (+)</text>`,
      `<rect x="164" y="9" width="10" height="10" rx="2" fill="#b91c1c"/><text x="178" y="18" font-size="10" font-weight="600" fill="#1f2937" font-family="system-ui,sans-serif">감소 (-)</text>`,
    ];

    for (let g = 0; g <= 3; g += 1) {
      const y = padT + (plotH * g) / 3;
      const tickVal = topVal - (span * g) / 3;
      parts.push(`<line x1="${padL}" y1="${y.toFixed(1)}" x2="${w - padR}" y2="${y.toFixed(1)}" stroke="#e5e7eb" stroke-width="1"/>`);
      parts.push(`<text x="${padL - 6}" y="${(y + 3.5).toFixed(1)}" text-anchor="end" font-size="9.5" fill="#6b7280" font-family="system-ui,sans-serif">${fmtNum(tickVal, 0)}</text>`);
    }

    const zeroY = yOf(0);
    parts.push(`<line x1="${padL}" y1="${zeroY.toFixed(1)}" x2="${w - padR}" y2="${zeroY.toFixed(1)}" stroke="#64748b" stroke-width="1"/>`);

    const slotW = plotW / Math.max(1, bars.length);
    const barW = Math.min(44, Math.max(18, slotW * 0.56));
    for (let i = 0; i < bars.length; i += 1) {
      const b = bars[i];
      const bx = padL + i * slotW + (slotW - barW) / 2;
      const y1 = yOf(Math.max(b.start, b.end));
      const y2 = yOf(Math.min(b.start, b.end));
      const bh = Math.max(2, y2 - y1);
      const fill = b.kind === 'total' ? '#132f54' : b.kind === 'pos' ? '#15803d' : '#b91c1c';
      parts.push(`<rect x="${bx.toFixed(1)}" y="${y1.toFixed(1)}" width="${barW.toFixed(1)}" height="${bh.toFixed(1)}" rx="2" fill="${fill}"/>`);

      if (i < bars.length - 1) {
        const nextBx = padL + (i + 1) * slotW + (slotW - barW) / 2;
        const connY = yOf(b.end);
        parts.push(`<line x1="${(bx + barW).toFixed(1)}" y1="${connY.toFixed(1)}" x2="${nextBx.toFixed(1)}" y2="${connY.toFixed(1)}" stroke="#94a3b8" stroke-dasharray="3 2" stroke-width="1"/>`);
      }
      const valTxt = b.kind === 'total' ? fmtNum(b.val, 1) : `${b.val >= 0 ? '+' : ''}${fmtNum(b.val, 1)}`;
      const lblY = b.kind === 'neg' ? Math.min(padT + plotH + 10, y2 + 11) : Math.max(padT - 2, y1 - 4);
      const valFill = b.kind === 'neg' ? '#b91c1c' : b.kind === 'pos' ? '#15803d' : '#111827';
      parts.push(`<text x="${(bx + barW / 2).toFixed(1)}" y="${lblY.toFixed(1)}" text-anchor="middle" font-size="10" font-weight="700" fill="${valFill}" font-family="system-ui,sans-serif">${escapeHtmlText(valTxt)}</text>`);
      parts.push(`<text x="${(bx + barW / 2).toFixed(1)}" y="${h - 10}" text-anchor="middle" font-size="9.5" font-weight="600" fill="#374151" font-family="system-ui,sans-serif">${escapeHtmlText(b.label)}</text>`);
    }
    parts.push('</svg>');
    return parts.join('');
  }

  function renderRollingForecastSvgString(spec) {
    const rows = Array.isArray(spec?.rows) ? spec.rows : [];
    const chartTitle = spec?.title || 'IBCS 3개월 예측 vs BP';
    const w = 520;
    const h = 240;
    const padL = 44;
    const padR = 16;
    const padT = 36;
    const padB = 46;
    const plotW = w - padL - padR;
    const plotH = h - padT - padB;

    if (!rows.length) {
      return `<svg viewBox="0 0 ${w} ${h}" width="100%" role="img" aria-label="${escapeHtmlText(chartTitle)}" xmlns="http://www.w3.org/2000/svg"><rect x="0" y="0" width="${w}" height="${h}" rx="6" fill="#ffffff"/><text x="${w / 2}" y="${h / 2}" text-anchor="middle" font-size="12" fill="#64748b" font-family="system-ui,sans-serif">예측 데이터 대기</text></svg>`;
    }

    const maxV = Math.max(
      1,
      ...rows.map((r) => Math.max(Number(r.bull_rev_eok || 0), Number(r.bp_rev_eok || 0), Number(r.base_rev_eok || 0))),
    ) * 1.16;
    const yOf = (v) => padT + plotH - (Math.max(0, v) / maxV) * plotH;

    const parts = [
      `<svg viewBox="0 0 ${w} ${h}" width="100%" role="img" aria-label="${escapeHtmlText(chartTitle)}" xmlns="http://www.w3.org/2000/svg">`,
      '<defs><pattern id="ibcs-hatch" width="6" height="6" patternTransform="rotate(45 0 0)" patternUnits="userSpaceOnUse"><rect width="6" height="6" fill="#eff6ff"/><line x1="0" y1="0" x2="0" y2="6" stroke="#1d4ed8" stroke-width="2.2"/></pattern></defs>',
      `<rect x="0" y="0" width="${w}" height="${h}" rx="6" fill="#ffffff"/>`,
      `<rect x="12" y="9" width="10" height="10" rx="2" fill="#132f54"/><text x="26" y="18" font-size="10" font-weight="600" fill="#1f2937" font-family="system-ui,sans-serif">실적 (AC)</text>`,
      `<rect x="94" y="9" width="10" height="10" rx="2" fill="url(#ibcs-hatch)" stroke="#1d4ed8"/><text x="108" y="18" font-size="10" font-weight="600" fill="#1f2937" font-family="system-ui,sans-serif">예측 (FC · Bull/Bear)</text>`,
      `<rect x="228" y="11" width="10" height="6" fill="#ffffff" stroke="#0f172a" stroke-width="1.5"/><text x="242" y="18" font-size="10" font-weight="600" fill="#1f2937" font-family="system-ui,sans-serif">계획 (BP)</text>`,
    ];

    for (let g = 0; g <= 3; g += 1) {
      const y = padT + (plotH * g) / 3;
      const tickVal = Math.round(maxV * (1 - g / 3));
      parts.push(`<line x1="${padL}" y1="${y.toFixed(1)}" x2="${w - padR}" y2="${y.toFixed(1)}" stroke="#e5e7eb" stroke-width="1"/>`);
      parts.push(`<text x="${padL - 6}" y="${(y + 3.5).toFixed(1)}" text-anchor="end" font-size="9.5" fill="#6b7280" font-family="system-ui,sans-serif">${fmtNum(tickVal, 0)}</text>`);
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
        parts.push(`<rect x="${bx.toFixed(1)}" y="${baseY.toFixed(1)}" width="${barW.toFixed(1)}" height="${baseH.toFixed(1)}" fill="url(#ibcs-hatch)" stroke="#1d4ed8" stroke-width="1.2"/>`);
        const cx = bx + barW / 2;
        const yBull = yOf(bullV);
        const yBear = yOf(bearV);
        parts.push(`<line x1="${cx.toFixed(1)}" y1="${yBull.toFixed(1)}" x2="${cx.toFixed(1)}" y2="${yBear.toFixed(1)}" stroke="#1e3a8a" stroke-width="1.5"/>`);
        parts.push(`<line x1="${(cx - 5).toFixed(1)}" y1="${yBull.toFixed(1)}" x2="${(cx + 5).toFixed(1)}" y2="${yBull.toFixed(1)}" stroke="#1e3a8a" stroke-width="1.5"/>`);
        parts.push(`<line x1="${(cx - 5).toFixed(1)}" y1="${yBear.toFixed(1)}" x2="${(cx + 5).toFixed(1)}" y2="${yBear.toFixed(1)}" stroke="#1e3a8a" stroke-width="1.5"/>`);
      } else {
        parts.push(`<rect x="${bx.toFixed(1)}" y="${baseY.toFixed(1)}" width="${barW.toFixed(1)}" height="${baseH.toFixed(1)}" fill="#132f54"/>`);
      }

      if (bpV > 0) {
        const bpY = yOf(bpV);
        parts.push(`<rect x="${(bx - 3).toFixed(1)}" y="${(bpY - 2.5).toFixed(1)}" width="${(barW + 6).toFixed(1)}" height="5" fill="#ffffff" stroke="#0f172a" stroke-width="1.5"/>`);
      }

      const topTxtY = Math.max(padT - 2, (isFc ? yOf(bullV) : baseY) - 4);
      parts.push(`<text x="${(bx + barW / 2).toFixed(1)}" y="${topTxtY.toFixed(1)}" text-anchor="middle" font-size="10" font-weight="700" fill="#111827" font-family="system-ui,sans-serif">${fmtNum(baseV, 1)}</text>`);
      parts.push(`<text x="${(bx + barW / 2).toFixed(1)}" y="${h - 22}" text-anchor="middle" font-size="9.5" font-weight="600" fill="#374151" font-family="system-ui,sans-serif">${escapeHtmlText(String(r.period || '').slice(2))}${isFc ? '(E)' : ''}</text>`);
      if (bpV > 0) {
        const diff = Number(r.var_vs_bp_eok ?? (baseV - bpV));
        const dCol = diff >= 0 ? '#15803d' : '#b91c1c';
        parts.push(`<text x="${(bx + barW / 2).toFixed(1)}" y="${h - 8}" text-anchor="middle" font-size="9" font-weight="700" fill="${dCol}" font-family="system-ui,sans-serif">${diff >= 0 ? '+' : ''}${fmtNum(diff, 1)}</text>`);
      }
    }
    parts.push('</svg>');
    return parts.join('');
  }

  function buildExecutiveReportModel(input) {
    const src = input || {};
    const reportDomain = String(src.reportDomain || 'maestro');
    const isDental = reportDomain === 'dental';
    const title = String(src.title || (isDental ? '단일 치과병원 월간 경영실적 보고서' : 'Project Maestro 경영실적 보고서'));
    const reportMonth = String(src.reportMonth || '2026-04');
    const unitLabel = String(src.unitLabel || (isDental ? '백만원' : '억원'));
    const pipelineTitle = String(src.pipelineTitle || 'MOA SQL 오케스트레이션 파이프라인');
    const labels = {
      brandChartTitle: String(src.brandChartTitle || (isDental ? `진료항목별 수납매출 추이 (${unitLabel})` : `브랜드별 매출 추이 (${unitLabel})`)),
      regionChartTitle: String(src.regionChartTitle || (isDental ? `비급여 vs 급여(보험) 추이 (${unitLabel})` : `서울 vs 서울 외 매출 추이 (${unitLabel})`)),
      slide2Heading: String(src.slide2Heading || (isDental ? '원장·상담실장별 성과 대사 및 데이터 품질(DQ) 검증' : '병원 · MSO 분리 손익 및 데이터 대사(DQ) 검증')),
      slide2TableTitle: String(src.slide2TableTitle || (isDental ? '1. 원장 · 상담실장별 상담 동의율 · 수납 · 환불 요약' : '1. 법인 구분별 손익 · MSO 수수료율 요약')),
      slide3BridgeTitle: String(src.slide3BridgeTitle || (isDental ? `진료항목별 전월비 매출 성장 Bridge (${unitLabel})` : `전년동월 대비 성장 분해 Bridge (${unitLabel})`)),
      slide3TableTitle: String(src.slide3TableTitle || (isDental ? '진료항목별 전월비 증감 · 상담 동의 퍼널' : '브랜드별 기존점·신규점 성장 & 마케팅 퍼널 (쌍지표)')),
      slide3AlertsTitle: String(src.slide3AlertsTitle || (isDental ? '원가(기공/재료) · 노쇼 · 리콜 · 상담 동의율 이상 경보' : '지점별 이상 징후 자동 탐지 (YoY -10%+ 또는 마케팅비율 38%+ 경보)')),
      slide4CashTitle: String(src.slide4CashTitle || (isDental ? '가용현금 · 선수금 부채 · 치료계획 파이프라인' : '브랜드별 가용현금 · MSO 미수금 · 익월 예약 선행지표')),
      regionSeriesA: isDental ? '비급여' : '서울',
      regionSeriesB: isDental ? '급여(보험)' : '서울 외',
    };
    const summaryRows = Array.isArray(src.summaryRows) ? src.summaryRows : [];
    const brandRows = Array.isArray(src.brandRows) ? src.brandRows : [];
    const regionRows = Array.isArray(src.regionRows) ? src.regionRows : [];
    const msoPlRows = Array.isArray(src.msoPlRows) ? src.msoPlRows : [];
    const dqResults = Array.isArray(src.dqResults) ? src.dqResults : [];
    const growthBridgeRows = Array.isArray(src.growthBridgeRows) ? src.growthBridgeRows : [];
    const branchAlertRows = Array.isArray(src.branchAlertRows) ? src.branchAlertRows : [];
    const cashArRows = Array.isArray(src.cashArRows) ? src.cashArRows : [];
    const forecastRows = Array.isArray(src.forecastRows) ? src.forecastRows : [];
    const dataGapNotes = Array.isArray(src.dataGapNotes) ? src.dataGapNotes : [];

    // Extract headline KPIs from summaryRows if present
    const revRow = summaryRows.find((r) => /병원매출|총\s*매출|수납매출|Total Revenue/i.test(String(r.metric || ''))) || summaryRows[0] || {};
    const mktRow = summaryRows.find((r) => /마케팅비|Marketing/i.test(String(r.metric || '')));
    const feeRow = summaryRows.find((r) => /MSO\s*수수료|순\s*MSO|변동원가|동의율/i.test(String(r.metric || '')));

    const curRev = Number(revRow.cur_month ?? revRow.month_val ?? 0);
    const prevYrRev = Number(revRow.prev_year_month ?? 0);
    const yoyPct = prevYrRev > 0 ? ((curRev - prevYrRev) / prevYrRev) * 100 : Number(revRow.yoy_pct ?? 0);
    const ytdRev = Number(revRow.ytd_cur ?? 0);
    const ytdPrev = Number(revRow.ytd_prev ?? 0);
    const ytdYoy = ytdPrev > 0 ? ((ytdRev - ytdPrev) / ytdPrev) * 100 : Number(revRow.ytd_yoy_pct ?? 0);
    const bpRev = Number(revRow.bp_target ?? revRow.annual_bp ?? 0);
    const annualProj = Number(revRow.annual_proj ?? 0);
    const bpAttain = bpRev > 0 && annualProj > 0 ? (annualProj / bpRev) * 100 : Number(revRow.bp_attain_pct ?? 0);
    const mktPct = curRev > 0 && mktRow ? (Math.abs(Number(mktRow.cur_month || 0)) / curRev) * 100 : Number(mktRow?.rev_pct ?? 0);
    const msoFeePct = feeRow && feeRow.isPct !== true && curRev > 0 ? (Math.abs(Number(feeRow.cur_month || 0)) / curRev) * 100 : Number(feeRow?.cur_month ?? feeRow?.rev_pct ?? 0);

    const kpis = [
      {
        label: isDental ? `당월 수납매출 (${reportMonth})` : `당월 병원매출 (${reportMonth})`,
        value: `${fmtNum(curRev, 1)}${unitLabel}`,
        delta: `${isDental ? '전월비' : 'YoY'} ${yoyPct >= 0 ? '+' : ''}${fmtPct(yoyPct, 1)}`,
        tone: yoyPct >= 0 ? 'up' : 'down',
      },
      {
        label: isDental ? 'YTD 누적 수납매출' : 'YTD 누적 병원매출',
        value: `${fmtNum(ytdRev, 1)}${unitLabel}`,
        delta: `YoY ${ytdYoy >= 0 ? '+' : ''}${fmtPct(ytdYoy, 1)}`,
        tone: ytdYoy >= 0 ? 'up' : 'down',
      },
      {
        label: '연환산 매출 / BP 달성률',
        value: `${fmtNum(annualProj, 1)}${unitLabel}`,
        delta: bpRev > 0 ? `BP ${fmtNum(bpRev, 1)}${unitLabel} (${fmtPct(bpAttain, 1)})` : 'BP 기준 대기',
        tone: bpAttain >= 95 ? 'up' : 'warn',
      },
      {
        label: isDental ? '마케팅비율 / 변동원가율' : '마케팅비율 / 순 MSO 수수료율',
        value: `${fmtPct(mktPct, 1)} / ${fmtPct(msoFeePct, 1)}`,
        delta: `DQ 검증 ${dqResults.filter((d) => d.passed).length}/${dqResults.length} 통과`,
        tone: dqResults.every((d) => d.passed) ? 'up' : 'warn',
      },
    ];

    // Build stacked chart series from brandRows (expects period, brand, revenue)
    const brandPalette = ['#132f54', '#e5a93c', '#7c828d', '#b91c1c', '#0f766e'];
    const periodOrder = [];
    const seenP = new Set();
    for (const r of brandRows) {
      const p = String(r.period || '');
      if (p && !seenP.has(p)) {
        seenP.add(p);
        periodOrder.push(p);
      }
    }
    const brandNames = [];
    const seenB = new Set();
    for (const r of brandRows) {
      const b = String(r.brand || '');
      if (b && !seenB.has(b)) {
        seenB.add(b);
        brandNames.push(b);
      }
    }
    const brandChart = {
      title: labels.brandChartTitle,
      labels: periodOrder,
      series: brandNames.map((b, idx) => ({
        name: b,
        color: brandPalette[idx % brandPalette.length],
        textColor: idx === 1 ? '#111827' : '#ffffff',
        values: periodOrder.map((p) => {
          const hit = brandRows.find((r) => String(r.period) === p && String(r.brand) === b);
          return Number(hit?.revenue || 0);
        }),
      })),
    };

    // Build region chart (서울 vs 서울 외 or 비급여 vs 급여)
    const regPeriods = [];
    const seenRp = new Set();
    for (const r of regionRows) {
      const p = String(r.period || '');
      if (p && !seenRp.has(p)) {
        seenRp.add(p);
        regPeriods.push(p);
      }
    }
    const regionChart = {
      title: labels.regionChartTitle,
      labels: regPeriods,
      series: [
        {
          name: labels.regionSeriesA,
          color: '#132f54',
          textColor: '#ffffff',
          values: regPeriods.map((p) => Number(regionRows.find((r) => String(r.period) === p && String(r.region) === '서울')?.revenue || 0)),
        },
        {
          name: labels.regionSeriesB,
          color: '#e5a93c',
          textColor: '#111827',
          values: regPeriods.map((p) => Number(regionRows.find((r) => String(r.period) === p && String(r.region) !== '서울')?.revenue || 0)),
        },
      ],
    };

    // Deterministic commentary (numbers directly from SQL results)
    const latestP = periodOrder[periodOrder.length - 1] || reportMonth;
    const latestBrands = brandRows
      .filter((r) => String(r.period) === latestP)
      .sort((a, b) => Number(b.revenue || 0) - Number(a.revenue || 0));
    const topBrand = latestBrands[0];
    const latestNonSeoul = Number(regionRows.find((r) => String(r.period) === latestP && String(r.region) !== '서울')?.revenue || 0);
    const latestSeoul = Number(regionRows.find((r) => String(r.period) === latestP && String(r.region) === '서울')?.revenue || 0);
    const nonSeoulShare = latestSeoul + latestNonSeoul > 0 ? (latestNonSeoul / (latestSeoul + latestNonSeoul)) * 100 : 0;

    const passCnt = dqResults.filter((d) => d.passed && d.severity !== 'warn').length;
    const warnCnt = dqResults.filter((d) => d.severity === 'warn').length;
    const failCnt = dqResults.filter((d) => !d.passed).length;

    // Slide 3: Growth Bridge chart (IBCS Waterfall)
    const gbTotal =
      growthBridgeRows.find((r) => r.highlight || /합계/.test(String(r.brand || ''))) ||
      growthBridgeRows.reduce(
        (acc, r) => ({
          prev_rev_eok: acc.prev_rev_eok + Number(r.prev_rev_eok || 0),
          same_store_delta_eok: acc.same_store_delta_eok + Number(r.same_store_delta_eok || 0),
          new_store_rev_eok: acc.new_store_rev_eok + Number(r.new_store_rev_eok || 0),
          closed_store_delta_eok: acc.closed_store_delta_eok + Number(r.closed_store_delta_eok || 0),
          cur_rev_eok: acc.cur_rev_eok + Number(r.cur_rev_eok || 0),
        }),
        { prev_rev_eok: 0, same_store_delta_eok: 0, new_store_rev_eok: 0, closed_store_delta_eok: 0, cur_rev_eok: 0 },
      );
    const growthBridgeChart = {
      title: labels.slide3BridgeTitle,
      unitLabel,
      items: growthBridgeRows.length
        ? [
            { label: isDental ? '전월매출' : '전년동월', value: Number(gbTotal.prev_rev_eok || 0), kind: 'total' },
            { label: isDental ? '전월대비 증감' : '기존점 증감', value: Number(gbTotal.same_store_delta_eok || 0), kind: 'delta' },
            { label: '신규/기타', value: Number(gbTotal.new_store_rev_eok || 0), kind: 'delta' },
            { label: '감소/이탈', value: Number(gbTotal.closed_store_delta_eok || 0), kind: 'delta' },
            { label: '당월실적', value: Number(gbTotal.cur_rev_eok || 0), kind: 'total' },
          ]
        : [],
    };

    // Slide 4: Cash/AR/Bookings/Forecast KPIs + Rolling 3M Chart + Decision Asks
    const cashSummary = computeSlide4CashSummary(unitLabel, cashArRows, forecastRows);
    const cashTotalRow = cashSummary.cashTotalRow || {};
    const cashKpis = cashSummary.cashKpis;
    const fcNext3 = cashSummary.fcNext3;
    const fcSumBase = cashSummary.fcSumBase;
    const fcSumBp = cashSummary.fcSumBp;
    const fcGap = cashSummary.fcGap;
    const fcGapPct = cashSummary.fcGapPct;

    const forecastChart = {
      title: `최근 3M 실적 + 향후 3M Rolling 예측 vs BP (${unitLabel})`,
      unitLabel,
      rows: forecastRows,
    };

    const worstBranch = branchAlertRows.find((r) => r.alert_level === 'CRITICAL') || branchAlertRows.find((r) => r.alert_level === 'WARN');
    const overdueBrand = cashSummary.overdueBrand;
    const cashArRowsForAsks = cashArRows;
    const defaultAsks = [];
    if (worstBranch) {
      defaultAsks.push({
        priority: worstBranch.alert_level === 'CRITICAL' ? '긴급 (P1)' : '주의 (P2)',
        topic: `${worstBranch.brand} ${worstBranch.branch} 매출·마케팅 이상 대응`,
        situation: `당월 ${fmtNum(worstBranch.cur_rev_eok, 1)}${unitLabel} (YoY ${fmtPct(worstBranch.yoy_pct, 1)}, 마케팅비율 ${fmtPct(worstBranch.mkt_ratio_pct, 1)}) — ${worstBranch.alert_reason || '효율 저하'}.`,
        options: 'A안: CPA 비효율 매체 20% 축소·상담전환 코칭 / B안: 2주 한시 프로모션 후 재평가',
        owner: '기획실 · 브랜드 본부장',
        ask: 'A안(마케팅 상한 33% 캡 적용) 승인 요청',
      });
    }
    if (overdueBrand) {
      defaultAsks.push({
        priority: '주의 (P2)',
        topic: `${overdueBrand.brand} MSO 30일 초과 미수 정산 회수`,
        situation: `MSO 미수금 중 30일 초과 연체 ${fmtNum(overdueBrand.overdue_30d_eok, 1)}${unitLabel} (연체율 ${fmtPct(overdueBrand.overdue_ratio_pct, 1)}) 발생.`,
        options: 'A안: 익월 5일 자동이체 일괄 정산 / B안: 2회 분할 상환 약정',
        owner: '재무실 · MSO 정산팀',
        ask: '정산 기일 표준화(말일 마감 후 D+10 수금) 지침 승인',
      });
    }
    if (fcNext3.length && fcSumBp > 0) {
      defaultAsks.push({
        priority: fcGap < 0 ? '전략 (P1)' : '점검 (P3)',
        topic: `향후 3개월 BP 편차 (${fcGap >= 0 ? '+' : ''}${fmtNum(fcGap, 1)}${unitLabel}) 대응 계획`,
        situation: `3개월 Rolling Base ${fmtNum(fcSumBase, 1)}${unitLabel} vs BP ${fmtNum(fcSumBp, 1)}${unitLabel} (${fcGap >= 0 ? '+' : ''}${fmtPct(fcGapPct, 1)}).`,
        options: fcGap < 0 ? 'A안: 신규점 램프업 집중 지원 / B안: 고객단가 시술 비중 확대' : 'A안: 현 궤적 유지 및 성수기 인력 선채용 / B안: BP 상향 재조정',
        owner: '전 브랜드 대표 · 기획실',
        ask: fcGap < 0 ? '신규점·고단가 패키지 집중 집행안 선택 요청' : '분기 인력·예산 배분 계획 확정 요청',
      });
    }
    if (!defaultAsks.length) {
      defaultAsks.push({
        priority: '정기 (P3)',
        topic: '전 브랜드 월간 실적 · MSO 정산 정상 범위 확인',
        situation: `기준월(${reportMonth}) 주요 지점·DQ 검증이 기준 범위 내에서 운영 중입니다.`,
        options: '현 운영 기조 유지 및 차월 선행지표 모니터링 지속',
        owner: '기획실',
        ask: '월간 실적 마감 승인',
      });
    }
    const decisionAsks = Array.isArray(src.decisionAsks) && src.decisionAsks.length ? src.decisionAsks : defaultAsks;

    const commentaries = Array.isArray(src.commentaries) && src.commentaries.length
      ? src.commentaries
      : isDental
        ? [
            {
              heading: '진료항목 · 비급여 매출 변동 요인',
              bullets: [
                `기준월(${reportMonth}) 총 수납매출은 ${fmtNum(curRev, 1)}${unitLabel}(전월비 ${yoyPct >= 0 ? '+' : ''}${fmtPct(yoyPct, 1)}), YTD 누적은 ${fmtNum(ytdRev, 1)}${unitLabel}입니다.`,
                topBrand
                  ? `최대 기여 진료항목은 ${topBrand.brand}(${fmtNum(topBrand.revenue, 1)}${unitLabel})이며, 비급여 비중은 ${fmtPct(100 - nonSeoulShare, 1)}(${fmtNum(latestSeoul, 1)}${unitLabel})입니다.`
                  : '진료항목별 세부 추이는 하단 누적 막대 차트 기준으로 자동 집계되었습니다.',
              ],
            },
            {
              heading: '원가 · 목표 달성 · 데이터 대사(DQ)',
              bullets: [
                `연간 목표 대비 현재 추세(${fmtPct(bpAttain, 1)})를 점검하며, 변동원가율(기공료+재료비) 및 상담실장별 동의율 편차에 대한 즉시 대응이 필요합니다.`,
                `마케팅비율은 매출 대비 ${fmtPct(mktPct, 1)}, 변동원가율은 ${fmtPct(msoFeePct, 1)}이며, 오케스트레이션 DQ 검증 ${passCnt}건 통과 · 경고 ${warnCnt}건 · 실패 ${failCnt}건입니다.`,
              ],
            },
          ]
        : [
            {
              heading: '매출 · 브랜드별 변동 요인',
              bullets: [
                `기준월(${reportMonth}) 병원 총매출은 ${fmtNum(curRev, 1)}${unitLabel}(YoY ${yoyPct >= 0 ? '+' : ''}${fmtPct(yoyPct, 1)}), YTD 누적 매출은 ${fmtNum(ytdRev, 1)}${unitLabel}(YoY ${ytdYoy >= 0 ? '+' : ''}${fmtPct(ytdYoy, 1)})입니다.`,
                topBrand
                  ? `최근 기간(${latestP}) 최대 매출 브랜드는 ${topBrand.brand}(${fmtNum(topBrand.revenue, 1)}${unitLabel})이며, 연환산 매출 ${fmtNum(annualProj, 1)}${unitLabel} 기준 BP 대비 ${fmtPct(bpAttain, 1)}${bpAttain < 98 ? ` (잔여 격차 ${fmtNum(Math.max(0, bpRev - annualProj), 1)}${unitLabel} 만회 필요)` : ' (BP 목표 순항)'} 추세입니다.`
                  : '브랜드별 세부 추이는 하단 누적 막대 차트 기준으로 자동 집계되었습니다.',
              ],
            },
            {
              heading: '서울/지방 비중 · 미수/비용 · 데이터 검증',
              bullets: [
                `최근 기간(${latestP}) 서울 외(지방) 지점 매출 비중은 ${fmtPct(nonSeoulShare, 1)}(서울 ${fmtNum(latestSeoul, 1)}${unitLabel} vs 서울 외 ${fmtNum(latestNonSeoul, 1)}${unitLabel})입니다.`,
                `마케팅비율은 매출 대비 ${fmtPct(mktPct, 1)}, 순 MSO 수수료율은 ${fmtPct(msoFeePct, 1)}${Number(cashTotalRow.overdue_30d_eok || 0) > 0 ? `, MSO 30일+ 연체는 ${fmtNum(cashTotalRow.overdue_30d_eok, 1)}${unitLabel}` : ''}이며, 오케스트레이션 DQ 검증 ${passCnt}건 통과 · 경고 ${warnCnt}건 · 실패 ${failCnt}건입니다.`,
              ],
            },
          ];

    return {
      reportKind: 'executive_4slide',
      reportDomain,
      labels,
      title,
      reportMonth,
      unitLabel,
      pipelineTitle,
      generatedAt: new Date().toISOString().slice(0, 19).replace('T', ' '),
      kpis,
      summaryRows,
      brandChart,
      regionChart,
      commentaries,
      msoPlRows,
      dqResults,
      growthBridgeRows,
      growthBridgeChart,
      branchAlertRows,
      cashKpis,
      cashArRows,
      forecastRows,
      forecastChart,
      decisionAsks,
      dataGapNotes,
    };
  }

  function round1(v) {
    return Math.round(Number(v || 0) * 10) / 10;
  }

  function computeSlide4CashSummary(unitLabel, cashArRows, forecastRows) {
    const listCash = Array.isArray(cashArRows) ? cashArRows : [];
    const listFc = Array.isArray(forecastRows) ? forecastRows : [];
    const cashTotalRow =
      listCash.find((r) => r.highlight || /합계/.test(String(r.brand || ''))) ||
      listCash.reduce(
        (acc, r) => ({
          total_cash_eok: acc.total_cash_eok + Number(r.total_cash_eok || 0),
          mso_ar_eok: acc.mso_ar_eok + Number(r.mso_ar_eok || 0),
          overdue_30d_eok: acc.overdue_30d_eok + Number(r.overdue_30d_eok || 0),
          next_month_bookings: acc.next_month_bookings + Number(r.next_month_bookings || 0),
          runway_months: Math.max(acc.runway_months, Number(r.runway_months || 0)),
          booking_mom_pct: Number(r.booking_mom_pct || acc.booking_mom_pct || 0),
          data_status: r.data_status || acc.data_status,
        }),
        { total_cash_eok: 0, mso_ar_eok: 0, overdue_30d_eok: 0, next_month_bookings: 0, runway_months: 0, booking_mom_pct: 0, data_status: '' },
      );
    const hasCash = Number(cashTotalRow.total_cash_eok || 0) > 0;
    const hasBook = Number(cashTotalRow.next_month_bookings || 0) > 0;
    const fcNext3 = listFc.filter((r) => String(r.row_type || '') === 'Forecast');
    const fcSumBase = fcNext3.reduce((s, r) => s + Number(r.base_rev_eok || 0), 0);
    const fcSumBp = fcNext3.reduce((s, r) => s + Number(r.bp_rev_eok || 0), 0);
    const fcGap = fcSumBase - fcSumBp;
    const fcGapPct = fcSumBp > 0 ? (fcGap / fcSumBp) * 100 : 0;
    const arOverduePct =
      Number(cashTotalRow.mso_ar_eok || 0) > 0
        ? (Number(cashTotalRow.overdue_30d_eok || 0) / Number(cashTotalRow.mso_ar_eok)) * 100
        : 0;

    const cashKpis = [
      {
        label: '총 가용현금 / Runway',
        value: hasCash ? `${fmtNum(cashTotalRow.total_cash_eok, 1)}${unitLabel}` : '원천 연동 예정',
        delta: hasCash ? `고정비 기준 Runway ${fmtNum(cashTotalRow.runway_months, 1)}개월` : '은행 잔액·ERP 시재 연동 필요',
        tone: hasCash && Number(cashTotalRow.runway_months || 0) < 3 ? 'down' : 'up',
      },
      {
        label: 'MSO 정산/미수 · 30일 연체',
        value: Number(cashTotalRow.mso_ar_eok || 0) > 0 ? `${fmtNum(cashTotalRow.mso_ar_eok, 1)}${unitLabel}` : '원천 연동 예정',
        delta:
          Number(cashTotalRow.mso_ar_eok || 0) > 0
            ? `30일+ 연체 ${fmtNum(cashTotalRow.overdue_30d_eok, 1)}${unitLabel} (${fmtPct(arOverduePct, 1)})`
            : '세금계산서 수금일 Aging 연동 필요',
        tone: Number(cashTotalRow.overdue_30d_eok || 0) > 0 ? 'warn' : 'up',
      },
      {
        label: '익월 사전 예약 잔량 (선행)',
        value: hasBook ? `${fmtNum(cashTotalRow.next_month_bookings, 0)}건` : '원천 연동 예정',
        delta: hasBook
          ? `전월비 ${Number(cashTotalRow.booking_mom_pct || 0) >= 0 ? '+' : ''}${fmtPct(cashTotalRow.booking_mom_pct, 1)}`
          : 'CRM/EMR 익월 예약건 연동 필요',
        tone: Number(cashTotalRow.booking_mom_pct || 0) < -5 ? 'warn' : 'up',
      },
      {
        label: '향후 3개월 예측 vs BP',
        value: fcNext3.length ? `${fmtNum(fcSumBase, 1)}${unitLabel}` : '예측 대기',
        delta:
          fcSumBp > 0
            ? `BP ${fmtNum(fcSumBp, 1)}${unitLabel} (${fcGap >= 0 ? '+' : ''}${fmtPct(fcGapPct, 1)})`
            : 'BP 월별 기준 대기',
        tone: fcSumBp > 0 && fcGap < 0 ? 'warn' : 'up',
      },
    ];
    const overdueBrand = listCash.find((r) => !r.highlight && Number(r.overdue_30d_eok || 0) > 0);
    return { cashKpis, cashTotalRow, fcNext3, fcSumBase, fcSumBp, fcGap, fcGapPct, overdueBrand };
  }

  function simulateExecutiveWhatIf(model, adjustments) {
    const clone = JSON.parse(JSON.stringify(model || {}));
    const adj = adjustments || {};
    const clamp = (n, lo, hi) => Math.min(hi, Math.max(lo, Number.isFinite(Number(n)) ? Number(n) : 0));
    const mktDeltaPctPts = clamp(adj.mktDeltaPctPts, -5, 5);
    const rampBoostPct = clamp(adj.rampBoostPct, -20, 30);
    const arCollectionPct = clamp(adj.arCollectionPct, 0, 100);

    if (mktDeltaPctPts === 0 && rampBoostPct === 0 && arCollectionPct === 0) {
      clone.whatIfMeta = {
        active: false,
        mktDeltaPctPts: 0,
        rampBoostPct: 0,
        arCollectionPct: 0,
        summary: '',
      };
      return clone;
    }

    const scale = 1 + rampBoostPct / 100;
    clone.forecastRows = (clone.forecastRows || []).map((r) => {
      if (String(r.row_type || '') !== 'Forecast') return r;
      const origBase = Number(r.base_rev_eok || 0);
      const base = round1(origBase * scale);
      const bull = round1(Number(r.bull_rev_eok || origBase) * scale);
      const bear = round1(Number(r.bear_rev_eok || origBase) * scale);
      const revDelta = base - origBase;
      const bpRev = Number(r.bp_rev_eok || 0);
      const varVsBp = round1(base - bpRev);
      const msoOp = round1(Number(r.mso_op_base_eok || 0) - base * (mktDeltaPctPts / 100) * 0.35 + revDelta * 0.13);
      return {
        ...r,
        base_rev_eok: base,
        bull_rev_eok: bull,
        bear_rev_eok: bear,
        var_vs_bp_eok: varVsBp,
        mso_op_base_eok: msoOp,
      };
    });

    clone.cashArRows = (clone.cashArRows || []).map((r) => {
      const origOverdue = Number(r.overdue_30d_eok || 0);
      const collected = round1(origOverdue * (arCollectionPct / 100));
      const hospCash = Number(r.hospital_cash_eok ?? r.hospital_cash_balance ?? 0);
      const newMsoCash = round1(Number(r.mso_cash_eok || 0) + collected);
      const origTotalCash = Number(r.total_cash_eok || hospCash + Number(r.mso_cash_eok || 0));
      const newTotalCash = round1(hospCash + newMsoCash);
      const newOverdue = round1(Math.max(0, origOverdue - collected));
      const origRunway = Number(r.runway_months || 0);
      const newRunway = origTotalCash > 0 && origRunway > 0 ? round1(origRunway * (newTotalCash / origTotalCash)) : origRunway;
      const msoAr = Number(r.mso_ar_eok || 0);
      const newOverdueRatio = msoAr > 0 ? round1((newOverdue / msoAr) * 100) : 0;
      return {
        ...r,
        mso_cash_eok: newMsoCash,
        total_cash_eok: newTotalCash,
        overdue_30d_eok: newOverdue,
        overdue_ratio_pct: newOverdueRatio,
        runway_months: newRunway,
      };
    });

    if (clone.forecastChart) {
      clone.forecastChart = { ...clone.forecastChart, rows: clone.forecastRows };
    }
    const recomputed = computeSlide4CashSummary(clone.unitLabel || '억원', clone.cashArRows, clone.forecastRows);
    clone.cashKpis = recomputed.cashKpis;
    clone.whatIfMeta = {
      active: true,
      mktDeltaPctPts,
      rampBoostPct,
      arCollectionPct,
      summary: `마케팅비율 ${mktDeltaPctPts >= 0 ? '+' : ''}${mktDeltaPctPts.toFixed(1)}%p · 신규점 램프업 ${rampBoostPct >= 0 ? '+' : ''}${rampBoostPct.toFixed(0)}% · 30일 연체 회수 ${arCollectionPct.toFixed(0)}%`,
    };
    return clone;
  }

  function buildExecutiveSnapshotSummary(model) {
    const m = model || {};
    const revRow = (m.summaryRows || []).find((r) => r.highlight) || (m.summaryRows || [])[0] || {};
    const msoSumRow = (m.msoPlRows || []).find((r) => r.highlight || /합계/.test(String(r.brand || ''))) || {};
    const cashSum = computeSlide4CashSummary(m.unitLabel || '억원', m.cashArRows, m.forecastRows);
    const criticalBranches = (m.branchAlertRows || [])
      .filter((r) => String(r.alert_level || '') === 'CRITICAL')
      .map((r) => `${r.brand || ''}·${r.branch || ''}`.replace(/^·|·$/g, ''));

    return {
      reportMonth: String(m.reportMonth || ''),
      capturedAt: new Date().toISOString().slice(0, 19).replace('T', ' '),
      curRevEok: round1(revRow.cur_month || 0),
      yoyPct: round1(revRow.yoy_pct || 0),
      bpAttainPct: round1(revRow.bp_attain_pct || 0),
      msoOpEok: round1(msoSumRow.mso_op || 0),
      totalCashEok: round1(cashSum.cashTotalRow.total_cash_eok || 0),
      overdue30dEok: round1(cashSum.cashTotalRow.overdue_30d_eok || 0),
      runwayMonths: round1(cashSum.cashTotalRow.runway_months || 0),
      criticalBranches,
      forecastGapEok: round1(cashSum.fcGap || 0),
    };
  }

  function diffExecutiveSnapshots(prevSnap, curSnap) {
    if (!prevSnap || typeof prevSnap !== 'object' || !curSnap || typeof curSnap !== 'object') {
      return {
        hasPrev: false,
        revDeltaEok: 0,
        bpDeltaPctPts: 0,
        cashDeltaEok: 0,
        runwayDeltaMonths: 0,
        newCritical: [],
        resolvedCritical: [],
      };
    }
    const prevSet = new Set(Array.isArray(prevSnap.criticalBranches) ? prevSnap.criticalBranches : []);
    const curSet = new Set(Array.isArray(curSnap.criticalBranches) ? curSnap.criticalBranches : []);
    return {
      hasPrev: true,
      prevReportMonth: String(prevSnap.reportMonth || ''),
      revDeltaEok: round1(Number(curSnap.curRevEok || 0) - Number(prevSnap.curRevEok || 0)),
      bpDeltaPctPts: round1(Number(curSnap.bpAttainPct || 0) - Number(prevSnap.bpAttainPct || 0)),
      cashDeltaEok: round1(Number(curSnap.totalCashEok || 0) - Number(prevSnap.totalCashEok || 0)),
      runwayDeltaMonths: round1(Number(curSnap.runwayMonths || 0) - Number(prevSnap.runwayMonths || 0)),
      newCritical: Array.from(curSet).filter((b) => !prevSet.has(b)),
      resolvedCritical: Array.from(prevSet).filter((b) => !curSet.has(b)),
    };
  }

  function buildExecutiveAlertMarkdown(model) {
    const m = model || {};
    const snap = buildExecutiveSnapshotSummary(m);
    const unit = m.unitLabel || '억원';
    const alerts = (m.branchAlertRows || []).filter((r) => r.alert_level === 'CRITICAL' || r.alert_level === 'WARN');
    const asks = m.decisionAsks || [];

    const lines = [
      `## [MOA 경영 브리프] ${m.reportMonth || ''} 병원·MSO 실적 및 의사결정 요약`,
      `- 당월 매출: **${fmtNum(snap.curRevEok, 1)}${unit}** (YoY ${snap.yoyPct >= 0 ? '+' : ''}${fmtPct(snap.yoyPct, 1)}, BP 달성률 ${fmtPct(snap.bpAttainPct, 1)})`,
      `- MSO 영업이익: **${fmtNum(snap.msoOpEok, 1)}${unit}** · 총현금 **${fmtNum(snap.totalCashEok, 1)}${unit}** (Runway ${fmtNum(snap.runwayMonths, 1)}개월 · 30일 연체 ${fmtNum(snap.overdue30dEok, 1)}${unit})`,
    ];
    if (m.whatIfMeta?.active && m.whatIfMeta.summary) {
      lines.push(`- 적용 시뮬레이션(What-If): ${m.whatIfMeta.summary}`);
    }
    lines.push('');
    lines.push('### 1. 이상 징후 경보 지점');
    if (alerts.length === 0) {
      lines.push('- CRITICAL/WARN 경보 지점 없음');
    } else {
      for (const a of alerts.slice(0, 8)) {
        lines.push(`- **[${a.alert_level}] ${a.brand} · ${a.branch}**: ${fmtNum(a.cur_rev_eok, 1)}${unit} (YoY ${fmtPct(a.yoy_pct, 1)}, MKT ${fmtPct(a.mkt_ratio_pct, 1)}) — ${a.alert_reason || ''}`);
      }
    }
    lines.push('');
    lines.push('### 2. 대표 의사결정 요청 (Decision Ask)');
    for (const d of asks) {
      lines.push(`- **[${d.priority || 'P2'}] ${d.topic || ''}** (${d.owner || '기획실'}): ${d.ask || ''}`);
    }
    return lines.join('\n');
  }

  function generateExecutiveReportHtml(modelInput) {
    const m = modelInput && modelInput.kpis ? modelInput : buildExecutiveReportModel(modelInput);
    const kpiCardsHtml = (m.kpis || [])
      .map(
        (k) =>
          `<div class="kpi-card tone-${escapeHtmlText(k.tone || 'up')}"><div class="kpi-lbl">${escapeHtmlText(k.label)}</div><div class="kpi-val">${escapeHtmlText(k.value)}</div><div class="kpi-sub">${escapeHtmlText(k.delta)}</div></div>`,
      )
      .join('');

    const summaryBody = (m.summaryRows || [])
      .map((r) => {
        const cls = r.highlight ? ' class="row-hi"' : r.isPct ? ' class="row-pct"' : '';
        const unitSuffix = r.isPct ? '%p' : '';
        return `<tr${cls}>
          <td class="col-label">${escapeHtmlText(r.metric || '')}</td>
          <td>${escapeHtmlText(r.cur_month_str ?? fmtNum(r.cur_month, r.decimals ?? 1))}</td>
          <td>${escapeHtmlText(r.prev_year_month_str ?? fmtNum(r.prev_year_month, r.decimals ?? 1))}</td>
          <td class="col-yoy">${escapeHtmlText(r.yoy_str ?? (r.yoy_pct !== undefined ? `${fmtPct(r.yoy_pct, 0)}` : '-'))}</td>
          <td>${escapeHtmlText(r.ytd_cur_str ?? fmtNum(r.ytd_cur, r.decimals ?? 1))}</td>
          <td>${escapeHtmlText(r.ytd_prev_str ?? fmtNum(r.ytd_prev, r.decimals ?? 1))}</td>
          <td class="col-yoy">${escapeHtmlText(r.ytd_yoy_str ?? (r.ytd_yoy_pct !== undefined ? `${fmtPct(r.ytd_yoy_pct, 0)}` : '-'))}</td>
          <td>${escapeHtmlText(r.annual_proj_str ?? fmtNum(r.annual_proj, r.decimals ?? 1))}</td>
          <td>${escapeHtmlText(r.bp_target_str ?? fmtNum(r.bp_target, r.decimals ?? 1))}</td>
          <td>${escapeHtmlText(r.bp_attain_str ?? (r.bp_attain_pct !== undefined ? `${fmtPct(r.bp_attain_pct, 1)}${unitSuffix}` : '-'))}</td>
        </tr>`;
      })
      .join('');

    const brandSvg = renderStackedBarSvgString(m.brandChart);
    const regionSvg = renderStackedBarSvgString(m.regionChart);

    const commHtml = (m.commentaries || [])
      .map(
        (c) =>
          `<div class="comm-box"><h4>${escapeHtmlText(c.heading)}</h4><ul>${(c.bullets || []).map((b) => `<li>${escapeHtmlText(b)}</li>`).join('')}</ul></div>`,
      )
      .join('');

    const msoRowsHtml = (m.msoPlRows || [])
      .map(
        (r) =>
          `<tr${r.highlight ? ' class="row-hi"' : ''}>
            <td class="col-label">${escapeHtmlText(r.entity_scope || '')}</td>
            <td>${escapeHtmlText(r.brand || '')}</td>
            <td>${escapeHtmlText(r.hospital_revenue_str ?? fmtNum(r.hospital_revenue, 1))}</td>
            <td>${escapeHtmlText(r.mso_revenue_str ?? fmtNum(r.mso_revenue, 1))}</td>
            <td>${escapeHtmlText(r.mso_cost_str ?? fmtNum(r.mso_cost, 1))}</td>
            <td>${escapeHtmlText(r.mso_op_str ?? fmtNum(r.mso_op, 1))}</td>
            <td>${escapeHtmlText(r.mso_op_margin_str ?? fmtPct(r.mso_op_margin_pct, 1))}</td>
            <td>${escapeHtmlText(r.fee_rate_str ?? fmtPct(r.fee_rate_pct, 1))}</td>
          </tr>`,
      )
      .join('');

    const dqHtml = (m.dqResults || [])
      .map((d) => {
        const badge = !d.passed ? 'FAIL' : d.severity === 'warn' ? 'WARN' : 'PASS';
        const bCls = !d.passed ? 'dq-fail' : d.severity === 'warn' ? 'dq-warn' : 'dq-pass';
        return `<tr><td>${escapeHtmlText(d.nodeLabel)}</td><td>${escapeHtmlText(d.rule)}</td><td><span class="dq-badge ${bCls}">${badge}</span></td><td>${escapeHtmlText(d.detail)}</td></tr>`;
      })
      .join('');

    const bridgeSvg = renderIbcsVarianceSvgString(m.growthBridgeChart);
    const forecastSvg = renderRollingForecastSvgString(m.forecastChart);

    const growthRowsHtml = (m.growthBridgeRows || [])
      .map(
        (r) =>
          `<tr${r.highlight ? ' class="row-hi"' : ''}>
            <td class="col-label">${escapeHtmlText(r.brand || '')}</td>
            <td>${escapeHtmlText(fmtNum(r.prev_rev_eok, 1))}</td>
            <td>${escapeHtmlText((Number(r.same_store_delta_eok || 0) >= 0 ? '+' : '') + fmtNum(r.same_store_delta_eok, 1))}</td>
            <td>${escapeHtmlText((Number(r.new_store_rev_eok || 0) >= 0 ? '+' : '') + fmtNum(r.new_store_rev_eok, 1))}</td>
            <td>${escapeHtmlText(fmtNum(r.cur_rev_eok, 1))}</td>
            <td class="col-yoy">${escapeHtmlText(fmtPct(r.yoy_pct, 1))}</td>
            <td>${escapeHtmlText(fmtNum(r.db_count, 0))}</td>
            <td>${escapeHtmlText(fmtNum(r.db_cpl_krw, 0))}</td>
            <td>${escapeHtmlText(fmtPct(r.db_to_consult_pct, 1))}</td>
            <td>${escapeHtmlText(fmtNum(r.arpu_manwon, 1))}</td>
            <td>${escapeHtmlText(fmtPct(r.mkt_ratio_pct, 1))}</td>
          </tr>`,
      )
      .join('');

    const branchAlertsHtml = (m.branchAlertRows || [])
      .slice(0, 10)
      .map((r) => {
        const lvl = String(r.alert_level || 'OK');
        const bCls = lvl === 'CRITICAL' ? 'dq-fail' : lvl === 'WARN' ? 'dq-warn' : 'dq-pass';
        return `<tr>
          <td><span class="dq-badge ${bCls}">${escapeHtmlText(lvl)}</span></td>
          <td class="col-label">${escapeHtmlText(`${r.brand || ''} · ${r.branch || ''}`)}</td>
          <td>${escapeHtmlText(r.store_type || '')}</td>
          <td>${escapeHtmlText(fmtNum(r.cur_rev_eok, 1))}</td>
          <td class="col-yoy">${escapeHtmlText(fmtPct(r.yoy_pct, 1))}</td>
          <td>${escapeHtmlText(fmtPct(r.mom_pct, 1))}</td>
          <td>${escapeHtmlText(fmtPct(r.mkt_ratio_pct, 1))}</td>
          <td>${escapeHtmlText(fmtNum(r.arpu_manwon, 1))}</td>
          <td class="col-label">${escapeHtmlText(r.alert_reason || '')}</td>
        </tr>`;
      })
      .join('');

    const cashKpisHtml = (m.cashKpis || [])
      .map(
        (k) =>
          `<div class="kpi-card tone-${escapeHtmlText(k.tone || 'up')}"><div class="kpi-lbl">${escapeHtmlText(k.label)}</div><div class="kpi-val">${escapeHtmlText(k.value)}</div><div class="kpi-sub">${escapeHtmlText(k.delta)}</div></div>`,
      )
      .join('');

    const forecastRowsHtml = (m.forecastRows || [])
      .map(
        (r) =>
          `<tr${String(r.row_type) === 'Forecast' ? ' class="row-pct"' : ''}>
            <td class="col-label">${escapeHtmlText(r.period || '')}</td>
            <td>${escapeHtmlText(r.row_type || '')}</td>
            <td>${escapeHtmlText(fmtNum(r.base_rev_eok, 1))}</td>
            <td>${escapeHtmlText(fmtNum(r.bear_rev_eok, 1))} ~ ${escapeHtmlText(fmtNum(r.bull_rev_eok, 1))}</td>
            <td>${escapeHtmlText(fmtNum(r.bp_rev_eok, 1))}</td>
            <td class="col-yoy">${escapeHtmlText((Number(r.var_vs_bp_eok || 0) >= 0 ? '+' : '') + fmtNum(r.var_vs_bp_eok, 1))}</td>
            <td>${escapeHtmlText(fmtNum(r.mso_op_base_eok, 1))}</td>
          </tr>`,
      )
      .join('');

    const cashArHtml = (m.cashArRows || [])
      .map(
        (r) =>
          `<tr${r.highlight ? ' class="row-hi"' : ''}>
            <td class="col-label">${escapeHtmlText(r.brand || '')}</td>
            <td>${escapeHtmlText(fmtNum(r.hospital_cash_eok, 1))}</td>
            <td>${escapeHtmlText(fmtNum(r.mso_cash_eok, 1))}</td>
            <td>${escapeHtmlText(fmtNum(r.total_cash_eok, 1))}</td>
            <td>${escapeHtmlText(fmtNum(r.mso_ar_eok, 1))}</td>
            <td>${escapeHtmlText(fmtNum(r.overdue_30d_eok, 1))}</td>
            <td>${escapeHtmlText(fmtNum(r.runway_months, 1))}</td>
            <td>${escapeHtmlText(fmtNum(r.next_month_bookings, 0))}</td>
            <td class="col-label">${escapeHtmlText(r.data_status || '')}</td>
          </tr>`,
      )
      .join('');

    const decisionHtml = (m.decisionAsks || [])
      .map(
        (d) => `<div class="decision-card">
          <div class="decision-head"><span class="dq-badge ${/긴급|P1/.test(String(d.priority || '')) ? 'dq-fail' : /주의|P2/.test(String(d.priority || '')) ? 'dq-warn' : 'dq-pass'}">${escapeHtmlText(d.priority || '')}</span><strong>${escapeHtmlText(d.topic || '')}</strong></div>
          <p class="decision-line"><strong>현황:</strong> ${escapeHtmlText(d.situation || '')}</p>
          <p class="decision-line"><strong>검토안:</strong> ${escapeHtmlText(d.options || '')}</p>
          <p class="decision-ask"><strong>대표 결정 요청 (${escapeHtmlText(d.owner || '')}):</strong> ${escapeHtmlText(d.ask || '')}</p>
        </div>`,
      )
      .join('');

    const gapBannerHtml = (m.dataGapNotes || []).length
      ? `<div class="gap-banner"><strong>원천 연동 Gap 안내:</strong> ${m.dataGapNotes.map((g) => escapeHtmlText(g)).join(' · ')}</div>`
      : '';
    const whatIfBannerHtml = m.whatIfMeta?.active
      ? `<div class="gap-banner"><strong>What-If 민감도 시뮬레이션 적용:</strong> ${escapeHtmlText(m.whatIfMeta.summary || '')}</div>`
      : '';
    const dqTotal = (m.dqResults || []).length;
    const dqPass = (m.dqResults || []).filter((d) => d.passed).length;
    const lineageText = `DQ ${dqPass}/${dqTotal} 통과 · ${m.whatIfMeta?.active ? 'What-If 시뮬레이션' : '실측/표준 집계'}`;

    return [
      '<!DOCTYPE html><html lang="ko"><head><meta charset="utf-8">',
      `<title>${escapeHtmlText(m.title)}</title>`,
      '<style>',
      '@page{size:A4 landscape;margin:8mm}',
      '*{box-sizing:border-box}body{margin:0;padding:18px;background:#eef2f7;color:#111827;font-family:system-ui,-apple-system,"Segoe UI",sans-serif;line-height:1.4}',
      '.slide{background:#ffffff;max-width:1180px;margin:0 auto 20px auto;padding:22px 26px;border-radius:10px;box-shadow:0 4px 18px rgba(15,23,42,.08);page-break-after:always;overflow-x:auto}',
      '.slide:last-of-type{page-break-after:auto}',
      '.hd{display:flex;justify-content:space-between;align-items:flex-end;gap:12px;flex-wrap:wrap;border-bottom:2px solid #132f54;padding-bottom:10px;margin-bottom:14px}',
      '.hd h1{margin:0;font-size:21px;color:#132f54;letter-spacing:-0.02em}',
      '.hd .sub{margin:3px 0 0;font-size:12px;color:#475569}',
      '.hd .meta{text-align:right;font-size:11.5px;color:#475569}',
      '.kpi-grid{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:10px;margin-bottom:14px}',
      '.kpi-card{border:1px solid #cbd5e1;border-top:3px solid #132f54;border-radius:8px;padding:9px 11px;background:#f8fafc}',
      '.kpi-card.tone-warn{border-top-color:#d97706}.kpi-card.tone-down{border-top-color:#b91c1c}',
      '.kpi-lbl{font-size:11px;color:#475569;font-weight:600}.kpi-val{font-size:18px;font-weight:800;color:#0f172a;margin:3px 0}.kpi-sub{font-size:11px;color:#334155}',
      'table{width:100%;border-collapse:collapse;font-size:11.5px;margin-bottom:14px}',
      'th,td{border:1px solid #cbd5e1;padding:5px 7px;text-align:right;white-space:nowrap}',
      'th{background:#132f54;color:#ffffff;font-weight:700;text-align:center}',
      'td.col-label{text-align:left;font-weight:600}',
      'tr.row-hi td{background:#e8f0fe;font-weight:700}',
      'tr.row-pct td{background:#f8fafc;font-style:italic;color:#334155}',
      'th.col-yoy,td.col-yoy{background:#fdf2f4;color:#991b1b;font-weight:700}th.col-yoy{background:#8b1e3f;color:#ffffff}',
      '.charts-grid{display:grid;grid-template-columns:1fr 1fr;gap:14px;margin-bottom:12px}',
      '.chart-card{border:1px solid #cbd5e1;border-radius:8px;overflow:hidden;background:#ffffff}',
      '.chart-card h3{margin:0;padding:6px 10px;background:#132f54;color:#ffffff;font-size:12px;text-align:center}',
      '.comm-grid{display:grid;grid-template-columns:1fr 1fr;gap:14px}',
      '.comm-box{border:1px solid #cbd5e1;border-radius:8px;padding:10px 12px;background:#f8fafc;font-size:11.5px;overflow-x:auto}',
      '.comm-box h4{margin:0 0 6px;font-size:12.5px;color:#132f54}',
      '.comm-box ul{margin:0;padding-left:16px}.comm-box li{margin-bottom:4px}',
      '.sec-title{margin:12px 0 6px;font-size:14px;color:#132f54;border-left:4px solid #132f54;padding-left:8px}',
      '.note{font-size:11px;color:#475569;background:#f1f5f9;border-radius:6px;padding:8px 10px;margin-bottom:12px}',
      '.dq-badge{display:inline-block;padding:1px 7px;border-radius:999px;font-size:10.5px;font-weight:700}',
      '.dq-pass{background:#dcfce7;color:#166534}.dq-warn{background:#fef3c7;color:#92400e}.dq-fail{background:#fee2e2;color:#991b1b}',
      '.decision-grid{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:10px;margin-top:8px}',
      '.decision-card{border:1px solid #cbd5e1;border-left:4px solid #132f54;border-radius:8px;padding:9px 11px;background:#f8fafc;font-size:11px}',
      '.decision-head{display:flex;align-items:center;gap:6px;margin-bottom:5px;color:#0f172a;font-size:12px}',
      '.decision-line{margin:3px 0;color:#334155}',
      '.decision-ask{margin:5px 0 0;color:#132f54;font-weight:700}',
      '.gap-banner{font-size:11px;color:#92400e;background:#fffbeb;border:1px solid #fcd34d;border-radius:6px;padding:7px 10px;margin-bottom:10px}',
      '@media(max-width:900px){.decision-grid,.charts-grid,.comm-grid{grid-template-columns:1fr}.kpi-grid{grid-template-columns:repeat(2,minmax(0,1fr))}}',
      '@media(max-width:720px){body{padding:8px}.slide{padding:14px 12px}.kpi-grid{grid-template-columns:1fr}.hd .meta{text-align:left}}',
      '.slide-nav{max-width:1180px;margin:0 auto 12px auto;display:flex;gap:8px;align-items:center;flex-wrap:wrap}',
      '.slide-nav button{border:1px solid #cbd5e1;background:#ffffff;color:#1e293b;padding:6px 12px;border-radius:999px;font-size:12px;font-weight:700;cursor:pointer}',
      '.slide-nav button.is-active{background:#132f54;border-color:#132f54;color:#ffffff}',
      '.slide.is-hidden{display:none}',
      '@media print{body{background:#fff;padding:0}.slide-nav{display:none}.slide{box-shadow:none;margin:0;padding:8px 12px;border-radius:0}.slide.is-hidden{display:block !important}}',
      '</style></head><body>',
      '<nav class="slide-nav" aria-label="슬라이드 전환">',
      '<button type="button" data-slide="1">Slide 1 · 경영실적</button>',
      '<button type="button" data-slide="2">Slide 2 · MSO 손익·DQ</button>',
      '<button type="button" data-slide="3">Slide 3 · 성장분해·경보</button>',
      '<button type="button" data-slide="4">Slide 4 · 현금·예측·결정</button>',
      '<button type="button" data-slide="all">전체 보기 (1~4)</button>',
      '</nav>',
      '<section class="slide" id="slide-1" data-label="1. 병원·MSO 경영실적 요약">',
      `<div class="hd"><div><h1>${escapeHtmlText(m.title)}</h1><p class="sub">실적보고 – 병원 및 MSO 재무·운영 KPI 요약 (단위: ${escapeHtmlText(m.unitLabel)})</p></div><div class="meta"><div>보고 기준월: <strong>${escapeHtmlText(m.reportMonth)}</strong></div><div>${escapeHtmlText(lineageText)} · ${escapeHtmlText(m.generatedAt)}</div></div></div>`,
      `<div class="kpi-grid">${kpiCardsHtml}</div>`,
      '<table><thead><tr><th rowspan="2">항목</th><th colspan="3">당월 실적 (Monthly)</th><th colspan="3">연간 누적 (YTD)</th><th colspan="3">연간 전망 vs 사업계획(BP)</th></tr>',
      '<tr><th>당월</th><th>전년동월</th><th class="col-yoy">YoY</th><th>당년 YTD</th><th>전년 YTD</th><th class="col-yoy">YoY</th><th>연환산</th><th>목표(BP)</th><th>달성률</th></tr></thead>',
      `<tbody>${summaryBody}</tbody></table>`,
      '<div class="charts-grid">',
      `<div class="chart-card"><h3>${escapeHtmlText(m.brandChart?.title || `By Brand (${m.unitLabel})`)}</h3>${brandSvg}</div>`,
      `<div class="chart-card"><h3>${escapeHtmlText(m.regionChart?.title || `Region (${m.unitLabel})`)}</h3>${regionSvg}</div>`,
      '</div>',
      `<div class="comm-grid">${commHtml}</div>`,
      '</section>',
      '<section class="slide" id="slide-2" data-label="2. 손익·성과 및 DQ 검증">',
      `<div class="hd"><div><h1>${escapeHtmlText(m.labels?.slide2Heading || '병원 · MSO 분리 손익 및 데이터 대사(DQ) 검증')}</h1><p class="sub">파이프라인: ${escapeHtmlText(m.pipelineTitle)}</p></div><div class="meta"><div>보고 기준월: <strong>${escapeHtmlText(m.reportMonth)}</strong></div><div>MOA SQL Orchestration</div></div></div>`,
      m.reportDomain === 'dental'
        ? '<div class="note">원칙: 수납 기준 매출과 상담 동의 금액을 분리해 실수납 vs 동의 파이프라인·환불률을 함께 점검합니다.</div>'
        : '<div class="note">원칙: 병원과 MSO는 내부거래(MSO 수수료·마케팅 정산 등)가 겹칠 수 있으므로 <strong>병원 별도 / MSO 별도 / 단순합산(내부거래 제거 전 참고)</strong>을 분리 표기합니다. 모든 수치는 SQL 집계 결과입니다.</div>',
      `<h2 class="sec-title">${escapeHtmlText(m.labels?.slide2TableTitle || '1. 법인 구분별 손익 · MSO 수수료율 요약')}</h2>`,
      m.reportDomain === 'dental'
        ? '<table><thead><tr><th>상담실장</th><th>담당원장</th><th>원장 수납매출</th><th>상담 동의액</th><th>환불액</th><th>순성과</th><th>상담 동의율</th><th>환불률</th></tr></thead>'
        : '<table><thead><tr><th>구분 (Entity Scope)</th><th>브랜드/법인</th><th>병원매출</th><th>MSO 영업매출</th><th>MSO 영업비용</th><th>MSO 영업이익</th><th>영업이익률</th><th>MSO 수수료율</th></tr></thead>',
      `<tbody>${msoRowsHtml}</tbody></table>`,
      '<h2 class="sec-title">2. 오케스트레이션 데이터 품질(DQ) · Sanity Check 결과</h2>',
      '<table><thead><tr><th>파이프라인 노드</th><th>검증 규칙</th><th>판정</th><th>검증 상세</th></tr></thead>',
      `<tbody>${dqHtml}</tbody></table>`,
      '</section>',
      '<section class="slide" id="slide-3" data-label="3. 성장 원인 분해 · 퍼널 · 이상 경보">',
      `<div class="hd"><div><h1>성장 원인 분해 · 퍼널 효율 &amp; 이상 경보</h1><p class="sub">원인 분해 · 쌍지표(전환·객단가·비용비율) · 하위/이상 항목</p></div><div class="meta"><div>보고 기준월: <strong>${escapeHtmlText(m.reportMonth)}</strong></div><div>Balanced Scorecard · Grove Paired KPI</div></div></div>`,
      '<div class="charts-grid">',
      `<div class="chart-card"><h3>${escapeHtmlText(m.labels?.slide3BridgeTitle || `IBCS 전년비 매출 성장 Bridge (${m.unitLabel})`)}</h3>${bridgeSvg}</div>`,
      `<div class="comm-box"><h4>${escapeHtmlText(m.labels?.slide3TableTitle || '브랜드별 기존점·신규점 성장 & 마케팅 퍼널 (쌍지표)')}</h4><table><thead><tr><th>${m.reportDomain === 'dental' ? '진료항목' : '브랜드'}</th><th>기준</th><th>증감</th><th>기타</th><th>당월</th><th class="col-yoy">변동%</th><th>${m.reportDomain === 'dental' ? '상담수' : 'DB수'}</th><th>${m.reportDomain === 'dental' ? '평균동의(만)' : 'CPL'}</th><th>${m.reportDomain === 'dental' ? '동의율' : '상담률'}</th><th>객단가</th><th>${m.reportDomain === 'dental' ? '비중' : 'MKT%'}</th></tr></thead>` + `<tbody>${growthRowsHtml}</tbody></table></div>`,
      '</div>',
      `<h2 class="sec-title">${escapeHtmlText(m.labels?.slide3AlertsTitle || '지점별 이상 징후 자동 탐지 (YoY -10%+ 또는 마케팅비율 38%+ 경보)')}</h2>`,
      '<table><thead><tr><th>등급</th><th>구분 · 항목</th><th>유형</th><th>실적</th><th class="col-yoy">지표1%</th><th>지표2%</th><th>지표3%</th><th>지표4</th><th>이상 원인 요약</th></tr></thead>',
      `<tbody>${branchAlertsHtml}</tbody></table>`,
      '</section>',
      '<section class="slide" id="slide-4" data-label="4. 현금·미수 · 3개월 예측 · 의사결정">',
      `<div class="hd"><div><h1>현금·미수 · 향후 3개월 예측 &amp; 대표 의사결정 안건</h1><p class="sub">IBCS Rolling Forecast(실적 vs 예측 vs BP) · 현금/정산 리스크 · Minto 결론 우선 안건</p></div><div class="meta"><div>보고 기준월: <strong>${escapeHtmlText(m.reportMonth)}</strong></div><div>Minto Pyramid · IBCS Standard</div></div></div>`,
      whatIfBannerHtml,
      gapBannerHtml,
      `<div class="kpi-grid">${cashKpisHtml}</div>`,
      '<div class="charts-grid">',
      `<div class="chart-card"><h3>최근 3M 실적 + 3M Rolling 예측 vs BP (${escapeHtmlText(m.unitLabel)})</h3>${forecastSvg}</div>`,
      '<div><h2 class="sec-title">월별 예측 · Bull/Bear 범위 · BP 편차</h2><table><thead><tr><th>월</th><th>구분</th><th>Base</th><th>Bear~Bull</th><th>BP목표</th><th class="col-yoy">BP편차</th><th>영업이익(E)</th></tr></thead>' + `<tbody>${forecastRowsHtml}</tbody></table></div>`,
      '</div>',
      `<h2 class="sec-title">${escapeHtmlText(m.labels?.slide4CashTitle || '브랜드별 가용현금 · MSO 미수금 · 익월 예약 선행지표')}</h2>`,
      m.reportDomain === 'dental'
        ? '<table><thead><tr><th>구분</th><th>가용현금</th><th>선수금부채</th><th>현금잔액</th><th>미수금</th><th>30일연체</th><th>Runway(월)</th><th>차월예약추정</th><th>선행파이프라인</th></tr></thead>'
        : '<table><thead><tr><th>브랜드</th><th>병원현금</th><th>MSO현금</th><th>총현금</th><th>MSO미수</th><th>30일연체</th><th>Runway(월)</th><th>익월예약(건)</th><th>데이터상태</th></tr></thead>',
      `<tbody>${cashArHtml}</tbody></table>`,
      '<h2 class="sec-title">대표 의사결정 요청 (Decision Ask)</h2>',
      `<div class="decision-grid">${decisionHtml}</div>`,
      '</section>',
      '<script>(function(){var slides=Array.prototype.slice.call(document.querySelectorAll("section.slide"));var btns=Array.prototype.slice.call(document.querySelectorAll(".slide-nav button[data-slide]"));function showSlide(target){var n=Number(target);var mode=(n>=1&&n<=slides.length&&String(n)===String(target))?String(n):"all";slides.forEach(function(s,idx){var pageNo=String(idx+1);var hide=mode!=="all"&&pageNo!==mode;s.classList.toggle("is-hidden",hide);});btns.forEach(function(b){var active=b.getAttribute("data-slide")===mode;b.classList.toggle("is-active",active);b.setAttribute("aria-pressed",active?"true":"false");});window.scrollTo(0,0);}btns.forEach(function(b){b.addEventListener("click",function(){showSlide(b.getAttribute("data-slide"));});});function applyHash(){var m=(window.location.hash||"").match(/slide-(\d+)/i);if(m)showSlide(m[1]);}window.addEventListener("hashchange",applyHash);window.addEventListener("message",function(ev){if(ev.source!==window.parent)return;var d=ev&&ev.data;if(d&&d.type==="moa-review-goto"&&d.pageNo)showSlide(String(d.pageNo));});var inFrame=false;try{inFrame=window.self!==window.top;}catch(e){inFrame=true;}var initHash=(window.location.hash||"").match(/slide-(\d+)/i);if(initHash)showSlide(initHash[1]);else showSlide(inFrame?"1":"all");})();</script>',
      '</body></html>',
    ].join('\n');
  }

  function buildDailyFlashReportModel(input) {
    const src = input || {};
    const kpiRow = Array.isArray(src.kpiRows) && src.kpiRows.length ? src.kpiRows[0] : (src.kpiRow || {});
    const categoryRows = Array.isArray(src.categoryRows) ? src.categoryRows : [];
    const staffRows = Array.isArray(src.staffRows) ? src.staffRows : [];
    const exceptionRows = Array.isArray(src.exceptionRows) ? src.exceptionRows : [];
    const dqResults = Array.isArray(src.dqResults) ? src.dqResults : [];
    const reportDate = String(src.reportDate || kpiRow.report_date || '2026-04-30');
    const title = String(src.title || `단일 치과병원 일일 경영 마감 보고 (${reportDate})`);
    const pipelineTitle = String(src.pipelineTitle || '단일 치과병원 일일 마감 오케스트레이션');
    const unitLabel = String(src.unitLabel || '만원');

    const todayRev = Number(kpiRow.today_rev_manwon || 0);
    const todayNonpay = Number(kpiRow.today_nonpay_manwon || 0);
    const todayRefund = Number(kpiRow.today_refund_manwon || 0);
    const mtdRev = Number(kpiRow.mtd_rev_manwon || 0);
    const monthTgt = Number(kpiRow.month_target_manwon || 0);
    const mtdAttain = Number(kpiRow.mtd_attain_pct || 0);
    const elapsedDays = Number(kpiRow.elapsed_days || 0);
    const totalDays = Number(kpiRow.total_working_days || 0);
    const remainDays = Number(kpiRow.remain_days || 0);
    const reqRunrate = Number(kpiRow.required_daily_runrate_manwon || 0);
    const todayConsent = Number(kpiRow.today_consent_pct || 0);
    const tgtConsent = Number(kpiRow.target_consent_pct || 72);
    const todayConsults = Number(kpiRow.today_consults || 0);
    const todayAgreed = Number(kpiRow.today_agreed || 0);
    const todayNoshowPct = Number(kpiRow.today_noshow_pct || 0);
    const chairUtil = Number(kpiRow.chair_util_pct || 0);
    const todayVisited = Number(kpiRow.today_visited || 0);
    const todayNew = Number(kpiRow.today_new_patients || 0);
    const nextDayBook = Number(kpiRow.next_day_bookings || 0);
    const next7dBook = Number(kpiRow.next_7d_bookings || 0);
    const mtdUnagreed = Number(kpiRow.mtd_unagreed_fu || 0);

    const kpis = [
      {
        label: `당일 실수납 매출 (${reportDate})`,
        value: `${fmtNum(todayRev, 1)}${unitLabel}`,
        delta: `비급여 ${fmtNum(todayNonpay, 1)}${unitLabel} · 환불 ${fmtNum(todayRefund, 1)}${unitLabel}`,
        tone: todayRefund >= 100 ? 'warn' : 'up',
      },
      {
        label: `MTD 누적 (${elapsedDays}/${totalDays}일)`,
        value: `${fmtNum(mtdRev, 1)}${unitLabel} (${fmtPct(mtdAttain, 1)})`,
        delta: `잔여 ${remainDays}일 필요 일매출 ${fmtNum(reqRunrate, 1)}${unitLabel}`,
        tone: mtdAttain >= 90 ? 'up' : 'warn',
      },
      {
        label: '당일 치료계획 동의율',
        value: `${fmtPct(todayConsent, 1)} (${todayAgreed}/${todayConsults}건)`,
        delta: `월 목표 ${fmtPct(tgtConsent, 1)} · 동의 ${fmtNum(kpiRow.today_agreed_manwon || 0, 1)}${unitLabel}`,
        tone: todayConsent >= tgtConsent ? 'up' : 'warn',
      },
      {
        label: '당일 노쇼율 / 체어 가동률',
        value: `${fmtPct(todayNoshowPct, 1)} / ${fmtPct(chairUtil, 1)}`,
        delta: `내원 ${fmtNum(todayVisited, 0)}명 (신환 ${fmtNum(todayNew, 0)}명)`,
        tone: todayNoshowPct >= 12 ? 'down' : 'up',
      },
    ];

    const categoryChart = {
      title: `당일 vs 일평균 진료항목 수납 비교 (${unitLabel})`,
      labels: categoryRows.map((c) => String(c.treatment_category || '')),
      series: [
        {
          name: '당일 수납',
          color: '#132f54',
          textColor: '#ffffff',
          values: categoryRows.map((c) => Number(c.today_rev_manwon || 0)),
        },
        {
          name: 'MTD 일평균',
          color: '#e5a93c',
          textColor: '#111827',
          values: categoryRows.map((c) => (elapsedDays > 0 ? Math.round((Number(c.mtd_rev_manwon || 0) / elapsedDays) * 10) / 10 : 0)),
        },
      ],
    };

    const critList = exceptionRows.filter((e) => e.alert_level === 'CRITICAL');
    const commentaries = [
      {
        heading: '오늘의 마감 요약 & 목표 페이스',
        bullets: [
          `기준일(${reportDate}) 수납 ${fmtNum(todayRev, 1)}${unitLabel}, MTD 누적 ${fmtNum(mtdRev, 1)}${unitLabel}(목표 ${fmtNum(monthTgt, 1)}${unitLabel} 대비 ${fmtPct(mtdAttain, 1)})를 기록했습니다.`,
          `남은 영업일 ${remainDays}일 동안 일평균 ${fmtNum(reqRunrate, 1)}${unitLabel} 달성 시 월 목표에 도달합니다.`,
        ],
      },
      {
        heading: '익일(D+1) 준비 & 즉시 조치 필요 항목',
        bullets: [
          `익일 확정 예약 ${fmtNum(nextDayBook, 0)}건 · 향후 7일 예약 ${fmtNum(next7dBook, 0)}건 · 당월 미동의 상담 F/U 대기 ${fmtNum(mtdUnagreed, 0)}건입니다.`,
          critList.length
            ? `긴급(CRITICAL) 경보 ${critList.length}건: ${critList.map((c) => `${c.target_name}(${c.alert_reason})`).slice(0, 2).join(' / ')}`
            : '당일 CRITICAL 이상 징후 없이 정상 마감 범위입니다.',
        ],
      },
    ];

    return {
      reportKind: 'daily_flash',
      title,
      reportDate,
      reportMonth: reportDate,
      unitLabel,
      pipelineTitle,
      generatedAt: new Date().toISOString().slice(0, 19).replace('T', ' '),
      kpis,
      kpiRow,
      categoryRows,
      categoryChart,
      staffRows,
      exceptionRows,
      dqResults,
      nextDaySummary: {
        nextDayBook,
        next7dBook,
        mtdUnagreed,
        remainDays,
        reqRunrate,
      },
      commentaries,
    };
  }

  function generateDailyFlashReportHtml(modelInput) {
    const m = modelInput && modelInput.reportKind === 'daily_flash' ? modelInput : buildDailyFlashReportModel(modelInput);
    const kpiCardsHtml = (m.kpis || [])
      .map(
        (k) =>
          `<div class="kpi-card tone-${escapeHtmlText(k.tone || 'up')}"><div class="kpi-lbl">${escapeHtmlText(k.label)}</div><div class="kpi-val">${escapeHtmlText(k.value)}</div><div class="kpi-sub">${escapeHtmlText(k.delta)}</div></div>`,
      )
      .join('');
    const catSvg = renderStackedBarSvgString(m.categoryChart);
    const catRowsHtml = (m.categoryRows || [])
      .map(
        (r) =>
          `<tr><td class="col-label">${escapeHtmlText(r.treatment_category || '')}</td><td>${escapeHtmlText(r.payer_type || '')}</td><td>${escapeHtmlText(fmtNum(r.today_rev_manwon, 1))}</td><td>${escapeHtmlText(fmtNum(r.today_refund_manwon, 1))}</td><td>${escapeHtmlText(fmtNum(r.mtd_rev_manwon, 1))}</td><td class="col-yoy">${escapeHtmlText(fmtPct(r.today_share_pct, 1))}</td></tr>`,
      )
      .join('');
    const staffRowsHtml = (m.staffRows || [])
      .map(
        (r) =>
          `<tr><td class="col-label">${escapeHtmlText(r.doctor_name || '')}</td><td>${escapeHtmlText(r.counselor_name || '')}</td><td>${escapeHtmlText(fmtNum(r.consults, 0))}</td><td>${escapeHtmlText(fmtNum(r.agreed, 0))}</td><td class="col-yoy">${escapeHtmlText(fmtPct(r.consent_pct, 1))}</td><td>${escapeHtmlText(fmtNum(r.proposed_manwon, 1))}</td><td>${escapeHtmlText(fmtNum(r.agreed_manwon, 1))}</td></tr>`,
      )
      .join('');
    const excRowsHtml = (m.exceptionRows || [])
      .map((r) => {
        const lvl = String(r.alert_level || 'OK');
        const bCls = lvl === 'CRITICAL' ? 'dq-fail' : lvl === 'WARN' ? 'dq-warn' : 'dq-pass';
        return `<tr><td><span class="dq-badge ${bCls}">${escapeHtmlText(lvl)}</span></td><td class="col-label">${escapeHtmlText(r.scope || '')}</td><td class="col-label">${escapeHtmlText(r.target_name || '')}</td><td>${escapeHtmlText(fmtNum(r.metric_val, 1))}${escapeHtmlText(r.unit || '')}</td><td class="col-label">${escapeHtmlText(r.alert_reason || '')}</td></tr>`;
      })
      .join('');
    const commHtml = (m.commentaries || [])
      .map((c) => `<div class="comm-box"><h4>${escapeHtmlText(c.heading)}</h4><ul>${(c.bullets || []).map((b) => `<li>${escapeHtmlText(b)}</li>`).join('')}</ul></div>`)
      .join('');
    const dqTotal = (m.dqResults || []).length;
    const dqPass = (m.dqResults || []).filter((d) => d.passed).length;

    return [
      '<!DOCTYPE html><html lang="ko"><head><meta charset="utf-8">',
      `<title>${escapeHtmlText(m.title)}</title>`,
      '<style>',
      '@page{size:A4 landscape;margin:8mm}',
      '*{box-sizing:border-box}body{margin:0;padding:18px;background:#eef2f7;color:#111827;font-family:system-ui,-apple-system,"Segoe UI",sans-serif;line-height:1.4}',
      '.slide{background:#ffffff;max-width:1180px;margin:0 auto 20px auto;padding:22px 26px;border-radius:10px;box-shadow:0 4px 18px rgba(15,23,42,.08);page-break-after:always;overflow-x:auto}',
      '.slide:last-of-type{page-break-after:auto}',
      '.hd{display:flex;justify-content:space-between;align-items:flex-end;gap:12px;flex-wrap:wrap;border-bottom:2px solid #132f54;padding-bottom:10px;margin-bottom:14px}',
      '.hd h1{margin:0;font-size:21px;color:#132f54}.hd .sub{margin:3px 0 0;font-size:12px;color:#475569}.hd .meta{text-align:right;font-size:11.5px;color:#475569}',
      '.kpi-grid{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:10px;margin-bottom:14px}',
      '.kpi-card{border:1px solid #cbd5e1;border-top:3px solid #132f54;border-radius:8px;padding:9px 11px;background:#f8fafc}',
      '.kpi-card.tone-warn{border-top-color:#d97706}.kpi-card.tone-down{border-top-color:#b91c1c}',
      '.kpi-lbl{font-size:11px;color:#475569;font-weight:600}.kpi-val{font-size:18px;font-weight:800;color:#0f172a;margin:3px 0}.kpi-sub{font-size:11px;color:#334155}',
      '.charts-grid,.comm-grid{display:grid;grid-template-columns:1fr 1fr;gap:14px;margin-bottom:12px}',
      '.chart-card{border:1px solid #cbd5e1;border-radius:8px;overflow:hidden;background:#ffffff}.chart-card h3{margin:0;padding:6px 10px;background:#132f54;color:#ffffff;font-size:12px;text-align:center}',
      '.comm-box{border:1px solid #cbd5e1;border-radius:8px;padding:10px 12px;background:#f8fafc;font-size:11.5px;overflow-x:auto}.comm-box h4{margin:0 0 6px;font-size:12.5px;color:#132f54}.comm-box ul{margin:0;padding-left:16px}',
      'table{width:100%;border-collapse:collapse;font-size:11.5px;margin-bottom:12px}th,td{border:1px solid #cbd5e1;padding:5px 7px;text-align:right;white-space:nowrap}th{background:#132f54;color:#ffffff;font-weight:700;text-align:center}td.col-label{text-align:left;font-weight:600}th.col-yoy,td.col-yoy{background:#fdf2f4;color:#991b1b;font-weight:700}th.col-yoy{background:#8b1e3f;color:#ffffff}',
      '.sec-title{margin:12px 0 6px;font-size:14px;color:#132f54;border-left:4px solid #132f54;padding-left:8px}',
      '.dq-badge{display:inline-block;padding:1px 7px;border-radius:999px;font-size:10.5px;font-weight:700}.dq-pass{background:#dcfce7;color:#166534}.dq-warn{background:#fef3c7;color:#92400e}.dq-fail{background:#fee2e2;color:#991b1b}',
      '.slide-nav{max-width:1180px;margin:0 auto 12px auto;display:flex;gap:8px;align-items:center;flex-wrap:wrap}.slide-nav button{border:1px solid #cbd5e1;background:#ffffff;color:#1e293b;padding:6px 12px;border-radius:999px;font-size:12px;font-weight:700;cursor:pointer}.slide-nav button.is-active{background:#132f54;border-color:#132f54;color:#ffffff}.slide.is-hidden{display:none}',
      '@media(max-width:900px){.charts-grid,.comm-grid{grid-template-columns:1fr}.kpi-grid{grid-template-columns:repeat(2,minmax(0,1fr))}}',
      '@media(max-width:720px){body{padding:8px}.slide{padding:14px 12px}.kpi-grid{grid-template-columns:1fr}.hd .meta{text-align:left}}',
      '@media print{body{background:#fff;padding:0}.slide-nav{display:none}.slide{box-shadow:none;margin:0;padding:8px 12px;border-radius:0}.slide.is-hidden{display:block !important}}',
      '</style></head><body>',
      '<nav class="slide-nav" aria-label="일일 보고 슬라이드">',
      '<button type="button" data-slide="1">Slide 1 · 당일 마감 · MTD</button>',
      '<button type="button" data-slide="2">Slide 2 · 원장/실장 · 경보 · D+1</button>',
      '<button type="button" data-slide="all">전체 보기 (1~2)</button>',
      '</nav>',
      '<section class="slide" id="slide-1" data-label="1. 당일 마감 & MTD 진척">',
      `<div class="hd"><div><h1>${escapeHtmlText(m.title)}</h1><p class="sub">일일 경영 마감 브리프 (단위: ${escapeHtmlText(m.unitLabel)})</p></div><div class="meta"><div>보고 기준일: <strong>${escapeHtmlText(m.reportDate)}</strong></div><div>DQ ${dqPass}/${dqTotal} 통과 · ${escapeHtmlText(m.generatedAt)}</div></div></div>`,
      `<div class="kpi-grid">${kpiCardsHtml}</div>`,
      '<div class="charts-grid">',
      `<div class="chart-card"><h3>${escapeHtmlText(m.categoryChart?.title || '진료항목별 당일 수납')}</h3>${catSvg}</div>`,
      '<div class="comm-box"><h4>진료항목별 당일 · MTD 누적 수납</h4><table><thead><tr><th>진료항목</th><th>급여구분</th><th>당일수납</th><th>당일환불</th><th>MTD누적</th><th class="col-yoy">당일비중</th></tr></thead>' + `<tbody>${catRowsHtml}</tbody></table></div>`,
      '</div>',
      `<div class="comm-grid">${commHtml}</div>`,
      '</section>',
      '<section class="slide" id="slide-2" data-label="2. 원장/실장 성과 · 경보 · D+1">',
      `<div class="hd"><div><h1>원장·상담실장 일일 성과 · 이상 경보 &amp; 익일(D+1) 브리핑</h1><p class="sub">파이프라인: ${escapeHtmlText(m.pipelineTitle)}</p></div><div class="meta"><div>익일 예약: <strong>${escapeHtmlText(fmtNum(m.nextDaySummary?.nextDayBook || 0, 0))}건</strong></div><div>7일 예약: ${escapeHtmlText(fmtNum(m.nextDaySummary?.next7dBook || 0, 0))}건 · 미동의 F/U ${escapeHtmlText(fmtNum(m.nextDaySummary?.mtdUnagreed || 0, 0))}건</div></div></div>`,
      '<h2 class="sec-title">1. 원장 · 상담실장별 당일 상담 동의 현황</h2>',
      '<table><thead><tr><th>담당원장</th><th>상담실장</th><th>상담건수</th><th>동의건수</th><th class="col-yoy">동의율</th><th>제시액(만)</th><th>동의액(만)</th></tr></thead>' + `<tbody>${staffRowsHtml}</tbody></table>`,
      '<h2 class="sec-title">2. 당일 이상 징후 자동 경보 (고액환불 · 노쇼 · 동의율)</h2>',
      '<table><thead><tr><th>등급</th><th>영역</th><th>대상</th><th>지표값</th><th>조치 권고</th></tr></thead>' + `<tbody>${excRowsHtml}</tbody></table>`,
      '</section>',
      '<script>(function(){var slides=Array.prototype.slice.call(document.querySelectorAll("section.slide"));var btns=Array.prototype.slice.call(document.querySelectorAll(".slide-nav button[data-slide]"));function showSlide(target){var n=Number(target);var mode=(n>=1&&n<=slides.length&&String(n)===String(target))?String(n):"all";slides.forEach(function(s,idx){var pageNo=String(idx+1);var hide=mode!=="all"&&pageNo!==mode;s.classList.toggle("is-hidden",hide);});btns.forEach(function(b){var active=b.getAttribute("data-slide")===mode;b.classList.toggle("is-active",active);b.setAttribute("aria-pressed",active?"true":"false");});window.scrollTo(0,0);}btns.forEach(function(b){b.addEventListener("click",function(){showSlide(b.getAttribute("data-slide"));});});function applyHash(){var m=(window.location.hash||"").match(/slide-(\d+)/i);if(m)showSlide(m[1]);}window.addEventListener("hashchange",applyHash);window.addEventListener("message",function(ev){if(ev.source!==window.parent)return;var d=ev&&ev.data;if(d&&d.type==="moa-review-goto"&&d.pageNo)showSlide(String(d.pageNo));});var inFrame=false;try{inFrame=window.self!==window.top;}catch(e){inFrame=true;}var initHash=(window.location.hash||"").match(/slide-(\d+)/i);if(initHash)showSlide(initHash[1]);else showSlide(inFrame?"1":"all");})();</script>',
      '</body></html>',
    ].join('\n');
  }

  // Phase 2: Browser-only GCP BigQuery DryRun & Google Sheets direct read-only helpers
  function parseBigQueryProjectId(projectDataset) {
    const cleaned = String(projectDataset || '').replace(/`/g, '').trim();
    if (!cleaned) return '';
    const first = cleaned.split('.')[0].trim();
    return /^[a-z][a-z0-9-]{4,29}$/i.test(first) ? first.toLowerCase() : '';
  }

  function estimateBigQueryCost(totalBytesProcessed) {
    const bytes = Math.max(0, Number(totalBytesProcessed) || 0);
    const gb = bytes / 1073741824;
    const tib = bytes / 1099511627776;
    const usdEstimate = tib * 6.25;
    let formattedBytes;
    if (bytes >= 1099511627776) formattedBytes = `${tib.toFixed(2)} TB`;
    else if (bytes >= 1073741824) formattedBytes = `${gb.toFixed(2)} GB`;
    else if (bytes >= 1048576) formattedBytes = `${(bytes / 1048576).toFixed(2)} MB`;
    else if (bytes >= 1024) formattedBytes = `${(bytes / 1024).toFixed(1)} KB`;
    else formattedBytes = `${bytes} B`;
    const formattedUsd = usdEstimate >= 0.01 ? `$${usdEstimate.toFixed(2)}` : `$${usdEstimate.toFixed(4)}`;
    return { bytes, gb, tib, usdEstimate, formattedBytes, formattedUsd };
  }

  function parseBigQueryDryRunResponse(resp, maxScanGb) {
    const qStats = resp?.statistics?.query || {};
    const bytes = Math.max(0, Number(qStats.totalBytesProcessed ?? resp?.totalBytesProcessed ?? 0) || 0);
    const cacheHit = Boolean(qStats.cacheHit ?? resp?.cacheHit);
    const statementType = String(qStats.statementType || 'SELECT').trim().toUpperCase();
    const referencedTables = Array.isArray(qStats.referencedTables)
      ? qStats.referencedTables
          .map((t) => [t?.projectId, t?.datasetId, t?.tableId].filter(Boolean).join('.'))
          .filter(Boolean)
      : [];
    const limitRaw = Number(maxScanGb);
    const limitGb = Number.isFinite(limitRaw) ? Math.min(500, Math.max(0.1, limitRaw)) : 10;
    const maxBytesBilled = Math.round(limitGb * 1073741824);
    const cost = estimateBigQueryCost(bytes);

    let allowed = true;
    let blockReason = '';
    if (statementType !== 'SELECT') {
      allowed = false;
      blockReason = `읽기 전용(SELECT) 쿼리만 실행할 수 있습니다 (감지됨: ${statementType}).`;
    } else if (bytes > maxBytesBilled) {
      allowed = false;
      blockReason = `예상 스캔량(${cost.formattedBytes})이 설정한 상한(${limitGb}GB)을 초과합니다.`;
    }
    return {
      allowed,
      blockReason,
      statementType,
      cacheHit,
      referencedTables,
      cost,
      maxScanGb: limitGb,
      maxBytesBilled,
    };
  }

  function parseBigQueryQueryResults(resp) {
    const fields = Array.isArray(resp?.schema?.fields) ? resp.schema.fields : [];
    const headers = fields.map((f, idx) => cleanHeaderCellText(f?.name) || `col_${idx + 1}`);
    const numTypes = new Set(['INTEGER', 'INT64', 'FLOAT', 'FLOAT64', 'NUMERIC', 'BIGNUMERIC']);
    const rawRows = Array.isArray(resp?.rows) ? resp.rows : [];
    const rows = [];

    for (const r of rawRows) {
      const cells = Array.isArray(r?.f) ? r.f : [];
      const rec = {};
      for (let i = 0; i < headers.length; i += 1) {
        const col = headers[i];
        const v = cells[i]?.v;
        if (v === null || v === undefined) {
          rec[col] = '';
        } else if (typeof v === 'object') {
          rec[col] = JSON.stringify(v);
        } else {
          const fType = String(fields[i]?.type || '').toUpperCase();
          if (numTypes.has(fType)) {
            const n = Number(v);
            rec[col] = Number.isFinite(n) ? n : String(v);
          } else if (fType === 'BOOLEAN' || fType === 'BOOL') {
            rec[col] = String(v).toLowerCase() === 'true' ? 'true' : 'false';
          } else {
            rec[col] = String(v);
          }
        }
      }
      rows.push(rec);
    }

    return {
      headers,
      rows,
      totalRows: Number(resp?.totalRows ?? rows.length),
      jobComplete: resp?.jobComplete !== false,
      totalBytesProcessed: Number(resp?.totalBytesProcessed || 0),
    };
  }

  function parseGoogleSheetsUrl(urlOrId) {
    const s = String(urlOrId || '').trim();
    if (!s) return null;
    if (/^[A-Za-z0-9_-]{20,80}$/.test(s)) {
      return { spreadsheetId: s, gid: '' };
    }
    const idMatch = /\/spreadsheets\/d\/([A-Za-z0-9_-]{20,80})/.exec(s);
    if (!idMatch) return null;
    const gidMatch = /[#?&]gid=([0-9]+)/.exec(s);
    return {
      spreadsheetId: idMatch[1],
      gid: gidMatch ? gidMatch[1] : '',
    };
  }

  function parseGoogleSheetsValuesToDataset(values, sheetName, spreadsheetTitle) {
    const rawMatrix = Array.isArray(values) ? values.map((r) => (Array.isArray(r) ? r : [])) : [];
    const scanCap = Math.min(25, rawMatrix.length);
    let headerRowIndex = 0;
    let firstNonEmpty = -1;
    for (let r = 0; r < scanCap; r += 1) {
      const nonEmpty = rawMatrix[r].filter((cell) => cleanHeaderCellText(cell) !== '').length;
      if (nonEmpty >= 1 && firstNonEmpty < 0) firstNonEmpty = r;
      if (nonEmpty >= 2) {
        headerRowIndex = r;
        break;
      }
      headerRowIndex = firstNonEmpty >= 0 ? firstNonEmpty : 0;
    }

    const { columns, dataStartIdx } = extractHeadersFromMatrix(rawMatrix, headerRowIndex, false);
    const headers = columns.map((c) => c.name);
    const rows = [];
    for (let r = dataStartIdx; r < rawMatrix.length; r += 1) {
      const rawRow = rawMatrix[r] || [];
      const rec = {};
      let hasVal = false;
      for (const c of columns) {
        const txt = cleanHeaderCellText(rawRow[c.index]);
        if (txt !== '') hasVal = true;
        rec[c.name] = txt;
      }
      if (hasVal) rows.push(rec);
    }

    const sheetLabel = cleanHeaderCellText(sheetName) || 'Sheet1';
    const bookLabel = cleanHeaderCellText(spreadsheetTitle) || 'Google Sheets';
    return {
      tableName: normalizeTableName(sheetName || spreadsheetTitle || 'google_sheet'),
      sourceName: `${bookLabel} · ${sheetLabel}`,
      headers,
      rows,
      rawMatrix,
      headerRowIndex,
    };
  }

  function buildGoogleOAuthUrl(opts) {
    const o = opts || {};
    const clientId = String(o.clientId || '').trim();
    if (!/^[0-9]+-[A-Za-z0-9_-]+\.apps\.googleusercontent\.com$/.test(clientId)) {
      throw new Error('유효한 GCP OAuth Client ID(*.apps.googleusercontent.com)가 필요합니다.');
    }
    const redirectUri = String(o.redirectUri || '').trim();
    if (!/^(https:\/\/|http:\/\/127\.0\.0\.1(:|\/)|http:\/\/localhost(:|\/))/i.test(redirectUri)) {
      throw new Error('OAuth Redirect URI는 HTTPS(또는 로컬 개발 루프백)여야 합니다.');
    }
    const state = String(o.state || '').trim();
    if (state.length < 16) {
      throw new Error('OAuth state 값이 올바르지 않습니다.');
    }
    const ALLOWED_SCOPES = [
      'https://www.googleapis.com/auth/bigquery.readonly',
      'https://www.googleapis.com/auth/spreadsheets.readonly',
    ];
    const reqScopes = Array.isArray(o.scopes) ? o.scopes.filter((s) => ALLOWED_SCOPES.includes(s)) : [];
    const scopes = reqScopes.length ? reqScopes : ALLOWED_SCOPES;
    const qs = new URLSearchParams({
      client_id: clientId,
      redirect_uri: redirectUri,
      response_type: 'token',
      scope: scopes.join(' '),
      state,
      include_granted_scopes: 'true',
      prompt: 'consent',
    });
    return `https://accounts.google.com/o/oauth2/v2/auth?${qs.toString()}`;
  }

  const exported = {
    decodeArrowCellValue,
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
    detectMonthColumns,
    unpivotWideMatrix,
    MAESTRO_SCHEMA_CONTRACTS,
    normalizeReportMonthValue,
    normalizeDateValue,
    suggestMaestroColumnMapping,
    applyMaestroContractMapping,
    validateMaestroContract,
    buildExecutiveReportModel,
    buildDailyFlashReportModel,
    generateDailyFlashReportHtml,
    simulateExecutiveWhatIf,
    buildExecutiveSnapshotSummary,
    diffExecutiveSnapshots,
    buildExecutiveAlertMarkdown,
    generateExecutiveReportHtml,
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
    parseBigQueryProjectId,
    estimateBigQueryCost,
    parseBigQueryDryRunResponse,
    parseBigQueryQueryResults,
    parseGoogleSheetsUrl,
    parseGoogleSheetsValuesToDataset,
    buildGoogleOAuthUrl,
    topologicalOrder,
    SqlLocalEngine,
  };

  if (typeof module !== 'undefined' && module.exports) {
    module.exports = exported;
  } else {
    root.MoaSqlEngine = exported;
  }
})(typeof window !== 'undefined' ? window : globalThis);

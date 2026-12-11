import { unzipSync, zipSync, strFromU8, strToU8 } from 'fflate';

const BUILTIN_DATE_FMT_IDS = new Set([
  14, 15, 16, 17, 18, 19, 20, 21, 22, 27, 30, 36, 45, 46, 47, 50, 57,
]);

function isDateFormatCode(code) {
  if (!code) return false;
  const cleaned = String(code).replace(/"[^"]*"/g, '').replace(/\[[^\]]*\]/g, '');
  return /[ymdhs]/i.test(cleaned) && !/#|0\.0/.test(cleaned);
}

function excelSerialToIso(serial) {
  const num = Number(serial);
  if (!Number.isFinite(num)) return String(serial);
  // Excel 1900 date system (accounts for 1900-02-29 leap year bug)
  const utcDays = Math.floor(num - 25569);
  const frac = num - Math.floor(num);
  const ms = Math.round(utcDays * 86400 * 1000 + frac * 86400 * 1000);
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return String(serial);
  const yyyy = d.getUTCFullYear();
  const mm = String(d.getUTCMonth() + 1).padStart(2, '0');
  const dd = String(d.getUTCDate()).padStart(2, '0');
  if (Math.abs(frac) < 1e-6) {
    return `${yyyy}-${mm}-${dd}`;
  }
  const hh = String(d.getUTCHours()).padStart(2, '0');
  const mi = String(d.getUTCMinutes()).padStart(2, '0');
  const ss = String(d.getUTCSeconds()).padStart(2, '0');
  return `${yyyy}-${mm}-${dd} ${hh}:${mi}:${ss}`;
}

function colRefToIndex(ref) {
  const m = /^([A-Z]+)/i.exec(ref || '');
  if (!m) return -1;
  const letters = m[1].toUpperCase();
  let col = 0;
  for (let i = 0; i < letters.length; i += 1) {
    col = col * 26 + (letters.charCodeAt(i) - 64);
  }
  return col - 1;
}

function indexToColLetters(idx) {
  let n = idx + 1;
  let out = '';
  while (n > 0) {
    const rem = (n - 1) % 26;
    out = String.fromCharCode(65 + rem) + out;
    n = Math.floor((n - 1) / 26);
  }
  return out;
}

function parseXmlDoc(xmlText) {
  const parser = new DOMParser();
  return parser.parseFromString(xmlText, 'application/xml');
}

function parseSharedStrings(files) {
  const raw = files['xl/sharedStrings.xml'];
  if (!raw) return [];
  const doc = parseXmlDoc(strFromU8(raw));
  const sis = doc.getElementsByTagName('si');
  const out = [];
  for (let i = 0; i < sis.length; i += 1) {
    const ts = sis[i].getElementsByTagName('t');
    let text = '';
    for (let j = 0; j < ts.length; j += 1) {
      text += ts[j].textContent || '';
    }
    out.push(text);
  }
  return out;
}

function parseDateStyleIndices(files) {
  const raw = files['xl/styles.xml'];
  const dateIdx = new Set();
  if (!raw) return dateIdx;
  const doc = parseXmlDoc(strFromU8(raw));
  const customFmts = new Map();
  const numFmts = doc.getElementsByTagName('numFmt');
  for (let i = 0; i < numFmts.length; i += 1) {
    const id = Number(numFmts[i].getAttribute('numFmtId'));
    const code = numFmts[i].getAttribute('formatCode') || '';
    customFmts.set(id, code);
  }
  const cellXfs = doc.getElementsByTagName('cellXfs')[0];
  if (!cellXfs) return dateIdx;
  const xfs = cellXfs.getElementsByTagName('xf');
  for (let i = 0; i < xfs.length; i += 1) {
    const fmtId = Number(xfs[i].getAttribute('numFmtId') || '0');
    if (BUILTIN_DATE_FMT_IDS.has(fmtId) || isDateFormatCode(customFmts.get(fmtId))) {
      dateIdx.add(i);
    }
  }
  return dateIdx;
}

function parseWorkbookSheets(files) {
  const wbRaw = files['xl/workbook.xml'];
  if (!wbRaw) {
    throw new Error('유효한 XLSX 파일이 아닙니다 (xl/workbook.xml 누락)');
  }
  const relsMap = new Map();
  const relsRaw = files['xl/_rels/workbook.xml.rels'];
  if (relsRaw) {
    const relDoc = parseXmlDoc(strFromU8(relsRaw));
    const rels = relDoc.getElementsByTagName('Relationship');
    for (let i = 0; i < rels.length; i += 1) {
      const id = rels[i].getAttribute('Id') || '';
      const target = (rels[i].getAttribute('Target') || '').replace(/^\/+/, '');
      if (id && target) {
        relsMap.set(id, target.startsWith('xl/') ? target : `xl/${target}`);
      }
    }
  }
  const wbDoc = parseXmlDoc(strFromU8(wbRaw));
  const sheetEls = wbDoc.getElementsByTagName('sheet');
  const sheets = [];
  for (let i = 0; i < sheetEls.length; i += 1) {
    const el = sheetEls[i];
    const name = el.getAttribute('name') || `Sheet${i + 1}`;
    const rid =
      el.getAttribute('r:id') ||
      el.getAttributeNS('http://schemas.openxmlformats.org/officeDocument/2006/relationships', 'id') ||
      '';
    const path = relsMap.get(rid) || `xl/worksheets/sheet${i + 1}.xml`;
    if (files[path]) {
      sheets.push({ name, path });
    }
  }
  return sheets;
}

const SUMMARY_TOKENS = new Set(['합계', '소계', '총계', '월계', '누계', 'total', 'subtotal']);

function countNonEmptyCells(rowArr) {
  let nonEmpty = 0;
  let numericCount = 0;
  let headerCandidateStrings = 0;
  let hasSummaryToken = false;
  for (let i = 0; i < (rowArr || []).length; i += 1) {
    const s = String(rowArr[i] ?? '').trim();
    if (!s) continue;
    nonEmpty += 1;
    const lower = s.toLowerCase();
    if (lower === 'true' || lower === 'false') {
      continue;
    }
    if (SUMMARY_TOKENS.has(lower)) {
      hasSummaryToken = true;
      continue;
    }
    if (/^-?\d+(?:\.\d+)?$/.test(s.replace(/,/g, ''))) {
      numericCount += 1;
    } else if (s.length <= 40) {
      headerCandidateStrings += 1;
    }
  }
  return { nonEmpty, numericCount, headerCandidateStrings, hasSummaryToken };
}

function detectHeaderRowIndex(matrix) {
  if (!Array.isArray(matrix) || matrix.length <= 1) return 0;
  const scanLimit = Math.min(25, matrix.length);
  const scored = [];
  for (let r = 0; r < scanLimit; r += 1) {
    const st = countNonEmptyCells(matrix[r]);
    let score = st.headerCandidateStrings;
    if (st.hasSummaryToken && st.numericCount >= Math.max(1, st.headerCandidateStrings)) {
      score -= 4;
    }
    scored.push({ r, st, score });
  }
  const row0 = scored[0];
  let best = row0;
  for (let i = 1; i < scored.length; i += 1) {
    if (scored[i].score > best.score) {
      best = scored[i];
    }
  }
  if (best.r === 0) return 0;
  if (best.st.headerCandidateStrings < 3) return 0;
  if (
    row0.st.headerCandidateStrings >= 3 &&
    row0.score > 0 &&
    best.st.headerCandidateStrings < row0.st.headerCandidateStrings + 2
  ) {
    return 0;
  }
  return best.r;
}

function parseWorksheet(xmlBytes, sharedStrings, dateStyleIndices) {
  const doc = parseXmlDoc(strFromU8(xmlBytes));
  const rowEls = doc.getElementsByTagName('row');
  const matrix = [];
  let maxCols = 0;
  for (let i = 0; i < rowEls.length; i += 1) {
    const cells = rowEls[i].getElementsByTagName('c');
    const rowArr = [];
    let fallbackCol = 0;
    for (let j = 0; j < cells.length; j += 1) {
      const c = cells[j];
      const ref = c.getAttribute('r') || '';
      const colIdx = ref ? colRefToIndex(ref) : fallbackCol;
      fallbackCol = colIdx + 1;
      const type = c.getAttribute('t') || '';
      const styleAttr = c.getAttribute('s');
      const styleIdx = styleAttr !== null ? Number(styleAttr) : -1;

      let val = '';
      if (type === 's') {
        const vEl = c.getElementsByTagName('v')[0];
        const idx = vEl ? Number(vEl.textContent || '0') : -1;
        val = idx >= 0 && idx < sharedStrings.length ? sharedStrings[idx] : '';
      } else if (type === 'inlineStr') {
        const ts = c.getElementsByTagName('t');
        for (let k = 0; k < ts.length; k += 1) {
          val += ts[k].textContent || '';
        }
      } else if (type === 'b') {
        const vEl = c.getElementsByTagName('v')[0];
        val = vEl && vEl.textContent === '1' ? 'true' : 'false';
      } else {
        const vEl = c.getElementsByTagName('v')[0];
        const raw = vEl ? vEl.textContent || '' : '';
        if (raw !== '' && type !== 'str' && styleIdx >= 0 && dateStyleIndices.has(styleIdx)) {
          val = excelSerialToIso(raw);
        } else {
          val = raw;
        }
      }
      if (colIdx >= 0) {
        rowArr[colIdx] = val;
        if (colIdx + 1 > maxCols) maxCols = colIdx + 1;
      }
    }
    if (rowArr.some((v) => v !== undefined && String(v).trim() !== '')) {
      matrix.push(rowArr);
    }
  }

  if (matrix.length === 0) {
    return { headers: [], rows: [], headerRowIndex: 0, rawMatrix: [] };
  }
  const rawMatrix = matrix.map((r) =>
    Array.from({ length: maxCols }, (_, c) => (r[c] !== undefined ? String(r[c]) : '')),
  );
  const hIdx = detectHeaderRowIndex(matrix);
  const rawHeaders = matrix[hIdx];
  let dataCols = 0;
  for (let r = hIdx; r < matrix.length; r += 1) {
    if (matrix[r].length > dataCols) dataCols = matrix[r].length;
  }
  if (dataCols === 0) dataCols = maxCols;
  const headers = [];
  const seen = new Map();
  for (let c = 0; c < dataCols; c += 1) {
    const base = String(rawHeaders[c] ?? '').trim().replace(/\s+/g, ' ') || `col_${c + 1}`;
    const count = seen.get(base) || 0;
    seen.set(base, count + 1);
    headers.push(count === 0 ? base : `${base}_${count + 1}`);
  }
  const rows = [];
  for (let r = hIdx + 1; r < matrix.length; r += 1) {
    const rec = {};
    for (let c = 0; c < headers.length; c += 1) {
      rec[headers[c]] = matrix[r][c] !== undefined ? String(matrix[r][c]) : '';
    }
    rows.push(rec);
  }
  return { headers, rows, headerRowIndex: hIdx, rawMatrix };
}

function readXlsxBuffer(uint8Array) {
  const bytes = uint8Array instanceof Uint8Array ? uint8Array : new Uint8Array(uint8Array);
  const files = unzipSync(bytes);
  // Path traversal guard for zip entries
  for (const key of Object.keys(files)) {
    if (key.includes('..') || key.startsWith('/')) {
      throw new Error('안전하지 않은 압축 경로가 포함되어 있습니다');
    }
  }
  const sharedStrings = parseSharedStrings(files);
  const dateStyles = parseDateStyleIndices(files);
  const sheetDefs = parseWorkbookSheets(files);
  const sheets = sheetDefs.map((s) => {
    const parsed = parseWorksheet(files[s.path], sharedStrings, dateStyles);
    return {
      name: s.name,
      headers: parsed.headers,
      rows: parsed.rows,
      headerRowIndex: parsed.headerRowIndex,
      rawMatrix: parsed.rawMatrix,
    };
  });
  return { sheets };
}

function escapeXml(text) {
  return String(text ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&apos;');
}

function buildXlsxBytes(sheetName, headers, rows) {
  const safeSheet = String(sheetName || 'Result').replace(/[\\/?*[\]:]/g, '_').slice(0, 31) || 'Result';
  const rowXmls = [];
  const makeRow = (rowIdx, values) => {
    const cells = values.map((val, cIdx) => {
      const ref = `${indexToColLetters(cIdx)}${rowIdx}`;
      if (typeof val === 'number' && Number.isFinite(val)) {
        return `<c r="${ref}"><v>${val}</v></c>`;
      }
      return `<c r="${ref}" t="inlineStr"><is><t>${escapeXml(val)}</t></is></c>`;
    });
    return `<row r="${rowIdx}">${cells.join('')}</row>`;
  };
  rowXmls.push(makeRow(1, headers));
  for (let i = 0; i < rows.length; i += 1) {
    const r = rows[i];
    const vals = Array.isArray(r) ? r : headers.map((h) => r[h] ?? '');
    rowXmls.push(makeRow(i + 2, vals));
  }
  const sheetXml =
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>' +
    '<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>' +
    rowXmls.join('') +
    '</sheetData></worksheet>';
  const wbXml =
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>' +
    '<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" ' +
    'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">' +
    `<sheets><sheet name="${escapeXml(safeSheet)}" sheetId="1" r:id="rId1"/></sheets></workbook>`;
  const relsXml =
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>' +
    '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' +
    '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>' +
    '</Relationships>';
  const rootRels =
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>' +
    '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' +
    '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>' +
    '</Relationships>';
  const contentTypes =
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>' +
    '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">' +
    '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>' +
    '<Default Extension="xml" ContentType="application/xml"/>' +
    '<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>' +
    '<Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>' +
    '</Types>';

  return zipSync({
    '[Content_Types].xml': strToU8(contentTypes),
    '_rels/.rels': strToU8(rootRels),
    'xl/workbook.xml': strToU8(wbXml),
    'xl/_rels/workbook.xml.rels': strToU8(relsXml),
    'xl/worksheets/sheet1.xml': strToU8(sheetXml),
  });
}

export { readXlsxBuffer, buildXlsxBytes, excelSerialToIso, detectHeaderRowIndex };
if (typeof window !== 'undefined') {
  window.MoaXlsx = { readXlsxBuffer, buildXlsxBytes, excelSerialToIso, detectHeaderRowIndex };
}

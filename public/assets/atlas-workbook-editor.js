/**
 * MOA-Mini In-App Multi-Sheet Excel Grid (Drag Range Selection, Formula Point-and-Drag, OFFSET/INDEX/MATCH) & PPTX Editor
 * Strict CSP & Pure DOM: createElement + textContent only, zero raw HTML sinks or inline styles.
 */

import {
  EXCEL_FUNCTION_CATALOG,
  formatExcelNumberJs,
  inspectFormulaIntellisense,
  normalizeFormulaExpression,
  recalculateWorkbook,
} from "./atlas-excel-formula.js";

function isImeComposing(ev) {
  return Boolean(ev && (ev.isComposing || ev.keyCode === 229));
}

function openNativeDialog(dlg) {
  if (!dlg) return;
  if (typeof dlg.showModal === "function") {
    if (!dlg.open) dlg.showModal();
  } else {
    dlg.setAttribute("open", "open");
  }
}

function colLetter(colIdx) {
  let out = "";
  let n = colIdx + 1;
  while (n > 0) {
    const rem = (n - 1) % 26;
    out = String.fromCharCode(65 + rem) + out;
    n = Math.floor((n - 1) / 26);
  }
  return out;
}

function formatCoord(r, c, absMode = 0) {
  const col = colLetter(c);
  const row = String(r + 1);
  if (absMode === 1) return `$${col}$${row}`;
  if (absMode === 2) return `${col}$${row}`;
  if (absMode === 3) return `$${col}${row}`;
  return `${col}${row}`;
}

function formatSheetPrefix(sheetName) {
  const s = String(sheetName || "");
  if (!s) return "";
  if (/[\s!':+\-*/^&=<>(),%]/.test(s) || /^\d/.test(s)) {
    return "'" + s.replaceAll("'", "''") + "'!";
  }
  return s + "!";
}

function formatRangeRef(r1, c1, r2, c2, sheetPrefix = "", absMode = 0) {
  const minR = Math.min(r1, r2);
  const maxR = Math.max(r1, r2);
  const minC = Math.min(c1, c2);
  const maxC = Math.max(c1, c2);
  if (minR === maxR && minC === maxC) {
    return sheetPrefix + formatCoord(minR, minC, absMode);
  }
  return sheetPrefix + formatCoord(minR, minC, absMode) + ":" + formatCoord(maxR, maxC, absMode);
}

function clearChildren(el) {
  while (el && el.firstChild) {
    el.removeChild(el.firstChild);
  }
}

const MIN_EXCEL_ROWS = 50;
const MIN_EXCEL_COLS = 26;
const MAX_EXCEL_ROWS = 5000;
const MAX_EXCEL_COLS = 200;

function colIndexFromLetters(letters) {
  let out = 0;
  const up = String(letters || "").toUpperCase();
  for (let i = 0; i < up.length; i += 1) {
    const code = up.charCodeAt(i) - 64;
    if (code < 1 || code > 26) return -1;
    out = out * 26 + code;
  }
  return out - 1;
}

function transformFormulaTokens(formula, mapper) {
  const src = String(formula || "");
  if (!src.startsWith("=")) return src;
  let out = "";
  let i = 0;
  let inStr = false;
  while (i < src.length) {
    const ch = src[i];
    if (ch === '"') {
      inStr = !inStr;
      out += ch;
      i += 1;
      continue;
    }
    if (!inStr) {
      const prev = i > 0 ? src[i - 1] : "";
      const prevBlocks = /[A-Za-z0-9_!']/.test(prev);
      if (!prevBlocks) {
        const rest = src.slice(i);
        const m = /^(\$?)([A-Z]{1,3})(\$?)([0-9]{1,5})(?![A-Za-z0-9_(])/.exec(rest);
        if (m) {
          const absCol = m[1];
          const colStr = m[2];
          const absRow = m[3];
          const rowNum = Number(m[4]);
          const cIdx = colIndexFromLetters(colStr);
          const rIdx = rowNum - 1;
          if (cIdx >= 0 && cIdx < MAX_EXCEL_COLS && rIdx >= 0 && rIdx < MAX_EXCEL_ROWS) {
            out += mapper({ absCol, colStr, cIdx, absRow, rIdx, raw: m[0] });
            i += m[0].length;
            continue;
          }
        }
      }
    }
    out += ch;
    i += 1;
  }
  return out;
}

function rewriteFormulaForShift(formula, axis, atIndex, delta) {
  return transformFormulaTokens(formula, ({ absCol, cIdx, absRow, rIdx }) => {
    let nr = rIdx;
    let nc = cIdx;
    if (axis === "row") {
      if (delta > 0) {
        if (nr >= atIndex) nr = Math.min(MAX_EXCEL_ROWS - 1, nr + delta);
      } else if (delta < 0) {
        const delEnd = atIndex + (-delta) - 1;
        if (nr > delEnd) nr = Math.max(0, nr + delta);
        else if (nr >= atIndex && nr <= delEnd) nr = Math.max(0, atIndex - 1);
      }
    } else if (axis === "col") {
      if (delta > 0) {
        if (nc >= atIndex) nc = Math.min(MAX_EXCEL_COLS - 1, nc + delta);
      } else if (delta < 0) {
        const delEnd = atIndex + (-delta) - 1;
        if (nc > delEnd) nc = Math.max(0, nc + delta);
        else if (nc >= atIndex && nc <= delEnd) nc = Math.max(0, atIndex - 1);
      }
    }
    return `${absCol}${colLetter(nc)}${absRow}${nr + 1}`;
  });
}

function shiftFormulaRelative(formula, dr, dc) {
  return transformFormulaTokens(formula, ({ absCol, cIdx, absRow, rIdx }) => {
    const nc = absCol ? cIdx : Math.max(0, Math.min(MAX_EXCEL_COLS - 1, cIdx + dc));
    const nr = absRow ? rIdx : Math.max(0, Math.min(MAX_EXCEL_ROWS - 1, rIdx + dr));
    return `${absCol}${colLetter(nc)}${absRow}${nr + 1}`;
  });
}

function shiftCoordMap(obj, axis, atIndex, delta) {
  const next = {};
  if (!obj || typeof obj !== "object") return next;
  const delCount = delta < 0 ? -delta : 0;
  for (const [k, v] of Object.entries(obj)) {
    const parts = k.split(",");
    if (parts.length !== 2) continue;
    let r = Number(parts[0]);
    let c = Number(parts[1]);
    if (!Number.isFinite(r) || !Number.isFinite(c)) continue;
    if (axis === "row") {
      if (delta > 0) {
        if (r >= atIndex) r += delta;
      } else if (delCount > 0) {
        if (r >= atIndex && r < atIndex + delCount) continue;
        if (r >= atIndex + delCount) r -= delCount;
      }
    } else {
      if (delta > 0) {
        if (c >= atIndex) c += delta;
      } else if (delCount > 0) {
        if (c >= atIndex && c < atIndex + delCount) continue;
        if (c >= atIndex + delCount) c -= delCount;
      }
    }
    if (r >= 0 && c >= 0) {
      next[`${r},${c}`] = v;
    }
  }
  return next;
}

function shiftIndexMap(obj, atIndex, delta) {
  const next = {};
  if (!obj || typeof obj !== "object") return next;
  const delCount = delta < 0 ? -delta : 0;
  for (const [k, v] of Object.entries(obj)) {
    let idx = Number(k);
    if (!Number.isFinite(idx)) continue;
    if (delta > 0) {
      if (idx >= atIndex) idx += delta;
    } else if (delCount > 0) {
      if (idx >= atIndex && idx < atIndex + delCount) continue;
      if (idx >= atIndex + delCount) idx -= delCount;
    }
    if (idx >= 0) next[String(idx)] = v;
  }
  return next;
}

function shiftSheetAxis(sh, axis, atIndex, rawDelta) {
  const { rows, colCount } = normalizeSheetMatrix(sh, false);
  if (axis === "row") {
    if (rawDelta > 0) {
      const count = Math.min(rawDelta, Math.max(0, MAX_EXCEL_ROWS - rows.length));
      if (count <= 0) return 0;
      const clampedAt = Math.max(0, Math.min(rows.length, atIndex));
      const blank = [];
      for (let i = 0; i < count; i += 1) blank.push(new Array(colCount).fill(""));
      rows.splice(clampedAt, 0, ...blank);
      sh.formulas = shiftCoordMap(sh.formulas, "row", clampedAt, count);
      sh.raw_nums = shiftCoordMap(sh.raw_nums, "row", clampedAt, count);
      sh.styles = shiftCoordMap(sh.styles, "row", clampedAt, count);
      sh.num_fmts = shiftCoordMap(sh.num_fmts, "row", clampedAt, count);
      sh.row_heights = shiftIndexMap(sh.row_heights, clampedAt, count);
      for (const fk of Object.keys(sh.formulas)) {
        sh.formulas[fk] = rewriteFormulaForShift(sh.formulas[fk], "row", clampedAt, count);
      }
      if (Array.isArray(sh.merges)) {
        sh.merges = sh.merges.map((m) => {
          if (!Array.isArray(m) || m.length < 4) return m;
          const [mr, mc, mrs, mcs] = m.map(Number);
          if (mr >= clampedAt) return [mr + count, mc, mrs, mcs];
          if (mr < clampedAt && mr + mrs > clampedAt) return [mr, mc, mrs + count, mcs];
          return [mr, mc, mrs, mcs];
        });
      }
      if (Number(sh.freeze_rows || 0) > clampedAt) {
        sh.freeze_rows = Math.min(10, Number(sh.freeze_rows) + count);
      }
      return count;
    }
    if (rawDelta < 0) {
      const reqDel = -rawDelta;
      const clampedAt = Math.max(0, Math.min(rows.length - 1, atIndex));
      const maxDel = Math.max(0, rows.length - 1);
      const count = Math.min(reqDel, maxDel, rows.length - clampedAt);
      if (count <= 0) {
        rows[0] = new Array(colCount).fill("");
        sh.formulas = shiftCoordMap(sh.formulas, "row", 0, -1);
        sh.raw_nums = shiftCoordMap(sh.raw_nums, "row", 0, -1);
        return 0;
      }
      rows.splice(clampedAt, count);
      sh.formulas = shiftCoordMap(sh.formulas, "row", clampedAt, -count);
      sh.raw_nums = shiftCoordMap(sh.raw_nums, "row", clampedAt, -count);
      sh.styles = shiftCoordMap(sh.styles, "row", clampedAt, -count);
      sh.num_fmts = shiftCoordMap(sh.num_fmts, "row", clampedAt, -count);
      sh.row_heights = shiftIndexMap(sh.row_heights, clampedAt, -count);
      for (const fk of Object.keys(sh.formulas)) {
        sh.formulas[fk] = rewriteFormulaForShift(sh.formulas[fk], "row", clampedAt, -count);
      }
      if (Array.isArray(sh.merges)) {
        sh.merges = sh.merges
          .map((m) => {
            if (!Array.isArray(m) || m.length < 4) return null;
            const [mr, mc, mrs, mcs] = m.map(Number);
            const mrEnd = mr + mrs - 1;
            const delEnd = clampedAt + count - 1;
            if (mr >= clampedAt && mrEnd <= delEnd) return null;
            if (mr > delEnd) return [mr - count, mc, mrs, mcs];
            if (mrEnd < clampedAt) return [mr, mc, mrs, mcs];
            const overlap = Math.min(mrEnd, delEnd) - Math.max(mr, clampedAt) + 1;
            const nextRs = mrs - overlap;
            if (nextRs <= 0 || (nextRs === 1 && mcs === 1)) return null;
            const nextR = mr >= clampedAt ? clampedAt : mr;
            return [nextR, mc, nextRs, mcs];
          })
          .filter(Boolean);
      }
      if (Number(sh.freeze_rows || 0) > clampedAt) {
        sh.freeze_rows = Math.max(0, Number(sh.freeze_rows) - count);
      }
      return -count;
    }
    return 0;
  }

  // axis === "col"
  if (rawDelta > 0) {
    const count = Math.min(rawDelta, Math.max(0, MAX_EXCEL_COLS - colCount));
    if (count <= 0) return 0;
    const clampedAt = Math.max(0, Math.min(colCount, atIndex));
    const blank = new Array(count).fill("");
    for (const r of rows) {
      r.splice(clampedAt, 0, ...blank);
    }
    sh.formulas = shiftCoordMap(sh.formulas, "col", clampedAt, count);
    sh.raw_nums = shiftCoordMap(sh.raw_nums, "col", clampedAt, count);
    sh.styles = shiftCoordMap(sh.styles, "col", clampedAt, count);
    sh.num_fmts = shiftCoordMap(sh.num_fmts, "col", clampedAt, count);
    sh.col_widths = shiftIndexMap(sh.col_widths, clampedAt, count);
    for (const fk of Object.keys(sh.formulas)) {
      sh.formulas[fk] = rewriteFormulaForShift(sh.formulas[fk], "col", clampedAt, count);
    }
    if (Array.isArray(sh.merges)) {
      sh.merges = sh.merges.map((m) => {
        if (!Array.isArray(m) || m.length < 4) return m;
        const [mr, mc, mrs, mcs] = m.map(Number);
        if (mc >= clampedAt) return [mr, mc + count, mrs, mcs];
        if (mc < clampedAt && mc + mcs > clampedAt) return [mr, mc, mrs, mcs + count];
        return [mr, mc, mrs, mcs];
      });
    }
    if (Number(sh.freeze_cols || 0) > clampedAt) {
      sh.freeze_cols = Math.min(5, Number(sh.freeze_cols) + count);
    }
    return count;
  }
  if (rawDelta < 0) {
    const reqDel = -rawDelta;
    const clampedAt = Math.max(0, Math.min(colCount - 1, atIndex));
    const maxDel = Math.max(0, colCount - 1);
    const count = Math.min(reqDel, maxDel, colCount - clampedAt);
    if (count <= 0) {
      for (const r of rows) r[0] = "";
      sh.formulas = shiftCoordMap(sh.formulas, "col", 0, -1);
      sh.raw_nums = shiftCoordMap(sh.raw_nums, "col", 0, -1);
      return 0;
    }
    for (const r of rows) {
      r.splice(clampedAt, count);
    }
    sh.formulas = shiftCoordMap(sh.formulas, "col", clampedAt, -count);
    sh.raw_nums = shiftCoordMap(sh.raw_nums, "col", clampedAt, -count);
    sh.styles = shiftCoordMap(sh.styles, "col", clampedAt, -count);
    sh.num_fmts = shiftCoordMap(sh.num_fmts, "col", clampedAt, -count);
    sh.col_widths = shiftIndexMap(sh.col_widths, clampedAt, -count);
    for (const fk of Object.keys(sh.formulas)) {
      sh.formulas[fk] = rewriteFormulaForShift(sh.formulas[fk], "col", clampedAt, -count);
    }
    if (Array.isArray(sh.merges)) {
      sh.merges = sh.merges
        .map((m) => {
          if (!Array.isArray(m) || m.length < 4) return null;
          const [mr, mc, mrs, mcs] = m.map(Number);
          const mcEnd = mc + mcs - 1;
          const delEnd = clampedAt + count - 1;
          if (mc >= clampedAt && mcEnd <= delEnd) return null;
          if (mc > delEnd) return [mr, mc - count, mrs, mcs];
          if (mcEnd < clampedAt) return [mr, mc, mrs, mcs];
          const overlap = Math.min(mcEnd, delEnd) - Math.max(mc, clampedAt) + 1;
          const nextCs = mcs - overlap;
          if (nextCs <= 0 || (mrs === 1 && nextCs === 1)) return null;
          const nextC = mc >= clampedAt ? clampedAt : mc;
          return [mr, nextC, mrs, nextCs];
        })
        .filter(Boolean);
    }
    if (Number(sh.freeze_cols || 0) > clampedAt) {
      sh.freeze_cols = Math.max(0, Number(sh.freeze_cols) - count);
    }
    return -count;
  }
  return 0;
}

function compactSheetForSave(sh) {
  const rows = Array.isArray(sh.rows) && sh.rows.length > 0 ? sh.rows : [[""]];
  let maxR = 0;
  let maxC = 0;
  for (let r = 0; r < rows.length; r += 1) {
    const arr = rows[r];
    if (!Array.isArray(arr)) continue;
    for (let c = 0; c < arr.length; c += 1) {
      if (arr[c] !== null && arr[c] !== undefined && String(arr[c]) !== "") {
        if (r > maxR) maxR = r;
        if (c > maxC) maxC = c;
      }
    }
  }
  const scanMap = (obj) => {
    if (!obj || typeof obj !== "object") return;
    for (const k of Object.keys(obj)) {
      const parts = k.split(",");
      if (parts.length !== 2) continue;
      const r = Number(parts[0]);
      const c = Number(parts[1]);
      if (Number.isFinite(r) && Number.isFinite(c)) {
        if (r > maxR) maxR = r;
        if (c > maxC) maxC = c;
      }
    }
  };
  scanMap(sh.formulas);
  scanMap(sh.raw_nums);
  scanMap(sh.styles);
  scanMap(sh.num_fmts);
  if (Array.isArray(sh.merges)) {
    for (const m of sh.merges) {
      if (Array.isArray(m) && m.length >= 4) {
        maxR = Math.max(maxR, Number(m[0]) + Number(m[2]) - 1);
        maxC = Math.max(maxC, Number(m[1]) + Number(m[3]) - 1);
      }
    }
  }
  const keepR = Math.min(rows.length, Math.max(maxR + 1, Math.min(rows.length, 4)));
  const origC = rows[0] ? rows[0].length : 1;
  const keepC = Math.min(origC, Math.max(maxC + 1, Math.min(origC, 4)));
  const cleanRawNums = {};
  if (sh.raw_nums && typeof sh.raw_nums === "object") {
    for (const [k, v] of Object.entries(sh.raw_nums)) {
      if (Number.isFinite(Number(v)) && Math.abs(Number(v)) < 1e12) {
        cleanRawNums[k] = v;
      }
    }
  }
  return {
    name: sh.name || "Sheet1",
    rows: rows.slice(0, keepR).map((r) => (Array.isArray(r) ? r.slice(0, keepC) : new Array(keepC).fill(""))),
    formulas: sh.formulas || {},
    raw_nums: cleanRawNums,
    styles: sh.styles || {},
    num_fmts: sh.num_fmts || {},
    col_widths: sh.col_widths || {},
    row_heights: sh.row_heights || {},
    freeze_rows: Number(sh.freeze_rows || 0),
    freeze_cols: Number(sh.freeze_cols || 0),
    merges: Array.isArray(sh.merges) ? sh.merges : [],
  };
}

function predictSeriesStep(values, stepIdx) {
  const n = values.length;
  if (n === 0) return "";
  const last = String(values[n - 1] ?? "").trim();
  // 1. ISO Year-Month (YYYY-MM)
  const ymMatches = values.map((v) => /^(\d{4})-(\d{2})$/.exec(String(v ?? "").trim()));
  if (ymMatches.every(Boolean)) {
    const toMonths = (m) => Number(m[1]) * 12 + (Number(m[2]) - 1);
    const step = n >= 2 ? toMonths(ymMatches[n - 1]) - toMonths(ymMatches[n - 2]) : 1;
    const total = toMonths(ymMatches[n - 1]) + step * (stepIdx + 1);
    const yy = Math.floor(total / 12);
    const mm = ((total % 12) + 12) % 12 + 1;
    return `${yy}-${String(mm).padStart(2, "0")}`;
  }
  // 2. Korean month (e.g. 1월, 2월)
  const krMonth = values.map((v) => /^(\d{1,2})월$/.exec(String(v ?? "").trim()));
  if (krMonth.every(Boolean)) {
    const step = n >= 2 ? Number(krMonth[n - 1][1]) - Number(krMonth[n - 2][1]) : 1;
    const nextM = (((Number(krMonth[n - 1][1]) - 1 + step * (stepIdx + 1)) % 12) + 12) % 12 + 1;
    return `${nextM}월`;
  }
  // 3. Pure numeric linear progression when 2+ numbers selected
  if (n >= 2) {
    const nums = values.map((v) => {
      const s = String(v ?? "").trim().replace(/^₩/, "").replaceAll(",", "");
      return s !== "" && Number.isFinite(Number(s)) ? Number(s) : null;
    });
    if (nums.every((x) => x !== null)) {
      const diff = nums[n - 1] - nums[n - 2];
      const nextVal = nums[n - 1] + diff * (stepIdx + 1);
      return String(Math.round(nextVal * 1e6) / 1e6);
    }
  }
  // 4. Default cycle/repeat source values
  return values[stepIdx % n];
}

function normalizeSheetMatrix(sheet, padToExcel = true) {
  const rawRows = Array.isArray(sheet.rows) && sheet.rows.length > 0 ? sheet.rows : [[""]];
  let maxCols = padToExcel ? MIN_EXCEL_COLS : 1;
  for (const r of rawRows) {
    if (Array.isArray(r) && r.length > maxCols) {
      maxCols = r.length;
    }
  }
  maxCols = Math.min(MAX_EXCEL_COLS, Math.max(maxCols, 1));
  const targetRows = Math.min(
    MAX_EXCEL_ROWS,
    padToExcel ? Math.max(rawRows.length, MIN_EXCEL_ROWS) : Math.max(rawRows.length, 1)
  );
  const normRows = rawRows.slice(0, MAX_EXCEL_ROWS).map((r) => {
    const arr = Array.isArray(r)
      ? r.slice(0, MAX_EXCEL_COLS).map((v) => (v === null || v === undefined ? "" : String(v)))
      : [""];
    while (arr.length < maxCols) {
      arr.push("");
    }
    return arr;
  });
  while (normRows.length < targetRows) {
    normRows.push(new Array(maxCols).fill(""));
  }
  sheet.rows = normRows;
  if (!sheet.formulas || typeof sheet.formulas !== "object") sheet.formulas = {};
  if (!sheet.raw_nums || typeof sheet.raw_nums !== "object") sheet.raw_nums = {};
  if (!sheet.styles || typeof sheet.styles !== "object") sheet.styles = {};
  if (!sheet.num_fmts || typeof sheet.num_fmts !== "object") sheet.num_fmts = {};
  if (!sheet.col_widths || typeof sheet.col_widths !== "object") sheet.col_widths = {};
  if (!sheet.row_heights || typeof sheet.row_heights !== "object") sheet.row_heights = {};
  if (!Number.isFinite(Number(sheet.freeze_rows))) sheet.freeze_rows = 0;
  if (!Number.isFinite(Number(sheet.freeze_cols))) sheet.freeze_cols = 0;
  if (!Array.isArray(sheet.merges)) sheet.merges = [];
  return { rows: normRows, colCount: maxCols };
}

function buildMergeMaps(sheet) {
  const anchorMap = new Map();
  const coveredToAnchor = new Map();
  const merges = Array.isArray(sheet.merges) ? sheet.merges : [];
  for (const m of merges) {
    if (!Array.isArray(m) || m.length < 4) continue;
    const mr = Number(m[0]);
    const mc = Number(m[1]);
    const mrs = Number(m[2]);
    const mcs = Number(m[3]);
    if (mrs <= 1 && mcs <= 1) continue;
    const aKey = `${mr},${mc}`;
    anchorMap.set(aKey, [mrs, mcs]);
    for (let dr = 0; dr < mrs; dr += 1) {
      for (let dc = 0; dc < mcs; dc += 1) {
        if (dr === 0 && dc === 0) continue;
        coveredToAnchor.set(`${mr + dr},${mc + dc}`, [mr, mc]);
      }
    }
  }
  return { anchorMap, coveredToAnchor };
}

function parseUserCellInput(rawInput, existingFmt) {
  const trimmed = String(rawInput ?? "").trim();
  if (trimmed.startsWith("=")) {
    return {
      isFormula: true,
      formula: normalizeFormulaExpression(trimmed),
      rawNum: null,
      fmt: existingFmt || "",
    };
  }
  if (trimmed === "") {
    return { isFormula: false, text: "", rawNum: null, fmt: existingFmt || "" };
  }
  if (trimmed.endsWith("%")) {
    const numPart = Number(trimmed.slice(0, -1).replaceAll(",", ""));
    if (Number.isFinite(numPart)) {
      const pctVal = numPart / 100;
      const fmt = existingFmt && existingFmt.startsWith("pct") ? existingFmt : "pct1";
      return {
        isFormula: false,
        text: formatExcelNumberJs(pctVal, fmt),
        rawNum: pctVal,
        fmt,
      };
    }
  }
  if (!(trimmed.length > 1 && trimmed.startsWith("0") && !trimmed.startsWith("0."))) {
    const clean = trimmed.replaceAll(",", "");
    const numVal = Number(clean);
    if (clean !== "" && Number.isFinite(numVal)) {
      const fmt = existingFmt || (trimmed.includes(",") || Math.abs(numVal) >= 1000 ? "int" : "");
      return {
        isFormula: false,
        text: formatExcelNumberJs(numVal, fmt),
        rawNum: numVal,
        fmt,
      };
    }
  }
  return { isFormula: false, text: String(rawInput ?? ""), rawNum: null, fmt: existingFmt || "" };
}

function toggleStyleToken(sheet, ckey, token, exclusiveGroup = null) {
  const cur = new Set(String(sheet.styles[ckey] || "").split(/\s+/).filter(Boolean));
  if (exclusiveGroup) {
    const had = cur.has(token);
    for (const g of exclusiveGroup) cur.delete(g);
    if (!had && token) cur.add(token);
  } else if (cur.has(token)) {
    cur.delete(token);
  } else if (token) {
    cur.add(token);
  }
  if (cur.size > 0) {
    sheet.styles[ckey] = Array.from(cur).join(" ");
  } else {
    delete sheet.styles[ckey];
  }
}

function tryExtractCellNumber(sheet, r, c) {
  const ckey = `${r},${c}`;
  if (sheet.raw_nums && typeof sheet.raw_nums[ckey] === "number" && Number.isFinite(sheet.raw_nums[ckey])) {
    return sheet.raw_nums[ckey];
  }
  const raw = sheet.rows[r] && sheet.rows[r][c] !== undefined ? String(sheet.rows[r][c]).trim() : "";
  if (!raw || raw === "-") return null;
  const clean = (raw.startsWith("₩") ? raw.slice(1) : raw).replaceAll(",", "");
  if (clean.endsWith("%")) {
    const p = Number(clean.slice(0, -1));
    return Number.isFinite(p) ? p / 100 : null;
  }
  const n = Number(clean);
  return clean !== "" && Number.isFinite(n) ? n : null;
}

const FORMULA_POINT_TRIGGER_CHARS = "=,(+-*/^&<>:";

function initSingleWorkbookEditor(root) {
  const jsonEl = root.querySelector("#moa-wb-initial-json");
  const gridHost = root.querySelector('[data-wb-grid-host="true"]');
  const tabsHost = root.querySelector('[data-wb-sheet-tabs="true"]');
  const sheetCountEl = root.querySelector('[data-wb-sheet-count="true"]');
  const sheetJumpList = root.querySelector('[data-wb-sheet-jump-list="true"]');
  const coordEl = root.querySelector('[data-wb-coord="true"]');
  const formulaInput = root.querySelector('[data-wb-formula="true"]');
  const fnSuggestEl = root.querySelector('[data-wb-fn-suggest="true"]');
  const fxStatusEl = root.querySelector('[data-wb-fx-status="true"]');
  const dirtyBadge = root.querySelector('[data-wb-dirty-badge="true"]') || document.querySelector('[data-wb-dirty-badge="true"]');
  const saveForm = root.querySelector('[data-wb-save-form="true"]') || document.querySelector('[data-wb-save-form="true"]');
  const hiddenJson = root.querySelector('[data-wb-hidden-json="true"]') || document.querySelector('[data-wb-hidden-json="true"]');
  const baseVersionInput = root.querySelector('[data-wb-base-version-input="true"]') || document.querySelector('[data-wb-base-version-input="true"]');
  const presenceHost = root.querySelector('[data-wb-collab-presence="true"]') || document.querySelector('[data-wb-collab-presence="true"]');
  const saveBtn = document.querySelector('[data-wb-save-btn="true"]');
  const autoSaveChk = document.querySelector('[data-wb-autosave="true"]');
  const findBar = root.querySelector('[data-wb-find-bar="true"]');
  const findInput = root.querySelector('[data-wb-find-input="true"]');
  const replaceInput = root.querySelector('[data-wb-replace-input="true"]');
  const findAllSheetsChk = root.querySelector('[data-wb-find-all-sheets="true"]');
  const findCountEl = root.querySelector('[data-wb-find-count="true"]');
  const nodeId = root.getAttribute("data-wb-node-id") || "";

  if (!jsonEl || !gridHost) return;

  let parsed = { sheets: [{ name: "Sheet1", rows: [[""]] }] };
  try {
    parsed = JSON.parse(jsonEl.value || jsonEl.textContent || "{}");
  } catch {
    parsed = { sheets: [{ name: "Sheet1", rows: [[""]] }] };
  }

  const canEdit = root.getAttribute("data-wb-editable") === "true";
  const state = {
    sheets:
      Array.isArray(parsed.sheets) && parsed.sheets.length > 0
        ? parsed.sheets
        : [{ name: "Sheet1", rows: [[""]] }],
    activeSheetIdx: 0,
    selR: 0,
    selC: 0,
    endR: 0,
    endC: 0,
    hasInitialClick: false,
    isDraggingSelection: false,
    isDraggingRows: false,
    isDraggingCols: false,
    isDraggingFill: false,
    fillTargetR: -1,
    fillTargetC: -1,
    ctxMenuEl: null,
    didDragRange: false,
    pendingMouseCell: null,
    editingCell: null,
    cellInputEl: null,
    // Formula point-and-drag session state
    formulaSession: null, // { originSheetIdx, originR, originC }
    isDraggingFormulaRef: false,
    refInsertSpan: null, // { start, end, anchorR, anchorC, endR, endC, sheetIdx, absMode }
    suppressNextBlurCommit: false,
    fnSuggestItems: [],
    fnSuggestIdx: 0,
    fnSuggestNavigated: false,
    fnReplaceStart: 0,
    fnReplaceEnd: 0,
    cellFnPopEl: null,
    dirty: false,
    undoStack: [],
    redoStack: [],
    filterEnabled: false,
    colFilters: {}, // colIdx -> substring
    findMatches: [],
    findMatchIdx: -1,
    collabPeers: new Map(),
    myClientId: "",
    ws: null,
  };

  const pushUndoSnapshot = () => {
    try {
      const snap = JSON.stringify({ sheets: state.sheets, activeSheetIdx: state.activeSheetIdx });
      state.undoStack.push(snap);
      if (state.undoStack.length > 50) state.undoStack.shift();
      state.redoStack = [];
    } catch {
      /* ignore */
    }
  };

  const performUndo = () => {
    if (!canEdit || state.undoStack.length === 0) return;
    try {
      const curSnap = JSON.stringify({ sheets: state.sheets, activeSheetIdx: state.activeSheetIdx });
      state.redoStack.push(curSnap);
      const prev = JSON.parse(state.undoStack.pop());
      state.sheets = prev.sheets;
      state.activeSheetIdx = Math.min(prev.activeSheetIdx || 0, state.sheets.length - 1);
      recalculateWorkbook(state.sheets);
      markDirty();
      renderTabs();
      renderGrid();
    } catch {
      /* ignore */
    }
  };

  const performRedo = () => {
    if (!canEdit || state.redoStack.length === 0) return;
    try {
      const curSnap = JSON.stringify({ sheets: state.sheets, activeSheetIdx: state.activeSheetIdx });
      state.undoStack.push(curSnap);
      const nxt = JSON.parse(state.redoStack.pop());
      state.sheets = nxt.sheets;
      state.activeSheetIdx = Math.min(nxt.activeSheetIdx || 0, state.sheets.length - 1);
      recalculateWorkbook(state.sheets);
      markDirty();
      renderTabs();
      renderGrid();
    } catch {
      /* ignore */
    }
  };

  const sendWsMessage = (payload) => {
    if (state.ws && state.ws.readyState === WebSocket.OPEN) {
      try {
        state.ws.send(JSON.stringify(payload));
      } catch {
        /* ignore */
      }
    }
  };

  const measureTextUnits = (txt) => {
    let units = 0;
    for (const ch of String(txt || "")) {
      units += ch.charCodeAt(0) > 127 ? 1.85 : 1;
    }
    return units;
  };

  const autoFitSheetColumns = (sh, overwriteExisting = false) => {
    if (!sh || !Array.isArray(sh.rows) || sh.rows.length === 0) return;
    if (!sh.col_widths || typeof sh.col_widths !== "object") sh.col_widths = {};
    const { anchorMap } = buildMergeMaps(sh);
    const colCount = sh.rows[0] ? sh.rows[0].length : 1;
    const sampleRows = Math.min(sh.rows.length, 45);
    for (let c = 0; c < colCount; c += 1) {
      if (!overwriteExisting && sh.col_widths[String(c)]) continue;
      let maxUnits = 0;
      for (let r = 0; r < sampleRows; r += 1) {
        const span = anchorMap.get(`${r},${c}`);
        if (span && span[1] > 1) continue;
        const val = sh.rows[r] && sh.rows[r][c] !== undefined ? String(sh.rows[r][c]) : "";
        const firstLine = val.split("\n")[0] || "";
        const u = measureTextUnits(firstLine);
        if (u > maxUnits) maxUnits = u;
      }
      const px = maxUnits <= 0 ? 50 : Math.max(70, Math.min(360, Math.round((maxUnits * 8 + 26) / 10) * 10));
      sh.col_widths[String(c)] = px;
    }
  };

  for (const sh of state.sheets) {
    normalizeSheetMatrix(sh);
    if (!sh.col_widths || Object.keys(sh.col_widths).length === 0) {
      autoFitSheetColumns(sh, false);
    }
  }
  recalculateWorkbook(state.sheets);

  const getActiveFormulaInput = () => {
    if (state.cellInputEl && document.activeElement === state.cellInputEl) {
      return state.cellInputEl;
    }
    if (formulaInput && document.activeElement === formulaInput) {
      return formulaInput;
    }
    if (state.isDraggingFormulaRef) {
      return state.cellInputEl || formulaInput;
    }
    return null;
  };

  const isFormulaPointMode = () => {
    if (!canEdit) return false;
    const inp = getActiveFormulaInput();
    if (!inp) return false;
    const val = String(inp.value || "");
    if (!val.trimStart().startsWith("=")) return false;
    if (state.refInsertSpan) return true;
    const caret = typeof inp.selectionStart === "number" ? inp.selectionStart : val.length;
    const before = val.slice(0, caret).trimEnd();
    if (!before) return false;
    const lastCh = before[before.length - 1];
    return FORMULA_POINT_TRIGGER_CHARS.includes(lastCh);
  };

  const ensureFormulaSession = () => {
    if (!state.formulaSession) {
      state.formulaSession = {
        originSheetIdx: state.activeSheetIdx,
        originR: state.selR,
        originC: state.selC,
      };
    }
    return state.formulaSession;
  };

  const clearFormulaRefHighlights = () => {
    for (const el of gridHost.querySelectorAll(".wb-cell--ref-range")) {
      el.classList.remove("wb-cell--ref-range");
    }
  };

  const highlightFormulaRefRange = () => {
    clearFormulaRefHighlights();
    const sp = state.refInsertSpan;
    if (!sp || sp.sheetIdx !== state.activeSheetIdx) return;
    const minR = Math.min(sp.anchorR, sp.endR);
    const maxR = Math.max(sp.anchorR, sp.endR);
    const minC = Math.min(sp.anchorC, sp.endC);
    const maxC = Math.max(sp.anchorC, sp.endC);
    for (let r = minR; r <= maxR; r += 1) {
      for (let c = minC; c <= maxC; c += 1) {
        const td = gridHost.querySelector(`td.wb-cell[data-r="${r}"][data-c="${c}"]`);
        if (td) td.classList.add("wb-cell--ref-range");
      }
    }
  };

  const applyFormulaRangeInsertion = (r, c, isDragContinuation) => {
    const inp = getActiveFormulaInput() || state.cellInputEl || formulaInput;
    if (!inp) return;
    const sess = ensureFormulaSession();
    const prefix =
      state.activeSheetIdx !== sess.originSheetIdx
        ? formatSheetPrefix(state.sheets[state.activeSheetIdx]?.name)
        : "";

    let startPos = typeof inp.selectionStart === "number" ? inp.selectionStart : inp.value.length;
    let endPos = typeof inp.selectionEnd === "number" ? inp.selectionEnd : startPos;
    let anchorR = r;
    let anchorC = c;
    let absMode = 0;

    if (state.refInsertSpan) {
      startPos = state.refInsertSpan.start;
      endPos = state.refInsertSpan.end;
      absMode = state.refInsertSpan.absMode || 0;
      if (isDragContinuation && state.refInsertSpan.sheetIdx === state.activeSheetIdx) {
        anchorR = state.refInsertSpan.anchorR;
        anchorC = state.refInsertSpan.anchorC;
      }
    }

    const token = formatRangeRef(anchorR, anchorC, r, c, prefix, absMode);
    const val = String(inp.value || "");
    const nextVal = val.slice(0, startPos) + token + val.slice(endPos);
    const nextCaret = startPos + token.length;

    inp.value = nextVal;
    if (state.cellInputEl && inp !== state.cellInputEl) {
      state.cellInputEl.value = nextVal;
    }
    if (formulaInput && inp !== formulaInput) {
      formulaInput.value = nextVal;
    }

    state.refInsertSpan = {
      start: startPos,
      end: nextCaret,
      anchorR,
      anchorC,
      endR: r,
      endC: c,
      sheetIdx: state.activeSheetIdx,
      absMode,
    };

    inp.focus({ preventScroll: true });
    inp.setSelectionRange(nextCaret, nextCaret);
    highlightFormulaRefRange();
    if (fxStatusEl) {
      fxStatusEl.textContent = `참조 선택: ${token} (드래그하여 범위 확장, Enter로 확정)`;
    }
  };

  const getSelectionBounds = () => ({
    minR: Math.min(state.selR, state.endR),
    maxR: Math.max(state.selR, state.endR),
    minC: Math.min(state.selC, state.endC),
    maxC: Math.max(state.selC, state.endC),
  });

  const serializeState = () => {
    if (hiddenJson) {
      hiddenJson.value = JSON.stringify({ sheets: state.sheets.map(compactSheetForSave) });
    }
  };

  let autoSaveTimer = null;
  let saveInFlight = false;

  const setSavedBadge = (verNo, labelText = "") => {
    if (!dirtyBadge) return;
    clearChildren(dirtyBadge);
    const dot = document.createElement("span");
    dot.className = "status-dot status-dot--ok";
    dirtyBadge.appendChild(dot);
    dirtyBadge.appendChild(document.createTextNode(labelText || `저장됨 v${verNo}`));
  };

  const performAsyncSave = async () => {
    if (!canEdit || !saveForm || !hiddenJson || saveInFlight) return;
    saveInFlight = true;
    serializeState();
    if (saveBtn) saveBtn.setAttribute("aria-busy", "true");
    if (dirtyBadge) {
      clearChildren(dirtyBadge);
      dirtyBadge.appendChild(document.createTextNode("저장 중..."));
    }
    try {
      const saveMode = root.getAttribute("data-wb-save-mode") || "form";
      let res;
      if (saveMode === "json") {
        const csrfVal = root.getAttribute("data-wb-csrf") || "";
        const titleEl = saveForm.querySelector('input[name="name"]');
        const noteEl = saveForm.querySelector('input[name="change_note"]');
        const incRef = root.getAttribute("data-wb-include-ref") === "1";
        res = await fetch(saveForm.action, {
          method: "PUT",
          credentials: "same-origin",
          headers: {
            Accept: "application/json",
            "Content-Type": "application/json",
            "X-CSRF-Token": csrfVal,
          },
          body: JSON.stringify({
            title: titleEl ? titleEl.value.trim() : "",
            change_note: noteEl ? noteEl.value.trim() : "",
            workbook: { sheets: state.sheets.map(compactSheetForSave) },
            include_reference: incRef,
          }),
        });
      } else {
        res = await fetch(saveForm.action, {
          method: "POST",
          credentials: "same-origin",
          headers: {
            Accept: "application/json",
            "Content-Type": "application/x-www-form-urlencoded",
          },
          body: new URLSearchParams(new FormData(saveForm)),
        });
      }
      const data = await res.json();
      if (res.ok && data && data.ok) {
        state.dirty = false;
        if (baseVersionInput instanceof HTMLInputElement && data.version_no) {
          baseVersionInput.value = String(data.version_no);
        }
        setSavedBadge(data.version_no || 1);
        root.dispatchEvent(new CustomEvent("moa:wb-saved", { bubbles: true, detail: data }));
      } else {
        setSavedBadge(baseVersionInput ? baseVersionInput.value : 1, "저장 실패: " + String((data && data.error) || res.status));
      }
    } catch {
      setSavedBadge(baseVersionInput ? baseVersionInput.value : 1, "네트워크 오류 (다시 시도)");
    } finally {
      saveInFlight = false;
      if (saveBtn) saveBtn.setAttribute("aria-busy", "false");
    }
  };

  const markDirty = () => {
    state.dirty = true;
    if (dirtyBadge) {
      clearChildren(dirtyBadge);
      const dot = document.createElement("span");
      dot.className = "status-dot status-dot--dirty";
      dirtyBadge.appendChild(dot);
      dirtyBadge.appendChild(document.createTextNode("수정됨 (저장 필요)"));
    }
    serializeState();
    if (autoSaveChk instanceof HTMLInputElement && autoSaveChk.checked) {
      if (autoSaveTimer !== null) window.clearTimeout(autoSaveTimer);
      autoSaveTimer = window.setTimeout(() => {
        autoSaveTimer = null;
        performAsyncSave();
      }, 3000);
    }
  };

  const currentSheet = () => state.sheets[state.activeSheetIdx] || state.sheets[0];

  const getEditableCellString = (sh, r, c) => {
    const ckey = `${r},${c}`;
    if (sh.formulas && sh.formulas[ckey]) {
      return sh.formulas[ckey];
    }
    if (sh.raw_nums && typeof sh.raw_nums[ckey] === "number" && Number.isFinite(sh.raw_nums[ckey])) {
      const fmt = sh.num_fmts ? sh.num_fmts[ckey] : "";
      if (fmt === "pct" || fmt === "pct1") {
        return Number((sh.raw_nums[ckey] * 100).toFixed(4)) + "%";
      }
      return String(sh.raw_nums[ckey]);
    }
    return sh.rows[r] && sh.rows[r][c] !== undefined ? String(sh.rows[r][c]) : "";
  };

  const applyCellCommitOnSheet = (shIdx, r, c, newRawText, broadcast = true) => {
    const sh = state.sheets[shIdx];
    if (!sh || !sh.rows[r]) return false;
    const ckey = `${r},${c}`;
    const prevEditStr = getEditableCellString(sh, r, c);
    if (String(newRawText) === prevEditStr) {
      return false;
    }
    if (broadcast) {
      pushUndoSnapshot();
    }
    const existingFmt = sh.num_fmts ? sh.num_fmts[ckey] : "";
    if (sh.spill_cells) delete sh.spill_cells[ckey];
    const parsedVal = parseUserCellInput(newRawText, existingFmt);
    if (parsedVal.isFormula) {
      delete sh.raw_nums[ckey];
      sh.rows[r][c] = "";
      sh.formulas[ckey] = parsedVal.formula;
    } else {
      delete sh.formulas[ckey];
      if (parsedVal.rawNum !== null) {
        sh.raw_nums[ckey] = parsedVal.rawNum;
        if (parsedVal.fmt) sh.num_fmts[ckey] = parsedVal.fmt;
        const curSt = String(sh.styles[ckey] || "");
        if (!/\ba[lcr]\b/.test(curSt)) {
          sh.styles[ckey] = (curSt + " ar").trim();
        }
      } else {
        delete sh.raw_nums[ckey];
      }
      sh.rows[r][c] = parsedVal.text;
    }
    recalculateWorkbook(state.sheets);
    markDirty();
    if (broadcast) {
      sendWsMessage({ type: "cell_patch", sheet_idx: shIdx, r, c, raw_input: String(newRawText) });
    }
    return true;
  };

  const applyCellCommit = (r, c, newRawText) => applyCellCommitOnSheet(state.activeSheetIdx, r, c, newRawText);

  const syncFormulaBar = () => {
    const sh = currentSheet();
    const { rows, colCount } = normalizeSheetMatrix(sh);
    if (state.selR >= rows.length) state.selR = Math.max(0, rows.length - 1);
    if (state.selC >= colCount) state.selC = Math.max(0, colCount - 1);
    if (state.endR >= rows.length) state.endR = Math.max(0, rows.length - 1);
    if (state.endC >= colCount) state.endC = Math.max(0, colCount - 1);

    const { coveredToAnchor } = buildMergeMaps(sh);
    if (state.selR === state.endR && state.selC === state.endC) {
      const covAnchor = coveredToAnchor.get(`${state.selR},${state.selC}`);
      if (covAnchor) {
        state.selR = covAnchor[0];
        state.selC = covAnchor[1];
        state.endR = covAnchor[0];
        state.endC = covAnchor[1];
      }
    }

    const { minR, maxR, minC, maxC } = getSelectionBounds();
    const isMultiRange = minR !== maxR || minC !== maxC;
    const ckey = `${state.selR},${state.selC}`;
    const dispVal = rows[state.selR] && rows[state.selR][state.selC] ? rows[state.selR][state.selC] : "";
    const fStr = sh.formulas ? sh.formulas[ckey] : "";

    const coordTxt = isMultiRange
      ? formatRangeRef(minR, minC, maxR, maxC)
      : colLetter(state.selC) + String(state.selR + 1);
    if (coordEl) {
      coordEl.textContent = coordTxt;
    }
    if (formulaInput && document.activeElement !== formulaInput && !state.cellInputEl) {
      formulaInput.value = getEditableCellString(sh, state.selR, state.selC);
    }
    if (fxStatusEl && !state.refInsertSpan) {
      if (isMultiRange) {
        let sum = 0;
        let numCnt = 0;
        let nonBlank = 0;
        for (let r = minR; r <= maxR; r += 1) {
          for (let c = minC; c <= maxC; c += 1) {
            const raw = rows[r] && rows[r][c] ? String(rows[r][c]).trim() : "";
            if (raw) nonBlank += 1;
            const n = tryExtractCellNumber(sh, r, c);
            if (n !== null) {
              sum += n;
              numCnt += 1;
            }
          }
        }
        const dimTxt = `${maxR - minR + 1}×${maxC - minC + 1}`;
        if (numCnt > 0) {
          const avg = sum / numCnt;
          const sumTxt = formatExcelNumberJs(sum, "int");
          const avgTxt = formatExcelNumberJs(avg, "dec1");
          fxStatusEl.textContent = `${dimTxt} · 합계 ${sumTxt} · 평균 ${avgTxt}`;
          fxStatusEl.title = `범위 ${dimTxt} · 합계 ${sumTxt} · 평균 ${avgTxt} · 숫자 ${numCnt}개 (클릭하여 복사)`;
        } else {
          const txt = `범위 ${dimTxt} · 입력 셀 ${nonBlank}개`;
          fxStatusEl.textContent = txt;
          fxStatusEl.title = `${txt} (클릭하여 복사)`;
        }
      } else if (fStr) {
        const txt = `수식 결과: ${dispVal || "0"} · 시트 ${state.activeSheetIdx + 1}/${state.sheets.length}`;
        fxStatusEl.textContent = txt;
        fxStatusEl.title = `${fStr} = ${dispVal || "0"} (클릭하여 복사)`;
      } else if (sh.spill_cells && sh.spill_cells[ckey]) {
        const anchorKey = sh.spill_cells[ckey];
        const [ar, ac] = anchorKey.split(",").map(Number);
        const anchorCoord = colLetter(ac) + String(ar + 1);
        const anchorFx = (sh.formulas && sh.formulas[anchorKey]) || "";
        const txt = `동적 배열 결과 ← ${anchorCoord} (${anchorFx})`;
        fxStatusEl.textContent = txt;
        fxStatusEl.title = txt;
      } else {
        const fCnt = sh.formulas ? Object.keys(sh.formulas).length : 0;
        const txt =
          `셀 ${coordTxt} · 시트 ${state.activeSheetIdx + 1}/${state.sheets.length}` +
          (fCnt > 0 ? ` · 수식 ${fCnt.toLocaleString("ko-KR")}개` : "");
        fxStatusEl.textContent = txt;
        fxStatusEl.title = txt;
      }
    }
  };

  const renderPeerPresence = () => {
    if (!presenceHost) return;
    clearChildren(presenceHost);
    const peers = Array.from(state.collabPeers.values());
    if (peers.length === 0) return;
    const peerSummary = peers
      .map((p) => `${p.display_name} (${colLetter(p.sel_c || 0)}${(p.sel_r || 0) + 1})`)
      .join(", ");
    presenceHost.title = peerSummary;
    const sumChip = document.createElement("span");
    sumChip.className = "status-meta";
    const dot = document.createElement("span");
    dot.className = "status-dot status-dot--ok";
    sumChip.appendChild(dot);
    sumChip.appendChild(document.createTextNode(`접속 ${peers.length}명`));
    presenceHost.appendChild(sumChip);
    const others = peers.filter((p) => p.client_id !== state.myClientId);
    if (others.length > 0) {
      const first = others[0];
      const chip = document.createElement("span");
      chip.className = "wb-peer-chip";
      const coord = colLetter(first.sel_c || 0) + String((first.sel_r || 0) + 1);
      chip.textContent = others.length > 1 ? `${first.display_name} (${coord}) +${others.length - 1}` : `${first.display_name} (${coord})`;
      presenceHost.appendChild(chip);
    }
  };

  const renderPeerCursors = () => {
    for (const oldFlag of gridHost.querySelectorAll(".wb-peer-flag")) {
      oldFlag.remove();
    }
    for (let idx = 0; idx < 4; idx += 1) {
      for (const el of gridHost.querySelectorAll(`.wb-peer-color-${idx}`)) {
        el.classList.remove(`wb-peer-color-${idx}`);
      }
    }
    for (const p of state.collabPeers.values()) {
      if (p.client_id === state.myClientId) continue;
      if ((p.sheet_idx || 0) !== state.activeSheetIdx) continue;
      const td = gridHost.querySelector(`td.wb-cell[data-r="${p.sel_r || 0}"][data-c="${p.sel_c || 0}"]`);
      if (!td) continue;
      const cidx = Number(p.color_idx || 0) % 4;
      td.classList.add(`wb-peer-color-${cidx}`);
      const flag = document.createElement("span");
      flag.className = "wb-peer-flag";
      flag.textContent = p.display_name;
      td.appendChild(flag);
    }
  };

  const highlightSelection = () => {
    syncFormulaBar();

    const { minR, maxR, minC, maxC } = getSelectionBounds();
    const isMulti = minR !== maxR || minC !== maxC;
    const prevClasses = [
      "wb-cell--selected",
      "wb-cell--in-range",
      "wb-cell--range-top",
      "wb-cell--range-bottom",
      "wb-cell--range-left",
      "wb-cell--range-right",
      "wb-cell--fill-preview",
    ];
    for (const fh of gridHost.querySelectorAll(".wb-fill-handle")) {
      fh.remove();
    }
    let fillMinR = -1;
    let fillMaxR = -1;
    let fillMinC = -1;
    let fillMaxC = -1;
    if (state.isDraggingFill && state.fillTargetR >= 0 && state.fillTargetC >= 0) {
      const drDown = state.fillTargetR > maxR ? state.fillTargetR - maxR : 0;
      const drUp = state.fillTargetR < minR ? minR - state.fillTargetR : 0;
      const dcRight = state.fillTargetC > maxC ? state.fillTargetC - maxC : 0;
      const dcLeft = state.fillTargetC < minC ? minC - state.fillTargetC : 0;
      const vDist = Math.max(drDown, drUp);
      const hDist = Math.max(dcRight, dcLeft);
      if (vDist >= hDist && vDist > 0) {
        fillMinC = minC;
        fillMaxC = maxC;
        fillMinR = Math.min(minR, state.fillTargetR);
        fillMaxR = Math.max(maxR, state.fillTargetR);
      } else if (hDist > 0) {
        fillMinR = minR;
        fillMaxR = maxR;
        fillMinC = Math.min(minC, state.fillTargetC);
        fillMaxC = Math.max(maxC, state.fillTargetC);
      }
    }

    for (const rh of gridHost.querySelectorAll("th.wb-row-hdr")) {
      const rr = Number(rh.getAttribute("data-r"));
      rh.classList.toggle("wb-row-hdr--active", rr >= minR && rr <= maxR);
    }
    for (const ch of gridHost.querySelectorAll("th.wb-col-hdr")) {
      const cc = Number(ch.getAttribute("data-c"));
      ch.classList.toggle("wb-col-hdr--active", cc >= minC && cc <= maxC);
    }

    for (const cell of gridHost.querySelectorAll("td.wb-cell")) {
      cell.classList.remove(...prevClasses);
      const cr = Number(cell.getAttribute("data-r"));
      const cc = Number(cell.getAttribute("data-c"));
      if (cr === state.selR && cc === state.selC) {
        cell.classList.add("wb-cell--selected");
      }
      if (isMulti && cr >= minR && cr <= maxR && cc >= minC && cc <= maxC) {
        cell.classList.add("wb-cell--in-range");
        if (cr === minR) cell.classList.add("wb-cell--range-top");
        if (cr === maxR) cell.classList.add("wb-cell--range-bottom");
        if (cc === minC) cell.classList.add("wb-cell--range-left");
        if (cc === maxC) cell.classList.add("wb-cell--range-right");
      }
      if (fillMinR >= 0 && cr >= fillMinR && cr <= fillMaxR && cc >= fillMinC && cc <= fillMaxC) {
        if (!(cr >= minR && cr <= maxR && cc >= minC && cc <= maxC)) {
          cell.classList.add("wb-cell--fill-preview");
        }
      }
      if (canEdit && !state.editingCell && cr === maxR && cc === maxC) {
        const handle = document.createElement("span");
        handle.className = "wb-fill-handle";
        handle.title = "드래그하여 수식·연속 데이터 자동 채우기";
        handle.addEventListener("mousedown", (hev) => {
          hev.preventDefault();
          hev.stopPropagation();
          state.isDraggingFill = true;
          state.fillTargetR = maxR;
          state.fillTargetC = maxC;
        });
        cell.appendChild(handle);
      }
    }

    const mergeBtn = root.querySelector('[data-wb-action="toggle-merge"]');
    if (mergeBtn) {
      const sh = currentSheet();
      const { anchorMap } = buildMergeMaps(sh);
      mergeBtn.setAttribute("aria-pressed", anchorMap.has(`${state.selR},${state.selC}`) ? "true" : "false");
    }
    renderPeerCursors();
    const curSh = currentSheet();
    root.dispatchEvent(
      new CustomEvent("moa:wb-selection", {
        bubbles: true,
        detail: {
          nodeId,
          sheetIdx: state.activeSheetIdx,
          sheetName: curSh ? curSh.name : "Sheet",
          minR,
          maxR,
          minC,
          maxC,
          rows: curSh ? curSh.rows : [],
        },
      })
    );
    sendWsMessage({
      type: "cursor_move",
      sheet_idx: state.activeSheetIdx,
      sel_r: state.selR,
      sel_c: state.selC,
      end_r: state.endR,
      end_c: state.endC,
    });
  };

  const handleFormulaInputKeydown = (ev, inp) => {
    if (isImeComposing(ev)) return false;
    if (state.fnSuggestItems.length > 0) {
      const len = state.fnSuggestItems.length;
      if (ev.key === "ArrowDown") {
        ev.preventDefault();
        state.fnSuggestIdx = (state.fnSuggestIdx + 1) % len;
        state.fnSuggestNavigated = true;
        refreshActiveSuggestRow();
        return true;
      }
      if (ev.key === "ArrowUp") {
        ev.preventDefault();
        state.fnSuggestIdx = (state.fnSuggestIdx - 1 + len) % len;
        state.fnSuggestNavigated = true;
        refreshActiveSuggestRow();
        return true;
      }
      if (ev.key === "Tab" && !ev.shiftKey) {
        ev.preventDefault();
        acceptFnSuggestion(inp, state.fnSuggestItems[state.fnSuggestIdx]);
        return true;
      }
      if (ev.key === "Enter" && state.fnSuggestNavigated) {
        ev.preventDefault();
        acceptFnSuggestion(inp, state.fnSuggestItems[state.fnSuggestIdx]);
        return true;
      }
      if (ev.key === "Escape") {
        ev.preventDefault();
        hideFnSuggest();
        return true;
      }
    }
    // F4 cycles relative/absolute reference ($D$4 -> D$4 -> $D4 -> D4) on active ref span
    if (ev.key === "F4" && state.refInsertSpan) {
      ev.preventDefault();
      const sp = state.refInsertSpan;
      sp.absMode = ((sp.absMode || 0) + 1) % 4;
      const sess = ensureFormulaSession();
      const prefix =
        sp.sheetIdx !== sess.originSheetIdx ? formatSheetPrefix(state.sheets[sp.sheetIdx]?.name) : "";
      const token = formatRangeRef(sp.anchorR, sp.anchorC, sp.endR, sp.endC, prefix, sp.absMode);
      const val = String(inp.value || "");
      const nextVal = val.slice(0, sp.start) + token + val.slice(sp.end);
      sp.end = sp.start + token.length;
      inp.value = nextVal;
      if (formulaInput && inp !== formulaInput) formulaInput.value = nextVal;
      if (state.cellInputEl && inp !== state.cellInputEl) state.cellInputEl.value = nextVal;
      inp.setSelectionRange(sp.end, sp.end);
      return true;
    }
    if (
      ev.key.length === 1 &&
      !ev.ctrlKey &&
      !ev.metaKey &&
      state.refInsertSpan
    ) {
      state.refInsertSpan = null;
      clearFormulaRefHighlights();
    }
    return false;
  };

  const startInlineEdit = (tdEl, rIdx, cIdx, initialOverride = null) => {
    if (!canEdit || !tdEl) return;
    if (state.editingCell === tdEl) return;
    const sh = currentSheet();
    const curEditStr = getEditableCellString(sh, rIdx, cIdx);
    const startVal = initialOverride !== null ? initialOverride : curEditStr;
    const origDisplay =
      sh.rows[rIdx] && sh.rows[rIdx][cIdx] !== undefined && String(sh.rows[rIdx][cIdx]) !== ""
        ? String(sh.rows[rIdx][cIdx])
        : "\u00a0";

    clearChildren(tdEl);
    tdEl.classList.add("wb-cell--editing");

    // Invisible sizer locks exact cell width & height so activating <input> causes 0px layout shift
    const sizer = document.createElement("span");
    sizer.className = "wb-cell-sizer";
    sizer.setAttribute("aria-hidden", "true");
    sizer.textContent = origDisplay;

    const inp = document.createElement("input");
    inp.type = "text";
    inp.setAttribute("size", "1");
    inp.className = "wb-cell-input";
    inp.value = startVal;
    state.editingCell = tdEl;
    state.cellInputEl = inp;
    state.formulaSession = {
      originSheetIdx: state.activeSheetIdx,
      originR: rIdx,
      originC: cIdx,
    };
    state.refInsertSpan = null;
    if (formulaInput) {
      formulaInput.value = startVal;
    }

    let committed = false;
    const commit = (saveChanges) => {
      if (committed) return;
      committed = true;
      const sess = state.formulaSession || {
        originSheetIdx: state.activeSheetIdx,
        originR: rIdx,
        originC: cIdx,
      };
      state.editingCell = null;
      state.cellInputEl = null;
      state.formulaSession = null;
      state.refInsertSpan = null;
      state.isDraggingFormulaRef = false;
      hideFnSuggest();
      clearFormulaRefHighlights();
      tdEl.classList.remove("wb-cell--editing");

      const nextMouse = state.pendingMouseCell;
      state.pendingMouseCell = null;

      let changed = false;
      if (saveChanges) {
        changed = applyCellCommitOnSheet(sess.originSheetIdx, sess.originR, sess.originC, inp.value);
      }

      if (state.activeSheetIdx !== sess.originSheetIdx) {
        state.activeSheetIdx = sess.originSheetIdx;
      }

      if (nextMouse) {
        state.selR = nextMouse[0];
        state.selC = nextMouse[1];
        state.endR = nextMouse[0];
        state.endC = nextMouse[1];
        state.hasInitialClick = true;
      }

      if (changed) {
        renderTabs();
        renderGrid();
      } else {
        clearChildren(tdEl);
        tdEl.textContent = state.sheets[sess.originSheetIdx].rows[sess.originR][sess.originC];
        renderTabs();
        renderGrid();
      }
    };

    inp.addEventListener("input", () => {
      if (formulaInput) {
        formulaInput.value = inp.value;
      }
      updateFnSuggest(inp);
    });

    inp.addEventListener("click", () => updateFnSuggest(inp));
    inp.addEventListener("keyup", (ev) => {
      if (ev.key === "ArrowLeft" || ev.key === "ArrowRight" || ev.key === "Home" || ev.key === "End") {
        updateFnSuggest(inp);
      }
    });

    inp.addEventListener("keydown", (ev) => {
      if (handleFormulaInputKeydown(ev, inp)) return;
      if (isImeComposing(ev)) return;
      if (ev.key === "Enter") {
        ev.preventDefault();
        ev.stopPropagation();
        const originSh = state.sheets[state.formulaSession ? state.formulaSession.originSheetIdx : state.activeSheetIdx];
        if (rIdx + 1 < originSh.rows.length) {
          state.selR = rIdx + 1;
          state.endR = rIdx + 1;
          state.endC = cIdx;
        }
        commit(true);
        gridHost.focus({ preventScroll: true });
      } else if (ev.key === "Tab") {
        ev.preventDefault();
        ev.stopPropagation();
        const originSh = state.sheets[state.formulaSession ? state.formulaSession.originSheetIdx : state.activeSheetIdx];
        const maxC = originSh.rows[0] ? originSh.rows[0].length : 1;
        if (ev.shiftKey) {
          state.selC = Math.max(0, cIdx - 1);
        } else if (cIdx + 1 < maxC) {
          state.selC = cIdx + 1;
        }
        state.endR = rIdx;
        state.endC = state.selC;
        commit(true);
        gridHost.focus({ preventScroll: true });
      } else if (ev.key === "Escape") {
        ev.preventDefault();
        ev.stopPropagation();
        commit(false);
        gridHost.focus({ preventScroll: true });
      }
    });

    inp.addEventListener("blur", () => {
      if (state.suppressNextBlurCommit) {
        state.suppressNextBlurCommit = false;
        return;
      }
      if (state.isDraggingFormulaRef) {
        return;
      }
      commit(true);
    });

    tdEl.appendChild(sizer);
    tdEl.appendChild(inp);
    inp.focus({ preventScroll: true });
    if (initialOverride === null) {
      inp.select();
    }
    if (String(inp.value || "").trimStart().startsWith("=")) {
      updateFnSuggest(inp);
    }
  };

  const renderTabs = () => {
    root.dataset.activeSheetIdx = String(state.activeSheetIdx);
    if (sheetCountEl) {
      sheetCountEl.textContent = String(state.sheets.length);
    }
    const switchToSheet = (idx) => {
      state.activeSheetIdx = idx;
      state.selR = 0;
      state.selC = 0;
      state.endR = 0;
      state.endC = 0;
      renderTabs();
      renderGrid(true);
    };
    if (tabsHost) {
      clearChildren(tabsHost);
      let activeBtn = null;
      state.sheets.forEach((sh, idx) => {
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "btn tab-btn wb-sheet-tab";
        btn.setAttribute("role", "tab");
        btn.setAttribute("data-wb-sheet-idx", String(idx));
        const isAct = idx === state.activeSheetIdx;
        btn.setAttribute("aria-selected", isAct ? "true" : "false");
        const fCount = sh.formulas ? Object.keys(sh.formulas).length : 0;
        const cleanNm = sh.name || "Sheet" + String(idx + 1);
        btn.textContent = cleanNm;
        btn.title = fCount > 0 ? `${cleanNm} · 수식 ${fCount.toLocaleString("ko-KR")}개` : cleanNm;
        if (isAct) activeBtn = btn;

        btn.addEventListener("mousedown", (ev) => {
          const activeInp = getActiveFormulaInput();
          if (activeInp && String(activeInp.value || "").trimStart().startsWith("=")) {
            ev.preventDefault();
            const sess = ensureFormulaSession();
            const curFormulaText = activeInp.value;
            const curCaret = typeof activeInp.selectionStart === "number" ? activeInp.selectionStart : curFormulaText.length;
            if (state.cellInputEl && formulaInput) {
              state.suppressNextBlurCommit = true;
              state.editingCell = null;
              state.cellInputEl = null;
              formulaInput.value = curFormulaText;
              formulaInput.focus({ preventScroll: true });
              formulaInput.setSelectionRange(curCaret, curCaret);
              state.formulaSession = sess;
            }
            state.activeSheetIdx = idx;
            renderTabs();
            renderGrid(true);
            highlightFormulaRefRange();
          }
        });

        btn.addEventListener("click", () => {
          const activeInp = getActiveFormulaInput();
          if (activeInp && String(activeInp.value || "").trimStart().startsWith("=")) {
            return;
          }
          switchToSheet(idx);
        });
        tabsHost.appendChild(btn);
      });
      if (activeBtn && typeof activeBtn.scrollIntoView === "function") {
        activeBtn.scrollIntoView({ block: "nearest", inline: "nearest" });
      }
    }
    if (sheetJumpList) {
      clearChildren(sheetJumpList);
      state.sheets.forEach((sh, idx) => {
        const jBtn = document.createElement("button");
        jBtn.type = "button";
        jBtn.className = "nav-popover-item";
        jBtn.setAttribute("data-wb-jump-sheet", String(idx));
        jBtn.setAttribute("aria-pressed", idx === state.activeSheetIdx ? "true" : "false");
        const nmSpan = document.createElement("span");
        nmSpan.textContent = sh.name || "Sheet" + String(idx + 1);
        const fxSpan = document.createElement("span");
        fxSpan.className = "status-meta";
        const fCount = sh.formulas ? Object.keys(sh.formulas).length : 0;
        fxSpan.textContent = fCount > 0 ? `fx ${fCount.toLocaleString("ko-KR")}` : "";
        jBtn.appendChild(nmSpan);
        jBtn.appendChild(fxSpan);
        jBtn.addEventListener("click", () => {
          const parentMenu = jBtn.closest('details[data-popover-menu="true"]');
          if (parentMenu instanceof HTMLDetailsElement) parentMenu.open = false;
          switchToSheet(idx);
        });
        sheetJumpList.appendChild(jBtn);
      });
    }
  };

  const closeContextMenu = () => {
    if (state.ctxMenuEl) {
      state.ctxMenuEl.remove();
      state.ctxMenuEl = null;
    }
  };

  const copySelectionToClipboard = () => {
    const sh = currentSheet();
    const { minR, maxR, minC, maxC } = getSelectionBounds();
    const lines = [];
    for (let r = minR; r <= maxR; r += 1) {
      const cols = [];
      for (let c = minC; c <= maxC; c += 1) {
        cols.push(sh.rows[r] && sh.rows[r][c] !== undefined ? String(sh.rows[r][c]) : "");
      }
      lines.push(cols.join("\t"));
    }
    const tsv = lines.join("\n");
    if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
      navigator.clipboard.writeText(tsv).catch(() => {});
    }
    return tsv;
  };

  const clearSelectionCells = () => {
    if (!canEdit) return;
    const sh = currentSheet();
    const { minR, maxR, minC, maxC } = getSelectionBounds();
    let anyCleared = false;
    for (let r = minR; r <= maxR; r += 1) {
      for (let c = minC; c <= maxC; c += 1) {
        const ckey = `${r},${c}`;
        if ((sh.rows[r] && sh.rows[r][c]) || (sh.formulas && sh.formulas[ckey])) {
          anyCleared = true;
          break;
        }
      }
      if (anyCleared) break;
    }
    if (!anyCleared) return;
    pushUndoSnapshot();
    for (let r = minR; r <= maxR; r += 1) {
      for (let c = minC; c <= maxC; c += 1) {
        const ckey = `${r},${c}`;
        delete sh.formulas[ckey];
        delete sh.raw_nums[ckey];
        if (sh.rows[r]) sh.rows[r][c] = "";
      }
    }
    recalculateWorkbook(state.sheets);
    markDirty();
    renderTabs();
    renderGrid();
    gridHost.focus({ preventScroll: true });
  };

  const pasteTextAtSelection = (clip, valuesOnly = false) => {
    if (!canEdit || !clip) return;
    const sh = currentSheet();
    const { minR, minC } = getSelectionBounds();
    const lines = clip.replace(/\r\n/g, "\n").replace(/\r/g, "\n").split("\n");
    if (lines.length > 1 && lines[lines.length - 1] === "") lines.pop();
    if (lines.length === 0) return;

    pushUndoSnapshot();
    const splitLines = lines.map((ln) => ln.split("\t"));
    const neededRows = Math.min(MAX_EXCEL_ROWS, minR + splitLines.length);
    const curCols = sh.rows[0] ? sh.rows[0].length : MIN_EXCEL_COLS;
    let neededCols = curCols;
    for (const rowVals of splitLines) {
      neededCols = Math.min(MAX_EXCEL_COLS, Math.max(neededCols, minC + rowVals.length));
    }
    while (sh.rows.length < neededRows) {
      sh.rows.push(new Array(neededCols).fill(""));
    }
    for (const r of sh.rows) {
      while (r.length < neededCols) r.push("");
    }
    for (let dr = 0; dr < splitLines.length; dr += 1) {
      const rr = minR + dr;
      if (rr >= MAX_EXCEL_ROWS) break;
      for (let dc = 0; dc < splitLines[dr].length; dc += 1) {
        const cc = minC + dc;
        if (cc >= MAX_EXCEL_COLS) break;
        const ckey = `${rr},${cc}`;
        const rawTxt = splitLines[dr][dc];
        const parsedVal = valuesOnly && String(rawTxt).trim().startsWith("=")
          ? { isFormula: false, text: String(rawTxt), rawNum: null, fmt: sh.num_fmts[ckey] || "" }
          : parseUserCellInput(rawTxt, sh.num_fmts[ckey] || "");
        if (parsedVal.isFormula) {
          delete sh.raw_nums[ckey];
          sh.rows[rr][cc] = "";
          sh.formulas[ckey] = parsedVal.formula;
        } else {
          delete sh.formulas[ckey];
          if (parsedVal.rawNum !== null) {
            sh.raw_nums[ckey] = parsedVal.rawNum;
            if (parsedVal.fmt) sh.num_fmts[ckey] = parsedVal.fmt;
          } else {
            delete sh.raw_nums[ckey];
          }
          sh.rows[rr][cc] = parsedVal.text;
        }
      }
    }
    state.selR = minR;
    state.selC = minC;
    state.endR = Math.min(sh.rows.length - 1, minR + splitLines.length - 1);
    state.endC = Math.min(neededCols - 1, minC + Math.max(...splitLines.map((l) => l.length)) - 1);
    recalculateWorkbook(state.sheets);
    markDirty();
    renderTabs();
    renderGrid();
    gridHost.focus({ preventScroll: true });
  };

  const applyBulkAxisOp = (axis, mode, count) => {
    if (!canEdit) return;
    const sh = currentSheet();
    const { rows, colCount } = normalizeSheetMatrix(sh, false);
    const { minR, maxR, minC, maxC } = getSelectionBounds();
    const n = Math.max(1, Math.min(axis === "row" ? 1000 : 100, Number(count || 1)));
    pushUndoSnapshot();
    if (axis === "row") {
      if (mode === "before") {
        shiftSheetAxis(sh, "row", minR, n);
        state.selR = minR;
        state.endR = Math.min(sh.rows.length - 1, minR + n - 1);
      } else if (mode === "after") {
        shiftSheetAxis(sh, "row", maxR + 1, n);
        state.selR = maxR + 1;
        state.endR = Math.min(sh.rows.length - 1, maxR + n);
      } else if (mode === "end") {
        const oldLen = rows.length;
        shiftSheetAxis(sh, "row", oldLen, n);
        state.selR = oldLen;
        state.endR = oldLen;
      } else if (mode === "delete") {
        const delCnt = maxR - minR + 1;
        shiftSheetAxis(sh, "row", minR, -delCnt);
        state.selR = Math.min(minR, Math.max(0, sh.rows.length - 1));
        state.endR = state.selR;
      }
    } else {
      if (mode === "before") {
        shiftSheetAxis(sh, "col", minC, n);
        state.selC = minC;
        state.endC = Math.min((sh.rows[0] ? sh.rows[0].length : 1) - 1, minC + n - 1);
      } else if (mode === "after") {
        shiftSheetAxis(sh, "col", maxC + 1, n);
        state.selC = maxC + 1;
        state.endC = Math.min((sh.rows[0] ? sh.rows[0].length : 1) - 1, maxC + n);
      } else if (mode === "end") {
        const oldCols = colCount;
        shiftSheetAxis(sh, "col", oldCols, n);
        state.selC = oldCols;
        state.endC = oldCols;
      } else if (mode === "delete") {
        const delCnt = maxC - minC + 1;
        shiftSheetAxis(sh, "col", minC, -delCnt);
        const nextCols = sh.rows[0] ? sh.rows[0].length : 1;
        state.selC = Math.min(minC, Math.max(0, nextCols - 1));
        state.endC = state.selC;
      }
    }
    recalculateWorkbook(state.sheets);
    markDirty();
    renderTabs();
    renderGrid(false, true);
    gridHost.focus({ preventScroll: true });
  };

  const openBulkInsertDialog = (axis) => {
    const dlg = root.querySelector('[data-wb-bulk-dialog="true"]');
    const form = root.querySelector('[data-wb-bulk-form="true"]');
    const titleEl = root.querySelector('[data-wb-bulk-title="true"]');
    const posSel = root.querySelector('[data-wb-bulk-pos="true"]');
    const cntInp = root.querySelector('[data-wb-bulk-count="true"]');
    if (!(dlg instanceof HTMLDialogElement) || !(form instanceof HTMLFormElement) || !(cntInp instanceof HTMLInputElement)) {
      return;
    }
    const isRow = axis === "row";
    if (titleEl) titleEl.textContent = isRow ? "여러 행 한꺼번에 추가 · 삽입" : "여러 열 한꺼번에 추가 · 삽입";
    cntInp.max = isRow ? "1000" : "100";
    cntInp.value = isRow ? "20" : "5";
    if (posSel instanceof HTMLSelectElement) {
      posSel.options[0].textContent = isRow ? "현재 선택 위에 삽입" : "현재 선택 왼쪽에 삽입";
      posSel.options[1].textContent = isRow ? "현재 선택 아래에 삽입" : "현재 선택 오른쪽에 삽입";
      posSel.options[2].textContent = isRow ? "시트 맨 아래에 추가" : "시트 맨 오른쪽에 추가";
      posSel.value = "after";
    }
    form.onsubmit = (fev) => {
      fev.preventDefault();
      const cnt = Math.max(1, Math.min(isRow ? 1000 : 100, Number(cntInp.value || 1)));
      const pos = posSel instanceof HTMLSelectElement ? posSel.value : "after";
      dlg.close();
      applyBulkAxisOp(axis, pos, cnt);
    };
    openNativeDialog(dlg);
    cntInp.select();
  };

  const applyFillHandle = () => {
    if (!canEdit || !state.isDraggingFill) return;
    const tr = state.fillTargetR;
    const tc = state.fillTargetC;
    state.isDraggingFill = false;
    state.fillTargetR = -1;
    state.fillTargetC = -1;
    if (tr < 0 || tc < 0) return;

    const sh = currentSheet();
    const { minR, maxR, minC, maxC } = getSelectionBounds();
    const drDown = tr > maxR ? tr - maxR : 0;
    const drUp = tr < minR ? minR - tr : 0;
    const dcRight = tc > maxC ? tc - maxC : 0;
    const dcLeft = tc < minC ? minC - tc : 0;
    const vDist = Math.max(drDown, drUp);
    const hDist = Math.max(dcRight, dcLeft);
    if (vDist === 0 && hDist === 0) {
      highlightSelection();
      return;
    }

    pushUndoSnapshot();
    const writeFilledCell = (srcR, srcC, dstR, dstC, seriesVals, stepIdx) => {
      const sKey = `${srcR},${srcC}`;
      const dKey = `${dstR},${dstC}`;
      if (sh.styles && sh.styles[sKey]) sh.styles[dKey] = sh.styles[sKey];
      if (sh.num_fmts && sh.num_fmts[sKey]) sh.num_fmts[dKey] = sh.num_fmts[sKey];
      if (sh.formulas && sh.formulas[sKey]) {
        delete sh.raw_nums[dKey];
        sh.rows[dstR][dstC] = "";
        sh.formulas[dKey] = shiftFormulaRelative(sh.formulas[sKey], dstR - srcR, dstC - srcC);
        return;
      }
      const nextRaw = predictSeriesStep(seriesVals, stepIdx);
      const parsedVal = parseUserCellInput(nextRaw, (sh.num_fmts && sh.num_fmts[dKey]) || "");
      delete sh.formulas[dKey];
      if (parsedVal.rawNum !== null) {
        sh.raw_nums[dKey] = parsedVal.rawNum;
        if (parsedVal.fmt) sh.num_fmts[dKey] = parsedVal.fmt;
      } else {
        delete sh.raw_nums[dKey];
      }
      sh.rows[dstR][dstC] = parsedVal.text;
    };

    if (vDist >= hDist) {
      const srcH = maxR - minR + 1;
      for (let c = minC; c <= maxC; c += 1) {
        const seriesVals = [];
        for (let r = minR; r <= maxR; r += 1) {
          seriesVals.push(sh.rows[r] ? sh.rows[r][c] : "");
        }
        if (drDown > 0) {
          for (let i = 0; i < drDown; i += 1) {
            const dstR = maxR + 1 + i;
            const srcR = minR + (i % srcH);
            writeFilledCell(srcR, c, dstR, c, seriesVals, i);
          }
        } else if (drUp > 0) {
          const revVals = seriesVals.slice().reverse();
          for (let i = 0; i < drUp; i += 1) {
            const dstR = minR - 1 - i;
            const srcR = maxR - (i % srcH);
            writeFilledCell(srcR, c, dstR, c, revVals, i);
          }
        }
      }
      state.selR = Math.min(minR, tr);
      state.endR = Math.max(maxR, tr);
      state.selC = minC;
      state.endC = maxC;
    } else {
      const srcW = maxC - minC + 1;
      for (let r = minR; r <= maxR; r += 1) {
        const seriesVals = [];
        for (let c = minC; c <= maxC; c += 1) {
          seriesVals.push(sh.rows[r] ? sh.rows[r][c] : "");
        }
        if (dcRight > 0) {
          for (let i = 0; i < dcRight; i += 1) {
            const dstC = maxC + 1 + i;
            const srcC = minC + (i % srcW);
            writeFilledCell(r, srcC, r, dstC, seriesVals, i);
          }
        } else if (dcLeft > 0) {
          const revVals = seriesVals.slice().reverse();
          for (let i = 0; i < dcLeft; i += 1) {
            const dstC = minC - 1 - i;
            const srcC = maxC - (i % srcW);
            writeFilledCell(r, srcC, r, dstC, revVals, i);
          }
        }
      }
      state.selR = minR;
      state.endR = maxR;
      state.selC = Math.min(minC, tc);
      state.endC = Math.max(maxC, tc);
    }

    recalculateWorkbook(state.sheets);
    markDirty();
    renderTabs();
    renderGrid();
    gridHost.focus({ preventScroll: true });
  };

  const openContextMenu = (anchorEl, kind) => {
    closeContextMenu();
    if (!canEdit || !anchorEl) return;
    const { minR, maxR, minC, maxC } = getSelectionBounds();
    const rCnt = maxR - minR + 1;
    const cCnt = maxC - minC + 1;

    const menu = document.createElement("div");
    menu.className = "wb-ctx-menu";
    menu.setAttribute("role", "menu");
    menu.addEventListener("mousedown", (ev) => ev.stopPropagation());

    const addItem = (label, fn, danger = false) => {
      const b = document.createElement("button");
      b.type = "button";
      b.className = danger ? "wb-pop-item wb-pop-item--danger" : "wb-pop-item";
      b.textContent = label;
      b.addEventListener("click", (ev) => {
        ev.stopPropagation();
        closeContextMenu();
        fn();
      });
      menu.appendChild(b);
    };
    const addSep = () => {
      const hr = document.createElement("hr");
      hr.className = "wb-pop-sep";
      menu.appendChild(hr);
    };

    addItem("잘라내기 (Ctrl+X)", () => {
      copySelectionToClipboard();
      clearSelectionCells();
    });
    addItem("복사 (Ctrl+C)", () => copySelectionToClipboard());
    addItem("값만 붙여넣기", async () => {
      try {
        if (navigator.clipboard && typeof navigator.clipboard.readText === "function") {
          const txt = await navigator.clipboard.readText();
          if (txt) pasteTextAtSelection(txt, true);
        }
      } catch {
        /* ignore clipboard read permission error */
      }
    });
    addItem("내용 지우기 (Del)", () => clearSelectionCells());

    if (kind !== "col") {
      addSep();
      addItem(`위에 ${rCnt}행 삽입`, () => applyBulkAxisOp("row", "before", rCnt));
      addItem(`아래에 ${rCnt}행 삽입`, () => applyBulkAxisOp("row", "after", rCnt));
      addItem("아래에 +10행 추가", () => applyBulkAxisOp("row", "after", 10));
      addItem("여러 행 삽입 (개수 지정)…", () => openBulkInsertDialog("row"));
      addItem(`선택 ${rCnt}행 삭제`, () => applyBulkAxisOp("row", "delete", rCnt), true);
    }

    if (kind !== "row") {
      addSep();
      addItem(`왼쪽에 ${cCnt}열 삽입`, () => applyBulkAxisOp("col", "before", cCnt));
      addItem(`오른쪽에 ${cCnt}열 삽입`, () => applyBulkAxisOp("col", "after", cCnt));
      addItem("오른쪽에 +5열 추가", () => applyBulkAxisOp("col", "after", 5));
      addItem("여러 열 삽입 (개수 지정)…", () => openBulkInsertDialog("col"));
      addItem(`선택 ${cCnt}열 삭제`, () => applyBulkAxisOp("col", "delete", cCnt), true);
    }

    anchorEl.appendChild(menu);
    const aRect = anchorEl.getBoundingClientRect();
    const vpRect = gridHost.getBoundingClientRect();
    menu.classList.toggle("wb-ctx-menu--up", aRect.bottom > vpRect.bottom - 260);
    menu.classList.toggle("wb-ctx-menu--right", aRect.left > vpRect.right - 230);
    state.ctxMenuEl = menu;
  };

  document.addEventListener("mousedown", (ev) => {
    if (state.ctxMenuEl && !state.ctxMenuEl.contains(ev.target)) {
      closeContextMenu();
    }
  });

  const VIRTUAL_ROW_THRESHOLD = 160;
  const V_ROW_PX = 32;
  const SPACER_UNITS = [16384, 8192, 4096, 2048, 1024, 512, 256, 128, 64, 32];

  const appendBinarySpacerRows = (tbodyEl, pxHeight, spanCols) => {
    let rem = Math.max(0, Math.round(pxHeight / V_ROW_PX) * V_ROW_PX);
    for (const unit of SPACER_UNITS) {
      while (rem >= unit) {
        const spTr = document.createElement("tr");
        spTr.className = `wb-vspacer wb-sp-${unit}`;
        spTr.setAttribute("aria-hidden", "true");
        const spTd = document.createElement("td");
        spTd.colSpan = spanCols;
        spTr.appendChild(spTd);
        tbodyEl.appendChild(spTr);
        rem -= unit;
      }
    }
  };

  const renderGrid = (resetScroll = false, ensureSelectedVisible = false) => {
    let targetScrollTop = resetScroll ? 0 : gridHost.scrollTop;
    const prevScrollLeft = resetScroll ? 0 : gridHost.scrollLeft;
    const sh = currentSheet();
    const { rows, colCount } = normalizeSheetMatrix(sh);
    const { anchorMap, coveredToAnchor } = buildMergeMaps(sh);
    const hasRichStyles = sh.styles && Object.keys(sh.styles).length > 0;
    const freezeRows = Math.max(0, Number(sh.freeze_rows || 0));
    const freezeCols = Math.max(0, Number(sh.freeze_cols || 0));

    const useVirtual = rows.length > VIRTUAL_ROW_THRESHOLD && !state.filterEnabled;
    if (useVirtual && ensureSelectedVisible) {
      const vpH = gridHost.clientHeight || 520;
      const selY = state.selR * V_ROW_PX;
      if (selY < targetScrollTop + freezeRows * V_ROW_PX) {
        targetScrollTop = Math.max(0, selY - freezeRows * V_ROW_PX - V_ROW_PX);
      } else if (selY + V_ROW_PX * 2 > targetScrollTop + vpH) {
        targetScrollTop = Math.max(0, selY + V_ROW_PX * 3 - vpH);
      }
    }
    let winStart = freezeRows;
    let winEnd = rows.length - 1;
    if (useVirtual) {
      winStart = Math.max(freezeRows, Math.floor(targetScrollTop / V_ROW_PX) - 40);
      winEnd = Math.min(rows.length - 1, winStart + 130);
      if (Array.isArray(sh.merges)) {
        for (const m of sh.merges) {
          if (!Array.isArray(m) || m.length < 4) continue;
          const mr = Number(m[0]);
          const mrs = Number(m[2]);
          const mrEnd = mr + mrs - 1;
          if (mr <= winEnd && mrEnd >= winStart) {
            if (mr >= freezeRows) winStart = Math.min(winStart, mr);
            winEnd = Math.max(winEnd, mrEnd);
          }
        }
      }
      state.virtualActive = true;
      state.lastVirtualScrollTop = targetScrollTop;
    } else {
      state.virtualActive = false;
    }

    const table = document.createElement("table");
    table.className = "wb-table";

    const colgroup = document.createElement("colgroup");
    const cornerCol = document.createElement("col");
    cornerCol.className = "wb-col-w-50";
    colgroup.appendChild(cornerCol);
    for (let c = 0; c < colCount; c += 1) {
      const colEl = document.createElement("col");
      const cw = Number((sh.col_widths && sh.col_widths[String(c)]) || 110);
      const snappedCw = Math.max(50, Math.min(560, Math.round(cw / 10) * 10));
      colEl.className = `wb-col-w-${snappedCw}`;
      colgroup.appendChild(colEl);
    }
    table.appendChild(colgroup);

    const thead = document.createElement("thead");
    const headTr = document.createElement("tr");
    const cornerTh = document.createElement("th");
    cornerTh.className = "wb-corner";
    cornerTh.textContent = "#";
    cornerTh.title = "전체 선택 (Ctrl+A)";
    cornerTh.addEventListener("mousedown", (ev) => {
      if (ev.button !== 0) return;
      ev.preventDefault();
      state.hasInitialClick = true;
      state.selR = 0;
      state.selC = 0;
      state.endR = rows.length - 1;
      state.endC = colCount - 1;
      highlightSelection();
      gridHost.focus({ preventScroll: true });
    });
    headTr.appendChild(cornerTh);

    const sortColumn = (cIdx, desc) => {
      if (rows.length <= 1) return;
      pushUndoSnapshot();
      const header = rows[0];
      const body = rows.slice(1).map((rArr, idx) => ({ row: rArr, origIdx: idx + 1 }));
      body.sort((a, b) => {
        const va = String(a.row[cIdx] ?? "").trim();
        const vb = String(b.row[cIdx] ?? "").trim();
        const na = Number(va.replaceAll(",", "").replace(/^₩/, "").replace(/%$/, ""));
        const nb = Number(vb.replaceAll(",", "").replace(/^₩/, "").replace(/%$/, ""));
        let cmp = 0;
        if (va !== "" && vb !== "" && Number.isFinite(na) && Number.isFinite(nb)) {
          cmp = na - nb;
        } else {
          cmp = va.localeCompare(vb, "ko");
        }
        return desc ? -cmp : cmp;
      });
      sh.rows = [header, ...body.map((b) => b.row)];
      markDirty();
      renderGrid();
    };

    for (let c = 0; c < colCount; c += 1) {
      const th = document.createElement("th");
      th.className = c < freezeCols ? "wb-col-hdr wb-frozen-col" : "wb-col-hdr";
      th.setAttribute("data-c", String(c));
      th.addEventListener("mousedown", (ev) => {
        if (ev.button !== 0 || ev.target.closest(".wb-col-resizer, .wb-col-filter-btn, .wb-col-filter-pop")) return;
        ev.preventDefault();
        state.hasInitialClick = true;
        if (ev.shiftKey) {
          state.selR = 0;
          state.endR = rows.length - 1;
          state.endC = c;
        } else {
          state.selR = 0;
          state.endR = rows.length - 1;
          state.selC = c;
          state.endC = c;
        }
        state.isDraggingCols = true;
        highlightSelection();
        gridHost.focus({ preventScroll: true });
      });
      th.addEventListener("mouseenter", () => {
        if (state.isDraggingCols && state.endC !== c) {
          state.endC = c;
          highlightSelection();
        }
      });
      th.addEventListener("contextmenu", (ev) => {
        if (!canEdit) return;
        ev.preventDefault();
        const { minC, maxC } = getSelectionBounds();
        if (!(c >= minC && c <= maxC && state.selR === 0 && state.endR === rows.length - 1)) {
          state.selR = 0;
          state.endR = rows.length - 1;
          state.selC = c;
          state.endC = c;
          highlightSelection();
        }
        openContextMenu(th, "col");
      });
      const hdrInner = document.createElement("div");
      hdrInner.className = "wb-col-hdr-inner";
      const lblSpan = document.createElement("span");
      lblSpan.textContent = colLetter(c);
      hdrInner.appendChild(lblSpan);

      if (state.filterEnabled) {
        const fltBtn = document.createElement("button");
        fltBtn.type = "button";
        const activeFlt = Boolean(state.colFilters[c]);
        fltBtn.className = activeFlt ? "wb-col-filter-btn wb-col-filter-btn--active" : "wb-col-filter-btn";
        fltBtn.textContent = "▾";
        fltBtn.setAttribute("aria-label", `${colLetter(c)}열 정렬 및 필터`);
        fltBtn.addEventListener("click", (ev) => {
          ev.stopPropagation();
          for (const oldPop of th.parentElement.querySelectorAll(".wb-col-filter-pop")) {
            oldPop.remove();
          }
          const pop = document.createElement("div");
          pop.className = "wb-col-filter-pop";
          const ascBtn = document.createElement("button");
          ascBtn.type = "button";
          ascBtn.className = "nav-popover-item";
          ascBtn.textContent = "오름차순 정렬 (ㄱ→ㅎ / 작은순)";
          ascBtn.addEventListener("click", () => sortColumn(c, false));

          const descBtn = document.createElement("button");
          descBtn.type = "button";
          descBtn.className = "nav-popover-item";
          descBtn.textContent = "내림차순 정렬 (ㅎ→ㄱ / 큰순)";
          descBtn.addEventListener("click", () => sortColumn(c, true));

          const fltIn = document.createElement("input");
          fltIn.type = "text";
          fltIn.placeholder = "포함 텍스트 필터...";
          fltIn.value = state.colFilters[c] || "";
          fltIn.addEventListener("keydown", (kev) => {
            if (kev.key === "Enter") {
              kev.preventDefault();
              const v = fltIn.value.trim();
              if (v) state.colFilters[c] = v;
              else delete state.colFilters[c];
              renderGrid();
            }
          });

          const applyBtn = document.createElement("button");
          applyBtn.type = "button";
          applyBtn.className = "btn btn--primary btn--compact";
          applyBtn.textContent = "필터 적용";
          applyBtn.addEventListener("click", () => {
            const v = fltIn.value.trim();
            if (v) state.colFilters[c] = v;
            else delete state.colFilters[c];
            renderGrid();
          });

          const clrBtn = document.createElement("button");
          clrBtn.type = "button";
          clrBtn.className = "btn btn--quiet btn--compact";
          clrBtn.textContent = "필터 해제";
          clrBtn.addEventListener("click", () => {
            delete state.colFilters[c];
            renderGrid();
          });

          pop.appendChild(ascBtn);
          pop.appendChild(descBtn);
          pop.appendChild(fltIn);
          pop.appendChild(applyBtn);
          pop.appendChild(clrBtn);
          th.appendChild(pop);
          fltIn.focus();
        });
        hdrInner.appendChild(fltBtn);
      }
      th.appendChild(hdrInner);

      const resizer = document.createElement("div");
      resizer.className = "wb-col-resizer";
      resizer.title = "드래그하여 열 너비 조절 (더블클릭: 자동 맞춤)";
      resizer.addEventListener("mousedown", (ev) => {
        if (!canEdit) return;
        ev.preventDefault();
        ev.stopPropagation();
        const startX = ev.clientX;
        const startW = Number((sh.col_widths && sh.col_widths[String(c)]) || th.getBoundingClientRect().width || 110);
        const colTarget = colgroup.children[c + 1];
        const onMove = (mev) => {
          const nextW = Math.max(50, Math.min(560, Math.round((startW + (mev.clientX - startX)) / 10) * 10));
          sh.col_widths[String(c)] = nextW;
          if (colTarget) colTarget.className = `wb-col-w-${nextW}`;
        };
        const onUp = () => {
          window.removeEventListener("mousemove", onMove);
          window.removeEventListener("mouseup", onUp);
          markDirty();
        };
        window.addEventListener("mousemove", onMove);
        window.addEventListener("mouseup", onUp);
      });
      resizer.addEventListener("dblclick", (ev) => {
        if (!canEdit) return;
        ev.preventDefault();
        ev.stopPropagation();
        let maxLen = 4;
        for (const rArr of rows.slice(0, 200)) {
          const txt = String(rArr[c] || "");
          maxLen = Math.max(maxLen, Math.min(48, txt.length));
        }
        const autoW = Math.max(60, Math.min(420, Math.round((maxLen * 9 + 24) / 10) * 10));
        sh.col_widths[String(c)] = autoW;
        markDirty();
        renderGrid();
      });
      th.appendChild(resizer);
      headTr.appendChild(th);
    }
    thead.appendChild(headTr);
    table.appendChild(thead);

    const activeFilterEntries = Object.entries(state.colFilters);
    const tbody = document.createElement("tbody");
    const renderRowIndices = [];
    for (let r = 0; r < Math.min(freezeRows, rows.length); r += 1) {
      renderRowIndices.push(r);
    }
    if (useVirtual) {
      for (let r = winStart; r <= winEnd; r += 1) {
        renderRowIndices.push(r);
      }
    } else {
      for (let r = freezeRows; r < rows.length; r += 1) {
        renderRowIndices.push(r);
      }
    }

    let insertedTopSpacer = false;
    for (const r of renderRowIndices) {
      if (useVirtual && !insertedTopSpacer && r >= winStart) {
        insertedTopSpacer = true;
        if (winStart > freezeRows) {
          appendBinarySpacerRows(tbody, (winStart - freezeRows) * V_ROW_PX, colCount + 1);
        }
      }
      if (state.filterEnabled && r > 0 && activeFilterEntries.length > 0) {
        let rowMatches = true;
        for (const [fcIdx, needle] of activeFilterEntries) {
          const cellTxt = String(rows[r][Number(fcIdx)] || "").toLowerCase();
          if (!cellTxt.includes(String(needle).toLowerCase())) {
            rowMatches = false;
            break;
          }
        }
        if (!rowMatches) continue;
      }

      const tr = document.createElement("tr");
      const trCls = [];
      if (r < freezeRows) trCls.push("wb-frozen-row");
      const rh = Number((sh.row_heights && sh.row_heights[String(r)]) || 0);
      if (rh >= 28 && rh <= 180) {
        const snapRh = rh <= 64 ? Math.round(rh / 4) * 4 : Math.round(rh / 8) * 8;
        trCls.push(`wb-row-h-${snapRh}`);
      }
      if (trCls.length > 0) tr.className = trCls.join(" ");

      const rowHdr = document.createElement("th");
      rowHdr.className = "wb-row-hdr";
      rowHdr.setAttribute("data-r", String(r));
      rowHdr.textContent = String(r + 1);
      rowHdr.addEventListener("mousedown", (ev) => {
        if (ev.button !== 0 || ev.target.closest(".wb-row-resizer")) return;
        ev.preventDefault();
        state.hasInitialClick = true;
        if (ev.shiftKey) {
          state.selC = 0;
          state.endC = colCount - 1;
          state.endR = r;
        } else {
          state.selR = r;
          state.endR = r;
          state.selC = 0;
          state.endC = colCount - 1;
        }
        state.isDraggingRows = true;
        highlightSelection();
        gridHost.focus({ preventScroll: true });
      });
      rowHdr.addEventListener("mouseenter", () => {
        if (state.isDraggingRows && state.endR !== r) {
          state.endR = r;
          highlightSelection();
        }
      });
      rowHdr.addEventListener("contextmenu", (ev) => {
        if (!canEdit) return;
        ev.preventDefault();
        const { minR, maxR } = getSelectionBounds();
        if (!(r >= minR && r <= maxR && state.selC === 0 && state.endC === colCount - 1)) {
          state.selR = r;
          state.endR = r;
          state.selC = 0;
          state.endC = colCount - 1;
          highlightSelection();
        }
        openContextMenu(rowHdr, "row");
      });
      const rowResizer = document.createElement("div");
      rowResizer.className = "wb-row-resizer";
      rowResizer.title = "드래그하여 행 높이 조절";
      rowResizer.addEventListener("mousedown", (ev) => {
        if (!canEdit) return;
        ev.preventDefault();
        ev.stopPropagation();
        const startY = ev.clientY;
        const startH = Number((sh.row_heights && sh.row_heights[String(r)]) || tr.getBoundingClientRect().height || 32);
        const onMove = (mev) => {
          const rawH = Math.max(28, Math.min(180, startH + (mev.clientY - startY)));
          const snapH = rawH <= 64 ? Math.round(rawH / 4) * 4 : Math.round(rawH / 8) * 8;
          sh.row_heights[String(r)] = snapH;
          tr.className = (r < freezeRows ? "wb-frozen-row " : "") + `wb-row-h-${snapH}`;
        };
        const onUp = () => {
          window.removeEventListener("mousemove", onMove);
          window.removeEventListener("mouseup", onUp);
          markDirty();
        };
        window.addEventListener("mousemove", onMove);
        window.addEventListener("mouseup", onUp);
      });
      rowHdr.appendChild(rowResizer);
      tr.appendChild(rowHdr);

      for (let c = 0; c < colCount; c += 1) {
        const ckey = `${r},${c}`;
        if (coveredToAnchor.has(ckey)) {
          continue;
        }
        const td = document.createElement("td");
        const clsList = ["wb-cell"];
        if (c < freezeCols) clsList.push("wb-frozen-col");
        if (r === 0 && !hasRichStyles) {
          clsList.push("wb-cell--head");
        }
        const stStr = sh.styles && sh.styles[ckey] ? String(sh.styles[ckey]) : "";
        if (stStr) {
          for (const tok of stStr.split(/\s+/)) {
            if (tok) clsList.push("wb-st-" + tok);
          }
        }
        if (sh.formulas && sh.formulas[ckey]) {
          clsList.push("wb-cell--formula");
          if (sh.spill_ranges && sh.spill_ranges[ckey]) {
            clsList.push("wb-cell--spill-anchor");
          }
          td.title = "수식: " + sh.formulas[ckey];
        } else if (sh.spill_cells && sh.spill_cells[ckey]) {
          clsList.push("wb-cell--spilled");
          const anchorKey = sh.spill_cells[ckey];
          const [ar, ac] = anchorKey.split(",").map(Number);
          td.title = `동적 배열 결과 ← ${colLetter(ac)}${ar + 1}`;
        }
        td.className = clsList.join(" ");
        td.setAttribute("data-r", String(r));
        td.setAttribute("data-c", String(c));

        if (anchorMap.has(ckey)) {
          const [rs, cs] = anchorMap.get(ckey);
          if (rs > 1) td.rowSpan = rs;
          if (cs > 1) td.colSpan = cs;
        }

        td.textContent = rows[r][c] || "";
        let wasSingleSameOnDown = false;

        td.addEventListener("mousedown", (ev) => {
          if (ev.button !== 0) return;
          if (state.editingCell === td) return;

          // 1. Formula Point-and-Drag mode (e.g., user typed "=sum(" and clicks/drags cells!)
          if (isFormulaPointMode()) {
            const sess = ensureFormulaSession();
            if (!(state.activeSheetIdx === sess.originSheetIdx && r === sess.originR && c === sess.originC)) {
              ev.preventDefault();
              ev.stopPropagation();
              state.isDraggingFormulaRef = true;
              applyFormulaRangeInsertion(r, c, Boolean(ev.shiftKey && state.refInsertSpan));
              return;
            }
          }

          // 2. Leaving an active non-point cell edit by clicking another cell
          if (state.editingCell && state.editingCell !== td) {
            state.pendingMouseCell = [r, c];
            return;
          }

          // 3. Normal Excel Grid Selection & Drag Range mode
          ev.preventDefault();
          if (ev.shiftKey && state.hasInitialClick) {
            state.endR = r;
            state.endC = c;
            state.isDraggingSelection = true;
            state.didDragRange = true;
            wasSingleSameOnDown = false;
            highlightSelection();
            gridHost.focus({ preventScroll: true });
            return;
          }

          wasSingleSameOnDown =
            state.hasInitialClick &&
            state.selR === r &&
            state.selC === c &&
            state.endR === r &&
            state.endC === c;

          state.hasInitialClick = true;
          state.selR = r;
          state.selC = c;
          state.endR = r;
          state.endC = c;
          state.isDraggingSelection = true;
          state.didDragRange = false;
          highlightSelection();
          gridHost.focus({ preventScroll: true });
        });

        td.addEventListener("mouseenter", () => {
          if (state.isDraggingFill) {
            if (state.fillTargetR !== r || state.fillTargetC !== c) {
              state.fillTargetR = r;
              state.fillTargetC = c;
              highlightSelection();
            }
            return;
          }
          if (state.isDraggingFormulaRef) {
            applyFormulaRangeInsertion(r, c, true);
            return;
          }
          if (state.isDraggingSelection) {
            if (state.endR !== r || state.endC !== c) {
              state.endR = r;
              state.endC = c;
              state.didDragRange = true;
              highlightSelection();
            }
          }
        });

        td.addEventListener("contextmenu", (ev) => {
          if (!canEdit || state.editingCell === td) return;
          ev.preventDefault();
          const { minR, maxR, minC, maxC } = getSelectionBounds();
          if (!(r >= minR && r <= maxR && c >= minC && c <= maxC)) {
            state.hasInitialClick = true;
            state.selR = r;
            state.selC = c;
            state.endR = r;
            state.endC = c;
            highlightSelection();
          }
          openContextMenu(td, "cell");
        });

        td.addEventListener("click", () => {
          state.pendingMouseCell = null;
          if (state.editingCell === td || isFormulaPointMode()) return;
          if (!state.didDragRange && wasSingleSameOnDown && canEdit) {
            startInlineEdit(td, r, c, null);
          }
        });

        td.addEventListener("dblclick", () => {
          if (isFormulaPointMode()) return;
          state.pendingMouseCell = null;
          state.isDraggingSelection = false;
          state.hasInitialClick = true;
          state.selR = r;
          state.selC = c;
          state.endR = r;
          state.endC = c;
          highlightSelection();
          startInlineEdit(td, r, c, null);
        });

        tr.appendChild(td);
      }
      tbody.appendChild(tr);
    }
    if (useVirtual && winEnd < rows.length - 1) {
      appendBinarySpacerRows(tbody, (rows.length - 1 - winEnd) * V_ROW_PX, colCount + 1);
    }
    table.appendChild(tbody);

    clearChildren(gridHost);
    gridHost.appendChild(table);
    if (canEdit) {
      const expBar = document.createElement("div");
      expBar.className = "wb-expand-bar";

      const rGrp = document.createElement("div");
      rGrp.className = "wb-expand-group";
      const rBtn = document.createElement("button");
      rBtn.type = "button";
      rBtn.className = "btn btn--quiet btn--small";
      rBtn.textContent = "하단에 행 추가";
      const rInp = document.createElement("input");
      rInp.type = "number";
      rInp.className = "wb-expand-input";
      rInp.min = "1";
      rInp.max = "1000";
      rInp.value = "50";
      rInp.setAttribute("aria-label", "하단에 추가할 행 개수");
      rBtn.addEventListener("click", () => applyBulkAxisOp("row", "end", Number(rInp.value || 50)));
      rGrp.appendChild(rBtn);
      rGrp.appendChild(rInp);
      rGrp.appendChild(document.createTextNode("행"));

      const cGrp = document.createElement("div");
      cGrp.className = "wb-expand-group";
      const cBtn = document.createElement("button");
      cBtn.type = "button";
      cBtn.className = "btn btn--quiet btn--small";
      cBtn.textContent = "우측에 열 추가";
      const cInp = document.createElement("input");
      cInp.type = "number";
      cInp.className = "wb-expand-input";
      cInp.min = "1";
      cInp.max = "50";
      cInp.value = "10";
      cInp.setAttribute("aria-label", "우측에 추가할 열 개수");
      cBtn.addEventListener("click", () => applyBulkAxisOp("col", "end", Number(cInp.value || 10)));
      cGrp.appendChild(cBtn);
      cGrp.appendChild(cInp);
      cGrp.appendChild(document.createTextNode("열"));

      const dimMeta = document.createElement("span");
      dimMeta.className = "wb-expand-meta";
      dimMeta.textContent = `현재 ${rows.length.toLocaleString("ko-KR")}행 × ${colCount}열 (A~${colLetter(colCount - 1)}) · 우클릭으로 다중 삽입·삭제`;

      expBar.appendChild(rGrp);
      expBar.appendChild(cGrp);
      expBar.appendChild(dimMeta);
      gridHost.appendChild(expBar);
    }
    gridHost.scrollTop = targetScrollTop;
    gridHost.scrollLeft = prevScrollLeft;
    highlightSelection();
  };

  let scrollRafPending = false;
  gridHost.addEventListener("scroll", () => {
    if (!state.virtualActive || state.editingCell || scrollRafPending) return;
    if (Math.abs(gridHost.scrollTop - (state.lastVirtualScrollTop || 0)) < 760) return;
    scrollRafPending = true;
    window.requestAnimationFrame(() => {
      scrollRafPending = false;
      if (state.virtualActive && !state.editingCell) {
        renderGrid(false, false);
      }
    });
  });

  for (const scBtn of root.querySelectorAll("[data-wb-tab-scroll]")) {
    scBtn.addEventListener("click", () => {
      if (!tabsHost) return;
      const dir = scBtn.getAttribute("data-wb-tab-scroll") === "prev" ? -1 : 1;
      tabsHost.scrollBy({ left: dir * 200, behavior: "smooth" });
    });
  }

  if (fxStatusEl) {
    fxStatusEl.addEventListener("click", async () => {
      const copyVal = String(fxStatusEl.textContent || "").trim();
      if (!copyVal || copyVal.startsWith("✓")) return;
      try {
        if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
          await navigator.clipboard.writeText(copyVal);
          fxStatusEl.textContent = "✓ 요약 복사 완료";
          window.setTimeout(() => syncFormulaBar(), 900);
        }
      } catch {
        /* ignore clipboard errors */
      }
    });
  }

  // Touch formula-range drag support on mobile / foldable screens
  gridHost.addEventListener(
    "touchstart",
    (ev) => {
      if (!isFormulaPointMode() || ev.touches.length !== 1) return;
      const touch = ev.touches[0];
      const el = document.elementFromPoint(touch.clientX, touch.clientY);
      const td = el && typeof el.closest === "function" ? el.closest("td.wb-cell") : null;
      if (!td) return;
      const r = Number(td.getAttribute("data-r"));
      const c = Number(td.getAttribute("data-c"));
      const sess = ensureFormulaSession();
      if (state.activeSheetIdx === sess.originSheetIdx && r === sess.originR && c === sess.originC) return;
      ev.preventDefault();
      state.isDraggingFormulaRef = true;
      applyFormulaRangeInsertion(r, c, false);
    },
    { passive: false }
  );

  gridHost.addEventListener(
    "touchmove",
    (ev) => {
      if (!state.isDraggingFormulaRef || ev.touches.length !== 1) return;
      const touch = ev.touches[0];
      const el = document.elementFromPoint(touch.clientX, touch.clientY);
      const td = el && typeof el.closest === "function" ? el.closest("td.wb-cell") : null;
      if (!td) return;
      ev.preventDefault();
      const r = Number(td.getAttribute("data-r"));
      const c = Number(td.getAttribute("data-c"));
      applyFormulaRangeInsertion(r, c, true);
    },
    { passive: false }
  );

  window.addEventListener("touchend", () => {
    state.isDraggingFormulaRef = false;
  });

  window.addEventListener("mouseup", () => {
    if (state.isDraggingFill) {
      applyFillHandle();
    }
    state.isDraggingSelection = false;
    state.isDraggingRows = false;
    state.isDraggingCols = false;
    state.isDraggingFormulaRef = false;
  });

  const getActiveSuggestHost = (inp) => {
    if (state.cellInputEl && inp === state.cellInputEl && state.editingCell) {
      if (!state.cellFnPopEl) {
        const pop = document.createElement("div");
        pop.className = "wb-cell-fn-pop";
        pop.setAttribute("role", "listbox");
        pop.setAttribute("aria-label", "엑셀 함수 자동완성");
        state.cellFnPopEl = pop;
      }
      if (state.cellFnPopEl.parentElement !== state.editingCell) {
        state.editingCell.appendChild(state.cellFnPopEl);
      }
      const tdRect = state.editingCell.getBoundingClientRect();
      const vpRect = gridHost.getBoundingClientRect();
      state.cellFnPopEl.classList.toggle("wb-cell-fn-pop--up", tdRect.bottom > vpRect.bottom - 240);
      state.cellFnPopEl.classList.toggle("wb-cell-fn-pop--right", tdRect.left > vpRect.right - 390);
      if (fnSuggestEl) {
        fnSuggestEl.hidden = true;
        clearChildren(fnSuggestEl);
      }
      return state.cellFnPopEl;
    }
    if (state.cellFnPopEl && state.cellFnPopEl.parentElement) {
      state.cellFnPopEl.remove();
    }
    return fnSuggestEl;
  };

  const hideFnSuggest = () => {
    state.fnSuggestItems = [];
    state.fnSuggestIdx = 0;
    state.fnSuggestNavigated = false;
    if (fnSuggestEl) {
      fnSuggestEl.hidden = true;
      clearChildren(fnSuggestEl);
    }
    if (state.cellFnPopEl) {
      state.cellFnPopEl.hidden = true;
      clearChildren(state.cellFnPopEl);
      if (state.cellFnPopEl.parentElement) {
        state.cellFnPopEl.remove();
      }
    }
  };

  const refreshActiveSuggestRow = () => {
    const activeHost =
      state.cellFnPopEl && !state.cellFnPopEl.hidden
        ? state.cellFnPopEl
        : fnSuggestEl && !fnSuggestEl.hidden
          ? fnSuggestEl
          : null;
    if (!activeHost) return;
    const btns = Array.from(activeHost.querySelectorAll(".wb-fn-item"));
    btns.forEach((btn, idx) => {
      const sel = idx === state.fnSuggestIdx;
      btn.setAttribute("aria-selected", sel ? "true" : "false");
      const hintEl = btn.querySelector(".wb-fn-tab-hint");
      if (hintEl) hintEl.hidden = !sel;
      if (sel && typeof btn.scrollIntoView === "function") {
        btn.scrollIntoView({ block: "nearest" });
      }
    });
  };

  const acceptFnSuggestion = (inp, fnItem) => {
    if (!inp || !fnItem) return;
    const raw = String(inp.value || "");
    const insertTxt = fnItem.name + "(";
    const head = raw.slice(0, state.fnReplaceStart);
    const tail = raw.slice(state.fnReplaceEnd);
    const nextVal = head + insertTxt + tail;
    const nextPos = head.length + insertTxt.length;
    inp.value = nextVal;
    inp.focus({ preventScroll: true });
    inp.setSelectionRange(nextPos, nextPos);
    if (state.cellInputEl && inp !== state.cellInputEl) state.cellInputEl.value = nextVal;
    if (formulaInput && inp !== formulaInput) formulaInput.value = nextVal;
    state.fnSuggestNavigated = false;
    updateFnSuggest(inp);
  };

  const buildCalltipEl = (callInfo) => {
    const tip = document.createElement("div");
    tip.className = "wb-fn-calltip";
    const sig = document.createElement("div");
    sig.className = "wb-fn-calltip__sig";

    const nameStrong = document.createElement("strong");
    nameStrong.textContent = callInfo.name + "(";
    sig.appendChild(nameStrong);

    const argList = Array.isArray(callInfo.item?.args) ? callInfo.item.args : [];
    argList.forEach((argTxt, idx) => {
      if (idx > 0) {
        sig.appendChild(document.createTextNode(", "));
      }
      const span = document.createElement("span");
      const isAct = idx === callInfo.argIndex || (idx === argList.length - 1 && argTxt === "..." && callInfo.argIndex >= idx);
      if (isAct) span.className = "wb-fn-arg--active";
      span.textContent = argTxt;
      sig.appendChild(span);
    });
    sig.appendChild(document.createTextNode(")"));
    tip.appendChild(sig);

    if (callInfo.item?.desc) {
      const descEl = document.createElement("div");
      descEl.className = "status-meta";
      descEl.textContent = callInfo.item.desc;
      tip.appendChild(descEl);
    }
    return tip;
  };

  const updateFnSuggest = (inp) => {
    if (!inp) return;
    const raw = String(inp.value || "");
    const caret = typeof inp.selectionStart === "number" ? inp.selectionStart : raw.length;
    const info = inspectFormulaIntellisense(raw, caret);
    if (!info || (info.suggestions.length === 0 && !info.enclosingCall)) {
      hideFnSuggest();
      return;
    }
    const host = getActiveSuggestHost(inp);
    if (!host) return;
    clearChildren(host);

    if (info.enclosingCall) {
      host.appendChild(buildCalltipEl(info.enclosingCall));
    }

    state.fnSuggestItems = info.suggestions;
    state.fnSuggestIdx = 0;
    state.fnSuggestNavigated = false;
    state.fnReplaceStart = info.replaceStart;
    state.fnReplaceEnd = info.replaceEnd;

    info.suggestions.forEach((fnItem, idx) => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "wb-fn-item";
      btn.setAttribute("aria-selected", idx === 0 ? "true" : "false");

      const left = document.createElement("span");
      const strong = document.createElement("strong");
      strong.textContent = fnItem.syntax;
      left.appendChild(strong);

      const right = document.createElement("span");
      right.className = "row";

      const catBadge = document.createElement("span");
      catBadge.className = "wb-fn-cat-badge";
      catBadge.textContent = fnItem.category;
      right.appendChild(catBadge);

      const tabHint = document.createElement("span");
      tabHint.className = "wb-fn-tab-hint";
      tabHint.textContent = "Tab ↹";
      tabHint.hidden = idx !== 0;
      right.appendChild(tabHint);

      btn.appendChild(left);
      btn.appendChild(right);
      btn.title = `${fnItem.desc} · 예: ${fnItem.example}`;
      btn.addEventListener("mousedown", (ev) => {
        ev.preventDefault();
        acceptFnSuggestion(inp, fnItem);
      });
      host.appendChild(btn);
    });
    host.hidden = false;
  };

  if (formulaInput && canEdit) {
    formulaInput.addEventListener("focus", () => {
      if (!state.formulaSession) {
        state.formulaSession = {
          originSheetIdx: state.activeSheetIdx,
          originR: state.selR,
          originC: state.selC,
        };
      }
    });

    formulaInput.addEventListener("input", () => {
      if (state.cellInputEl) {
        state.cellInputEl.value = formulaInput.value;
      }
      updateFnSuggest(formulaInput);
    });

    formulaInput.addEventListener("click", () => updateFnSuggest(formulaInput));
    formulaInput.addEventListener("keyup", (ev) => {
      if (ev.key === "ArrowLeft" || ev.key === "ArrowRight" || ev.key === "Home" || ev.key === "End") {
        updateFnSuggest(formulaInput);
      }
    });

    formulaInput.addEventListener("blur", () => {
      window.setTimeout(hideFnSuggest, 120);
    });

    const commitFromFormulaBar = () => {
      const sess = state.formulaSession || {
        originSheetIdx: state.activeSheetIdx,
        originR: state.selR,
        originC: state.selC,
      };
      state.formulaSession = null;
      state.refInsertSpan = null;
      state.isDraggingFormulaRef = false;
      clearFormulaRefHighlights();

      const changed = applyCellCommitOnSheet(sess.originSheetIdx, sess.originR, sess.originC, formulaInput.value);
      if (state.activeSheetIdx !== sess.originSheetIdx) {
        state.activeSheetIdx = sess.originSheetIdx;
      }
      state.selR = sess.originR;
      state.selC = sess.originC;
      state.endR = sess.originR;
      state.endC = sess.originC;
      if (changed) {
        renderTabs();
        renderGrid();
      } else {
        renderTabs();
        renderGrid();
      }
    };

    formulaInput.addEventListener("keydown", (ev) => {
      if (handleFormulaInputKeydown(ev, formulaInput)) return;
      if (isImeComposing(ev)) return;
      if (ev.key === "Enter") {
        ev.preventDefault();
        const sess = state.formulaSession || {
          originSheetIdx: state.activeSheetIdx,
          originR: state.selR,
          originC: state.selC,
        };
        commitFromFormulaBar();
        const sh = state.sheets[sess.originSheetIdx];
        if (sess.originR + 1 < sh.rows.length) {
          state.selR = sess.originR + 1;
          state.endR = sess.originR + 1;
          highlightSelection();
        }
        gridHost.focus({ preventScroll: true });
      } else if (ev.key === "Escape") {
        ev.preventDefault();
        const sess = state.formulaSession;
        state.formulaSession = null;
        state.refInsertSpan = null;
        clearFormulaRefHighlights();
        if (sess && state.activeSheetIdx !== sess.originSheetIdx) {
          state.activeSheetIdx = sess.originSheetIdx;
          renderTabs();
          renderGrid();
        }
        syncFormulaBar();
        gridHost.focus({ preventScroll: true });
      }
    });
  }

  // Find & Replace controller
  const refreshFindMatches = (jumpToFirst = false) => {
    const needle = (findInput ? findInput.value : "").trim().toLowerCase();
    state.findMatches = [];
    state.findMatchIdx = -1;
    if (!needle) {
      if (findCountEl) findCountEl.textContent = "0 / 0";
      return;
    }
    const allSheets = Boolean(findAllSheetsChk && findAllSheetsChk instanceof HTMLInputElement && findAllSheetsChk.checked);
    const startIdx = allSheets ? 0 : state.activeSheetIdx;
    const endIdx = allSheets ? state.sheets.length - 1 : state.activeSheetIdx;
    for (let sIdx = startIdx; sIdx <= endIdx; sIdx += 1) {
      const sObj = state.sheets[sIdx];
      const sRows = sObj.rows || [];
      for (let r = 0; r < sRows.length; r += 1) {
        for (let c = 0; c < (sRows[r] ? sRows[r].length : 0); c += 1) {
          const disp = String(sRows[r][c] || "").toLowerCase();
          const fTxt = String((sObj.formulas && sObj.formulas[`${r},${c}`]) || "").toLowerCase();
          if (disp.includes(needle) || fTxt.includes(needle)) {
            state.findMatches.push({ sheetIdx: sIdx, r, c });
          }
        }
      }
    }
    if (state.findMatches.length > 0) {
      state.findMatchIdx = 0;
      if (jumpToFirst) {
        const hit = state.findMatches[0];
        if (hit.sheetIdx !== state.activeSheetIdx) {
          state.activeSheetIdx = hit.sheetIdx;
          renderTabs();
          renderGrid();
        }
        state.selR = hit.r;
        state.selC = hit.c;
        state.endR = hit.r;
        state.endC = hit.c;
        highlightSelection();
      }
    }
    if (findCountEl) {
      findCountEl.textContent = state.findMatches.length > 0 ? `${state.findMatchIdx + 1} / ${state.findMatches.length}` : "0 / 0";
    }
  };

  const openFindBar = (focusReplace = false) => {
    if (!findBar) return;
    findBar.hidden = false;
    const toggleFindBtn = root.querySelector('[data-wb-action="toggle-find"]');
    if (toggleFindBtn) toggleFindBtn.setAttribute("aria-pressed", "true");
    if (focusReplace && replaceInput) {
      replaceInput.focus();
      replaceInput.select();
    } else if (findInput) {
      findInput.focus();
      findInput.select();
    }
  };

  if (findBar) {
    if (findInput) {
      findInput.addEventListener("input", () => refreshFindMatches(true));
      findInput.addEventListener("keydown", (ev) => {
        if (ev.key === "Enter") {
          ev.preventDefault();
          const nextBtn = findBar.querySelector('[data-wb-find-act="next"]');
          if (nextBtn instanceof HTMLElement) nextBtn.click();
        } else if (ev.key === "Escape") {
          findBar.hidden = true;
          gridHost.focus({ preventScroll: true });
        }
      });
    }
    if (findAllSheetsChk) {
      findAllSheetsChk.addEventListener("change", () => refreshFindMatches(true));
    }
    for (const fBtn of findBar.querySelectorAll("[data-wb-find-act]")) {
      fBtn.addEventListener("click", () => {
        const fAct = fBtn.getAttribute("data-wb-find-act") || "";
        if (fAct === "close") {
          findBar.hidden = true;
          const tBtn = root.querySelector('[data-wb-action="toggle-find"]');
          if (tBtn) tBtn.setAttribute("aria-pressed", "false");
          gridHost.focus({ preventScroll: true });
          return;
        }
        if (fAct === "next" || fAct === "prev") {
          if (state.findMatches.length === 0) refreshFindMatches(false);
          if (state.findMatches.length === 0) return;
          const step = fAct === "next" ? 1 : -1;
          state.findMatchIdx = (state.findMatchIdx + step + state.findMatches.length) % state.findMatches.length;
          const hit = state.findMatches[state.findMatchIdx];
          if (hit.sheetIdx !== state.activeSheetIdx) {
            state.activeSheetIdx = hit.sheetIdx;
            renderTabs();
            renderGrid(true, false);
          }
          state.selR = hit.r;
          state.selC = hit.c;
          state.endR = hit.r;
          state.endC = hit.c;
          if (state.virtualActive) {
            renderGrid(false, true);
          } else {
            highlightSelection();
          }
          if (findCountEl) findCountEl.textContent = `${state.findMatchIdx + 1} / ${state.findMatches.length}`;
          return;
        }
        if ((fAct === "replace" || fAct === "replace-all") && canEdit) {
          const findTxt = findInput ? findInput.value : "";
          const repTxt = replaceInput ? replaceInput.value : "";
          if (!findTxt) return;
          if (state.findMatches.length === 0) refreshFindMatches(false);
          if (state.findMatches.length === 0) return;
          pushUndoSnapshot();
          const targets = fAct === "replace-all" ? state.findMatches : [state.findMatches[Math.max(0, state.findMatchIdx)]];
          for (const tgt of targets) {
            const sObj = state.sheets[tgt.sheetIdx];
            const curVal = getEditableCellString(sObj, tgt.r, tgt.c);
            const nextVal = curVal.split(findTxt).join(repTxt);
            applyCellCommitOnSheet(tgt.sheetIdx, tgt.r, tgt.c, nextVal, true);
          }
          renderTabs();
          renderGrid();
          refreshFindMatches(true);
        }
      });
    }
  }

  for (const actBtn of root.querySelectorAll("[data-wb-action]")) {
    actBtn.addEventListener("click", () => {
      const action = actBtn.getAttribute("data-wb-action") || "";
      const parentMenu = actBtn.closest('details[data-popover-menu="true"]');
      if (parentMenu instanceof HTMLDetailsElement) parentMenu.open = false;

      if (action === "toggle-find") {
        if (findBar && findBar.hidden) openFindBar(false);
        else if (findBar) {
          findBar.hidden = true;
          actBtn.setAttribute("aria-pressed", "false");
        }
        return;
      }
      if (action === "toggle-filter-row") {
        state.filterEnabled = !state.filterEnabled;
        if (!state.filterEnabled) state.colFilters = {};
        actBtn.setAttribute("aria-pressed", state.filterEnabled ? "true" : "false");
        renderGrid();
        return;
      }
      if (!canEdit) return;
      if (action === "open-fx-helper") {
        const fxDlg = root.querySelector('[data-wb-fx-dialog="true"]');
        const fxSearch = root.querySelector('[data-wb-fx-search="true"]');
        const fxCats = root.querySelector('[data-wb-fx-cats="true"]');
        const fxList = root.querySelector('[data-wb-fx-list="true"]');
        if (!(fxDlg instanceof HTMLDialogElement) || !fxCats || !fxList) return;

        let activeCat = "전체";
        const categories = ["전체", ...new Set(EXCEL_FUNCTION_CATALOG.map((f) => f.category))];

        const insertFxFromHelper = (fnItem) => {
          fxDlg.close();
          const td = gridHost.querySelector(`td.wb-cell[data-r="${state.selR}"][data-c="${state.selC}"]`);
          const curVal = getEditableCellString(currentSheet(), state.selR, state.selC);
          const nextFormula =
            curVal.trimStart().startsWith("=") && FORMULA_POINT_TRIGGER_CHARS.includes(curVal.trimEnd().slice(-1))
              ? curVal + fnItem.name + "("
              : "=" + fnItem.name + "(";
          if (td) {
            startInlineEdit(td, state.selR, state.selC, nextFormula);
            if (state.cellInputEl) {
              state.cellInputEl.setSelectionRange(nextFormula.length, nextFormula.length);
              updateFnSuggest(state.cellInputEl);
            }
          } else if (formulaInput) {
            formulaInput.value = nextFormula;
            formulaInput.focus({ preventScroll: true });
            formulaInput.setSelectionRange(nextFormula.length, nextFormula.length);
            updateFnSuggest(formulaInput);
          }
        };

        const renderFxList = () => {
          const q = (fxSearch instanceof HTMLInputElement ? fxSearch.value : "").trim().toLowerCase();
          clearChildren(fxList);
          const items = EXCEL_FUNCTION_CATALOG.filter((f) => {
            if (activeCat !== "전체" && f.category !== activeCat) return false;
            if (!q) return true;
            return (
              f.name.toLowerCase().includes(q) ||
              f.desc.toLowerCase().includes(q) ||
              f.category.toLowerCase().includes(q)
            );
          }).sort((a, b) => a.rank - b.rank);

          if (items.length === 0) {
            const empty = document.createElement("div");
            empty.className = "status-meta";
            empty.textContent = "일치하는 함수가 없습니다.";
            fxList.appendChild(empty);
            return;
          }
          for (const fnItem of items) {
            const btn = document.createElement("button");
            btn.type = "button";
            btn.className = "wb-fn-item";
            const left = document.createElement("span");
            const strong = document.createElement("strong");
            strong.textContent = fnItem.syntax;
            const desc = document.createElement("div");
            desc.className = "status-meta";
            desc.textContent = `${fnItem.desc} · 예: ${fnItem.example}`;
            left.appendChild(strong);
            left.appendChild(desc);

            const catBadge = document.createElement("span");
            catBadge.className = "wb-fn-cat-badge";
            catBadge.textContent = fnItem.category;
            btn.appendChild(left);
            btn.appendChild(catBadge);
            btn.addEventListener("click", () => insertFxFromHelper(fnItem));
            fxList.appendChild(btn);
          }
        };

        const renderCats = () => {
          clearChildren(fxCats);
          for (const cat of categories) {
            const cBtn = document.createElement("button");
            cBtn.type = "button";
            cBtn.className = "btn tab-btn btn--compact";
            cBtn.setAttribute("aria-pressed", cat === activeCat ? "true" : "false");
            cBtn.textContent = cat;
            cBtn.addEventListener("click", () => {
              activeCat = cat;
              renderCats();
              renderFxList();
            });
            fxCats.appendChild(cBtn);
          }
        };

        if (fxSearch instanceof HTMLInputElement) {
          fxSearch.value = "";
          fxSearch.oninput = (iev) => {
            if (isImeComposing(iev)) return;
            renderFxList();
          };
        }
        renderCats();
        renderFxList();
        openNativeDialog(fxDlg, actBtn);
        if (fxSearch instanceof HTMLInputElement) fxSearch.focus();
        return;
      }
      if (action === "undo") {
        performUndo();
        return;
      }
      if (action === "redo") {
        performRedo();
        return;
      }

      const sh = currentSheet();
      const { rows, colCount } = normalizeSheetMatrix(sh);
      const { minR, maxR, minC, maxC } = getSelectionBounds();
      const fillGroup = ["bg-dark", "bg-blue", "bg-green", "bg-yellow", "bg-accent", "bg-subtle", "bg-gold"];
      const fgGroup = ["fg-accent", "fg-blue", "fg-green", "fg-danger", "fg-muted", "fg-white"];
      const borderGroup = ["box", "bt", "bb", "bd-outer", "bd-double"];
      const alignGroup = ["al", "ac", "ar"];

      const applyToRange = (fn) => {
        pushUndoSnapshot();
        for (let r = minR; r <= maxR; r += 1) {
          for (let c = minC; c <= maxC; c += 1) {
            fn(r, c, `${r},${c}`);
          }
        }
        markDirty();
        renderGrid();
      };

      if (action === "toggle-bold") {
        applyToRange((_r, _c, ckey) => toggleStyleToken(sh, ckey, "b"));
      } else if (action === "toggle-italic") {
        applyToRange((_r, _c, ckey) => toggleStyleToken(sh, ckey, "i"));
      } else if (action === "align-left") {
        applyToRange((_r, _c, ckey) => toggleStyleToken(sh, ckey, "al", alignGroup));
      } else if (action === "align-center") {
        applyToRange((_r, _c, ckey) => toggleStyleToken(sh, ckey, "ac", alignGroup));
      } else if (action === "align-right") {
        applyToRange((_r, _c, ckey) => toggleStyleToken(sh, ckey, "ar", alignGroup));
      } else if (action.startsWith("fg-")) {
        const tok = action === "fg-default" ? "" : action;
        applyToRange((_r, _c, ckey) => toggleStyleToken(sh, ckey, tok, fgGroup));
      } else if (action.startsWith("fill-")) {
        if (action === "fill-clear") {
          applyToRange((_r, _c, ckey) => {
            delete sh.styles[ckey];
            delete sh.num_fmts[ckey];
          });
        } else {
          const tok = action === "fill-none" ? "" : "bg-" + action.slice(5);
          applyToRange((_r, _c, ckey) => toggleStyleToken(sh, ckey, tok, fillGroup));
        }
      } else if (action.startsWith("bd-")) {
        const tokMap = { "bd-box": "box", "bd-outer": "bd-outer", "bd-double": "bd-double", "bd-bottom": "bb", "bd-clear": "" };
        const tok = tokMap[action] ?? "";
        applyToRange((_r, _c, ckey) => toggleStyleToken(sh, ckey, tok, borderGroup));
      } else if (action === "toggle-merge") {
        pushUndoSnapshot();
        const merges = Array.isArray(sh.merges) ? sh.merges : (sh.merges = []);
        const existIdx = merges.findIndex((m) => Array.isArray(m) && m[0] === minR && m[1] === minC);
        if (existIdx >= 0) {
          merges.splice(existIdx, 1);
        } else if (maxR > minR || maxC > minC) {
          const cleaned = merges.filter((m) => {
            if (!Array.isArray(m) || m.length < 4) return false;
            const mr2 = m[0] + m[2] - 1;
            const mc2 = m[1] + m[3] - 1;
            return mr2 < minR || m[0] > maxR || mc2 < minC || m[1] > maxC;
          });
          cleaned.push([minR, minC, maxR - minR + 1, maxC - minC + 1]);
          sh.merges = cleaned;
        }
        markDirty();
        renderGrid();
      } else if (action === "fmt-comma" || action === "fmt-percent" || action === "fmt-krw" || action === "fmt-dec2") {
        const fmtTok = action === "fmt-comma" ? "int" : action === "fmt-percent" ? "pct1" : action === "fmt-krw" ? "krw" : "dec2";
        applyToRange((r, c, ckey) => {
          sh.num_fmts[ckey] = fmtTok;
          if (typeof sh.raw_nums[ckey] === "number") {
            sh.rows[r][c] = formatExcelNumberJs(sh.raw_nums[ckey], fmtTok);
          }
        });
      } else if (action === "freeze-none") {
        pushUndoSnapshot();
        sh.freeze_rows = 0;
        sh.freeze_cols = 0;
        markDirty();
        renderGrid();
      } else if (action === "freeze-r1") {
        pushUndoSnapshot();
        sh.freeze_rows = 1;
        markDirty();
        renderGrid();
      } else if (action === "freeze-rcur") {
        pushUndoSnapshot();
        sh.freeze_rows = Math.min(10, state.selR + 1);
        markDirty();
        renderGrid();
      } else if (action === "freeze-c1") {
        pushUndoSnapshot();
        sh.freeze_cols = 1;
        markDirty();
        renderGrid();
      } else if (action === "freeze-r1c1") {
        pushUndoSnapshot();
        sh.freeze_rows = 1;
        sh.freeze_cols = 1;
        markDirty();
        renderGrid();
      } else if (action === "add-row") {
        applyBulkAxisOp("row", "end", 1);
      } else if (action === "add-rows-10") {
        applyBulkAxisOp("row", "end", 10);
      } else if (action === "add-rows-50") {
        applyBulkAxisOp("row", "end", 50);
      } else if (action === "insert-row-above") {
        applyBulkAxisOp("row", "before", maxR - minR + 1);
      } else if (action === "insert-row-below") {
        applyBulkAxisOp("row", "after", maxR - minR + 1);
      } else if (action === "insert-rows-bulk") {
        openBulkInsertDialog("row");
      } else if (action === "delete-row") {
        applyBulkAxisOp("row", "delete", maxR - minR + 1);
      } else if (action === "add-col") {
        applyBulkAxisOp("col", "end", 1);
      } else if (action === "add-cols-5") {
        applyBulkAxisOp("col", "end", 5);
      } else if (action === "add-cols-10") {
        applyBulkAxisOp("col", "end", 10);
      } else if (action === "insert-col-left") {
        applyBulkAxisOp("col", "before", maxC - minC + 1);
      } else if (action === "insert-col-right") {
        applyBulkAxisOp("col", "after", maxC - minC + 1);
      } else if (action === "insert-cols-bulk") {
        openBulkInsertDialog("col");
      } else if (action === "delete-col") {
        applyBulkAxisOp("col", "delete", maxC - minC + 1);
      } else if (action === "add-sheet" || action === "rename-sheet") {
        const sheetDlg = root.querySelector('[data-wb-sheet-dialog="true"]');
        const sheetDlgForm = root.querySelector('[data-wb-sheet-dlg-form="true"]');
        const sheetDlgTitle = root.querySelector('[data-wb-sheet-dlg-title="true"]');
        const sheetDlgInput = root.querySelector('[data-wb-sheet-dlg-input="true"]');
        if (!(sheetDlg instanceof HTMLDialogElement) || !(sheetDlgForm instanceof HTMLFormElement) || !(sheetDlgInput instanceof HTMLInputElement)) {
          return;
        }
        const isAdd = action === "add-sheet";
        const nextNo = state.sheets.length + 1;
        const curName = sh.name || "Sheet" + String(state.activeSheetIdx + 1);
        if (sheetDlgTitle) {
          sheetDlgTitle.textContent = isAdd ? "새 시트 추가" : "시트 이름 변경";
        }
        sheetDlgInput.value = isAdd ? "Sheet" + String(nextNo) : curName;
        sheetDlgForm.onsubmit = (sev) => {
          sev.preventDefault();
          const cleanName = sheetDlgInput.value.trim().slice(0, 31);
          if (!cleanName) return;
          sheetDlg.close();
          pushUndoSnapshot();
          if (isAdd) {
            const blankRows = [];
            for (let r = 0; r < MIN_EXCEL_ROWS; r += 1) blankRows.push(new Array(MIN_EXCEL_COLS).fill(""));
            state.sheets.push({ name: cleanName, rows: blankRows });
            state.activeSheetIdx = state.sheets.length - 1;
            state.selR = 0;
            state.selC = 0;
            state.endR = 0;
            state.endC = 0;
            markDirty();
            renderTabs();
            renderGrid(true);
          } else {
            sh.name = cleanName;
            markDirty();
            renderTabs();
          }
        };
        sheetDlgInput.onkeydown = (kev) => {
          if (kev.key === "Enter" && isImeComposing(kev)) {
            kev.preventDefault();
          }
        };
        openNativeDialog(sheetDlg, actBtn);
        sheetDlgInput.select();
      } else if (action === "duplicate-sheet") {
        pushUndoSnapshot();
        const copyObj = JSON.parse(JSON.stringify(sh));
        copyObj.name = String((sh.name || "Sheet") + " 사본").slice(0, 31);
        state.sheets.splice(state.activeSheetIdx + 1, 0, copyObj);
        state.activeSheetIdx += 1;
        markDirty();
        renderTabs();
        renderGrid();
      } else if (action === "move-sheet-left" && state.activeSheetIdx > 0) {
        pushUndoSnapshot();
        const tmp = state.sheets[state.activeSheetIdx - 1];
        state.sheets[state.activeSheetIdx - 1] = sh;
        state.sheets[state.activeSheetIdx] = tmp;
        state.activeSheetIdx -= 1;
        markDirty();
        renderTabs();
      } else if (action === "move-sheet-right" && state.activeSheetIdx < state.sheets.length - 1) {
        pushUndoSnapshot();
        const tmp = state.sheets[state.activeSheetIdx + 1];
        state.sheets[state.activeSheetIdx + 1] = sh;
        state.sheets[state.activeSheetIdx] = tmp;
        state.activeSheetIdx += 1;
        markDirty();
        renderTabs();
      } else if (action === "autofit-cols") {
        autoFitSheetColumns(sh, true);
        markDirty();
        renderGrid();
      } else if (action === "delete-sheet" && state.sheets.length > 1) {
        pushUndoSnapshot();
        state.sheets.splice(state.activeSheetIdx, 1);
        state.activeSheetIdx = Math.max(0, state.activeSheetIdx - 1);
        markDirty();
        renderTabs();
        renderGrid();
      }
    });
  }

  gridHost.tabIndex = 0;
  gridHost.addEventListener("keydown", (ev) => {
    if (state.editingCell) return;

    if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === "s") {
      ev.preventDefault();
      if (canEdit) performAsyncSave();
      return;
    }
    if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === "f") {
      ev.preventDefault();
      openFindBar(false);
      return;
    }
    if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === "h") {
      ev.preventDefault();
      openFindBar(true);
      return;
    }
    if (canEdit && (ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === "z" && !ev.shiftKey) {
      ev.preventDefault();
      performUndo();
      return;
    }
    if (canEdit && (ev.ctrlKey || ev.metaKey) && (ev.key.toLowerCase() === "y" || (ev.key.toLowerCase() === "z" && ev.shiftKey))) {
      ev.preventDefault();
      performRedo();
      return;
    }

    // Ctrl+C / Ctrl+X / Ctrl+A / Ctrl+B / Ctrl+I
    if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === "c") {
      ev.preventDefault();
      copySelectionToClipboard();
      return;
    }
    if (canEdit && (ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === "x") {
      ev.preventDefault();
      copySelectionToClipboard();
      clearSelectionCells();
      return;
    }
    if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === "a") {
      ev.preventDefault();
      const shAll = currentSheet();
      state.selR = 0;
      state.selC = 0;
      state.endR = Math.max(0, shAll.rows.length - 1);
      state.endC = Math.max(0, (shAll.rows[0] ? shAll.rows[0].length : 1) - 1);
      highlightSelection();
      return;
    }
    if (canEdit && (ev.ctrlKey || ev.metaKey) && (ev.key.toLowerCase() === "b" || ev.key.toLowerCase() === "i")) {
      ev.preventDefault();
      const tok = ev.key.toLowerCase() === "b" ? "b" : "i";
      const shFmt = currentSheet();
      const { minR, maxR, minC, maxC } = getSelectionBounds();
      pushUndoSnapshot();
      for (let r = minR; r <= maxR; r += 1) {
        for (let c = minC; c <= maxC; c += 1) {
          toggleStyleToken(shFmt, `${r},${c}`, tok);
        }
      }
      markDirty();
      renderGrid();
      return;
    }
    if (ev.key === "Escape" && state.ctxMenuEl) {
      ev.preventDefault();
      closeContextMenu();
      return;
    }

    if (canEdit && (ev.keyCode === 229 || ev.key === "Process")) {
      const td = gridHost.querySelector(`td.wb-cell[data-r="${state.selR}"][data-c="${state.selC}"]`);
      startInlineEdit(td, state.selR, state.selC, "");
      return;
    }
    if (isImeComposing(ev)) return;
    const sh = currentSheet();
    const rowLen = sh.rows.length;
    const colLen = sh.rows[0] ? sh.rows[0].length : 1;
    const { anchorMap } = buildMergeMaps(sh);
    const span = anchorMap.get(`${state.selR},${state.selC}`) || [1, 1];
    const hasVal = (rr, cc) => Boolean(sh.rows[rr] && sh.rows[rr][cc] !== undefined && String(sh.rows[rr][cc]).trim() !== "");

    const jumpAxis = (rStart, cStart, dr, dc) => {
      let nr = rStart;
      let nc = cStart;
      const curFilled = hasVal(nr, nc);
      const nextR = nr + dr;
      const nextC = nc + dc;
      if (nextR < 0 || nextR >= rowLen || nextC < 0 || nextC >= colLen) return [nr, nc];
      if (curFilled && hasVal(nextR, nextC)) {
        while (nr + dr >= 0 && nr + dr < rowLen && nc + dc >= 0 && nc + dc < colLen && hasVal(nr + dr, nc + dc)) {
          nr += dr;
          nc += dc;
        }
      } else {
        nr += dr;
        nc += dc;
        while (nr + dr >= 0 && nr + dr < rowLen && nc + dc >= 0 && nc + dc < colLen && !hasVal(nr, nc)) {
          nr += dr;
          nc += dc;
        }
      }
      return [nr, nc];
    };

    if (ev.key === "Tab") {
      ev.preventDefault();
      if (ev.shiftKey) {
        state.selC = Math.max(0, state.selC - 1);
      } else {
        if (canEdit && state.selC + span[1] >= colLen && colLen < MAX_EXCEL_COLS) {
          shiftSheetAxis(sh, "col", colLen, 5);
          state.selC = colLen;
          state.endR = state.selR;
          state.endC = state.selC;
          renderGrid(false, true);
          return;
        }
        state.selC = Math.min(colLen - 1, state.selC + span[1]);
      }
      state.endR = state.selR;
      state.endC = state.selC;
      highlightSelection();
    } else if (ev.key === "Home") {
      ev.preventDefault();
      if (ev.ctrlKey || ev.metaKey) {
        state.selR = 0;
        state.selC = 0;
      } else {
        state.selC = 0;
      }
      if (!ev.shiftKey) {
        state.endR = state.selR;
        state.endC = state.selC;
      }
      renderGrid(false, true);
    } else if (ev.key === "End" && (ev.ctrlKey || ev.metaKey)) {
      ev.preventDefault();
      const comp = compactSheetForSave(sh);
      const lastR = Math.max(0, comp.rows.length - 1);
      const lastC = Math.max(0, (comp.rows[0] ? comp.rows[0].length : 1) - 1);
      if (ev.shiftKey) {
        state.endR = lastR;
        state.endC = lastC;
      } else {
        state.selR = lastR;
        state.selC = lastC;
        state.endR = lastR;
        state.endC = lastC;
      }
      renderGrid(false, true);
    } else if (ev.key === "ArrowDown") {
      ev.preventDefault();
      if (ev.ctrlKey || ev.metaKey) {
        const [jr] = jumpAxis(ev.shiftKey ? state.endR : state.selR, ev.shiftKey ? state.endC : state.selC, 1, 0);
        if (ev.shiftKey) state.endR = jr;
        else { state.selR = jr; state.endR = jr; state.endC = state.selC; }
      } else if (ev.shiftKey) {
        state.endR = Math.min(rowLen - 1, state.endR + 1);
      } else {
        if (canEdit && state.selR + span[0] >= rowLen && rowLen < MAX_EXCEL_ROWS) {
          shiftSheetAxis(sh, "row", rowLen, 20);
          state.selR = rowLen;
          state.endR = state.selR;
          state.endC = state.selC;
          renderGrid(false, true);
          return;
        }
        state.selR = Math.min(rowLen - 1, state.selR + span[0]);
        state.endR = state.selR;
        state.endC = state.selC;
      }
      if (state.virtualActive && !gridHost.querySelector(`td.wb-cell[data-r="${state.selR}"][data-c="${state.selC}"]`)) {
        renderGrid(false, true);
      } else {
        highlightSelection();
      }
    } else if (ev.key === "ArrowUp") {
      ev.preventDefault();
      if (ev.ctrlKey || ev.metaKey) {
        const [jr] = jumpAxis(ev.shiftKey ? state.endR : state.selR, ev.shiftKey ? state.endC : state.selC, -1, 0);
        if (ev.shiftKey) state.endR = jr;
        else { state.selR = jr; state.endR = jr; state.endC = state.selC; }
      } else if (ev.shiftKey) {
        state.endR = Math.max(0, state.endR - 1);
      } else {
        state.selR = Math.max(0, state.selR - 1);
        state.endR = state.selR;
        state.endC = state.selC;
      }
      if (state.virtualActive && !gridHost.querySelector(`td.wb-cell[data-r="${state.selR}"][data-c="${state.selC}"]`)) {
        renderGrid(false, true);
      } else {
        highlightSelection();
      }
    } else if (ev.key === "ArrowRight") {
      ev.preventDefault();
      if (ev.ctrlKey || ev.metaKey) {
        const [, jc] = jumpAxis(ev.shiftKey ? state.endR : state.selR, ev.shiftKey ? state.endC : state.selC, 0, 1);
        if (ev.shiftKey) state.endC = jc;
        else { state.selC = jc; state.endR = state.selR; state.endC = jc; }
      } else if (ev.shiftKey) {
        state.endC = Math.min(colLen - 1, state.endC + 1);
      } else {
        if (canEdit && state.selC + span[1] >= colLen && colLen < MAX_EXCEL_COLS) {
          shiftSheetAxis(sh, "col", colLen, 5);
          state.selC = colLen;
          state.endR = state.selR;
          state.endC = state.selC;
          renderGrid(false, true);
          return;
        }
        state.selC = Math.min(colLen - 1, state.selC + span[1]);
        state.endR = state.selR;
        state.endC = state.selC;
      }
      highlightSelection();
    } else if (ev.key === "ArrowLeft") {
      ev.preventDefault();
      if (ev.ctrlKey || ev.metaKey) {
        const [, jc] = jumpAxis(ev.shiftKey ? state.endR : state.selR, ev.shiftKey ? state.endC : state.selC, 0, -1);
        if (ev.shiftKey) state.endC = jc;
        else { state.selC = jc; state.endR = state.selR; state.endC = jc; }
      } else if (ev.shiftKey) {
        state.endC = Math.max(0, state.endC - 1);
      } else {
        state.selC = Math.max(0, state.selC - 1);
        state.endR = state.selR;
        state.endC = state.selC;
      }
      highlightSelection();
    } else if ((ev.key === "Enter" || ev.key === "F2") && canEdit) {
      ev.preventDefault();
      const td = gridHost.querySelector(`td.wb-cell[data-r="${state.selR}"][data-c="${state.selC}"]`);
      startInlineEdit(td, state.selR, state.selC, null);
    } else if ((ev.key === "Delete" || ev.key === "Backspace") && canEdit) {
      ev.preventDefault();
      clearSelectionCells();
    } else if (canEdit && ev.key.length === 1 && !ev.ctrlKey && !ev.metaKey && !ev.altKey) {
      const td = gridHost.querySelector(`td.wb-cell[data-r="${state.selR}"][data-c="${state.selC}"]`);
      startInlineEdit(td, state.selR, state.selC, "");
    }
  });

  gridHost.addEventListener("paste", (ev) => {
    if (!canEdit || state.editingCell) return;
    const clip = ev.clipboardData ? ev.clipboardData.getData("text/plain") : "";
    if (!clip) return;
    ev.preventDefault();
    pasteTextAtSelection(clip, false);
  });

  if (saveForm && hiddenJson) {
    serializeState();
    saveForm.addEventListener("submit", (ev) => {
      ev.preventDefault();
      performAsyncSave();
    });
  }
  document.addEventListener("keydown", (ev) => {
    if (canEdit && (ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === "s") {
      ev.preventDefault();
      performAsyncSave();
    }
  });

  const connectCollabSocket = () => {
    if (!nodeId || typeof WebSocket === "undefined") return;
    const wsScheme = window.location.protocol.startsWith("https") ? "wss:" : "ws:";
    const wsUrl = wsScheme + "//" + window.location.host + "/ws/drive/" + encodeURIComponent(nodeId);
    let hbTimer = null;
    try {
      const ws = new WebSocket(wsUrl);
      state.ws = ws;
      ws.addEventListener("open", () => {
        hbTimer = window.setInterval(() => {
          if (!document.hidden) {
            sendWsMessage({ type: "ping" });
          }
        }, 25000);
      });
      ws.addEventListener("message", (ev) => {
        let msg = null;
        try {
          msg = JSON.parse(String(ev.data || "{}"));
        } catch {
          return;
        }
        if (!msg || typeof msg !== "object") return;
        if (msg.type === "welcome") {
          state.myClientId = String(msg.client_id || "");
          state.collabPeers.clear();
          for (const p of msg.peers || []) {
            if (p && p.client_id) state.collabPeers.set(p.client_id, p);
          }
          renderPeerPresence();
          renderPeerCursors();
        } else if (msg.type === "presence_sync") {
          state.collabPeers.clear();
          for (const p of msg.peers || []) {
            if (p && p.client_id) state.collabPeers.set(p.client_id, p);
          }
          renderPeerPresence();
          renderPeerCursors();
        } else if (msg.type === "cursor_move" && msg.client_id) {
          const existing = state.collabPeers.get(msg.client_id) || { client_id: msg.client_id };
          state.collabPeers.set(msg.client_id, { ...existing, ...msg });
          renderPeerPresence();
          renderPeerCursors();
        } else if (msg.type === "cell_patch") {
          const shIdx = Number(msg.sheet_idx || 0);
          const rr = Number(msg.r || 0);
          const cc = Number(msg.c || 0);
          if (applyCellCommitOnSheet(shIdx, rr, cc, String(msg.raw_input || ""), false)) {
            renderTabs();
            renderGrid();
          }
        } else if (msg.type === "version_saved" && baseVersionInput instanceof HTMLInputElement) {
          baseVersionInput.value = String(msg.version_no || baseVersionInput.value);
        }
      });
      ws.addEventListener("close", () => {
        if (hbTimer !== null) {
          window.clearInterval(hbTimer);
          hbTimer = null;
        }
        if (state.ws === ws) state.ws = null;
      });
    } catch {
      /* ignore websocket unavailability in offline/test browsers */
    }
  };

  if (nodeId && root.getAttribute("data-wb-collab") === "on") {
    connectCollabSocket();
    document.addEventListener("visibilitychange", () => {
      if (!document.hidden && !state.ws) {
        connectCollabSocket();
      }
    });
  }

  window.addEventListener("moa:smart-append-sheet", (ev) => {
    const detail = ev && ev.detail ? ev.detail : null;
    const newSh = detail ? detail.sheet : null;
    if (!newSh || typeof newSh !== "object") return;
    pushUndoSnapshot();
    const copySh = JSON.parse(JSON.stringify(newSh));
    normalizeSheetMatrix(copySh);
    state.sheets.push(copySh);
    state.activeSheetIdx = state.sheets.length - 1;
    state.selR = 0;
    state.selC = 0;
    state.endR = 0;
    state.endC = 0;
    recalculateWorkbook(state.sheets);
    if (baseVersionInput && detail.version) {
      baseVersionInput.value = String(detail.version);
    }
    if (hiddenJson) {
      hiddenJson.value = JSON.stringify({ sheets: state.sheets });
    }
    renderTabs();
    renderGrid(true);
  });

  renderTabs();
  renderGrid();
}

function initSinglePptEditor(root) {
  const jsonEl = root.querySelector("#moa-ppt-initial-json");
  const listHost = root.querySelector('[data-ppt-list="true"]');
  const countEl = root.querySelector('[data-ppt-count="true"]');
  const viewTitle = root.querySelector('[data-ppt-view-title="true"]');
  const viewBody = root.querySelector('[data-ppt-view-body="true"]');
  const titleInput = root.querySelector('[data-ppt-field="title"]');
  const bodyInput = root.querySelector('[data-ppt-field="body"]');
  const notesInput = root.querySelector('[data-ppt-field="notes"]');
  const dirtyBadge = root.querySelector('[data-ppt-dirty="true"]');
  const saveForm = root.querySelector('[data-ppt-save-form="true"]');
  const hiddenJson = root.querySelector('[data-ppt-hidden-json="true"]');

  if (!jsonEl || !listHost) return;

  let parsed = { slides: [{ slide_no: 1, title: "Slide 1", body: "", notes: "" }] };
  try {
    parsed = JSON.parse(jsonEl.value || jsonEl.textContent || "{}");
  } catch {
    parsed = { slides: [{ slide_no: 1, title: "Slide 1", body: "", notes: "" }] };
  }

  const canEdit = root.getAttribute("data-ppt-editable") === "true";
  const state = {
    slides:
      Array.isArray(parsed.slides) && parsed.slides.length > 0
        ? parsed.slides
        : [{ slide_no: 1, title: "Slide 1", body: "", notes: "" }],
    activeIdx: 0,
  };

  const markDirty = () => {
    if (dirtyBadge) {
      dirtyBadge.textContent = "● 수정됨 (저장 필요)";
      dirtyBadge.classList.add("chip--gold");
    }
    if (hiddenJson) {
      hiddenJson.value = JSON.stringify({ slides: state.slides });
    }
  };

  const renderPlainPreviewBody = (text) => {
    if (!viewBody) return;
    clearChildren(viewBody);
    const lines = String(text || "").split("\n");
    for (const line of lines) {
      const trimmed = line.trim();
      if (!trimmed) continue;
      const p = document.createElement("p");
      p.textContent = trimmed;
      viewBody.appendChild(p);
    }
  };

  const renderSlideList = () => {
    clearChildren(listHost);
    state.slides.forEach((sl, idx) => {
      sl.slide_no = idx + 1;
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "market-doc-item";
      btn.setAttribute("data-ppt-slide-idx", String(idx));
      btn.setAttribute("aria-current", idx === state.activeIdx ? "true" : "false");

      const meta = document.createElement("div");
      meta.className = "dir-sub-meta";
      meta.textContent = "Slide " + String(idx + 1);

      const titleWrap = document.createElement("div");
      const strong = document.createElement("strong");
      strong.textContent = sl.title || "Slide " + String(idx + 1);
      titleWrap.appendChild(strong);

      btn.appendChild(meta);
      btn.appendChild(titleWrap);
      btn.addEventListener("click", () => {
        state.activeIdx = idx;
        renderSlideList();
        syncActiveSlide();
      });
      listHost.appendChild(btn);
    });
    if (countEl) {
      countEl.textContent = String(state.slides.length);
    }
  };

  const syncActiveSlide = () => {
    const sl = state.slides[state.activeIdx] || state.slides[0];
    if (viewTitle) viewTitle.textContent = sl.title || "Slide " + String(state.activeIdx + 1);
    renderPlainPreviewBody(sl.body || "");
    if (titleInput) titleInput.value = sl.title || "";
    if (bodyInput) bodyInput.value = sl.body || "";
    if (notesInput) notesInput.value = sl.notes || "";
  };

  if (canEdit) {
    if (titleInput) {
      titleInput.addEventListener("input", () => {
        const sl = state.slides[state.activeIdx];
        if (!sl) return;
        sl.title = titleInput.value;
        if (viewTitle) viewTitle.textContent = sl.title || "Slide " + String(state.activeIdx + 1);
        renderSlideList();
        markDirty();
      });
    }
    if (bodyInput) {
      bodyInput.addEventListener("input", () => {
        const sl = state.slides[state.activeIdx];
        if (!sl) return;
        sl.body = bodyInput.value;
        renderPlainPreviewBody(sl.body);
        markDirty();
      });
    }
    if (notesInput) {
      notesInput.addEventListener("input", () => {
        const sl = state.slides[state.activeIdx];
        if (!sl) return;
        sl.notes = notesInput.value;
        markDirty();
      });
    }
    for (const btn of root.querySelectorAll("[data-ppt-action]")) {
      btn.addEventListener("click", () => {
        const act = btn.getAttribute("data-ppt-action") || "";
        if (act === "add-slide") {
          const nextNo = state.slides.length + 1;
          state.slides.push({
            slide_no: nextNo,
            title: "Slide " + String(nextNo),
            body: "- 핵심 내용을 입력하세요",
            notes: "",
          });
          state.activeIdx = state.slides.length - 1;
          renderSlideList();
          syncActiveSlide();
          markDirty();
        } else if (act === "delete-slide") {
          if (state.slides.length <= 1) {
            state.slides[0] = { slide_no: 1, title: "Slide 1", body: "", notes: "" };
          } else {
            state.slides.splice(state.activeIdx, 1);
            if (state.activeIdx >= state.slides.length) {
              state.activeIdx = state.slides.length - 1;
            }
          }
          renderSlideList();
          syncActiveSlide();
          markDirty();
        }
      });
    }
  }

  if (saveForm && hiddenJson) {
    hiddenJson.value = JSON.stringify({ slides: state.slides });
    saveForm.addEventListener("submit", () => {
      hiddenJson.value = JSON.stringify({ slides: state.slides });
    });
  }

  renderSlideList();
}

export function initVaultEditors() {
  for (const wbRoot of document.querySelectorAll('[data-wb-editor="true"]')) {
    initSingleWorkbookEditor(wbRoot);
  }
  for (const pptRoot of document.querySelectorAll('[data-ppt-editor="true"]')) {
    initSinglePptEditor(pptRoot);
  }
}


function buildMoaEl(tag, cls, txt) {
  const n = document.createElement(tag);
  if (cls) n.className = cls;
  if (txt !== undefined && txt !== null) n.textContent = String(txt);
  return n;
}

function buildMenuDetails(summaryText, summaryTitle, items, upMode) {
  const det = buildMoaEl("details", upMode ? "wb-action-menu wb-action-menu--up" : "wb-action-menu");
  det.setAttribute("data-popover-menu", "true");
  const sum = buildMoaEl("summary", "wb-tool-btn", summaryText);
  if (summaryTitle) sum.title = summaryTitle;
  det.appendChild(sum);
  const panel = buildMoaEl("div", "wb-action-menu__panel");
  for (const it of items) {
    if (it.sep) {
      panel.appendChild(buildMoaEl("hr", "wb-pop-sep"));
      continue;
    }
    const b = buildMoaEl("button", it.cls || "wb-pop-item", it.label);
    b.type = "button";
    if (it.action) b.setAttribute("data-wb-action", it.action);
    b.addEventListener("click", () => { det.open = false; });
    panel.appendChild(b);
  }
  det.appendChild(panel);
  return det;
}

function buildSwatchDetails(summaryText, summaryTitle, items) {
  const det = buildMoaEl("details", "wb-action-menu");
  det.setAttribute("data-popover-menu", "true");
  const sum = buildMoaEl("summary", "wb-tool-btn", summaryText);
  if (summaryTitle) sum.title = summaryTitle;
  det.appendChild(sum);
  const panel = buildMoaEl("div", "wb-action-menu__panel");
  const grid = buildMoaEl("div", "wb-swatch-grid");
  for (const it of items) {
    const b = buildMoaEl("button", "wb-swatch-btn" + (it.cls ? " " + it.cls : ""), it.label);
    b.type = "button";
    b.setAttribute("data-wb-action", it.action);
    b.addEventListener("click", () => { det.open = false; });
    grid.appendChild(b);
  }
  panel.appendChild(grid);
  det.appendChild(panel);
  return det;
}

/**
 * Mounts the full MOA Web Excel Editor inside `hostEl` using 100% Pure DOM (Strict CSP).
 */
export function mountMoaWorkbookEditor(hostEl, opts) {
  if (!hostEl) return null;
  clearChildren(hostEl);

  const canEdit = Boolean(opts && opts.canEdit);
  const workbook = (opts && opts.workbook) || { sheets: [{ name: "Sheet1", rows: [[""]] }] };
  const sheets = Array.isArray(workbook.sheets) && workbook.sheets.length > 0
    ? workbook.sheets
    : [{ name: "Sheet1", rows: [[""]] }];
  const titleVal = (opts && opts.title) || "새 워크북";
  const saveUrl = (opts && opts.saveUrl) || "";
  const exportXlsxUrl = (opts && opts.exportXlsxUrl) || "";
  const csrfToken = (opts && opts.csrfToken) || "";
  const versionNo = Number((opts && opts.versionNo) || 1);
  const includeRef = Boolean(opts && opts.includeReference);

  const root = buildMoaEl("div", "wb-editor-root");
  root.setAttribute("data-wb-editor", "true");
  root.setAttribute("data-wb-editable", canEdit ? "true" : "false");
  root.setAttribute("data-wb-multisheet", "true");
  root.setAttribute("data-wb-collab", "off");
  root.setAttribute("data-wb-save-mode", "json");
  root.setAttribute("data-wb-csrf", csrfToken);
  root.setAttribute("data-wb-include-ref", includeRef ? "1" : "0");
  root.setAttribute("data-wb-base-version", String(versionNo));

  const initJson = document.createElement("textarea");
  initJson.id = "moa-wb-initial-json";
  initJson.hidden = true;
  initJson.readOnly = true;
  initJson.value = JSON.stringify({ sheets });
  root.appendChild(initJson);

  // 1. Save / Metadata Bar (DESIGN.md: 1 primary CTA on right)
  const saveForm = buildMoaEl("form", "wb-save-bar");
  saveForm.setAttribute("data-wb-save-form", "true");
  saveForm.action = saveUrl;

  const hiddenJson = document.createElement("textarea");
  hiddenJson.name = "content_json";
  hiddenJson.hidden = true;
  hiddenJson.setAttribute("data-wb-hidden-json", "true");
  saveForm.appendChild(hiddenJson);

  const baseVerInp = document.createElement("input");
  baseVerInp.type = "hidden";
  baseVerInp.name = "base_version";
  baseVerInp.value = String(versionNo);
  baseVerInp.setAttribute("data-wb-base-version-input", "true");
  saveForm.appendChild(baseVerInp);

  const titleWrap = buildMoaEl("div", "wb-title-field");
  const titleInp = document.createElement("input");
  titleInp.type = "text";
  titleInp.name = "name";
  titleInp.value = titleVal;
  titleInp.readOnly = !canEdit;
  titleInp.setAttribute("aria-label", "시트 제목");
  titleWrap.appendChild(titleInp);
  saveForm.appendChild(titleWrap);

  if (canEdit) {
    const noteWrap = buildMoaEl("div", "wb-note-field");
    const noteInp = document.createElement("input");
    noteInp.type = "text";
    noteInp.name = "change_note";
    noteInp.placeholder = "변경 메모 (선택)";
    noteInp.setAttribute("aria-label", "변경 메모");
    noteWrap.appendChild(noteInp);
    saveForm.appendChild(noteWrap);
  }

  const dirtyBadge = buildMoaEl("span", "wb-status-meta");
  dirtyBadge.setAttribute("data-wb-dirty-badge", "true");
  const dot = buildMoaEl("span", "wb-status-dot");
  dirtyBadge.appendChild(dot);
  dirtyBadge.appendChild(document.createTextNode(canEdit ? "v" + String(versionNo) + " · 저장됨" : "열람 전용"));
  saveForm.appendChild(dirtyBadge);

  if (exportXlsxUrl) {
    const dlLink = buildMoaEl("a", "btn btn--quiet btn--small", "엑셀(.xlsx) 받기");
    dlLink.href = exportXlsxUrl;
    saveForm.appendChild(dlLink);
  }

  if (canEdit) {
    const saveBtn = buildMoaEl("button", "btn btn--small", "변경사항 저장");
    saveBtn.type = "submit";
    saveBtn.setAttribute("data-wb-save-btn", "true");
    saveForm.appendChild(saveBtn);
  }
  root.appendChild(saveForm);

  // 2. Command Strip (Ribbon + Formula Bar)
  const cmdStrip = buildMoaEl("div", "wb-command-strip");
  if (canEdit) {
    const ribbon = buildMoaEl("div", "wb-ribbon");
    ribbon.setAttribute("role", "toolbar");
    ribbon.setAttribute("aria-label", "스프레드시트 편집 도구");

    const addGroup = (btns) => {
      const grp = buildMoaEl("div", "wb-tool-group");
      for (const b of btns) {
        if (b instanceof Node) {
          grp.appendChild(b);
          continue;
        }
        const btn = buildMoaEl("button", "wb-tool-btn", b.label);
        btn.type = "button";
        btn.setAttribute("data-wb-action", b.action);
        if (b.title) btn.title = b.title;
        if (b.pressed !== undefined) btn.setAttribute("aria-pressed", b.pressed ? "true" : "false");
        grp.appendChild(btn);
      }
      ribbon.appendChild(grp);
    };

    addGroup([
      { label: "↶", action: "undo", title: "실행 취소 (Ctrl+Z)" },
      { label: "↷", action: "redo", title: "다시 실행 (Ctrl+Y)" },
      { label: "찾기", action: "toggle-find", title: "찾기 및 바꾸기 (Ctrl+F)", pressed: false },
    ]);

    addGroup([
      { label: "B", action: "toggle-bold", title: "굵게" },
      { label: "I", action: "toggle-italic", title: "기울임" },
      { label: "좌", action: "align-left", title: "왼쪽 정렬" },
      { label: "중", action: "align-center", title: "가운데 정렬" },
      { label: "우", action: "align-right", title: "오른쪽 정렬" },
    ]);

    addGroup([
      buildSwatchDetails("글자색 ▾", "글자색", [
        { label: "기본", action: "fg-default" },
        { label: "강조", action: "fg-accent", cls: "wb-st-fg-accent" },
        { label: "녹색", action: "fg-green", cls: "wb-st-fg-green" },
        { label: "적색", action: "fg-danger", cls: "wb-st-fg-danger" },
        { label: "흐림", action: "fg-muted", cls: "wb-st-fg-muted" },
        { label: "흰색", action: "fg-white", cls: "wb-st-bg-dark wb-st-fg-white" },
      ]),
      buildSwatchDetails("배경색 ▾", "채우기 색상", [
        { label: "없음", action: "fill-none" },
        { label: "연회색", action: "fill-subtle", cls: "wb-st-bg-subtle" },
        { label: "노랑", action: "fill-yellow", cls: "wb-st-bg-yellow" },
        { label: "파랑", action: "fill-blue", cls: "wb-st-bg-blue" },
        { label: "초록", action: "fill-green", cls: "wb-st-bg-green" },
        { label: "강조", action: "fill-accent", cls: "wb-st-bg-accent" },
        { label: "진한색", action: "fill-dark", cls: "wb-st-bg-dark" },
      ]),
      buildMenuDetails("테두리 ▾", "셀 테두리", [
        { label: "모든 테두리", action: "bd-box" },
        { label: "굵은 외곽선", action: "bd-outer" },
        { label: "합계 이중 하단선", action: "bd-double" },
        { label: "하단선", action: "bd-bottom" },
        { label: "테두리 지우기", action: "bd-clear" },
      ], false),
    ]);

    addGroup([
      { label: "병합", action: "toggle-merge", title: "셀 병합/분할", pressed: false },
      { label: "1,000", action: "fmt-comma", title: "천단위 콤마" },
      { label: "%", action: "fmt-percent", title: "백분율" },
      { label: "₩", action: "fmt-krw", title: "원화" },
      { label: ".00", action: "fmt-dec2", title: "소수 둘째자리" },
      { label: "서식해제", action: "fill-clear", title: "서식 초기화" },
    ]);

    addGroup([
      buildMenuDetails("행·열 ▾", "행/열 삽입·삭제 (선택 개수만큼 일괄 적용)", [
        { label: "위에 행 삽입 (선택 개수)", action: "insert-row-above" },
        { label: "아래에 행 삽입 (선택 개수)", action: "insert-row-below" },
        { label: "맨 아래 +10행 추가", action: "add-rows-10" },
        { label: "맨 아래 +50행 추가", action: "add-rows-50" },
        { label: "여러 행 삽입 (개수 지정)…", action: "insert-rows-bulk" },
        { label: "선택 행 삭제", action: "delete-row", cls: "wb-pop-item wb-pop-item--danger" },
        { sep: true },
        { label: "왼쪽에 열 삽입 (선택 개수)", action: "insert-col-left" },
        { label: "오른쪽에 열 삽입 (선택 개수)", action: "insert-col-right" },
        { label: "맨 오른쪽 +5열 추가", action: "add-cols-5" },
        { label: "맨 오른쪽 +10열 추가", action: "add-cols-10" },
        { label: "여러 열 삽입 (개수 지정)…", action: "insert-cols-bulk" },
        { label: "선택 열 삭제", action: "delete-col", cls: "wb-pop-item wb-pop-item--danger" },
      ], false),
      buildMenuDetails("틀고정 ▾", "틀 고정", [
        { label: "틀 고정 해제", action: "freeze-none" },
        { label: "첫 행(1행) 고정", action: "freeze-r1" },
        { label: "현재 행까지 고정", action: "freeze-rcur" },
        { label: "첫 열(A열) 고정", action: "freeze-c1" },
        { label: "1행 + A열 고정", action: "freeze-r1c1" },
      ], false),
      { label: "필터·정렬", action: "toggle-filter-row", title: "열 정렬 및 필터", pressed: false },
      { label: "열맞춤", action: "autofit-cols", title: "열 너비 자동 맞춤" },
    ]);

    cmdStrip.appendChild(ribbon);
  }

  // Formula bar
  const fxBar = buildMoaEl("div", "wb-formula-bar");
  const coordEl = buildMoaEl("span", "wb-cell-coord", "A1");
  coordEl.setAttribute("data-wb-coord", "true");
  fxBar.appendChild(coordEl);

  const fxBtn = buildMoaEl(canEdit ? "button" : "span", "wb-fx-badge", "fx");
  if (canEdit) {
    fxBtn.type = "button";
    fxBtn.setAttribute("data-wb-action", "open-fx-helper");
    fxBtn.title = "엑셀 함수 도우미 (115+ 함수)";
    fxBtn.setAttribute("aria-label", "엑셀 함수 도우미 열기");
  }
  fxBar.appendChild(fxBtn);

  const fxWrap = buildMoaEl("div", "wb-formula-wrap");
  const fxInp = buildMoaEl("input", "wb-formula-input");
  fxInp.type = "text";
  fxInp.readOnly = !canEdit;
  fxInp.setAttribute("data-wb-formula", "true");
  fxInp.setAttribute("aria-label", "셀 값 또는 수식 입력");
  fxInp.placeholder = canEdit
    ? "값 또는 수식 입력 (예: =SUM(B2:B10), =XLOOKUP(...), =FILTER(...))"
    : "열람 전용";
  fxWrap.appendChild(fxInp);

  const fnSuggest = buildMoaEl("div", "wb-fn-suggest");
  fnSuggest.setAttribute("data-wb-fn-suggest", "true");
  fnSuggest.hidden = true;
  fxWrap.appendChild(fnSuggest);
  fxBar.appendChild(fxWrap);
  cmdStrip.appendChild(fxBar);
  root.appendChild(cmdStrip);

  // 3. Find/Replace Bar
  const findBar = buildMoaEl("div", "wb-find-bar");
  findBar.setAttribute("data-wb-find-bar", "true");
  findBar.hidden = true;
  const fIn = document.createElement("input");
  fIn.type = "text";
  fIn.placeholder = "찾을 내용 (Ctrl+F)";
  fIn.setAttribute("data-wb-find-input", "true");
  findBar.appendChild(fIn);
  const rIn = document.createElement("input");
  rIn.type = "text";
  rIn.placeholder = "바꿀 내용";
  rIn.setAttribute("data-wb-replace-input", "true");
  findBar.appendChild(rIn);
  const allLbl = buildMoaEl("label", "wb-status-meta");
  const allChk = document.createElement("input");
  allChk.type = "checkbox";
  allChk.setAttribute("data-wb-find-all-sheets", "true");
  allLbl.appendChild(allChk);
  allLbl.appendChild(document.createTextNode("전체 시트"));
  findBar.appendChild(allLbl);
  const fCnt = buildMoaEl("span", "wb-status-meta", "0 / 0");
  fCnt.setAttribute("data-wb-find-count", "true");
  findBar.appendChild(fCnt);
  const mkFBtn = (txt, act, quiet) => {
    const b = buildMoaEl("button", quiet ? "btn btn--quiet btn--small" : "btn btn--small", txt);
    b.type = "button";
    b.setAttribute("data-wb-find-act", act);
    return b;
  };
  findBar.appendChild(mkFBtn("이전", "prev", true));
  findBar.appendChild(mkFBtn("다음", "next", true));
  if (canEdit) {
    findBar.appendChild(mkFBtn("바꾸기", "replace", true));
    findBar.appendChild(mkFBtn("모두 바꾸기", "replace-all", false));
  }
  findBar.appendChild(mkFBtn("닫기", "close", true));
  root.appendChild(findBar);

  // 4. Grid Viewport
  const gridHost = buildMoaEl("div", "wb-grid-viewport");
  gridHost.setAttribute("data-wb-grid-host", "true");
  root.appendChild(gridHost);

  // 5. Bottom Sheet Bar & Status Dock
  const botBar = buildMoaEl("div", "wb-bottom-bar");
  const botLeft = buildMoaEl("div", "wb-bottom-left");
  if (canEdit) {
    const addSh = buildMoaEl("button", "wb-tool-btn wb-tool-btn--icon", "+");
    addSh.type = "button";
    addSh.title = "새 시트 추가";
    addSh.setAttribute("aria-label", "새 시트 추가");
    addSh.setAttribute("data-wb-action", "add-sheet");
    botLeft.appendChild(addSh);
  }
  const sheetMenuDet = buildMoaEl("details", "wb-action-menu wb-action-menu--up");
  sheetMenuDet.setAttribute("data-popover-menu", "true");
  sheetMenuDet.setAttribute("data-wb-sheet-menu", "true");
  const sheetSum = buildMoaEl("summary", "wb-tool-btn");
  const cntSpan = buildMoaEl("span", "", String(sheets.length));
  cntSpan.setAttribute("data-wb-sheet-count", "true");
  sheetSum.appendChild(document.createTextNode("시트 "));
  sheetSum.appendChild(cntSpan);
  sheetSum.appendChild(document.createTextNode(" ▴"));
  sheetMenuDet.appendChild(sheetSum);
  const sheetPanel = buildMoaEl("div", "wb-action-menu__panel");
  const jumpList = buildMoaEl("div", "wb-sheet-jump-list");
  jumpList.setAttribute("data-wb-sheet-jump-list", "true");
  sheetPanel.appendChild(jumpList);
  if (canEdit) {
    sheetPanel.appendChild(buildMoaEl("hr", "wb-pop-sep"));
    for (const m of [
      { label: "시트 이름 변경", action: "rename-sheet" },
      { label: "현재 시트 복제", action: "duplicate-sheet" },
      { label: "왼쪽으로 이동", action: "move-sheet-left" },
      { label: "오른쪽으로 이동", action: "move-sheet-right" },
      { label: "현재 시트 삭제", action: "delete-sheet", cls: "wb-pop-item wb-pop-item--danger" },
    ]) {
      const mb = buildMoaEl("button", m.cls || "wb-pop-item", m.label);
      mb.type = "button";
      mb.setAttribute("data-wb-action", m.action);
      mb.addEventListener("click", () => { sheetMenuDet.open = false; });
      sheetPanel.appendChild(mb);
    }
  }
  sheetMenuDet.appendChild(sheetPanel);
  botLeft.appendChild(sheetMenuDet);
  botBar.appendChild(botLeft);

  const tabsHost = buildMoaEl("div", "wb-sheet-bar");
  tabsHost.setAttribute("role", "tablist");
  tabsHost.setAttribute("aria-label", "시트 목록");
  tabsHost.setAttribute("data-wb-sheet-tabs", "true");
  botBar.appendChild(tabsHost);

  const statusDock = buildMoaEl("button", "wb-status-dock", "셀 A1");
  statusDock.type = "button";
  statusDock.title = "클릭하여 선택 범위 요약 복사";
  statusDock.setAttribute("data-wb-fx-status", "true");
  botBar.appendChild(statusDock);
  root.appendChild(botBar);

  // 6. Native Dialogs (MOA DESIGN.md .modal--form: 닫기 left, primary right)
  if (canEdit) {
    const shDlg = buildMoaEl("dialog", "modal modal--form");
    shDlg.setAttribute("data-wb-sheet-dialog", "true");
    const shHead = buildMoaEl("div", "modal__head");
    const shTitle = buildMoaEl("h3", "modal__title", "시트 이름 지정");
    shTitle.setAttribute("data-wb-sheet-dlg-title", "true");
    const shX = buildMoaEl("button", "btn btn--icon", "✕");
    shX.type = "button";
    shX.setAttribute("aria-label", "닫기");
    shX.addEventListener("click", () => shDlg.close());
    shHead.appendChild(shTitle);
    shHead.appendChild(shX);
    shDlg.appendChild(shHead);

    const shForm = buildMoaEl("form", "form");
    shForm.method = "dialog";
    shForm.setAttribute("data-wb-sheet-dlg-form", "true");
    const shBody = buildMoaEl("div", "modal__body");
    const shField = buildMoaEl("div", "field");
    const shLbl = buildMoaEl("label", "field__label", "시트 이름 (최대 31자)");
    const shInp = document.createElement("input");
    shInp.type = "text";
    shInp.maxLength = 31;
    shInp.required = true;
    shInp.setAttribute("data-wb-sheet-dlg-input", "true");
    shField.appendChild(shLbl);
    shField.appendChild(shInp);
    shBody.appendChild(shField);
    shForm.appendChild(shBody);

    const shFoot = buildMoaEl("div", "modal__foot");
    const shClose = buildMoaEl("button", "btn btn--quiet", "닫기");
    shClose.type = "button";
    shClose.addEventListener("click", () => shDlg.close());
    const shOk = buildMoaEl("button", "btn", "적용하기");
    shOk.type = "submit";
    shOk.setAttribute("data-wb-sheet-dlg-submit", "true");
    shFoot.appendChild(shClose);
    shFoot.appendChild(shOk);
    shForm.appendChild(shFoot);
    shDlg.appendChild(shForm);
    root.appendChild(shDlg);

    const fxDlg = buildMoaEl("dialog", "modal modal--form");
    fxDlg.setAttribute("data-wb-fx-dialog", "true");
    const fxHead = buildMoaEl("div", "modal__head");
    fxHead.appendChild(buildMoaEl("h3", "modal__title", "엑셀 함수 검색 · 삽입 (115+ 함수)"));
    const fxX = buildMoaEl("button", "btn btn--icon", "✕");
    fxX.type = "button";
    fxX.setAttribute("aria-label", "닫기");
    fxX.addEventListener("click", () => fxDlg.close());
    fxHead.appendChild(fxX);
    fxDlg.appendChild(fxHead);

    const fxBody = buildMoaEl("div", "modal__body");
    const fxSearch = document.createElement("input");
    fxSearch.type = "search";
    fxSearch.placeholder = "함수명 또는 기능 검색 (예: SUMIFS, XLOOKUP, FILTER, IRR…)";
    fxSearch.setAttribute("data-wb-fx-search", "true");
    fxBody.appendChild(fxSearch);
    const fxCats = buildMoaEl("div", "wb-fx-cats");
    fxCats.setAttribute("data-wb-fx-cats", "true");
    fxBody.appendChild(fxCats);
    const fxList = buildMoaEl("div", "wb-fx-list");
    fxList.setAttribute("data-wb-fx-list", "true");
    fxBody.appendChild(fxList);
    fxDlg.appendChild(fxBody);

    const fxFoot = buildMoaEl("div", "modal__foot");
    const fxClose = buildMoaEl("button", "btn btn--quiet", "닫기");
    fxClose.type = "button";
    fxClose.addEventListener("click", () => fxDlg.close());
    fxFoot.appendChild(fxClose);
    fxDlg.appendChild(fxFoot);
    root.appendChild(fxDlg);

    const bulkDlg = buildMoaEl("dialog", "modal modal--form");
    bulkDlg.setAttribute("data-wb-bulk-dialog", "true");
    const bHead = buildMoaEl("div", "modal__head");
    const bTitle = buildMoaEl("h3", "modal__title", "여러 행 한꺼번에 추가 · 삽입");
    bTitle.setAttribute("data-wb-bulk-title", "true");
    const bX = buildMoaEl("button", "btn btn--icon", "✕");
    bX.type = "button";
    bX.setAttribute("aria-label", "닫기");
    bX.addEventListener("click", () => bulkDlg.close());
    bHead.appendChild(bTitle);
    bHead.appendChild(bX);
    bulkDlg.appendChild(bHead);

    const bForm = buildMoaEl("form", "form");
    bForm.method = "dialog";
    bForm.setAttribute("data-wb-bulk-form", "true");
    const bBody = buildMoaEl("div", "modal__body");

    const fPos = buildMoaEl("div", "field");
    fPos.appendChild(buildMoaEl("label", "field__label", "삽입 위치"));
    const pSel = document.createElement("select");
    pSel.setAttribute("data-wb-bulk-pos", "true");
    [
      ["before", "현재 선택 앞에 삽입"],
      ["after", "현재 선택 뒤에 삽입"],
      ["end", "시트 맨 끝에 추가"],
    ].forEach(([val, txt]) => {
      const o = document.createElement("option");
      o.value = val;
      o.textContent = txt;
      pSel.appendChild(o);
    });
    fPos.appendChild(pSel);
    bBody.appendChild(fPos);

    const fCnt = buildMoaEl("div", "field");
    fCnt.appendChild(buildMoaEl("label", "field__label", "추가할 개수"));
    const cInp = document.createElement("input");
    cInp.type = "number";
    cInp.min = "1";
    cInp.max = "1000";
    cInp.value = "20";
    cInp.required = true;
    cInp.setAttribute("data-wb-bulk-count", "true");
    fCnt.appendChild(cInp);
    bBody.appendChild(fCnt);
    bForm.appendChild(bBody);

    const bFoot = buildMoaEl("div", "modal__foot");
    const bClose = buildMoaEl("button", "btn btn--quiet", "닫기");
    bClose.type = "button";
    bClose.addEventListener("click", () => bulkDlg.close());
    const bOk = buildMoaEl("button", "btn", "추가하기");
    bOk.type = "submit";
    bFoot.appendChild(bClose);
    bFoot.appendChild(bOk);
    bForm.appendChild(bFoot);
    bulkDlg.appendChild(bForm);
    root.appendChild(bulkDlg);
  }

  hostEl.appendChild(root);
  initSingleWorkbookEditor(root);
  return root;
}

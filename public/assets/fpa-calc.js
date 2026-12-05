/* 6개월 추정손익 계산 엔진 — 모아 경영통계(FP&A) 이식본.
 * 원본: 박종신 팀장 시안 4 · v16.1 화면의 calc.js (리팅 대구점). 리팅 대구 숫자는 원본과 같게 유지하고,
 * 다이트(강남·창원)처럼 계정 이름·시트 모양이 다른 사업장도 읽도록 별칭·보조 규칙을 더했다.
 * 입력: 서버가 개인정보를 뺀 배포본(/fpa/api/bundle/{사업장}) → 출력: 화면이 그리는 숫자 전부(M)
 * 단위: 백만원. 열 8개 = [전전월 실적, 전월 가마감, 보고월 ~ +5 추정].
 * 급여대장은 서버가 보낸 합계(payroll_aggregate)만 쓴다. 개인 행은 이 파일에 들어오지 않는다.
 */
(function (root) {
"use strict";
const MIO = 1e6;
const ROMAN = /^[ⅠⅡⅢⅣⅤⅥⅦⅧⅨⅩ]+\s*\.?\s*/;
const norm = s => String(s ?? "").replace(/\s+/g, "");
const num = v => (typeof v === "number" && isFinite(v) ? v : null);
const sum = a => a.reduce((s, v) => s + (v || 0), 0);
const avg = a => { const b = a.filter(v => v != null); return b.length ? sum(b) / b.length : 0; };
const median = a => { const b = a.filter(v => v != null).sort((x, y) => x - y); if (!b.length) return 0; const h = b.length >> 1; return b.length % 2 ? b[h] : (b[h - 1] + b[h]) / 2; };
const ymOf = v => {
  if (typeof v === "number") return v >= 40000 && v <= 60000 ? serialYM(v) : null;
  const s = String(v ?? "").trim();
  const m = /^(\d{4})\s*년\s*(\d{1,2})\s*월$/.exec(s) || /^(\d{4})[-_.](\d{1,2})$/.exec(s);
  return m ? m[1] + "-" + m[2].padStart(2, "0") : null;
};
const addM = (ym, k) => { const [y, m] = ym.split("-").map(Number); const t = y * 12 + m - 1 + k; return Math.floor(t / 12) + "-" + String(t % 12 + 1).padStart(2, "0"); };
const monOf = ym => Number(ym.slice(5));
const serialYM = v => { if (typeof v !== "number" || !isFinite(v)) return null; const d = new Date(Date.UTC(1899, 11, 30) + v * 864e5); return d.getUTCFullYear() + "-" + String(d.getUTCMonth() + 1).padStart(2, "0"); };

/* ---------- 배포본에서 시트 찾기 ---------- */
function sheetsOf(b, slot) {
  const s = (b.slots || []).find(x => x.id === slot); const out = [];
  if (!s) return out;
  for (const f of s.files || []) { const file = (b.files || {})[f.output_name]; if (!file) continue;
    for (const [nm, sh] of Object.entries(file.sheets || {})) out.push({ file: f.output_name, name: nm, rows: sh.rows || [] }); }
  return out;
}
const sheet = (b, slot, name) => sheetsOf(b, slot).find(s => norm(s.name) === norm(name) || norm(s.name).includes(norm(name)));
const nameHit = (sn, name) => norm(sn) === norm(name) || norm(sn).includes(norm(name));
/* 여러 슬롯 중 처음 찾은 시트 */
function findSheet(b, slots, name) { for (const s of slots) { const x = sheet(b, s, name); if (x) return x; } return null; }
/* 채권채무 칸을 끄면(검증 틀) 다른 칸에서 대신 읽지 않는다 */
const slotOn = (b, id) => { const s = (b.slots || []).find(x => x.id === id); return !s || s.status !== "off"; };

/* 명세서 기간별손익: {label: {ym: 백만원}}, cat[분류] 합계 */
function parsePL(rows) {
  const out = { acc: {}, cat: {}, months: [] }; if (!rows) return out;
  let h = -1, lc = 1;
  for (let i = 0; i < Math.min(rows.length, 15) && h < 0; i++) (rows[i] || []).forEach((c, j) => { if (h < 0 && (norm(c) === "과목" || norm(c) === "계정" || norm(c) === "계정과목")) { h = i; lc = j; } });
  if (h < 0) return out;
  const cols = []; (rows[h] || []).forEach((c, j) => { const m = ymOf(c); if (m) cols.push([j, m]); });
  for (const r of rows.slice(h + 1)) {
    if (!r || typeof r[lc] !== "string") continue;
    const lab = r[lc].trim().replace(ROMAN, ""), cat = lc > 0 && typeof r[lc - 1] === "string" ? r[lc - 1].trim() : null;
    const v = {}; cols.forEach(([j, m]) => { const x = num(r[j]); if (x != null) v[m] = x / MIO; });
    if (!Object.keys(v).length) continue;
    /* 같은 이름이 또 나오면 월 값이 더 많은 줄을 쓴다(같으면 뒤의 줄 · 아래쪽 요약표가 덮어쓰지 못하게) */
    const prev = out.acc[lab]; if (!prev || Object.keys(v).length >= Object.keys(prev).length) out.acc[lab] = v;
    const nk = norm(lab); if (nk !== lab) out.acc[nk] = out.acc[lab];
    if (cat) { const c = out.cat[cat] = out.cat[cat] || {}; for (const m in v) c[m] = (c[m] || 0) + v[m]; const ck = norm(cat); if (ck !== cat) out.cat[ck] = c; }
  }
  const rev = out.acc["매출액"] || {};
  out.months = cols.map(c => c[1]).filter(m => rev[m]);
  return out;
}
/* 자금수지표: 행 이름(또는 분류) → {ym: 백만원} */
/* 자금수지표: 행 이름(또는 분류) → {ym: 백만원}
 * 리팅: 1열 분류 · 2열 행 이름. 다이트: 2열 입금/출금 · 3열 대분류 · 4열 소분류 (월 머리글이 엑셀 날짜 숫자). */
const H_ALIAS = [
  ["매출대금입금", ["입금:운영매출"]], ["기타입금", ["입금:임대매출", "입금:기타입금", "입금:차입금"]],
  ["인건비", ["출금:급여", "출금:4대보험", "출금:원천세", "출금:비경상급여"]], ["의약품", ["출금:의약품외"]],
  ["환불", ["출금:환불"]], ["지급임차료", ["출금:임차관리비"]],
  ["운영비", ["출금:기타운영비", "출금:비경상운영비", "출금:법인카드", "출금:주차비", "출금:외주용역비", "출금:밀착코칭정산", "출금:유료앱정산", "출금:식품정산"]],
  ["MSO수수료", ["출금:MSO수수료", "출금:비경상MSO수수료"]], ["세금", ["출금:부가세"]], ["차입금상환", ["출금:원금상환"]],
  ["이자비용", ["출금:이자비용"]], ["보증금", ["출금:보증금"]],
  ["인출금", ["출금:급여성인출금", "출금:카드대금", "출금:기타", "출금:비경상인출금"]],
];
const M_ALIAS = [
  ["입금:기타", ["입금:기타입금", "입금:임대매출", "입금:로열티", "입금:식품", "입금:밀착코칭", "입금:유료앱", "입금:인건비매출"]],
  ["출금:광고선전비", ["출금:테크랩스", "출금:기타광고비", "출금:비경상테크랩스"]],
  ["출금:지급임차료", ["출금:임차관리비"]], ["출금:인건비", ["출금:급여", "출금:비경상급여"]],
  ["출금:지급수수료", ["출금:로열티", "출금:기타운영비", "출금:비경상운영비", "출금:물류포장", "출금:앱운영비"]],
];
function fundAliases(out, byCat) {
  const R = out.row;
  const sumRows = keys => { let any = false; const v = {}; for (const k of keys) { const r = R[k]; if (!r) continue; any = true; for (const m in r) v[m] = (v[m] || 0) + r[m]; } return any ? v : null; };
  if (byCat) { for (const [name, keys] of H_ALIAS) { const v = sumRows(keys); if (v) out.cat[name] = v; } }
  else { for (const [name, keys] of M_ALIAS) { if (R[name]) continue; const v = sumRows(keys); if (v) R[name] = v; } }
}
function parseFund(rows, byCat) {
  const out = { row: {}, cat: {}, item: {}, months: [], last: "", n: 0 }; if (!rows) return out;   // item[분류][항목] = {ym: 백만원}
  let h = -1; for (let i = 0; i < 10 && h < 0; i++) if ((rows[i] || []).some(c => norm(c) === "구분")) h = i;
  if (h < 0) return out;
  const cols = []; rows[h].forEach((c, j) => { const m = ymOf(c); if (m) cols.push([j, m]); });
  out.months = cols.map(c => c[1]);
  const four = rows.slice(0, 16).some(r => r && (norm(r[2]) === "대분류" || norm(r[3]) === "소분류"));
  const vals = r => { const v = {}; cols.forEach(([j, m]) => { const x = num(r[j]); if (x != null) { v[m] = x / MIO; out.n++; if (m > out.last) out.last = m; } }); return v; };
  let sec = null, cat4 = null;
  for (const r of rows.slice(h + 1)) {
    if (!r) continue;
    if (r.some(c => /^\d{1,2}월$/.test(String(c ?? "")))) break; // 아래 요약 블록 시작
    if (four) {
      const n1 = norm(r[1]), c2 = typeof r[2] === "string" ? r[2].trim() : "", c3 = typeof r[3] === "string" ? r[3].trim() : "";
      const v = vals(r);
      if (n1 === "입금" || n1 === "출금") { sec = n1; cat4 = null; if (!out.row[n1]) out.row[n1] = v; continue; }
      if (c2 && norm(c2) !== "대분류") cat4 = c2;
      const lab = c3 || (c2 && norm(c2) !== "대분류" ? c2 : null) || (typeof r[1] === "string" && n1 ? r[1].trim() : null);
      if (!lab || norm(lab) === "소분류") continue;
      if (!out.row[lab]) out.row[lab] = v;
      if (sec) out.row[sec + ":" + lab] = v;
      continue;
    }
    const lab = typeof r[1] === "string" ? r[1].trim() : null, cat = typeof r[0] === "string" ? r[0].trim() : null;
    if (lab === "입금" || lab === "출금") sec = lab;
    const v = vals(r);
    if (lab && !out.row[lab]) out.row[lab] = v;
    if (lab && sec) out.row[sec + ":" + lab] = v;
    if (byCat && cat) { const c = out.cat[cat] = out.cat[cat] || {}; for (const m in v) c[m] = (c[m] || 0) + v[m];
      if (lab) { const ci = out.item[cat] = out.item[cat] || {}; const it = ci[lab] = ci[lab] || {}; for (const m in v) it[m] = (it[m] || 0) + v[m]; } }
  }
  if (four) fundAliases(out, byCat);
  return out;
}
/* 같은 이름 시트가 여럿(자금수지표(2025) · (2026))이면 가장 최근 자료가 있는 것을 고른다(JSON 시트 순서는 믿지 않는다) */
function bestFund(b, slot, name, byCat) {
  let best = null;
  for (const sh of sheetsOf(b, slot)) {
    if (!nameHit(sh.name, name)) continue;
    const p = parseFund(sh.rows, byCat); p.key = p.last + ":" + String(1e7 + p.n);
    if (!best || p.key > best.key) best = p;
  }
  return best || parseFund(null, byCat);
}
/* 손익 명세서: 이름에 '기간별손익'이 있는 시트를 먼저, 없으면 '과목' 머리글과 월 열이 있는 시트 중 가장 최근 것 */
function bestPL(b, slot) {
  let best = null;
  for (const sh of sheetsOf(b, slot)) {
    const p = parsePL(sh.rows); if (!p.months.length) continue;
    p.pref = norm(sh.name).includes("기간별손익") ? 1 : 0; p.sheetName = sh.name;
    const better = !best || p.pref > best.pref || (p.pref === best.pref && p.months[p.months.length - 1] > best.months[best.months.length - 1]);
    if (better) best = p;
  }
  return best || parsePL(null);
}
/* 다이트 인출금 시트: (정기)·(비정기) 인출금 소계를 월별로 더한다 */
function parseWithdraw(rows) {
  const v = {}; if (!rows) return v;
  let h = -1; for (let i = 0; i < 6 && h < 0; i++) if ((rows[i] || []).some(c => norm(c) === "구분")) h = i;
  if (h < 0) return v;
  const cols = []; rows[h].forEach((c, j) => { const m = ymOf(c); if (m) cols.push([j, m]); });
  for (const r of rows.slice(h + 1)) { if (!r || !r.some(c => typeof c === "string" && /인출금\s*소계/.test(c))) continue;
    cols.forEach(([j, m]) => { const x = num(r[j]); if (x != null) v[m] = (v[m] || 0) + x / MIO; }); }
  return v;
}
/* 명세서(차입금 · 외상매출금 · 미지급금): 머리글로 열을 찾는다 */
function parseLedger(rows) {
  const out = { items: [], total: null }; if (!rows) return out;
  let h = -1, col = {};
  for (let i = 0; i < 12 && h < 0; i++) { const r = rows[i] || []; if (r.some(c => norm(c) === "잔액")) { h = i; r.forEach((c, j) => { const k = norm(c); if (k && !(k in col)) col[k] = j; }); } }
  if (h < 0) return out;
  const nameCol = col["거래처"] ?? col["거래처명"] ?? 1;
  for (const r of rows.slice(h + 1)) {
    if (!r) continue;
    const nm = r.slice(1, nameCol + 1).map(c => typeof c === "string" ? c.trim() : "").filter(Boolean).join(" ");
    const bal = num(r[col["잔액"]]);
    if (/합\s*계/.test(nm)) { out.total = bal / MIO; break; }
    if (bal == null) continue;
    out.items.push({ name: String(r[nameCol] ?? nm).trim(), bal: bal / MIO, due: serialYM(r[col["만기일"]]), dec: (num(r[col["감소"]]) || 0) / MIO });
  }
  if (out.total == null) out.total = sum(out.items.map(x => x.bal));
  return out;
}
function parseFunnel(rows) {
  const out = { m: {}, months: [] }; if (!rows) return out;
  let h = -1; for (let i = 0; i < 10 && h < 0; i++) if ((rows[i] || []).some(c => norm(c) === "지표")) h = i;
  if (h < 0) return out;
  const cols = []; rows[h].forEach((c, j) => { const m = ymOf(c); if (m) cols.push([j, m]); });
  out.months = cols.map(c => c[1]);
  for (const r of rows.slice(h + 1)) { const k = r && typeof r[4] === "string" ? norm(r[4]) : null; if (!k || out.m[k]) continue;
    const v = {}; cols.forEach(([j, m]) => { const x = num(r[j]); if (x != null) v[m] = x; }); out.m[k] = v; }
  return out;
}
function parseTier(rows, site) {
  const t = []; if (!rows) return t;
  /* 머리글 '변경후보수료' 칸마다 한 묶음(from · to · 보수료). 다이트는 한 시트에 여러 묶음이 가로로 놓여 있다. */
  const blocks = [];
  for (let i = 0; i < 4; i++) (rows[i] || []).forEach((c, j) => { if (norm(c) === "변경후보수료") blocks.push({ fc: j, row: i }); });
  if (!blocks.length) blocks.push({ fc: 2, row: -1 });
  let pick = blocks[0];
  if (blocks.length > 1) {
    const branch = String(site || "").replace(/^(다이트|리팅)/, "");
    if (branch) for (const bl of blocks) { const txt = []; for (let i = 0; i < Math.max(bl.row, 1); i++) for (let j = bl.fc - 2; j <= bl.fc + 1; j++) txt.push(String((rows[i] || [])[j] ?? "")); if (txt.join(" ").includes(branch)) pick = bl; }
  }
  const single = blocks.length === 1, ca = single ? 0 : pick.fc - 2, cz = single ? 1 : pick.fc - 1, fc = pick.fc;
  for (const r of rows) { const a = num(r && r[ca]), z = num(r && r[cz]), f = num(r && r[fc]); if (a != null && z != null && f != null && z > a) t.push([a / MIO, (z + 1) / MIO, f / MIO]); }
  return t;
}
function parsePayroll(rows) {
  const out = { ok: false }; if (!rows) return out;
  let hr = -1, cols = {};
  for (let i = 0; i < 20 && hr < 0; i++) { const r = rows[i] || []; if (r.some(c => norm(c) === "지급합계" || norm(c) === "급여합계")) { hr = i; r.forEach((c, j) => { const k = norm(c); if (k) cols[k] = j; }); } }
  if (hr < 0) return out;
  const payKey = cols["지급합계"] != null ? "지급합계" : "급여합계";
  const noC = cols["NO"] ?? 1, outC = cols["퇴사일"] ?? cols["퇴사일자"], payC = cols[payKey];
  let tot = rows.find((r, i) => i < hr + 3 && r && r.some((c, j) => j < 15 && (norm(c) === "합계" || norm(c) === "총계")));
  if (!tot && hr > 0) { const r = rows[hr - 1]; if (r && num(r[payC]) > 0 && num(r[noC]) == null) tot = r; }
  const emp = rows.slice(hr + 1).filter(r => r && num(r[noC]) != null && num(r[payC]) != null);
  const v = k => (tot ? (num(tot[cols[k]]) || 0) : sum(emp.map(r => num(r[cols[k]]) || 0))) / MIO;
  const pick = re => Object.keys(cols).filter(k => re.test(k)).reduce((s, k) => s + v(k), 0);
  out.total = v(payKey);
  out.counsel = pick(/^(신규매출|재방문|실장기여|워크인|제품판매|매출|소개|소개매출|목표달성)인센티브$/);
  out.doctor = pick(/^의료진.*인센티브$/);
  out.bonus = v("상여") + v("PS상여");
  out.ot = pick(/^(OT|OT수당|특근수당|숙직수당|응급수당|응급수술수당|목표달성포상|우수사원포상|특별포상|연차수당|기타수당)$/);
  out.fixed = out.total - out.counsel - out.doctor - out.bonus - out.ot;
  out.heads = emp.filter(r => outC == null || r[outC] == null || r[outC] === "").length;
  out.ok = out.total > 0;
  return out;
}
/* 급여대장 후보: 서버가 보낸 합계(payroll_aggregate)가 있으면 그것, 개인 행이 담긴 옛 배포본이면 같은 이름 시트 */
function payEntries(b) {
  const s = (b.slots || []).find(x => x.id === "RAW_급여대장"), out = [];
  if (!s) return out;
  for (const f of s.files || []) { const file = (b.files || {})[f.output_name]; if (!file) continue;
    if (file.payroll_aggregate) { out.push({ file: f.output_name, ym: payMonthOf(f.output_name), agg: file.payroll_aggregate }); continue; }
    for (const [nm, sh] of Object.entries(file.sheets || {})) if (norm(nm).includes("급여대장")) out.push({ file: f.output_name, name: nm, rows: sh.rows || [], ym: payMonthOf(f.output_name) }); }
  return out;
}

/* 급여대장 파일 이름의 귀속 연월: '2609_리팅(대구)_급여대장' · '다이트한의원(서울)_2610_급여대장_v1.2' → 2026-09 · 2026-10,
 * '(리팅PS 대구) 26년 8월 귀속 급여대장' → 2026-08. 못 읽으면 null. */
function payMonthOf(name) {
  const s = String(name ?? "");
  let m = /(\d{2})\s*년\s*(\d{1,2})\s*월/.exec(s); if (m) return "20" + m[1] + "-" + m[2].padStart(2, "0");
  m = /(?:^|\D)(2\d)(0[1-9]|1[0-2])(?=\D|$)/.exec(s); return m ? "20" + m[1] + "-" + m[2] : null;
}
/* 일회성 출금: 추정 평균에서 뺀다. 자금수지표 '환불' 분류의 합의금 (손익 명세서에서는 '환자환불금' — 지급수수료 평균에서 이미 뺌) */
const ONE_OFF = /합의금/;

/* ---------- 계산 ---------- */
const HOLIDAY = { "2025-10": "추석", "2026-02": "설", "2026-09": "추석", "2027-02": "설", "2027-09": "추석", "2028-01": "설", "2028-10": "추석" };
const DEFAULT = { mode: "A", floorH: 350, floorM: 50, feeAdj: 0, feeAdjFrom: 0, heads: null, headDelta: 0, perHeadCost: 4.5, welfarePer: null, newLoan: null,
  minMsoProfit: 0, seasonWeight: 0.5, kLabor: 1, kAd: 1, kOther: 1, msoLaborAdd: 0, feeDiscount: 0, targets: null, site: "" };

function calc(b, opt) {
  const P = Object.assign({}, DEFAULT, opt || {});
  const W = []; // 경고
  const hPL = bestPL(b, "RAW_병원PL");
  const mPL = bestPL(b, "RAW_MSOPL");
  const hF = bestFund(b, "RAW_자금_병원", "자금수지표", true);
  const mF = bestFund(b, "RAW_자금_MSO", "자금수지표", false);
  { const dr = hF.cat["인출금"]; if (!dr || !Object.values(dr).some(v => Math.abs(v) > 0)) { const wd = parseWithdraw((sheet(b, "RAW_인출금", "인출금") || {}).rows); if (Object.keys(wd).length) hF.cat["인출금"] = wd; } }
  const ledSlots = slotOn(b, "RAW_채권채무") ? ["RAW_채권채무", "RAW_MSOPL", "RAW_병원PL"] : ["RAW_채권채무"];
  const led = (name, slots) => parseLedger((findSheet(b, slots, name) || {}).rows);
  let ar = led("외상매출금", ledSlots.filter(s => s !== "RAW_병원PL"));
  if (/^다이트/.test(P.site || "") && ar.items.length > 1) {   // MSO 법인 명세서에서 이 지점의 채권만 (다이트 지점명이 거래처 이름에 들어 있다)
    const br = String(P.site).replace(/^다이트/, ""), hit = ar.items.find(x => String(x.name).includes(br));
    if (hit) ar = { items: ar.items, total: hit.bal, scoped: hit.name };
  }
  const ap = led("미지급금", ledSlots.filter(s => s !== "RAW_병원PL"));
  let stl = led("단기차입금", ledSlots.filter(s => s !== "RAW_MSOPL"));
  let ltl = led("장기차입금", ledSlots.filter(s => s !== "RAW_MSOPL"));
  if (!stl.items.length && !ltl.items.length) { const all = led("차입금", ledSlots); if (all.items.length) { stl = { items: [], total: 0 }; ltl = all; } }
  const fn = parseFunnel((sheet(b, "RAW_퍼널", "대시보드") || {}).rows);
  const tierRows = (sheet(b, "RAW_보수표", "보수표") || sheetsOf(b, "RAW_보수표").find(s => (s.rows || []).slice(0, 4).some(r => (r || []).some(c => norm(c) === "변경후보수료"))) || {}).rows;
  const tier = parseTier(tierRows, P.site);
  const paySheets = payEntries(b);
  const alt = !hPL.acc["의료매출"], altM = !mPL.acc["수수료매출"];       // 다이트형(의료매출 · 수수료매출 줄이 따로 없음)
  if (!hPL.months.length) throw new Error("병원 명세서(기간별손익)를 읽지 못했습니다");

  const last = hPL.months[hPL.months.length - 1];            // 가마감 월 (명세서 마지막 달)
  /* 급여대장: 손익 마지막 달과 같은 달 파일 (인건비 비급여분 = 그 달 손익 인건비 − 그 달 급여대장, 인센티브율 = 그 달 인센티브 ÷ 그 달 의료매출).
     같은 달이 없으면 가장 최근 파일을 쓰고 경고한다. 2026-11-26: 전에는 첫 파일(가장 최근 10월)을 9월 손익과 섞어 썼다. */
  const payPick = paySheets.find(x => x.ym === last) || paySheets[0] || null;
  const pay = payPick ? (payPick.agg ? Object.assign({}, payPick.agg) : parsePayroll(payPick.rows)) : { ok: false };
  const payMonth = payPick ? payPick.ym || "달 모름" : null;
  if (payPick && payMonth !== last) W.push("손익 마지막 달(" + last + ") 급여대장이 없어 " + payMonth + " 급여대장을 썼습니다 · 인건비 비급여분의 달이 다릅니다");
  const R = addM(last, 1);                                   // 보고월
  const YM = [addM(last, -1), last].concat([0, 1, 2, 3, 4, 5].map(k => addM(R, k)));
  const MON = YM.map(m => monOf(m) + "월");
  const KIND = ["실적", "가마감", "추정", "추정", "추정", "추정", "추정", "추정"];
  const L3 = [addM(last, -2), addM(last, -1), last];         // 최근 3개월
  const h = (k, m) => { const a = hPL.acc[k] || hPL.acc[norm(k)]; if (a) return a[m]; if (!alt || k === "매출") return undefined; const c = hPL.cat[k] || hPL.cat[norm(k)]; return c ? c[m] : undefined; };
  const hc = (k, m) => (hPL.cat[k] || hPL.cat[norm(k)] || {})[m];
  const ms = (k, m) => { const a = mPL.acc[k] || mPL.acc[norm(k)]; if (a) return a[m]; if (!altM || k === "매출") return undefined; const c = mPL.cat[k] || mPL.cat[norm(k)]; return c ? c[m] : undefined; };
  const fa = (k, m) => (hF.cat[k] || {})[m];
  const fr = (k, m) => (hF.row[k] || {})[m];
  const mr = (k, m) => (mF.row["출금:" + k] || mF.row[k] || {})[m];
  const fu = (k, m) => (fn.m[norm(k)] || {})[m];
  const a3 = f => avg(L3.map(f));
  const S = {}; const put = (k, i, v) => { (S[k] = S[k] || Array(8).fill(null))[i] = (typeof v === "number" && !isFinite(v)) ? null : v; };

  /* 보수표 */
  const feeRaw = med => { for (const [a, z, f] of tier) if (med >= a && med < z) return f; return tier.length ? tier[tier.length - 1][2] : med * 0.4; };
  const fee = med => feeRaw(med) * (1 - (P.feeDiscount || 0) / 100);
  const tierOf = med => tier.find(([a, z]) => med >= a && med < z) || null;
  if (!tier.length) W.push("보수표를 읽지 못해 보수료를 의료매출 × 40%로 잡았습니다");

  /* A. 의료매출 */
  const prodOf = m => alt ? (h("상품매출", m) || 0) + (h("식품매출", m) || 0) : h("상품매출", m);
  const cogsPOf = m => alt ? (h("상품매출원가", m) || 0) + (h("식품매출원가", m) || 0) : h("상품매출원가", m);
  const cogsMOf = m => alt ? (h("진료원가", m) ?? Math.max(0, (h("매출원가", m) || 0) - cogsPOf(m))) : h("의약품 매출원가", m);
  const medOf = m => { const parts = ["처방매출", "관리매출", "시술매출", "AI센터매출", "진료매출"].map(k => (hPL.acc[k] || {})[m]);
    if (parts.some(v => v != null) && sum(parts) > 0) return sum(parts);
    const tot = h("매출", m) ?? h("매출액", m); return tot == null ? undefined : tot - prodOf(m); };
  const medH = hPL.acc["의료매출"] || (() => { const o = {}; hPL.months.forEach(m => { const v = medOf(m); if (v != null) o[m] = v; }); return o; })();
  const seasRaw = {}, seasN = {};
  [0, 1].forEach(y => { const w = Array.from({ length: 12 }, (_, i) => addM(last, -11 - 12 * y + i)); if (w.some(m => !medH[m])) return;
    const mean = avg(w.map(m => medH[m])); w.forEach(m => { const c = monOf(m); seasRaw[c] = (seasRaw[c] || 0) + medH[m] / mean; seasN[c] = (seasN[c] || 0) + 1; }); });
  const raw = {}, sap = {}; for (let c = 1; c <= 12; c++) { raw[c] = seasN[c] ? seasRaw[c] / seasN[c] : 1; sap[c] = 1 + P.seasonWeight * (raw[c] - 1); }
  if (!seasN[1]) W.push("의료매출 이력이 12개월이 안 되어 계절지수를 1로 두었습니다");
  const start = a3(m => medH[m]);
  const baseSeas = avg(L3.map(m => sap[monOf(m)]));
  const ds = m => medH[m] / raw[monOf(m)];
  const p3 = [3, 4, 5].map(k => addM(last, -k));
  const trendRatio = p3.every(m => medH[m]) ? sum(L3.map(ds)) / sum(p3.map(ds)) : 1;
  const trendM = Math.pow(trendRatio, 1 / 3) - 1;
  const level = start / baseSeas;
  const medA = [], medBv = [];
  const tgtOf = m => { const v = fu("총매출목표", m); return v ? v / MIO : null; };
  const achv = avg(L3.map(m => { const t = tgtOf(m); return t ? (h("매출", m) ?? h("매출액", m)) / t : null; }).filter(v => v != null));
  const tgtR = tgtOf(R);
  const bScale = tgtR && achv ? tgtR * achv / start : 1;
  for (let k = 0; k < 6; k++) { const m = addM(R, k); const a = level * sap[monOf(m)] * Math.pow(1 + trendM, k + 1); medA.push(a); medBv.push(a * bScale); }
  if (Array.isArray(P.targets)) P.targets.forEach((v, k) => { if (k < 6 && v != null && v !== "" && isFinite(v)) medBv[k] = Number(v) * (achv || 1); });
  const medF = P.mode === "B" ? medBv : medA;

  /* 비율 · 평균 (최근 3개월) */
  const rev3 = L3.map(m => h("매출", m) ?? h("매출액", m));
  const prodAvg = a3(m => prodOf(m));
  const rCogsM = sum(L3.map(m => cogsMOf(m))) / sum(L3.map(m => medH[m]));
  const rCogsP = sum(L3.map(m => cogsPOf(m))) / Math.max(sum(L3.map(m => prodOf(m))), 1e-9);
  const rCard = sum(L3.map(m => h("카드수수료", m))) / sum(rev3);
  const bldgAvg = a3(m => h("건물관리비 등", m));
  const feesAvg = a3(m => (h("지급수수료", m) || 0) - (h("환자환불금", m) || 0) + (alt ? (h("채용수수료", m) || 0) : 0));
  const depAvg = a3(m => h("감가상각비", m));
  const intAvg = a3(m => h("이자비용", m));
  const welfareTot = a3(m => h("복리후생성 비용", m)), welfareCore = a3(m => h("복리후생비", m));
  const heads = P.heads ?? (pay.ok ? pay.heads : 40);
  const welfarePer = P.welfarePer ?? (welfareCore / Math.max(heads, 1));
  const welfareOther = welfareTot - welfareCore;
  /* 인건비: 급여대장 합계 행 */
  const laborLast = h("인건비", last);
  const nonPay = pay.ok ? laborLast - pay.total : 0;
  const rCounsel = pay.ok ? pay.counsel / medH[last] : 0, rDoctor = pay.ok ? pay.doctor / medH[last] : 0;
  const fixed = pay.ok ? pay.fixed : laborLast, ot = pay.ok ? pay.ot : 0, bonusAmt = pay.ok ? (pay.bonus || 0) : 0;
  if (!pay.ok) W.push("급여대장 합계 행을 읽지 못해 인건비를 최근 월로 고정했습니다");
  /* 일회성 출금(합의금)의 그 달 금액 — 추정 평균에서 뺀다 */
  const oneOffOf = (cat, m) => sum(Object.entries(hF.item[cat] || {}).filter(([k]) => ONE_OFF.test(k)).map(([, v]) => v[m] || 0));
  const refundOneOff = sum(L3.map(m => oneOffOf("환불", m)));
  /* 인출금: 자금 12개월 평균(튀는 달 제외) */
  const drawHist = hF.months.filter(m => m <= last).slice(-12).map(m => fa("인출금", m)).filter(v => v != null);
  const dMed = median(drawHist);
  const drawKept = drawHist.filter(v => v >= dMed * 0.5 && v <= dMed * 1.5);
  const drawAvg = avg(drawKept);
  /* MSO */
  const msoFeeRev = m => altM ? (ms("서비스매출-MSO", m) ?? ms("수수료매출", m)) : ms("수수료매출", m);
  const mOtherOf = m => altM ? Math.max(0, (ms("매출액", m) || 0) - (msoFeeRev(m) || 0)) : ms("기타매출", m);
  const rRoy = sum(L3.map(m => ms("MSO수수료", m))) / Math.max(sum(L3.map(msoFeeRev)), 1e-9);
  const mOtherAvg = a3(m => mOtherOf(m));
  const mLaborAvg = a3(m => ms("인건비", m));
  const mFeesAvg = a3(m => ms("지급수수료", m));
  const mEtcOf = m => (ms("건물관리비 등", m) || 0) + (ms("감가상각비", m) || 0) + (altM ? (ms("복리후생성 비용", m) || 0) : 0);
  const mEtcAvg = a3(m => mEtcOf(m));
  /* 마케팅비 역산 (퍼널 최근 3개월) */
  const fs = k => sum(L3.map(m => fu(k, m)));
  const F = { price: fs("수시술 매출") / fs("총 상담수"), conv: fs("총 상담수") / fs("전체 원내 내원수"), ob: fs("원내_아웃_내원수") / fs("전체 원내 내원수"),
    outRate: fs("원내_아웃_내원수") / fs("총 아웃 DB"), cpa: fs("DB게더링비") / fs("총 아웃 DB"), other: (fs("총마케팅비") - fs("DB게더링비")) / 3 / MIO,
    adRatio: sum(L3.map(m => ms("광고선전비", m))) / (fs("총마케팅비") / MIO) };
  const fOK = isFinite(F.price) && F.price > 0 && isFinite(F.outRate) && F.outRate > 0;
  if (!fOK) W.push("퍼널을 읽지 못해 광고선전비를 의료매출 비율로 잡았습니다");
  const adRatioMed = sum(L3.map(m => ms("광고선전비", m))) / sum(L3.map(m => medH[m]));
  { const paid = sum(L3.map(m => h("MSO수수료", m) || 0)), billed = sum(L3.map(m => msoFeeRev(m) || 0));
    if (paid > 0 && billed > paid * 1.5) W.push("MSO 명세서의 수수료매출이 병원이 낸 MSO수수료보다 훨씬 커서 여러 병원이 합산된 MSO 값일 수 있습니다 · MSO 손익은 참고용"); }
  const ladder = med => { const consult = med * MIO / F.price, visit = consult / F.conv, out = visit * F.ob, db = out / F.outRate, gather = db * F.cpa / MIO;
    return { med, consult, visit, out, db, gather, other: F.other, total: gather + F.other }; };
  const adOf = med => fOK ? ladder(med).total * F.adRatio : med * adRatioMed;
  const settle = mk => { // 목표 마케팅비 → 가능한 매출
    if (!fOK) return mk / adRatioMed; const g = mk / F.adRatio - F.other; const db = g * MIO / F.cpa; return db * F.outRate / F.ob * F.conv * F.price / MIO; };

  /* 차입금 */
  const loanEnd = (stl.total || 0) + (ltl.total || 0);
  /* 상환 스케줄: 단기 = 올해 감소액 ÷ 경과 월 · 장기 = 잔액 ÷ 만기까지 남은 월(올해 갚은 건만) · 추정 기간 안 만기 = 잔액 일시상환 */
  const elapsed = monOf(last), horizonEnd = addM(R, 5);
  const bullets = {}, sched = [];
  const monthsTo = due => { const [y1, m1] = last.split("-").map(Number), [y2, m2] = due.split("-").map(Number); return (y2 - y1) * 12 + m2 - m1; };
  stl.items.forEach(x => { x.kind = "단기"; }); ltl.items.forEach(x => { x.kind = "장기"; });
  [...stl.items, ...ltl.items].forEach(x => { if (!(x.bal > 0)) return;
    if (x.due && x.due >= R && x.due <= horizonEnd) { (bullets[x.due] = bullets[x.due] || []).push(x); sched.push({ ...x, monthly: 0, how: x.due + " 일시상환" }); return; }
    let mly = 0, how = "상환 없음";
    if (x.dec > 0 && x.kind === "단기") { mly = x.dec / elapsed; how = "올해 감소 ÷ " + elapsed + "개월"; }
    else if (x.dec > 0 && x.due && monthsTo(x.due) > 0) { mly = x.bal / monthsTo(x.due); how = "잔액 ÷ 만기까지 " + monthsTo(x.due) + "개월"; }
    else if (x.dec > 0) how = "만기일 없음 · 제외";
    sched.push({ ...x, monthly: mly, how }); });
  const repAvg = sum(sched.map(x => x.monthly));
  /* 세금 (병원: 최근 납부 주기 3개월 · MSO 부가세: 분기 다음 달) */
  const hTaxHist = hF.months.filter(m => m <= last).map(m => [m, fa("세금", m) || 0]).filter(x => x[1] > 1);
  const hTaxLast = hTaxHist.length ? hTaxHist[hTaxHist.length - 1][0] : null;
  const hTaxAmt = avg(hTaxHist.slice(-4).map(x => x[1]));
  const monthsBetween = (a, z) => { const [y1, m1] = a.split("-").map(Number), [y2, m2] = z.split("-").map(Number); return (y2 - y1) * 12 + m2 - m1; };

  /* ---------- 열별 계산 ---------- */
  let arPrev, techPrev, loanPrev;
  const msoOpByYM = {};
  for (let i = 0; i < 8; i++) {
    const m = YM[i], est = i >= 2;
    let med, prod, rev, cogsM, cogsP, labor, welfare, bldg, msoFee, card, fees, dep, intr, draw, lc = {};
    if (!est) {
      med = medH[m]; prod = prodOf(m) || 0; rev = h("매출", m) ?? h("매출액", m);
      cogsM = cogsMOf(m) || 0; cogsP = cogsPOf(m) || 0;
      labor = h("인건비", m) || 0; welfare = h("복리후생성 비용", m) || 0; bldg = h("건물관리비 등", m) || 0;
      msoFee = i === 1 ? fee(med) : (h("MSO수수료", m) || 0); card = h("카드수수료", m) || 0; fees = (h("지급수수료", m) || 0) + (alt ? (h("채용수수료", m) || 0) : 0); dep = h("감가상각비", m) || 0;
      intr = h("이자비용", m) || 0; draw = fa("인출금", m) || 0;
      if (i === 1 && pay.ok) lc = { counsel: pay.counsel, doctor: pay.doctor, bonus: pay.bonus };
    } else {
      med = medF[i - 2]; prod = prodAvg; rev = med + prod;
      cogsM = med * rCogsM; cogsP = prod * rCogsP;
      lc = { counsel: med * rCounsel, doctor: med * rDoctor, bonus: HOLIDAY[m] ? bonusAmt : 0 };
      labor = (fixed + nonPay + ot + lc.counsel + lc.doctor + lc.bonus) * P.kLabor + P.headDelta * P.perHeadCost;
      welfare = (welfarePer * (heads + P.headDelta) + welfareOther) * P.kOther; bldg = bldgAvg * P.kOther;
      msoFee = fee(med) + (i - 2 >= P.feeAdjFrom ? P.feeAdj / 100 * med : 0);
      card = rev * rCard; fees = feesAvg * P.kOther; dep = depAvg; intr = intAvg; draw = drawAvg;
    }
    const cogs = cogsM + cogsP;
    const cost = cogs + labor + welfare + bldg + msoFee + card + fees + dep;
    const op = rev - cost, ebitda = op + dep, kx = ebitda - draw - intr;
    const tgt = i <= 2 || fu("총매출목표", m) ? tgtOf(m) : null;
    Object.entries({ tgt, ach: tgt ? rev / tgt : null, rev, med, prod, cost, cogs, cogsM, cogsP, labor, welfare, bldg, msoFee, card, fees, dep, op, ebitda, draw, int: intr, kx,
      lCounsel: lc.counsel ?? null, lDoctor: lc.doctor ?? null, lBonus: lc.bonus ?? null }).forEach(([k, v]) => put(k, i, v));

    /* MSO 손익 */
    const mFee = est || i === 1 ? msoFee : msoFeeRev(m) ?? msoFee;
    const mOther = est ? mOtherAvg : (mOtherOf(m) || 0);
    const mRoy = est || i === 1 ? mFee * rRoy : ms("MSO수수료", m) || 0;
    const mLabor = est ? mLaborAvg + P.msoLaborAdd : ms("인건비", m) || 0;
    const mFees = est ? mFeesAvg : ms("지급수수료", m) || 0;
    const mEtc = est ? mEtcAvg : mEtcOf(m);
    const mAd = est ? adOf(med) * P.kAd : ms("광고선전비", m) || 0;
    const mSga = mLabor + mRoy + mFees + mEtc + mAd, mRev = mFee + mOther, mOp = mRev - mSga;
    msoOpByYM[m] = mOp;
    Object.entries({ mRev, mFee, mOther, mSga, mLabor, mRoy, mFees, mEtc, mAd, mOp }).forEach(([k, v]) => put(k, i, v));

    /* 병원 자금 */
    const hB = i === 0 ? (fr("기초잔액", m) ?? 0) : S.hE[i - 1];
    let hInSales, hInOther, outs, hMsoVat, hMsoAdj = 0, hTax, hRep, hDeposit, hDrug, hPromo, hRefund, hRent, hOpex, hIntC, hLaborC, bulletNote = null;
    if (!est) {
      hInSales = fa("매출대금입금", m) || 0; hInOther = fa("기타입금", m) || 0;
      hLaborC = fa("인건비", m) || 0; hDrug = (fa("의약품", m) || 0) + (fa("상품", m) || 0); hPromo = fa("판촉비", m) || 0; hRefund = fa("환불", m) || 0;
      hRent = fa("지급임차료", m) || 0; hOpex = fa("운영비", m) || 0; hMsoVat = fa("MSO수수료", m) || 0; hTax = fa("세금", m) || 0;
      hRep = fa("차입금상환", m) || 0; hIntC = fa("이자비용", m) || 0; hDeposit = fa("보증금", m) || 0;
    } else {
      const collect = sum(L3.map(m2 => fa("매출대금입금", m2))) / sum(rev3);
      hInSales = rev * collect; hInOther = median(L3.map(m2 => fa("기타입금", m2)));
      hLaborC = labor; hDrug = a3(m2 => (fa("의약품", m2) || 0) + (fa("상품", m2) || 0)); hPromo = a3(m2 => fa("판촉비", m2)); hRefund = a3(m2 => (fa("환불", m2) || 0) - oneOffOf("환불", m2));
      hRent = a3(m2 => fa("지급임차료", m2)); hOpex = a3(m2 => fa("운영비", m2)); hMsoVat = msoFee * 1.1;
      hTax = hTaxLast && monthsBetween(hTaxLast, m) % 3 === 0 ? hTaxAmt : 0;
      const bl = bullets[m] || []; hRep = repAvg + sum(bl.map(x => x.bal));
      if (bl.length) bulletNote = monOf(m) + "월 " + bl.map(x => x.name + " 만기 " + Math.round(x.bal)).join(", ") + " 포함";
      if (P.newLoan && P.newLoan.from && m > P.newLoan.from) hRep += P.newLoan.monthly || 0;
      hIntC = a3(m2 => fa("이자비용", m2)); hDeposit = a3(m2 => fa("보증금", m2));
    }
    const newLoan = est && P.newLoan && P.newLoan.from === m ? (P.newLoan.amount || 0) : 0;
    hInOther += newLoan;
    const hIn = hInSales + hInOther;
    const base = hLaborC + hDrug + hPromo + hRefund + hRent + hOpex + hMsoVat + hTax + hRep + hIntC + hDeposit + draw;
    let pre = hB + hIn - base;
    if (est) { const backlog = Math.max(arPrev, 0); hMsoAdj = pre < P.floorH ? pre - P.floorH : Math.min(pre - P.floorH, backlog); }
    const hOut = base + hMsoAdj, hE = est ? pre - hMsoAdj : (fr("기말잔액", m) ?? pre);
    Object.entries({ hB, hIn, hInSales, hInOther, hOut, hLaborC, hDrug, hPromo, hRefund, hRent, hOpex, hMsoVat, hMsoAdj, hTax, hRep, hIntC, hDeposit, hDraw: draw, hDelta: hE - hB, hE, hFloor: P.floorH }).forEach(([k, v]) => put(k, i, v));
    if (bulletNote) S._bullet = bulletNote;

    /* 채권 · 차입금 */
    const arAcc = est || i === 1 ? msoFee * 1.1 : (h("MSO수수료", m) || 0) * 1.1;
    const arPay = est ? hMsoVat + hMsoAdj : hMsoVat;
    let arEnd;
    if (i === 0) { const accL = (h("MSO수수료", last) || 0) * 1.1, payL = fa("MSO수수료", last) || 0; arEnd = (ar.total ?? 0) - accL + payL; }
    else arEnd = arPrev + arAcc - arPay;
    arPrev = arEnd; put("ar", i, arEnd); put("arAcc", i, arAcc); put("arPay", i, arPay);
    const loanRep = hRep;
    const lEnd = i === 1 ? loanEnd : i === 0 ? loanEnd + (fa("차입금상환", last) || 0) : loanPrev - loanRep + newLoan;
    loanPrev = lEnd; put("loan", i, lEnd); put("loanNew", i, newLoan); put("loanRep", i, loanRep);

    /* MSO 자금 */
    const mB = i === 0 ? (mF.row["기초잔액"] || {})[m] : S.mE[i - 1];
    let mInFee, mInAdj = 0, mInOther, mLaborC, mWelf, mRentC, mAdVat, mTechAdj = 0, mFeesC, mIntC, mVat, mCit;
    const mOutRow = k => (mF.row["출금:" + k] || {})[m] || 0;
    if (!est) {
      mInFee = (mF.row["입금:MSO수수료"] || {})[m] || 0; mInOther = ((mF.row["입금:이자수익"] || {})[m] || 0) + ((mF.row["입금:기타"] || {})[m] || 0);
      mLaborC = mOutRow("인건비") + mOutRow("4대보험"); mWelf = mOutRow("법인카드") + mOutRow("복리후생비"); mRentC = mOutRow("지급임차료");
      mAdVat = mOutRow("광고선전비"); mFeesC = mOutRow("지급수수료") + mOutRow("통신비") + mOutRow("세금과공과") + mOutRow("소모품비");
      mIntC = mOutRow("이자비용"); mVat = mOutRow("부가세"); mCit = mOutRow("법인세");
    } else {
      const ma = k => avg(L3.map(m2 => (mF.row["출금:" + k] || {})[m2] || 0));
      mInFee = hMsoVat; mInAdj = hMsoAdj; mInOther = avg(L3.map(m2 => ((mF.row["입금:이자수익"] || {})[m2] || 0)));
      mLaborC = mLabor; mWelf = ma("법인카드") + ma("복리후생비"); mRentC = ma("지급임차료"); mAdVat = mAd * 1.1;
      mFeesC = ma("지급수수료") + ma("통신비") + ma("세금과공과") + ma("소모품비"); mIntC = 0;
      // 부가세: 1 · 4 · 7 · 10월에 직전 분기 (보수료 − 광고비 − 수수료) × 10%
      mVat = 0; if ([1, 4, 7, 10].includes(monOf(m))) { const q = [3, 2, 1].map(k => addM(m, -k)); mVat = Math.max(0, sum(q.map(qm => { const j = YM.indexOf(qm);
        const fe = j >= 0 ? S.mFee[j] : msoFeeRev(qm) || 0, ad = j >= 0 ? S.mAd[j] : ms("광고선전비", qm) || 0, fz = j >= 0 ? S.mFees[j] : ms("지급수수료", qm) || 0; return (fe - ad - fz) * 0.1; }))); }
      mCit = 0;
    }
    const mIn = mInFee + mInAdj + mInOther;
    const mBase = mLaborC + mWelf + mRentC + mAdVat + mFeesC + mIntC + mVat + mCit;
    const mPre = mB + mIn - mBase;
    if (est) { const backlog = Math.max(techPrev, 0); mTechAdj = mPre < P.floorM ? mPre - P.floorM : Math.min(mPre - P.floorM, backlog); }
    const mOut = mBase + mTechAdj, mE = est ? mPre - mTechAdj : ((mF.row["기말잔액"] || {})[m] ?? mPre);
    Object.entries({ mB, mIn, mInFee, mInAdj, mInOther, mOut, mLaborC, mWelf, mRentC, mAdVat, mTechAdj, mFeesC, mIntC, mVat, mCit, mDelta: mE - mB, mE, mFloor: P.floorM }).forEach(([k, v]) => put(k, i, v));

    /* 테크채무 */
    const techAcc = mAd * 1.1, techPay = mAdVat + mTechAdj;
    let tEnd; if (i === 0) { const t = ap.items.find(x => /테크랩스/.test(x.name)); const tL = t ? t.bal : (ap.total || 0);
      tEnd = tL - (ms("광고선전비", last) || 0) * 1.1 + ((mF.row["출금:광고선전비"] || {})[last] || 0); }
    else tEnd = techPrev + techAcc - techPay;
    techPrev = tEnd; put("tech", i, tEnd); put("techAcc", i, techAcc); put("techPay", i, techPay);
  }
  /* 가마감 열 채권: 명세서 잔액 + 보수표 차이 */
  /* 비교 지표 */
  const minMedOf = i => { // EBITDA − 인출금 − 이자 ≥ 0 이 되는 가장 작은 의료매출
    const varRate = rCogsM + rCard + rCounsel + rDoctor; const fixedPart = S.kx[i] - (S.med[i] * (1 - varRate) - S.msoFee[i]);
    for (let x = 200; x <= 3000; x += 0.5) if (fixedPart + x * (1 - varRate) - (fee(x) + (i >= 2 && i - 2 >= P.feeAdjFrom ? P.feeAdj / 100 * x : 0)) >= 0) return x;
    return null; };
  for (let i = 0; i < 8; i++) {
    const est = i >= 2; put("minMed", i, minMedOf(i));
    put("medA", i, est ? medA[i - 2] : null); put("medB", i, est ? medBv[i - 2] : null); put("bMinusA", i, est ? medBv[i - 2] - medA[i - 2] : null);
    put("medGap", i, est ? S.med[i] - S.minMed[i] : null); put("opCash", i, est ? S.ebitda[i] - S.int[i] : null);
    put("drawCap", i, est ? S.hMsoAdj[i] + S.hDraw[i] : null); put("drawAssumed", i, est ? S.hDraw[i] : null); put("drawGap", i, est ? S.hMsoAdj[i] : null);
  }

  /* 법인세 (MSO, 2026년분) · 보수율 인하 추천 */
  const yr = R.slice(0, 4);
  const citOf = base => { if (base <= 0) return 0; const t = base <= 200 ? base * 0.09 : base <= 20000 ? 18 + (base - 200) * 0.19 : 18 + 19800 * 0.19 + (base - 20000) * 0.21; return t * 1.1; }; // 지방세 10% 포함
  const msoYear = cut => { let s = 0; for (let k = 1; k <= 12; k++) { const m = yr + "-" + String(k).padStart(2, "0"); const i = YM.indexOf(m);
      let v = i >= 0 ? S.mOp[i] : m < YM[0] ? ((mPL.acc["영업이익"] || {})[m] || 0) : null; if (v == null) continue;
      if (i >= 2 && i - 2 >= P.feeAdjFrom) v -= cut / 100 * S.med[i] * (1 - rRoy); s += v; } return s; };
  const CUTS = [0, 1, 2, 3, 3.5, 4, 5, 6];
  const rec = CUTS.map(c => { const mm = [2, 3, 4, 5, 6, 7].map(i => S.mOp[i] - (i - 2 >= P.feeAdjFrom ? c / 100 * S.med[i] * (1 - rRoy) : 0));
    const hop = sum([2, 3, 4, 5, 6, 7].map(i => S.op[i] + (i - 2 >= P.feeAdjFrom ? c / 100 * S.med[i] : 0)));
    return { cut: c, tax: citOf(msoYear(c)), minMonthly: Math.min(...mm), mso6: sum(mm), hosp6: hop, ok: Math.min(...mm) > P.minMsoProfit }; });
  const okRec = rec.filter(r => r.ok); const pick = okRec.length ? okRec[okRec.length - 1].cut : 0;
  rec.forEach(r => r.pick = r.cut === pick && pick > 0);

  /* 6개월 합계와 비고 */
  const E = [2, 3, 4, 5, 6, 7];
  const T = k => sum(E.map(i => S[k][i]));
  const fx = (v, d = 1) => (v < 0 ? "−" : "") + Math.abs(v).toLocaleString("ko-KR", { minimumFractionDigits: d, maximumFractionDigits: d });
  const bonusM = E.filter(i => S.lBonus[i] > 0).map(i => MON[i] + " " + HOLIDAY[YM[i]] + " 상여 " + fx(S.lBonus[i])).join(" · ");
  const row = (t, l, k, tot, note) => [t, l, S[k].slice(), tot === undefined ? T(k) : tot, note || "", k];
  const ROWS = [
    ["g", "병원 손익"],
    ["t", "목표 매출", S.tgt.slice(), null, "퍼널 대시보드 총매출 목표" + (S.tgt.slice(3).some(v => v != null) ? "" : " · " + MON[3] + " 이후 미설정")],
    ["r", "목표 달성률", S.ach.slice(), null, "매출 ÷ 목표 (" + MON[2] + "은 추정)"],
    row("k", "매출", "rev"),
    row("s", "의료매출", "med", undefined, (P.mode === "B" ? "B 목표 기반" : "A 실적 기반") + " · 최근 3개월 " + Math.round(start) + "에서 출발"),
    row("s", "상품매출", "prod", undefined, "최근 3개월 평균"),
    row("k", "원가&판관비", "cost"),
    row("s", "매출원가", "cogs"),
    row("s2", "의료원가", "cogsM", undefined, "의료매출 × " + (rCogsM * 100).toFixed(1) + "%"),
    row("s2", "상품원가", "cogsP"),
    row("s", "인건비", "labor", undefined, [payMonth ? "급여대장 " + monOf(payMonth) + "월 기준" : "급여대장 없음 · 최근 월 인건비로 고정", bonusM].filter(Boolean).join(" · ")),
    row("s", "복리후생성 비용", "welfare", undefined, "1인 " + welfarePer.toFixed(2) + " × " + heads + "명 + 그 외 " + fx(welfareOther)),
    row("s", "건물관리비 등", "bldg", undefined, "최근 3개월 평균"),
    row("s", "MSO수수료 (보수료)", "msoFee", undefined, "보수표 구간 정액" + (P.feeAdj ? " " + (P.feeAdj > 0 ? "+" : "") + P.feeAdj + "%p" : "") + " · " + MON[1] + " 가마감도 보수표"),
    row("s", "카드수수료", "card", undefined, "매출 × " + (rCard * 100).toFixed(2) + "%"),
    row("s", "지급수수료 등", "fees", undefined, "최근 3개월 평균 (환자환불금 제외)"),
    row("s", "감가상각비", "dep"),
    row("k", "영업이익", "op"),
    row("k", "EBITDA", "ebitda"),
    row("s", "인출금", "draw", undefined, "자금 12개월 평균 (튀는 달 제외)"),
    row("s", "이자비용", "int", undefined, "명세서 차입금 이자"),
    row("kx", "EBITDA − 인출금 − 이자비용", "kx"),
    ["g", "병원 자금 (자금수지표)"],
    row("s0", "기초잔액", "hB", S.hB[2]),
    row("k1", "입금", "hIn"), row("s", "매출대금입금", "hInSales", undefined, "매출 × 수금률 " + (sum(L3.map(m2 => fa("매출대금입금", m2))) / sum(rev3)).toFixed(3)), row("s", "기타입금", "hInOther"),
    row("k1", "출금", "hOut"), row("s", "인건비", "hLaborC"), row("s", "의약품", "hDrug"), row("s", "판촉비", "hPromo"), row("s", "환불", "hRefund", undefined, refundOneOff > 0.05 ? "최근 3개월 평균 (일회성 합의금 " + fx(refundOneOff) + " 제외)" : "최근 3개월 평균"),
    row("s", "지급임차료", "hRent"), row("s", "운영비", "hOpex"), row("s", "MSO수수료 (VAT포함)", "hMsoVat"),
    row("s", "MSO 추가지급 (감액)", "hMsoAdj", undefined, "현금 하한 때문에 덜 낸 금액 → MSO채권"),
    row("s", "세금 (부가세)", "hTax", undefined, hTaxLast ? "최근 납부 " + monOf(hTaxLast) + "월부터 3개월 주기 · 평균 " + fx(hTaxAmt) : ""),
    row("s", "차입금상환", "hRep", undefined, "월 " + fx(repAvg) + " 스케줄" + (S._bullet ? " · " + S._bullet : "")), row("s", "이자비용", "hIntC"), row("s", "보증금", "hDeposit"), row("s", "인출금", "hDraw"),
    row("s0", "증감", "hDelta"), row("k", "기말잔액", "hE", S.hE[7], "하한 " + P.floorH + " 유지"), ["fl", "현금 하한", S.hFloor.slice(), null, ""],
    ["g", "MSO 손익"],
    row("k", "매출", "mRev"), row("s", "수수료매출 (보수료)", "mFee"), row("s", "기타매출", "mOther"),
    row("k", "판매비와관리비", "mSga"), row("s", "인건비", "mLabor"), row("s", "로열티", "mRoy", undefined, "보수료 × " + (rRoy * 100).toFixed(1) + "%"), row("s", "지급수수료", "mFees"),
    row("s", "건물관리·복리·감가", "mEtc"), row("s", "광고선전비 (테크랩스 등)", "mAd", undefined, fOK ? "마케팅비 역산" : "의료매출 비율"), row("k", "영업이익", "mOp"),
    ["g", "MSO 자금 (자금수지표)"],
    row("s0", "기초잔액", "mB", S.mB[2]), row("k1", "입금", "mIn"), row("s", "매출대금입금 (MSO수수료)", "mInFee"), row("s", "MSO 추가 (감액)", "mInAdj"), row("s", "기타입금", "mInOther"),
    row("k1", "출금", "mOut"), row("s", "인건비", "mLaborC"), row("s", "복리후생비", "mWelf"), row("s", "지급임차료", "mRentC"), row("s", "광고선전비 (VAT포함)", "mAdVat"),
    row("s", "테크 추가지급 (감액)", "mTechAdj", undefined, "MSO 현금 하한 → 테크채무"), row("s", "지급수수료", "mFeesC"), row("s", "이자비용", "mIntC"),
    row("s", "세금 (부가세)", "mVat", undefined, "1·4·7·10월 분기 납부"), row("s", "세금 (법인세)", "mCit", undefined, yr + "년분 " + fx(rec[0].tax) + " → " + (Number(yr) + 1) + ".4 납부"),
    row("s0", "증감", "mDelta"), row("k", "기말잔액", "mE", S.mE[7], "하한 " + P.floorM + " 유지"), ["fl", "현금 하한", S.mFloor.slice(), null, ""],
    ["g", "채권 · 채무"],
    row("kx", "MSO채권 기말 (병원 미지급)", "ar", S.ar[7], "병원이 아직 안 낸 MSO수수료 · " + MON[1] + "말 명세서 " + fx(ar.total || 0) + " + 가마감 차이"),
    row("s", "발생 (VAT포함)", "arAcc"), row("s", "지급 (병원 → MSO)", "arPay"),
    row("kx", "병원 차입금 기말 (단기+장기)", "loan", S.loan[7], (stl.items.length + ltl.items.length) + "건 만기 스케줄"),
    row("s", "신규 차입 (키인)", "loanNew"), row("s", "상환 (자금 차입금상환)", "loanRep"),
    row("kx", "테크채무 기말 (MSO 미지급)", "tech", S.tech[7], "MSO가 아직 안 낸 광고비"), row("s", "발생 (VAT포함)", "techAcc"), row("s", "지급 (MSO → 테크)", "techPay"),
    ["g", "비교 지표 (손익·자금에 연결하지 않음)"],
    row("s", "의료매출 A 실적 기반" + (P.mode === "A" ? " (적용)" : ""), "medA", undefined, "최근 3개월 실적에서 출발"),
    row("s", "의료매출 B 목표 기반" + (P.mode === "B" ? " (적용)" : ""), "medB", undefined, tgtR ? "보고월 목표 " + Math.round(tgtR) + " × 달성률 " + (achv * 100).toFixed(1) + "%" : "보고월 목표 없음"),
    row("s", "B − A", "bMinusA"),
    row("kx", "최소 필요 의료매출", "minMed", undefined, "EBITDA − 인출금 − 이자 ≥ 0 이 되는 매출"),
    row("s", "추정 의료매출 − 최소 필요", "medGap", undefined, E.filter(i => S.medGap[i] < 0).map(i => MON[i].replace("월", "")).join("·") ? E.filter(i => S.medGap[i] < 0).map(i => MON[i].replace("월", "")).join("·") + "월 미달" : "6개월 모두 충족"),
    row("s", "영업 창출 현금 (참고) = EBITDA − 이자", "opCash", undefined, "손익 기준"),
    row("kx", "인출 가능액 (자금)", "drawCap", undefined, "기초 + 입금 − 인출 외 지출 − 하한"),
    row("s", "가정 인출금", "drawAssumed"),
    row("s", "인출 과부족 = 인출 가능액 − 가정 인출금", "drawGap", undefined, "MSO채권이 쌓이는 것과 같은 그림"),
  ];
  /* 18개월 매출 추이 */
  const trend = []; for (let k = -11; k <= 6; k++) { const m = addM(last, k), i = YM.indexOf(m);
    trend.push({ ym: m, v: i >= 0 ? S.rev[i] : h("매출", m) ?? h("매출액", m) ?? null, t: tgtOf(m), min: i >= 2 ? S.minMed[i] : null, kind: k < 0 ? "a" : k === 0 ? "h" : "e" }); }

  /* 검증 */
  const near = (a, b2, tol) => a != null && b2 != null && Math.abs(a - b2) <= tol;
  const chk = [];
  const c0 = S.cost[0], plCost = (h("판매비와관리비", YM[0]) || 0) + (h("매출원가", YM[0]) || 0);
  chk.push([near(c0, plCost, 0.6), MON[0] + " 원가&판관비 계산 − PL: " + fx(c0 - plCost)]);
  chk.push([near(S.op[0], h("영업이익", YM[0]), 0.6), MON[0] + " 영업이익 계산 − PL: " + fx(S.op[0] - (h("영업이익", YM[0]) || 0))]);
  chk.push([near(S.mOp[0], ms("영업이익", YM[0]), 0.6), MON[0] + " MSO 영업이익 계산 − PL: " + fx(S.mOp[0] - (ms("영업이익", YM[0]) || 0))]);
  const fMk = fu("총마케팅비", last); chk.push([fMk != null, "퍼널 총마케팅비 (" + MON[1] + "): " + (fMk != null ? fx(fMk / MIO) : "없음")]);
  chk.push([pay.ok, "급여대장 " + (payMonth || "없음") + ": 합계 행만 읽음, 개인 정보 저장 안 함 · 재직 " + heads + "명"]);
  chk.push([payMonth === last, "급여대장 달 " + (payMonth || "없음") + " · 손익 마지막 달 " + last + (payMonth === last ? " (같음)" : " (다름)")]);
  chk.push([true, "월 추세율 " + fx(trendM * 100) + "% 적용 (계절 제외 최근 3M ÷ 그 전 3M)"]);
  chk.push([near(S.hE[1], fr("기말잔액", last), 0.6), MON[1] + " 병원 기말잔액 계산 − 자금수지표: " + fx(S.hE[1] - (fr("기말잔액", last) || 0))]);
  chk.push([true, "(참고) " + MON[0] + " 최소 필요 매출 " + Math.round(S.minMed[0]) + " · 실제 " + Math.round(S.med[0])]);
  W.forEach(w => chk.push([false, w]));

  return {
    ver: "calc-2", alt, altM, site: P.site, generatedAt: b.generated_at || null, opt: P, R, last, YM, MON, KIND, S, ROWS, trend, rec, pick, chk, warn: W,
    holiday: YM.map(m => HOLIDAY[m] || null), tgtMk: (() => { const g = fu("DB게더링비 목표", R); return g ? g / MIO + F.other * 1 : null; })(),
    tierTable: tier, fee, tierOf,
    seas: { raw, sap, start, baseSeas, trendM, level, months: E.map(i => YM[i]), medA, medB: medBv, tgtR, achv },
    ladder: fOK ? ladder(S.med[2]) : null, F, fOK, settle, adOf,
    labor: { fixed, nonPay, ot, rCounsel, rDoctor, bonusAmt, heads, welfarePer, welfareOther, welfareTot: welfarePer * heads + welfareOther, payMonth, refundOneOff },
    drawAvg, sched, repAvg, hTaxAmt, loanItems: stl.items.length + ltl.items.length,
    src: { arStmt: ar.total, techStmt: (ap.items.find(x => /테크랩스/.test(x.name)) || {}).bal ?? null, loanStmt: loanEnd },
  };
}
/* 근거 파일(칸)을 뺀 배포본. 그 칸에서 파일을 떼어 '자료 없음'으로 만든다(원본 배포본은 건드리지 않는다).
 * 검증 틀(/lab.html)의 '근거 파일 적용 · 미적용'이 쓴다. 한 파일을 두 칸이 나눠 써도 뺀 칸만 그 파일을 못 본다. */
function withoutSlots(b, ids) {
  const off = new Set(ids || []);
  if (!off.size) return b;
  return Object.assign({}, b, { slots: (b.slots || []).map(s => off.has(s.id)
    ? Object.assign({}, s, { status: "off", files: (s.files || []).map(f => ({ pattern: f.pattern, sheets: f.sheets })) }) : s) });
}
/* ---------- 표의 숫자 한 칸이 어떻게 나왔는지 (산식 문장 + 구성 숫자) ---------- */
const COMP = {
  rev: [["med", 1], ["prod", 1]],
  cogs: [["cogsM", 1], ["cogsP", 1]],
  cost: [["cogs", 1], ["labor", 1], ["welfare", 1], ["bldg", 1], ["msoFee", 1], ["card", 1], ["fees", 1], ["dep", 1]],
  op: [["rev", 1], ["cost", -1]], ebitda: [["op", 1], ["dep", 1]], kx: [["ebitda", 1], ["draw", -1], ["int", -1]],
  hIn: [["hInSales", 1], ["hInOther", 1]],
  hOut: [["hLaborC", 1], ["hDrug", 1], ["hPromo", 1], ["hRefund", 1], ["hRent", 1], ["hOpex", 1], ["hMsoVat", 1], ["hMsoAdj", 1], ["hTax", 1], ["hRep", 1], ["hIntC", 1], ["hDeposit", 1], ["hDraw", 1]],
  hDelta: [["hIn", 1], ["hOut", -1]], hE: [["hB", 1], ["hIn", 1], ["hOut", -1]],
  mRev: [["mFee", 1], ["mOther", 1]], mSga: [["mLabor", 1], ["mRoy", 1], ["mFees", 1], ["mEtc", 1], ["mAd", 1]], mOp: [["mRev", 1], ["mSga", -1]],
  mIn: [["mInFee", 1], ["mInAdj", 1], ["mInOther", 1]],
  mOut: [["mLaborC", 1], ["mWelf", 1], ["mRentC", 1], ["mAdVat", 1], ["mTechAdj", 1], ["mFeesC", 1], ["mIntC", 1], ["mVat", 1], ["mCit", 1]],
  mDelta: [["mIn", 1], ["mOut", -1]], mE: [["mB", 1], ["mIn", 1], ["mOut", -1]],
  medGap: [["med", 1], ["minMed", -1]], drawGap: [["drawCap", 1], ["drawAssumed", -1]], bMinusA: [["medB", 1], ["medA", -1]],
  opCash: [["ebitda", 1], ["int", -1]],
};
const NAMES = { med: "의료매출", prod: "상품매출", rev: "매출", cogs: "매출원가", cogsM: "의료원가", cogsP: "상품원가", labor: "인건비", welfare: "복리후생성 비용", bldg: "건물관리비 등",
  msoFee: "MSO수수료", card: "카드수수료", fees: "지급수수료 등", dep: "감가상각비", cost: "원가&판관비", op: "영업이익", ebitda: "EBITDA", draw: "인출금", int: "이자비용",
  kx: "EBITDA − 인출금 − 이자", hInSales: "매출대금입금", hInOther: "기타입금", hLaborC: "인건비", hDrug: "의약품", hPromo: "판촉비", hRefund: "환불", hRent: "지급임차료", hOpex: "운영비",
  hMsoVat: "MSO수수료(VAT)", hMsoAdj: "MSO 추가지급(감액)", hTax: "세금", hRep: "차입금상환", hIntC: "이자비용", hDeposit: "보증금", hDraw: "인출금", hIn: "입금", hOut: "출금", hB: "기초잔액", hE: "기말잔액", hDelta: "증감",
  mFee: "수수료매출", mOther: "기타매출", mRev: "매출", mLabor: "인건비", mRoy: "로열티", mFees: "지급수수료", mEtc: "건물관리·복리·감가", mAd: "광고선전비", mSga: "판매비와관리비", mOp: "영업이익",
  mInFee: "매출대금입금(MSO수수료)", mInAdj: "MSO 추가(감액)", mInOther: "기타입금", mIn: "입금", mLaborC: "인건비", mWelf: "복리후생비", mRentC: "지급임차료", mAdVat: "광고선전비(VAT)",
  mTechAdj: "테크 추가지급(감액)", mFeesC: "지급수수료", mIntC: "이자비용", mVat: "부가세", mCit: "법인세", mOut: "출금", mB: "기초잔액", mE: "기말잔액", mDelta: "증감",
  ar: "MSO채권", arAcc: "발생(VAT포함)", arPay: "지급", tech: "테크채무", techAcc: "발생(VAT포함)", techPay: "지급", loan: "차입금", loanNew: "신규 차입", loanRep: "상환",
  medA: "의료매출 A", medB: "의료매출 B", minMed: "최소 필요 의료매출", drawCap: "인출 가능액", drawAssumed: "가정 인출금" };
function explainCell(M, rowIdx, colIdx) {
  const r = M && M.ROWS && M.ROWS[rowIdx]; if (!r || r[0] === "g") return null;
  const [ty, label, vals, tot, note, k] = r;
  let section = ""; for (let i = 0; i <= rowIdx; i++) if (M.ROWS[i][0] === "g") section = M.ROWS[i][1];
  const isTot = colIdx === 8, i = isTot ? null : colIdx, est = !isTot && i >= 2;
  const S = M.S, f1 = v => (v == null || !isFinite(v) ? "–" : (v < 0 ? "−" : "") + Math.abs(v).toLocaleString("ko-KR", { minimumFractionDigits: 1, maximumFractionDigits: 1 }));
  const stage = isTot ? "6개월 합계" : M.KIND[i], monthLabel = isTot ? M.MON[2] + " ~ " + M.MON[7] : M.MON[i];
  const value = isTot ? tot : vals[i];
  const sea = M.seas, L = M.labor, F = M.F, opt = M.opt;
  let formula = "";
  if (isTot) formula = "추정 6개월(" + M.MON[2] + " ~ " + M.MON[7] + ") 칸의 합";
  else if (!est) formula = i === 0 ? "명세서·자금수지표의 실적 값 그대로" : "명세서·자금수지표의 가마감 값 (MSO수수료만 보수표로 다시 계산)";
  else {
    const cm = Number(M.YM[i].slice(5)), kk = i - 2;
    const byKey = {
      med: opt.mode === "B" ? "B 목표 기반 = A 값 × 목표 보정(보고월 목표 × 최근 달성률 ÷ 최근 3개월 평균)" :
        "최근 3개월 평균 " + f1(sea.start) + " ÷ 기준월 계절 " + sea.baseSeas.toFixed(3) + " × " + cm + "월 계절 " + (sea.sap[cm] ?? 1).toFixed(3) + " × 추세 " + Math.pow(1 + sea.trendM, kk + 1).toFixed(3),
      prod: "최근 3개월 평균", rev: "의료매출 + 상품매출",
      cogsM: "의료매출 × 최근 3개월 원가율", cogsP: "상품매출 × 최근 3개월 원가율",
      labor: "(고정급 " + f1(L.fixed) + " + 비급여 " + f1(L.nonPay) + " + 연장·포상 " + f1(L.ot) + " + 상담실장 인센 + 의료진 인센 + 명절 상여) × 조정계수 " + opt.kLabor + " + 직원 증감 " + opt.headDelta + "명 × 1인 " + opt.perHeadCost,
      welfare: "(1인당 " + f1(L.welfarePer) + " × " + (opt.heads ?? L.heads) + "명 + 그 외 " + f1(L.welfareOther) + ") × 조정계수 " + opt.kOther,
      bldg: "최근 3개월 평균 × 조정계수 " + opt.kOther, msoFee: "보수표 구간 정액" + (opt.feeAdj ? " " + (opt.feeAdj > 0 ? "+" : "") + opt.feeAdj + "%p × 의료매출" : "") + (opt.feeDiscount ? " × (1 − 인하율 " + opt.feeDiscount + "%)" : ""),
      card: "매출 × 최근 3개월 카드수수료율", fees: "최근 3개월 평균 × 조정계수 " + opt.kOther, dep: "최근 3개월 평균", draw: "자금 12개월 평균(튀는 달 제외)", int: "최근 3개월 평균",
      hIn: "매출 × 수금률 + 기타입금 중앙값 + 신규 차입", hMsoAdj: "현금이 하한 " + opt.floorH + "보다 모자라면 덜 낸 만큼(음수), 남으면 쌓인 채권 범위에서 더 냄",
      hE: "기초잔액 + 입금 − 출금 (하한 " + opt.floorH + " 유지)", mE: "기초잔액 + 입금 − 출금 (하한 " + opt.floorM + " 유지)",
      ar: "전월 채권 + 이달 발생(MSO수수료 × 1.1) − 이달 지급", tech: "전월 채무 + 이달 발생(광고선전비 × 1.1) − 이달 지급",
      mFee: "병원 보수료(보수표)", mRoy: "수수료매출 × 최근 3개월 로열티 비율", mAd: "퍼널 역산 마케팅비 × 광고선전비 환산 × 조정계수 " + opt.kAd,
      minMed: "EBITDA − 인출금 − 이자가 0 이상이 되는 가장 작은 의료매출", medGap: "추정 의료매출 − 최소 필요 의료매출", drawGap: "인출 가능액 − 가정 인출금",
    };
    formula = byKey[k] || (COMP[k] ? "구성 숫자의 합계(아래 표)" : "최근 3개월 실적에서 이어 추정" + (note ? " · " + note : ""));
  }
  const parts = [];
  if (COMP[k]) for (const [ck, sg] of COMP[k]) { const v = S[ck] ? S[ck][isTot ? 2 : i] : null; if (isTot) { const t = S[ck] ? [2, 3, 4, 5, 6, 7].reduce((a, j) => a + (S[ck][j] || 0), 0) : null; parts.push({ name: (sg < 0 ? "− " : "") + (NAMES[ck] || ck), value: t }); } else parts.push({ name: (sg < 0 ? "− " : "") + (NAMES[ck] || ck), value: v }); }
  if ((k === "hE" || k === "mE") && !isTot && i > 0) { /* 기초잔액은 전월 기말잔액 */ }
  if ((k === "ar" || k === "tech" || k === "loan") && !isTot && i > 0) parts.unshift({ name: "전월 " + (NAMES[k] || k), value: S[k][i - 1] });
  return { section, label, key: k || null, monthLabel, stage, value, formula, note: note || "", parts };
}
const api = { calc, addM, parsePL, parseFund, parsePayroll, withoutSlots, payMonthOf, explainCell, bestPL, bestFund };
if (typeof module !== "undefined" && module.exports) module.exports = api; else root.FPACalc = api;
})(typeof window !== "undefined" ? window : globalThis);

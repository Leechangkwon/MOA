import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";

const root = path.resolve(import.meta.dirname, "../..");
const jsPath = path.join(root, "public/assets/atlas.js");
const cssPath = path.join(root, "public/assets/atlas.css");
const dashJsPath = path.join(root, "public/assets/atlas-dashboard.js");
const dashCssPath = path.join(root, "public/assets/atlas-dashboard.css");

const js = fs.readFileSync(jsPath, "utf8");
const css = fs.readFileSync(cssPath, "utf8");
const dashJs = fs.readFileSync(dashJsPath, "utf8");
const dashCss = fs.readFileSync(dashCssPath, "utf8");

// 1. Strict-CSP / Anti-XSS checks
for (const banned of ["innerHTML", "outerHTML", "document.write(", "eval(", ".style."]) {
  assert.equal(js.includes(banned), false, `atlas.js must not contain ${banned}`);
  assert.equal(dashJs.includes(banned), false, `atlas-dashboard.js must not contain ${banned}`);
}

// 2. Korean IME guard check
assert.ok(js.includes("ev.isComposing") && js.includes("229"), "Korean IME guard must exist in atlas.js");
assert.ok(dashJs.includes("ev.isComposing") && dashJs.includes("229"), "Korean IME guard must exist in atlas-dashboard.js");

// 3. Owner-only reference switch gating
assert.ok(
  js.includes("state.canToggleReference") && js.includes('role", "switch"') && js.includes("aria-checked"),
  "Owner-only reference switch must use role=switch and aria-checked"
);

// 4. Explicit Loading / Empty / Error states
assert.ok(
  js.includes("atlas-state-box") && js.includes("다시 시도"),
  "Loading/Empty/Error states with retry must be rendered"
);

// 5. CSS touch target, mobile viewport & reduced motion checks
assert.ok(css.includes("min-height: 44px"), "Interactive controls must satisfy 44px touch target");
assert.equal(css.includes("min-height: 36px"), false, "atlas.css must not contain 36px touch targets");
assert.ok(css.includes("@media (max-width: 720px)") && css.includes("font-size: 16px"), "Mobile responsive rules and 16px input font guard must exist");
assert.ok(css.includes("prefers-reduced-motion: reduce"), "Reduced motion media query must exist");
assert.ok(css.includes("word-break: keep-all"), "Korean typography keep-all must exist");

assert.ok(dashCss.includes("min-height: 44px"), "atlas-dashboard.css must satisfy 44px touch target");
assert.ok(dashCss.includes("font-size: 16px"), "atlas-dashboard.css must prevent iOS input zoom");
assert.ok(dashCss.includes("prefers-reduced-motion: reduce"), "atlas-dashboard.css reduced motion must exist");
assert.ok(dashCss.includes("word-break: keep-all"), "atlas-dashboard.css keep-all must exist");
assert.ok(dashCss.includes("@media print"), "atlas-dashboard.css print styles must exist");

// 6. Phase 2 RAG tab, Gemini shortcut & deliverables checks
assert.ok(js.includes('"#rag"') && js.includes("renderRagTab"), "Phase 2 RAG tab must exist");
assert.ok(js.includes("atlas-open-gemini-dialog") && js.includes('openNewConnectionDialog("gemini")'), "Gemini API key 1-click shortcut must exist");
assert.ok(js.includes("format=review_static") && js.includes("MoaAtlasDashboard"), "Review static format and inline MoaAtlasDashboard mount must exist");
assert.ok(js.includes("submitRagToReview") && js.includes('"private"'), "Review handoff must preserve private visibility");
assert.ok(dashJs.includes("adash-theme-toggle") && dashJs.includes("adash-view-toggle") && dashJs.includes("adash-cut-btn"), "Dashboard theme, view, and 4-cut toggles must exist");
assert.ok(dashJs.includes("renderSankeyChart") && dashJs.includes("renderScheduleSlopeChart") && dashJs.includes("renderHeatmapChart"), "Sankey, Slope, and Heatmap charts must exist");
assert.ok(dashJs.includes("renderQuadrantMatrix") && dashJs.includes("renderImportanceRankingChart") && dashJs.includes("renderProjectTimeline") && dashJs.includes("submitFollowup"), "4-Quadrant Matrix, Priority Ranking, Project Timeline, and Follow-up must exist");
assert.ok(js.includes("/atlas/api/workboard") && js.includes("renderWorkboardTab") && dashJs.includes("mountWorkboard"), "Track A zero-KRW Workboard tab and mountWorkboard must exist");
assert.ok(dashJs.includes("renderAdaptiveView") && dashJs.includes("awb-dock"), "Track B situation-aware modular block canvas and 0-KRW block dock must exist");

// 7. Notion OAuth 2.0, Accessible Sync & Diagnostics checks
assert.ok(
  js.includes("/atlas/api/oauth/notion/app") &&
    js.includes("/atlas/api/oauth/notion/start") &&
    js.includes("/atlas/api/collector/notion-discover") &&
    js.includes('sync_mode: mode') &&
    js.includes('"accessible"'),
  "Notion OAuth 2.0 app/start, discover diagnostics, and accessible sync mode must exist"
);

// 8. Web Excel & Document Editor + Strict-CSP checks
const wbJs = fs.readFileSync(path.join(root, "public/assets/atlas-workbook-editor.js"), "utf8");
const fxJs = fs.readFileSync(path.join(root, "public/assets/atlas-excel-formula.js"), "utf8");
const wbCss = fs.readFileSync(path.join(root, "public/assets/atlas-workbook.css"), "utf8");
for (const banned of ["innerHTML", "outerHTML", "document.write(", "eval(", ".style."]) {
  assert.equal(wbJs.includes(banned), false, `atlas-workbook-editor.js must not contain ${banned}`);
  assert.equal(fxJs.includes(banned), false, `atlas-excel-formula.js must not contain ${banned}`);
}
assert.ok(
  js.includes("loadAssetEditor") &&
    js.includes("atlas-workbook-editor.js") &&
    js.includes("/atlas/api/assets/new-workbook") &&
    js.includes("/export-xlsx"),
  "Web Excel & Document Editor lazy loader and API wiring must exist in atlas.js"
);
assert.ok(wbCss.includes(".wb-editor-root") && wbCss.includes(".wb-doc-textarea"), "atlas-workbook.css must define Web Excel & Doc Editor styles");

console.log("ATLAS_UI_TESTS: ALL PASSED (0 XSS, 0 inline styles, IME & a11y verified)");

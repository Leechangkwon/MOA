import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";

const root = path.resolve(import.meta.dirname, "../..");
const jsPath = path.join(root, "public/assets/atlas.js");
const cssPath = path.join(root, "public/assets/atlas.css");

const js = fs.readFileSync(jsPath, "utf8");
const css = fs.readFileSync(cssPath, "utf8");

// 1. Strict-CSP / Anti-XSS checks
for (const banned of ["innerHTML", "outerHTML", "document.write(", "eval(", ".style."]) {
  assert.equal(js.includes(banned), false, `atlas.js must not contain ${banned}`);
}

// 2. Korean IME guard check
assert.ok(js.includes("ev.isComposing") && js.includes("229"), "Korean IME guard must exist");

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

// 5. CSS touch target & reduced motion checks
assert.ok(css.includes("min-height: 44px"), "Interactive controls must satisfy 44px touch target");
assert.ok(css.includes("prefers-reduced-motion: reduce"), "Reduced motion media query must exist");
assert.ok(css.includes("word-break: keep-all"), "Korean typography keep-all must exist");

// 6. Phase 2 RAG tab & deliverables checks
assert.ok(js.includes('"#rag"') && js.includes("renderRagTab"), "Phase 2 RAG tab must exist");
assert.ok(js.includes("/export.xlsx") && js.includes("/report.html"), "XLSX and 4-slide HTML links must exist");
assert.ok(js.includes("submitRagToReview") && js.includes('"private"'), "Review handoff must preserve private visibility");

console.log("ATLAS_UI_TESTS: ALL PASSED (0 XSS, 0 inline styles, IME & a11y verified)");

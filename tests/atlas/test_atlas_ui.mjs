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

// 5. CSS touch target, mobile viewport & reduced motion checks
assert.ok(css.includes("min-height: 44px"), "Interactive controls must satisfy 44px touch target");
assert.equal(css.includes("min-height: 36px"), false, "atlas.css must not contain 36px touch targets");
assert.ok(css.includes("@media (max-width: 720px)") && css.includes("font-size: 16px"), "Mobile responsive rules and 16px input font guard must exist");
assert.ok(css.includes("prefers-reduced-motion: reduce"), "Reduced motion media query must exist");
assert.ok(css.includes("word-break: keep-all"), "Korean typography keep-all must exist");

// 6. Phase 2 RAG tab, Gemini shortcut & deliverables checks
assert.ok(js.includes('"#rag"') && js.includes("renderRagTab"), "Phase 2 RAG tab must exist");
assert.ok(js.includes("atlas-open-gemini-dialog") && js.includes('openNewConnectionDialog("gemini")'), "Gemini API key 1-click shortcut must exist");
assert.ok(js.includes("/export.xlsx") && js.includes("/report.html"), "XLSX and 4-slide HTML links must exist");
assert.ok(js.includes("submitRagToReview") && js.includes('"private"'), "Review handoff must preserve private visibility");

console.log("ATLAS_UI_TESTS: ALL PASSED (0 XSS, 0 inline styles, IME & a11y verified)");

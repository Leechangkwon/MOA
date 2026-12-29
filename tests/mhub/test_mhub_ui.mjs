import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";

const root = path.resolve(import.meta.dirname, "../..");
const mhubJs = fs.readFileSync(path.join(root, "public/assets/mhub.js"), "utf8");
const mhubCss = fs.readFileSync(path.join(root, "public/assets/mhub.css"), "utf8");
const atlasJs = fs.readFileSync(path.join(root, "public/assets/atlas.js"), "utf8");

// 1. Strict CSP / Anti-XSS / Zero inline style checks
for (const banned of ["innerHTML", "outerHTML", "document.write(", "eval(", ".style."]) {
  assert.equal(mhubJs.includes(banned), false, `mhub.js must not contain ${banned}`);
}

// 2. Korean IME guard & visibilitychange poll pause
assert.ok(mhubJs.includes("ev.isComposing") && mhubJs.includes("229"), "Korean IME guard must exist in mhub.js");
assert.ok(mhubJs.includes("visibilitychange") && mhubJs.includes("document.hidden"), "visibilitychange poll pause must exist");

// 3. 4-Zone Unified Hub features, Executive Briefing & Atlas bridge
assert.ok(mhubJs.includes("mhub-stage--split"), "2-room split view must exist");
assert.ok(mhubJs.includes("openAtlasPickerDialog") && mhubJs.includes("/hub/api/atlas-search"), "Atlas document picker bridge must exist");
assert.ok(mhubJs.includes("openSaveToAtlasDialog") && mhubJs.includes("/hub/api/save-to-atlas"), "Save-to-Atlas bridge must exist");
assert.ok(mhubJs.includes("openConfigDialog") && mhubJs.includes("/hub/api/platforms/config"), "Iris & Telegram config dialog must exist");
assert.ok(mhubJs.includes("triggerMockIncoming") && mhubJs.includes("/hub/api/mock/incoming"), "Safe Mock simulator trigger must exist");
assert.ok(mhubJs.includes("renderBriefingDashboard") && mhubJs.includes("/hub/api/briefing"), "Real-time Executive Briefing Dashboard must exist");
assert.ok(mhubJs.includes("renderBriefingRooms") && mhubJs.includes("renderDraftQueueView"), "Per-room briefing & HITL draft approval queue must exist");
assert.ok(mhubJs.includes("renderCitationChips") && mhubJs.includes("/atlas/?asset="), "Clickable Notion/Sheets evidence citations must exist");
assert.ok(mhubJs.includes("runMessageCopilot") && mhubJs.includes("/hub/api/briefing/message-copilot"), "In-chat bubble copilot must exist");
assert.ok(mhubJs.includes("/hub/api/briefing/send-self") && mhubJs.includes("/approve-send"), "Self-chat safe preview and HITL approval send must exist");

// 4. Collector tab inside Atlas UI
assert.ok(atlasJs.includes("renderCollectorTab") && atlasJs.includes("/atlas/api/collector/upload"), "Collector tab and upload API must exist in atlas.js");
assert.ok(atlasJs.includes("openCollectorDeptDialog") && atlasJs.includes("/atlas/api/collector/departments"), "Department 1-root-1-dept editor must exist");

// 5. CSS accessibility & mobile guards
assert.ok(mhubCss.includes("min-height: 44px"), "mhub.css must satisfy 44px touch targets");
assert.ok(mhubCss.includes("@media (max-width: 900px)") && mhubCss.includes("font-size: 16px"), "mhub.css mobile layout & 16px input guard must exist");
assert.ok(mhubCss.includes("prefers-reduced-motion: reduce"), "mhub.css reduced motion must exist");
assert.ok(mhubCss.includes("word-break: keep-all"), "mhub.css Korean keep-all must exist");

console.log("MHUB_AND_COLLECTOR_UI_TESTS: ALL PASSED");

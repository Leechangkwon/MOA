(function () {
  "use strict";

  const SVG_NS = "http://www.w3.org/2000/svg";
  const THEME_KEY = "moa_adash_theme";

  const QUADRANT_META = {
    Q1_URGENT_PRECISE: { short: "Q1 최우선 집중", desc: "고속 × 고정확 (즉시 착수·이중검증)", tone: "brand" },
    Q2_DEEP_PRECISE: { short: "Q2 정밀 설계", desc: "여유 × 고정확 (사전 검증·서류 완성)", tone: "mid" },
    Q3_FAST_EXEC: { short: "Q3 빠른 실행", desc: "고속 × 표준정확 (신속 처리·공유)", tone: "warn" },
    Q4_PLANNED: { short: "Q4 계획 관리", desc: "여유 × 표준정확 (정기 점검)", tone: "muted" },
  };

  function el(tag, cls, text) {
    const n = document.createElement(tag);
    if (cls) n.className = cls;
    if (text !== undefined && text !== null) n.textContent = String(text);
    return n;
  }

  function svgEl(tag, attrs, text) {
    const n = document.createElementNS(SVG_NS, tag);
    if (attrs) {
      Object.keys(attrs).forEach(function (k) {
        n.setAttribute(k, String(attrs[k]));
      });
    }
    if (text !== undefined && text !== null) n.textContent = String(text);
    return n;
  }

  function clearNode(n) {
    while (n.firstChild) n.removeChild(n.firstChild);
  }

  function formatKrw(v) {
    return Number(v || 0).toLocaleString("ko-KR") + "원";
  }

  function parseIsoDateMs(iso) {
    if (!iso || typeof iso !== "string" || iso.length < 10) return null;
    const p = iso.slice(0, 10).split("-");
    if (p.length !== 3) return null;
    const y = Number(p[0]);
    const m = Number(p[1]);
    const d = Number(p[2]);
    if (!y || !m || !d) return null;
    return Date.UTC(y, m - 1, d);
  }

  function shortMmDd(iso) {
    if (!iso || iso.length < 10) return "-";
    return iso.slice(5, 10).replace("-", "/");
  }

  function inferFunctionalDept(t) {
    if (t.functional_dept) return t.functional_dept;
    const dc = t.dept_code || "";
    if (dc === "finance") return "재무 · 회계";
    if (dc === "marketing") return "마케팅 · 해외영업";
    if (dc === "hr") return "인사 · 조직/R&D";
    if (dc === "ops_support") return "기공소 · 운영지원";
    const cat = t.category || "";
    const title = t.title || "";
    const sum = t.summary_line || "";
    const asg = t.assignee || "";
    if (cat === "식약처 제조업허가" || asg.includes("메디행정사")) return "인허가 · 메디행정사";
    if (cat === "상표·특허 IP" || title.includes("상표") || title.includes("특허")) return "법무 · 상표/특허 IP";
    if (title.includes("재무") || title.includes("세금계산서") || title.includes("지급") || sum.includes("재무팀")) return "재무 · 정산 협업";
    if (title.includes("해외") || sum.includes("해외영업팀") || title.includes("회사소개서")) return "해외영업 · 마케팅";
    if (cat === "벤처확인·전담부서" || title.includes("인력") || title.includes("안전")) return "인사 · 조직/R&D";
    if (cat === "대표님 결정요청" || title.includes("[결정 요청]")) return "경영진 · 대표님 결정";
    return "전략기획실";
  }

  function hashTitle(str) {
    let h = 2166136261;
    for (let i = 0; i < str.length; i++) {
      h ^= str.charCodeAt(i);
      h = Math.imul(h, 16777619) >>> 0;
    }
    return h;
  }

  function enrichScheduleClientSide(report) {
    const sched = report && report.schedule;
    if (!sched) return;
    const anchorMs = parseIsoDateMs(sched.anchor_date || "2027-01-04") || Date.UTC(2027, 0, 4);
    const allLists = [sched.upcoming_tasks || [], sched.prior_tasks || []];
    allLists.forEach(function (arr) {
      arr.forEach(function (t) {
        t.functional_dept = inferFunctionalDept(t);
        if (!t.speed_score || !t.accuracy_score || !t.quadrant) {
          const endMs = parseIsoDateMs(t.due_end || t.due_start);
          const diff = endMs !== null ? Math.round((endMs - anchorMs) / 86400000) : 14;
          let sp = diff < 0 ? 92 : diff <= 2 ? 90 : diff <= 6 ? 80 : diff <= 13 ? 66 : diff <= 27 ? 48 : diff <= 55 ? 32 : 20;
          if ((t.priority || "").includes("높음")) sp += 6;
          if (t.status === "대표님 컨펌 대기") sp += 5;

          const baseMap = {
            "식약처 제조업허가": 84,
            "대표님 결정요청": 82,
            "상표·특허 IP": 80,
            "산업·수출바우처": 76,
            "벤처확인·전담부서": 74,
            "정부지원·창업패키지": 66,
            "인수인계·운영": 58,
          };
          let ac = baseMap[t.category] || 46;
          const txt = (t.title || "") + " " + (t.summary_line || "");
          if (/제출|계약|신고|허가|지급|세금|증빙|최종 검토|명부|승인/.test(txt)) ac += 9;
          if ((t.priority || "").includes("높음")) ac += 5;
          if ((t.predecessor_links || []).length > 0) ac += 4;
          if (/게스트|안내|초안|탐색|공고 확인/.test(t.title || "")) ac -= 12;

          const h = hashTitle(t.title || "");
          const jx = (h % 7) - 3;
          const jy = ((h >>> 4) % 7) - 3;
          t.speed_score = Math.max(12, Math.min(98, sp + jx));
          t.accuracy_score = Math.max(16, Math.min(98, ac + jy));
          t.importance_score = Math.max(10, Math.min(99, Math.round((t.speed_score * 52 + t.accuracy_score * 48) / 100)));
          if (t.speed_score >= 55 && t.accuracy_score >= 55) {
            t.quadrant = "Q1_URGENT_PRECISE";
            t.matrix_rationale = "마감 임박(속도 " + t.speed_score + ") + 공식 제출·인허가·의사결정 정확성(" + t.accuracy_score + ") 동시 필수";
          } else if (t.speed_score < 55 && t.accuracy_score >= 55) {
            t.quadrant = "Q2_DEEP_PRECISE";
            t.matrix_rationale = "기한 여유(속도 " + t.speed_score + ")가 있으나 서류·법무·허가 정확도(" + t.accuracy_score + ")가 핵심";
          } else if (t.speed_score >= 55) {
            t.quadrant = "Q3_FAST_EXEC";
            t.matrix_rationale = "신속 처리(속도 " + t.speed_score + ")가 중요한 단기 실행·협업 과업";
          } else {
            t.quadrant = "Q4_PLANNED";
            t.matrix_rationale = "중장기 계획 관리 과업(속도 " + t.speed_score + " · 정확성 " + t.accuracy_score + ")";
          }
        }
      });
    });

    const streams = (report.dashboard && report.dashboard.workstreams && report.dashboard.workstreams.length > 0)
      ? report.dashboard.workstreams
      : (sched.workstreams || []);
    const allTasks = (sched.prior_tasks || []).concat(sched.upcoming_tasks || []);
    streams.forEach(function (ws) {
      const related = allTasks.filter(function (t) { return t.category === ws.stream_name; });
      if (!ws.span_start || !ws.span_end) {
        let minD = "";
        let maxD = "";
        related.forEach(function (t) {
          [t.due_start, t.due_end].forEach(function (d) {
            if (d && d.length === 10) {
              if (!minD || d < minD) minD = d;
              if (!maxD || d > maxD) maxD = d;
            }
          });
        });
        ws.span_start = ws.span_start || minD;
        ws.span_end = ws.span_end || maxD;
      }
      if (!ws.functional_dept) {
        ws.functional_dept = related.length > 0 ? related[0].functional_dept : "전략기획실";
      }
      if (!ws.avg_importance) {
        const up = related.filter(function (t) { return (t.due_end || "") >= (sched.anchor_date || ""); });
        ws.avg_importance = up.length > 0
          ? Math.round(up.reduce(function (acc, t) { return acc + (t.importance_score || 50); }, 0) / up.length)
          : 55;
      }
    });
  }

  function mountDashboard(container, report, opts) {
    if (!container || !report) return;
    enrichScheduleClientSide(report);
    if (!Array.isArray(report.followups)) report.followups = [];

    const cfg = opts || {};
    const inline = Boolean(cfg.inline);
    const includeRef = Boolean(cfg.includeRef);
    const runId = cfg.runId || container.getAttribute("data-run-id") || "";
    const csrfToken = cfg.csrfToken || container.getAttribute("data-csrf") || "";
    const CHECK_KEY = "moa_adash_checks_" + String((report.title || "run").slice(0, 32));

    function readInitialTheme() {
      if (inline) {
        return document.documentElement.getAttribute("data-theme") || localStorage.getItem(THEME_KEY) || "light";
      }
      return localStorage.getItem(THEME_KEY) || "light";
    }

    function loadChecks() {
      try {
        return JSON.parse(localStorage.getItem(CHECK_KEY) || "{}");
      } catch (_e) {
        return {};
      }
    }

    const initialUpcoming = (report.schedule && report.schedule.upcoming_tasks) || [];
    const topInitTask = initialUpcoming.slice().sort(function (a, b) {
      return (b.importance_score || 0) - (a.importance_score || 0);
    })[0];

    const state = {
      cut: "ALL",
      dept: "ALL",
      category: "ALL",
      period: "ALL",
      quadrant: "ALL",
      search: "",
      viewMode: "summary",
      filtersCollapsed: false,
      timelineMode: "linked",
      collapsedProjects: {},
      selectedTaskId: topInitTask ? topInitTask.asset_public_id : "",
      followupInput: "",
      followupFocusTitle: "",
      followupBusy: false,
      followupError: "",
      theme: readInitialTheme(),
      checks: loadChecks(),
      statusMsg: "",
      useLegacy4Cut: !Boolean(report.adaptive_blocks),
      mountedBlocks: (report.adaptive_blocks && Array.isArray(report.adaptive_blocks.default_blocks) && report.adaptive_blocks.default_blocks.length > 0)
        ? report.adaptive_blocks.default_blocks.slice()
        : ["priority_top3", "sources_list"],
    };

    function saveChecks() {
      try {
        localStorage.setItem(CHECK_KEY, JSON.stringify(state.checks));
      } catch (_e) {
        /* ignore */
      }
    }

    function syncThemeAttr() {
      if (!inline) {
        document.body.classList.add("adash-standalone");
        document.documentElement.setAttribute("data-theme", state.theme);
      }
      container.setAttribute("data-adash-theme", state.theme);
    }

    function brandHex() { return state.theme === "dark" ? "#5eead4" : "#0f6a5c"; }
    function midHex() { return state.theme === "dark" ? "#14b8a6" : "#2a9582"; }
    function softHex() { return state.theme === "dark" ? "#2dd4bf" : "#7ecbb9"; }
    function warnHex() { return state.theme === "dark" ? "#fcd34d" : "#d97706"; }
    function mutedHex() { return state.theme === "dark" ? "#64748b" : "#94a3b8"; }
    function trackHex() { return state.theme === "dark" ? "#1e293b" : "#e2e8f0"; }
    function fgContrastHex() { return state.theme === "dark" ? "#042f2e" : "#ffffff"; }

    function heatHex(level) {
      const light = ["#e2e8f0", "#ccebe4", "#7ecbb9", "#2a9582", "#0f6a5c"];
      const dark = ["#1e293b", "#134e4a", "#0f766e", "#14b8a6", "#5eead4"];
      return state.theme === "dark" ? dark[Math.max(0, Math.min(4, level))] : light[Math.max(0, Math.min(4, level))];
    }

    function quadColor(q) {
      if (q === "Q1_URGENT_PRECISE") return brandHex();
      if (q === "Q2_DEEP_PRECISE") return midHex();
      if (q === "Q3_FAST_EXEC") return warnHex();
      return mutedHex();
    }

    function assetHref(uuid) {
      if (!uuid) return "/atlas/#explorer";
      return "/atlas/?asset=" + encodeURIComponent(uuid) + "&ref=" + (includeRef ? "1" : "0") + "#explorer";
    }

    function openAssetLink(ev, uuid) {
      if (inline && typeof cfg.onOpenAsset === "function" && uuid) {
        ev.preventDefault();
        cfg.onOpenAsset(uuid);
      }
    }

    function allScheduleTasks(sched) {
      return ((sched && sched.prior_tasks) || []).concat((sched && sched.upcoming_tasks) || []);
    }

    function computeFilteredTasks(sched, includePriorOverride) {
      const upcoming = (sched && sched.upcoming_tasks) || [];
      const prior = (sched && sched.prior_tasks) || [];
      const pool = includePriorOverride ? prior.concat(upcoming) : (state.period === "선행 (~1/3)" ? prior : upcoming);
      const q = state.search.trim().toLowerCase();
      return pool.filter(function (t) {
        if (state.dept !== "ALL" && t.functional_dept !== state.dept) return false;
        if (state.category !== "ALL" && t.category !== state.category) return false;
        if (state.quadrant !== "ALL" && t.quadrant !== state.quadrant) return false;
        if (!includePriorOverride && state.period !== "ALL" && state.period !== "선행 (~1/3)" && t.period_bucket !== state.period) return false;
        if (q) {
          const hay = [t.title, t.category, t.functional_dept, t.assignee, t.summary_line, (t.action_items || []).join(" ")]
            .join(" ")
            .toLowerCase();
          if (!hay.includes(q)) return false;
        }
        return true;
      });
    }

    function checklistStats(sched) {
      let total = 0;
      let done = 0;
      ((sched && sched.upcoming_tasks) || []).forEach(function (t) {
        (t.action_items || []).forEach(function (_act, idx) {
          total += 1;
          if (state.checks[t.asset_public_id + ":" + idx]) done += 1;
        });
      });
      return { total: total, done: done, pct: total > 0 ? Math.round((done / total) * 100) : 0 };
    }

    function buildProgressSvg(pct) {
      const clamped = Math.max(0, Math.min(100, Number(pct || 0)));
      const svg = svgEl("svg", { viewBox: "0 0 200 10", class: "adash-kpi__bar", role: "img", "aria-label": clamped + "%" });
      svg.appendChild(svgEl("rect", { x: 0, y: 0, width: 200, height: 10, rx: 5, fill: trackHex() }));
      if (clamped > 0) {
        svg.appendChild(svgEl("rect", { x: 0, y: 0, width: Math.max(8, Math.round(clamped * 2)), height: 10, rx: 5, fill: brandHex() }));
      }
      return svg;
    }

    async function submitFollowup(customQuestion) {
      const q = (customQuestion !== undefined ? customQuestion : state.followupInput).trim();
      if (!q || !runId || state.followupBusy) return;
      state.followupInput = q;
      state.followupBusy = true;
      state.followupError = "";
      render();
      try {
        const res = await fetch("/atlas/api/rag/runs/" + encodeURIComponent(runId) + "/followup", {
          method: "POST",
          credentials: "same-origin",
          headers: {
            "Content-Type": "application/json",
            Accept: "application/json",
            "X-CSRF-Token": csrfToken,
          },
          body: JSON.stringify({
            question: q,
            focus_task_title: state.followupFocusTitle || "",
            focus_dept: state.dept === "ALL" ? "" : state.dept,
            include_reference: includeRef,
          }),
        });
        const data = await res.json().catch(function () { return {}; });
        if (!res.ok) {
          throw new Error(data.error || "추가 질의 처리 실패 (HTTP " + res.status + ")");
        }
        if (Array.isArray(data.followups)) {
          report.followups = data.followups;
        } else if (data.followup) {
          report.followups.push(data.followup);
        }
        state.followupInput = "";
        state.followupBusy = false;
        state.statusMsg = "보고서 내 AI 추가 질의 결과가 반영·저장되었습니다.";
        render();
      } catch (err) {
        state.followupBusy = false;
        state.followupError = err.message || "추가 질의 중 오류가 발생했습니다.";
        render();
      }
    }

    function jumpToFollowupWithTask(task) {
      state.followupFocusTitle = task.title || "";
      state.followupInput = "'" + (task.title || "") + "' 과업의 세부 실행 체크리스트, 선행 조건, 리스크 대응 방안을 자세히 정리해 줘";
      if (state.cut !== "ALL" && state.cut !== "FOLLOWUP") {
        state.cut = "FOLLOWUP";
      }
      render();
      const target = document.getElementById("adash-followup-section");
      if (target && typeof target.scrollIntoView === "function") {
        target.scrollIntoView({ behavior: "smooth", block: "start" });
      }
    }

    function buildTaskInspectorCard(task, inspectorId) {
      const card = el("aside", "adash-inspector-card");
      card.id = inspectorId || "adash-task-inspector";
      if (!task) {
        card.appendChild(el("p", "adash-muted", "4분면의 점이나 타임라인 막대를 클릭하면 해당 업무의 상세 내용과 선행 일정을 바로 볼 수 있습니다."));
        return card;
      }
      const qm = QUADRANT_META[task.quadrant] || QUADRANT_META.Q4_PLANNED;
      const meta = el("div", "adash-task-meta");
      meta.appendChild(el("span", "adash-badge adash-badge--brand", qm.short));
      meta.appendChild(el("span", "adash-badge", task.functional_dept || "전략기획실"));
      meta.appendChild(el("span", "adash-badge", task.category || "기타"));
      meta.appendChild(el("span", task.is_urgent ? "adash-badge adash-badge--warn" : "adash-badge", task.status || "예정"));
      meta.appendChild(el("span", "adash-badge", task.due_raw || task.due_end || "-"));
      card.appendChild(meta);

      card.appendChild(el("h3", "adash-task-title", task.title));

      const scores = el("div", "adash-score-grid");
      [
        ["종합 중요도", (task.importance_score || 0) + "점", task.importance_score || 0],
        ["속도 요구도", (task.speed_score || 0) + "점", task.speed_score || 0],
        ["정확성 요구도", (task.accuracy_score || 0) + "점", task.accuracy_score || 0],
      ].forEach(function (it) {
        const b = el("div", "adash-score-box");
        b.appendChild(el("span", "adash-kpi__lbl", it[0]));
        b.appendChild(el("strong", "", it[1]));
        b.appendChild(buildProgressSvg(it[2]));
        scores.appendChild(b);
      });
      card.appendChild(scores);

      if (task.matrix_rationale) {
        card.appendChild(el("div", "adash-muted", "분류 근거: " + task.matrix_rationale));
      }
      if (task.summary_line) {
        card.appendChild(el("p", "adash-summary-text", task.summary_line));
      }

      if ((task.predecessor_links || []).length > 0) {
        const preBox = el("div", "adash-pre-box");
        preBox.appendChild(el("div", "adash-pre-title", "🔗 연관 이전 일정 (~1/3 선행 참고)"));
        const links = el("div", "adash-pre-links");
        task.predecessor_links.forEach(function (p) {
          const lbl = (p.due_end ? shortMmDd(p.due_end) + " " : "") + p.title + " [" + (p.status || "선행") + "]";
          if (p.asset_public_id) {
            const a = el("a", "adash-link-chip", lbl + " ↗");
            a.href = assetHref(p.asset_public_id);
            a.addEventListener("click", function (ev) { openAssetLink(ev, p.asset_public_id); });
            links.appendChild(a);
          } else {
            links.appendChild(el("span", "adash-badge", lbl));
          }
        });
        preBox.appendChild(links);
        card.appendChild(preBox);
      }

      const acts = task.action_items || [];
      if (acts.length > 0) {
        const list = el("div", "adash-checklist");
        acts.slice(0, 4).forEach(function (act, idx) {
          const key = task.asset_public_id + ":" + idx;
          const lbl = el("label", "adash-check-lbl");
          const cb = document.createElement("input");
          cb.type = "checkbox";
          cb.className = "adash-check-input";
          cb.checked = Boolean(state.checks[key]);
          const txt = el("span", cb.checked ? "adash-check-done" : "", act);
          cb.addEventListener("change", function () {
            state.checks[key] = cb.checked;
            saveChecks();
            render();
          });
          lbl.appendChild(cb);
          lbl.appendChild(txt);
          list.appendChild(lbl);
        });
        card.appendChild(list);
      }

      const foot = el("div", "adash-actions");
      if (runId) {
        const askBtn = el("button", "adash-btn adash-btn--primary", "💬 이 업무 AI 추가 질의");
        askBtn.type = "button";
        askBtn.addEventListener("click", function () { jumpToFollowupWithTask(task); });
        foot.appendChild(askBtn);
      }
      const openA = el("a", "adash-btn", "원문 인스펙터 ↗");
      openA.href = assetHref(task.asset_public_id);
      openA.addEventListener("click", function (ev) { openAssetLink(ev, task.asset_public_id); });
      foot.appendChild(openA);
      card.appendChild(foot);
      return card;
    }

    function renderHeader() {
      const card = el("header", "adash-card adash-header");
      const left = el("div");
      const modeLbl = report.ai_mode === "gemini_hybrid"
        ? "✨ Gemini AI 큐레이션 (" + (report.ai_model || "gemini") + ")"
        : "🧮 도메인 구조화 엔진";
      left.appendChild(el("p", "adash-kicker", "MOA DATA ATLAS · " + modeLbl));
      const dash = report.dashboard || {};
      left.appendChild(el("h1", "adash-title", dash.headline || report.title || "MOA AI 대시보드"));
      const subParts = [];
      if (report.intent && report.intent.raw_query) subParts.push("질의: " + report.intent.raw_query);
      if (report.schedule && report.schedule.anchor_date) subParts.push("기준일: " + report.schedule.anchor_date);
      left.appendChild(el("p", "adash-muted", subParts.join(" · ")));

      const acts = el("div", "adash-actions");
      if (inline && cfg.fullReportUrl) {
        const fullA = el("a", "adash-btn adash-btn--primary", "🖥 전체화면 대시보드 열기");
        fullA.href = cfg.fullReportUrl;
        fullA.target = "_blank";
        fullA.rel = "noopener noreferrer";
        acts.appendChild(fullA);
      }

      const themeBtn = el("button", "adash-btn", state.theme === "dark" ? "☀️ 라이트 모드" : "🌙 다크 모드");
      themeBtn.type = "button";
      themeBtn.id = "adash-theme-toggle";
      themeBtn.addEventListener("click", function () {
        state.theme = state.theme === "dark" ? "light" : "dark";
        localStorage.setItem(THEME_KEY, state.theme);
        render();
      });

      const viewBtn = el("button", "adash-btn", state.viewMode === "summary" ? "🔍 상세 보기" : "📋 요약 보기");
      viewBtn.type = "button";
      viewBtn.id = "adash-view-toggle";
      viewBtn.setAttribute("aria-pressed", state.viewMode === "detail" ? "true" : "false");
      viewBtn.addEventListener("click", function () {
        state.viewMode = state.viewMode === "summary" ? "detail" : "summary";
        render();
      });

      const copyBtn = el("button", "adash-btn", "💬 카톡 요약 복사");
      copyBtn.type = "button";
      copyBtn.addEventListener("click", async function () {
        try {
          await navigator.clipboard.writeText(report.kakao_summary || "");
          state.statusMsg = "카톡 공유용 요약이 복사되었습니다.";
        } catch (_e) {
          state.statusMsg = "아래 카톡 요약 상자에서 직접 복사하세요.";
        }
        render();
      });

      acts.appendChild(themeBtn);
      acts.appendChild(viewBtn);
      acts.appendChild(copyBtn);

      if (cfg.xlsxUrl) {
        const xlsxA = el("a", "adash-btn", "📥 Excel(.xlsx)");
        xlsxA.href = cfg.xlsxUrl;
        acts.appendChild(xlsxA);
      }
      if (inline && typeof cfg.onSubmitReview === "function") {
        const revBtn = el("button", "adash-btn", "📤 문서 리뷰 상신");
        revBtn.type = "button";
        revBtn.addEventListener("click", cfg.onSubmitReview);
        acts.appendChild(revBtn);
      }
      if (!inline) {
        const printBtn = el("button", "adash-btn adash-btn--primary", "🖨 PDF 저장 / 인쇄");
        printBtn.type = "button";
        printBtn.addEventListener("click", function () { window.print(); });
        const backA = el("a", "adash-btn", "← 데이터 지도");
        backA.href = "/atlas/#rag";
        acts.appendChild(printBtn);
        acts.appendChild(backA);
      }

      card.appendChild(left);
      card.appendChild(acts);
      return card;
    }

    function renderControls(isSchedule, isMetric, sched, agg) {
      const box = el("section", "adash-card adash-controls");

      const topBar = el("div", "adash-controls__top");
      topBar.appendChild(
        el("span", "adash-badge", "필터 · 부서: " + state.dept + " · 갈래: " + state.category + " · 시기: " + state.period)
      );
      const toggleBtn = el(
        "button",
        "adash-btn",
        state.filtersCollapsed ? "🔽 상세 필터 펼치기" : "🔼 상세 필터 접기"
      );
      toggleBtn.type = "button";
      toggleBtn.id = "adash-filter-collapse-toggle";
      toggleBtn.setAttribute("aria-expanded", state.filtersCollapsed ? "false" : "true");
      toggleBtn.addEventListener("click", function () {
        state.filtersCollapsed = !state.filtersCollapsed;
        render();
      });
      topBar.appendChild(toggleBtn);
      box.appendChild(topBar);

      const cutRow = el("div", "adash-pill-row");
      [
        ["ALL", "전체 대시보드"],
        ["CUT1", "1컷 · KPI·브리핑"],
        ["CUT2", "2컷 · 우선순위·4분면·차트"],
        ["CUT3", "3컷 · 날짜별 타임라인"],
        ["CUT4", "4컷 · 실행카드·부서·근거"],
        ["FOLLOWUP", "💬 AI 추가 질의 (" + (report.followups || []).length + ")"],
      ].forEach(function (pair) {
        const cb = el("button", "adash-pill-btn adash-cut-btn", pair[1]);
        cb.type = "button";
        cb.setAttribute("aria-pressed", state.cut === pair[0] ? "true" : "false");
        cb.addEventListener("click", function () {
          state.cut = pair[0];
          render();
        });
        cutRow.appendChild(cb);
      });
      box.appendChild(cutRow);

      const body = el("div", "adash-controls__body");
      body.hidden = state.filtersCollapsed;

      if (isSchedule && sched) {
        // Department Filter Row
        const deptCounts = {};
        (sched.upcoming_tasks || []).forEach(function (t) {
          const d = t.functional_dept || "전략기획실";
          deptCounts[d] = (deptCounts[d] || 0) + 1;
        });
        const deptRow = el("div", "adash-pill-row");
        deptRow.setAttribute("data-filter-group", "dept");
        const allDeptBtn = el("button", "adash-pill-btn", "전체 부서 (" + (sched.upcoming_tasks || []).length + ")");
        allDeptBtn.type = "button";
        allDeptBtn.setAttribute("aria-pressed", state.dept === "ALL" ? "true" : "false");
        allDeptBtn.addEventListener("click", function () { state.dept = "ALL"; render(); });
        deptRow.appendChild(allDeptBtn);
        Object.keys(deptCounts).forEach(function (d) {
          const b = el("button", "adash-pill-btn", d + " (" + deptCounts[d] + ")");
          b.type = "button";
          b.setAttribute("aria-pressed", state.dept === d ? "true" : "false");
          b.addEventListener("click", function () {
            state.dept = state.dept === d ? "ALL" : d;
            render();
          });
          deptRow.appendChild(b);
        });
        body.appendChild(deptRow);

        // Category / Project Filter Row
        const catCounts = {};
        (sched.upcoming_tasks || []).forEach(function (t) {
          catCounts[t.category] = (catCounts[t.category] || 0) + 1;
        });
        const catRow = el("div", "adash-pill-row");
        catRow.setAttribute("data-filter-group", "category");
        const allBtn = el("button", "adash-pill-btn", "전체 프로젝트 (" + (sched.upcoming_tasks || []).length + ")");
        allBtn.type = "button";
        allBtn.setAttribute("aria-pressed", state.category === "ALL" ? "true" : "false");
        allBtn.addEventListener("click", function () { state.category = "ALL"; render(); });
        catRow.appendChild(allBtn);
        Object.keys(catCounts).forEach(function (cat) {
          const b = el("button", "adash-pill-btn", cat + " (" + catCounts[cat] + ")");
          b.type = "button";
          b.setAttribute("aria-pressed", state.category === cat ? "true" : "false");
          b.addEventListener("click", function () {
            state.category = state.category === cat ? "ALL" : cat;
            render();
          });
          catRow.appendChild(b);
        });
        body.appendChild(catRow);

        // Period Filter Row
        const perRow = el("div", "adash-pill-row");
        [
          ["ALL", "전체 시기"],
          ["선행 (~1/3)", "🔗 선행 (~1/3 · " + ((sched.prior_tasks || []).length) + "건)"],
          ["1월 1주차 (~1/10)", "🔥 1월 1주차 (~1/10)"],
          ["1월 2주차 (1/11~17)", "1월 2주차 (1/11~17)"],
          ["1월 하순 (1/18~31)", "1월 하순 (1/18~31)"],
          ["2027-02", "2월"],
          ["2027-03 이후", "3월 이후"],
        ].forEach(function (pair) {
          const pb = el("button", "adash-pill-btn", pair[1]);
          pb.type = "button";
          pb.setAttribute("aria-pressed", state.period === pair[0] ? "true" : "false");
          pb.addEventListener("click", function () {
            state.period = state.period === pair[0] ? "ALL" : pair[0];
            render();
          });
          perRow.appendChild(pb);
        });
        body.appendChild(perRow);
      } else if (isMetric && agg) {
        const yrRow = el("div", "adash-pill-row");
        const allY = el("button", "adash-pill-btn", "전체 연도");
        allY.type = "button";
        allY.setAttribute("aria-pressed", state.period === "ALL" ? "true" : "false");
        allY.addEventListener("click", function () { state.period = "ALL"; render(); });
        yrRow.appendChild(allY);
        (agg.annual_rollups || []).forEach(function (y) {
          const b = el("button", "adash-pill-btn", y.year + "년 (" + y.covered_months_count + "개월)");
          b.type = "button";
          b.setAttribute("aria-pressed", state.period === y.year ? "true" : "false");
          b.addEventListener("click", function () {
            state.period = state.period === y.year ? "ALL" : y.year;
            render();
          });
          yrRow.appendChild(b);
        });
        body.appendChild(yrRow);
      }

      const sRow = el("div", "adash-search-row");
      const sIn = el("input", "adash-input");
      sIn.type = "search";
      sIn.placeholder = isSchedule ? "과업명 · 부서 · 담당 주체 · 선행 일정 검색…" : "월 · 항목 · 출처 검색…";
      sIn.value = state.search;
      let composing = false;
      sIn.addEventListener("compositionstart", function () { composing = true; });
      sIn.addEventListener("compositionend", function () {
        composing = false;
        state.search = sIn.value;
        renderTier4Only();
      });
      sIn.addEventListener("input", function () {
        if (composing) return;
        state.search = sIn.value;
        renderTier4Only();
      });
      sIn.addEventListener("keydown", function (ev) {
        if (ev.isComposing || ev.keyCode === 229) return;
        if (ev.key === "Enter") {
          state.search = sIn.value;
          render();
        }
      });
      sRow.appendChild(sIn);

      if (state.dept !== "ALL" || state.category !== "ALL" || state.period !== "ALL" || state.quadrant !== "ALL" || state.search || state.cut !== "ALL") {
        const resetBtn = el("button", "adash-btn", "필터 초기화");
        resetBtn.type = "button";
        resetBtn.addEventListener("click", function () {
          state.dept = "ALL";
          state.category = "ALL";
          state.period = "ALL";
          state.quadrant = "ALL";
          state.search = "";
          state.cut = "ALL";
          render();
        });
        sRow.appendChild(resetBtn);
      }
      body.appendChild(sRow);
      box.appendChild(body);
      return box;
    }

    function renderTier1(isSchedule, isMetric, sched, agg, dash) {
      const frag = document.createDocumentFragment();
      const kpiGrid = el("section", "adash-kpis");
      const kpiItems = [];
      if (isSchedule && sched) {
        const upCnt = (sched.upcoming_tasks || []).length;
        const q1Cnt = (sched.upcoming_tasks || []).filter(function (t) { return t.quadrant === "Q1_URGENT_PRECISE"; }).length;
        const preCnt = (sched.prior_tasks || []).length;
        const preDone = (sched.prior_tasks || []).filter(function (p) {
          return p.status === "완료" || p.status === "컨펌 완료/결과 정리";
        }).length;
        const q1Pct = upCnt > 0 ? Math.round((q1Cnt / upCnt) * 100) : 0;
        const prePct = preCnt > 0 ? Math.round((preDone / preCnt) * 100) : 100;
        const chk = checklistStats(sched);
        kpiItems.push(["1/4 이후 예정·진행", upCnt + "건", "기준일 " + (sched.anchor_date || "-"), 100]);
        kpiItems.push(["Q1 최우선 (고속×고정확)", q1Cnt + "건", "전체의 " + q1Pct + "% 즉시 집중", q1Pct]);
        kpiItems.push(["연관 선행 일정 (~1/3)", preCnt + "건", "완료 " + preDone + "건 · 컨펌 " + ((sched.pending_decisions || []).length) + "건", prePct]);
        kpiItems.push(["실행 체크리스트 진척률", chk.pct + "%", chk.done + " / " + chk.total + "개 완료 (클릭 저장)", chk.pct]);
      } else if (isMetric && agg) {
        const exp = (report.intent && report.intent.expected_months) || [];
        const miss = (agg.missing_months || []).length;
        const covPct = exp.length > 0 ? Math.round(((exp.length - miss) / exp.length) * 100) : 100;
        kpiItems.push(["확정 병합 합계", formatKrw(agg.grand_total_krw), (agg.total_aligned_rows || 0) + "행 합산", 100]);
        kpiItems.push(["연도별 추이", ((agg.annual_rollups || []).length) + "개 연도", "결정론적 정산", 100]);
        kpiItems.push(["기간 데이터 확보율", covPct + "%", "미확보 " + miss + "개월", covPct]);
        kpiItems.push(["참조 원천", ((report.citations || []).length) + "건", report.ai_mode || "deterministic", 100]);
      } else {
        kpiItems.push(["분석 주제", (report.intent && report.intent.target_label) || "종합 요약", "문서 기반", 100]);
        kpiItems.push(["참조 문서", ((report.citations || []).length) + "건", "근거 연결", 100]);
        kpiItems.push(["부서/도메인", ((dash.dept_domains || []).length) + "개", "현황 정리", 100]);
        kpiItems.push(["AI 큐레이션", report.ai_mode === "gemini_hybrid" ? "Gemini 활성" : "구조화 엔진", report.ai_model || "-", 100]);
      }

      kpiItems.forEach(function (it) {
        const c = el("article", "adash-card adash-kpi");
        c.appendChild(el("span", "adash-kpi__lbl", it[0]));
        c.appendChild(el("strong", "adash-kpi__val", it[1]));
        c.appendChild(el("span", "adash-kpi__sub", it[2]));
        c.appendChild(buildProgressSvg(it[3]));
        kpiGrid.appendChild(c);
      });
      frag.appendChild(kpiGrid);

      const briefGrid = el("section", "adash-brief-grid");
      const execCard = el("article", "adash-card");
      execCard.appendChild(el("h2", "adash-sec-title", "1단(1컷) · AI 핵심 경영 브리핑"));
      execCard.appendChild(el("p", "adash-summary-text", dash.executive_summary || ""));
      if ((dash.key_takeaways || []).length > 0) {
        const list = el("div", "adash-takeaway-list");
        dash.key_takeaways.forEach(function (k, idx) {
          const item = el("div", "adash-takeaway-item");
          item.appendChild(el("span", "adash-badge adash-badge--brand", String(idx + 1)));
          item.appendChild(el("span", "", k));
          list.appendChild(item);
        });
        execCard.appendChild(list);
      }
      const kkCard = el("article", "adash-card");
      kkCard.appendChild(el("h2", "adash-sec-title", "카톡 보고 요약 (3~4줄)"));
      kkCard.appendChild(el("pre", "adash-pre", report.kakao_summary || ""));
      briefGrid.appendChild(execCard);
      briefGrid.appendChild(kkCard);
      frag.appendChild(briefGrid);
      return frag;
    }

    // NEW: Importance Priority Ranking Bar Graph (Top 10)
    function renderImportanceRankingChart(sched) {
      const card = el("article", "adash-card adash-chart-card--wide");
      card.appendChild(el("h2", "adash-sec-title", "2단(2컷) · 업무 중요도별 우선순위 TOP 10 그래프 (막대 클릭 시 상세 확인)"));
      const tasks = computeFilteredTasks(sched, false)
        .slice()
        .sort(function (a, b) {
          return (b.importance_score || 0) - (a.importance_score || 0) || (a.due_end || "").localeCompare(b.due_end || "");
        })
        .slice(0, 10);

      if (tasks.length === 0) {
        card.appendChild(el("p", "adash-muted", "현재 필터에 해당하는 예정 과업이 없습니다."));
        return card;
      }

      const rowH = 34;
      const svgH = 26 + tasks.length * rowH;
      const svg = svgEl("svg", { viewBox: "0 0 840 " + svgH, class: "adash-svg", role: "img", "aria-label": "업무 중요도별 우선순위 그래프" });

      tasks.forEach(function (t, idx) {
        const y = 14 + idx * rowH;
        const isSel = state.selectedTaskId === t.asset_public_id;
        const g = svgEl("g", { class: "adash-svg-clickable" });
        g.addEventListener("click", function () {
          state.selectedTaskId = t.asset_public_id;
          render();
        });
        if (isSel) {
          g.appendChild(svgEl("rect", { x: 0, y: y - 4, width: 840, height: 30, rx: 6, fill: heatHex(1) }));
        }
        const rankTxt = "#" + (idx + 1) + " " + (t.title || "").slice(0, 22) + ((t.title || "").length > 22 ? "…" : "");
        g.appendChild(svgEl("text", { x: 8, y: y + 15, class: "adash-svg-label" }, rankTxt));
        const bw = Math.max(16, Math.round(((t.importance_score || 50) / 100) * 340));
        g.appendChild(svgEl("rect", { x: 310, y: y + 2, width: 340, height: 18, rx: 5, fill: trackHex() }));
        g.appendChild(svgEl("rect", { x: 310, y: y + 2, width: bw, height: 18, rx: 5, fill: quadColor(t.quadrant) }));
        const qShort = (QUADRANT_META[t.quadrant] && QUADRANT_META[t.quadrant].short) || "Q4";
        g.appendChild(svgEl("text", { x: 660, y: y + 15, class: "adash-svg-sub" }, (t.importance_score || 0) + "점 · " + qShort + " · " + shortMmDd(t.due_end)));
        svg.appendChild(g);
      });

      const wrap = el("div", "adash-svg-wrap");
      wrap.appendChild(svg);
      card.appendChild(wrap);
      return card;
    }

    // NEW: Interactive Speed x Accuracy 4-Quadrant Correlation Scatter + Detail Panel
    function renderQuadrantMatrix(sched) {
      const card = el("article", "adash-card adash-chart-card--wide");
      card.appendChild(el("h2", "adash-sec-title", "속도 × 정확성 4분면 상관관계표 (각 점을 클릭해 업무 상세 파악)"));

      const qBar = el("div", "adash-pill-row");
      [
        ["ALL", "전체 4분면"],
        ["Q1_URGENT_PRECISE", "Q1 최우선 집중 (고속×고정확)"],
        ["Q2_DEEP_PRECISE", "Q2 정밀 설계 (여유×고정확)"],
        ["Q3_FAST_EXEC", "Q3 빠른 실행 (고속×표준)"],
        ["Q4_PLANNED", "Q4 계획 관리 (여유×표준)"],
      ].forEach(function (pair) {
        const b = el("button", "adash-pill-btn", pair[1]);
        b.type = "button";
        b.setAttribute("aria-pressed", state.quadrant === pair[0] ? "true" : "false");
        b.addEventListener("click", function () {
          state.quadrant = state.quadrant === pair[0] ? "ALL" : pair[0];
          render();
        });
        qBar.appendChild(b);
      });
      card.appendChild(qBar);

      const tasks = computeFilteredTasks(sched, false);
      let selectedTask = allScheduleTasks(sched).find(function (t) { return t.asset_public_id === state.selectedTaskId; });
      if (!selectedTask && tasks.length > 0) {
        selectedTask = tasks.slice().sort(function (a, b) { return (b.importance_score || 0) - (a.importance_score || 0); })[0];
        state.selectedTaskId = selectedTask.asset_public_id;
      }

      const split = el("div", "adash-quad-split");
      const plotX = 58;
      const plotY = 26;
      const plotW = 580;
      const plotH = 340;
      const midX = plotX + plotW * 0.55;
      const midY = plotY + plotH * 0.45;
      const svg = svgEl("svg", { viewBox: "0 0 680 420", class: "adash-svg adash-svg--quad", role: "img", "aria-label": "속도와 정확성 4분면 상관관계표" });

      // Quadrant tint boxes
      svg.appendChild(svgEl("rect", { x: midX, y: plotY, width: plotX + plotW - midX, height: midY - plotY, fill: heatHex(1), "fill-opacity": "0.55" }));
      svg.appendChild(svgEl("rect", { x: plotX, y: plotY, width: midX - plotX, height: midY - plotY, fill: heatHex(1), "fill-opacity": "0.22" }));
      svg.appendChild(svgEl("rect", { x: midX, y: midY, width: plotX + plotW - midX, height: plotY + plotH - midY, fill: warnHex(), "fill-opacity": "0.1" }));
      svg.appendChild(svgEl("rect", { x: plotX, y: midY, width: midX - plotX, height: plotY + plotH - midY, fill: trackHex(), "fill-opacity": "0.35" }));

      // Outer border & 55/55 midpoint axes
      svg.appendChild(svgEl("rect", { x: plotX, y: plotY, width: plotW, height: plotH, rx: 8, fill: "none", stroke: mutedHex(), "stroke-width": 1.2 }));
      svg.appendChild(svgEl("line", { x1: midX, y1: plotY, x2: midX, y2: plotY + plotH, stroke: brandHex(), "stroke-dasharray": "5 4", "stroke-width": 1.5 }));
      svg.appendChild(svgEl("line", { x1: plotX, y1: midY, x2: plotX + plotW, y2: midY, stroke: brandHex(), "stroke-dasharray": "5 4", "stroke-width": 1.5 }));

      // Quadrant corner labels
      svg.appendChild(svgEl("text", { x: plotX + plotW - 10, y: plotY + 20, "text-anchor": "end", class: "adash-svg-label" }, "Q1 최우선 집중 (고속×고정확)"));
      svg.appendChild(svgEl("text", { x: plotX + 10, y: plotY + 20, class: "adash-svg-label" }, "Q2 정밀 설계 (여유×고정확)"));
      svg.appendChild(svgEl("text", { x: plotX + plotW - 10, y: plotY + plotH - 10, "text-anchor": "end", class: "adash-svg-sub" }, "Q3 빠른 실행 (고속×표준)"));
      svg.appendChild(svgEl("text", { x: plotX + 10, y: plotY + plotH - 10, class: "adash-svg-sub" }, "Q4 계획 관리 (여유×표준)"));

      // Axis labels
      svg.appendChild(svgEl("text", { x: plotX + plotW / 2, y: 404, "text-anchor": "middle", class: "adash-svg-label" }, "속도 요구도 (마감 임박 · 처리 속도 →)"));
      svg.appendChild(svgEl("text", { x: 18, y: plotY + plotH / 2, "text-anchor": "middle", transform: "rotate(-90 18 " + (plotY + plotH / 2) + ")", class: "adash-svg-label" }, "정확성 요구도 (인허가·재무·검증 ↑)"));

      // Plot clickable dots
      tasks.forEach(function (t, idx) {
        const cx = plotX + ((t.speed_score || 50) / 100) * plotW;
        const cy = plotY + plotH - ((t.accuracy_score || 50) / 100) * plotH;
        const r = Math.max(7, Math.min(13, 6 + Math.round((t.importance_score || 50) / 18)));
        const isSel = selectedTask && selectedTask.asset_public_id === t.asset_public_id;
        const g = svgEl("g", { class: "adash-svg-clickable adash-quad-dot", "data-task-id": t.asset_public_id, role: "button", tabindex: "0" });
        g.appendChild(svgEl("title", {}, t.title + " (속도 " + t.speed_score + ", 정확성 " + t.accuracy_score + ", 중요도 " + t.importance_score + ")"));
        g.addEventListener("click", function () {
          state.selectedTaskId = t.asset_public_id;
          render();
        });
        if (isSel) {
          g.appendChild(svgEl("circle", { cx: cx.toFixed(1), cy: cy.toFixed(1), r: r + 6, fill: brandHex(), "fill-opacity": "0.22", stroke: brandHex(), "stroke-width": 2 }));
        }
        g.appendChild(svgEl("circle", {
          cx: cx.toFixed(1),
          cy: cy.toFixed(1),
          r: r,
          fill: quadColor(t.quadrant),
          "fill-opacity": isSel ? "1" : "0.86",
          stroke: fgContrastHex(),
          "stroke-width": isSel ? 2.5 : 1.5,
        }));
        g.appendChild(svgEl("text", {
          x: cx.toFixed(1),
          y: (cy + 3.5).toFixed(1),
          "text-anchor": "middle",
          "font-size": "9",
          "font-weight": "700",
          fill: fgContrastHex(),
        }, String(idx + 1)));
        svg.appendChild(g);
      });

      const wrap = el("div", "adash-svg-wrap");
      wrap.appendChild(svg);
      split.appendChild(wrap);
      split.appendChild(buildTaskInspectorCard(selectedTask, "adash-task-inspector"));
      card.appendChild(split);
      return card;
    }

    // Existing Sankey, Heatmap, Slope charts
    function renderSankeyChart(sched, dash) {
      const card = el("article", "adash-card adash-chart-card--wide");
      card.appendChild(el("h2", "adash-sec-title", "선행(~1/3) ➔ 업무 갈래 ➔ 1/4 이후 마감 생키 흐름도 (Sankey · 클릭 시 필터)"));
      const streams = (dash.workstreams && dash.workstreams.length > 0 ? dash.workstreams : (sched && sched.workstreams)) || [];
      if (streams.length === 0) {
        card.appendChild(el("p", "adash-muted", "연계 흐름 데이터가 없습니다."));
        return card;
      }

      const activeStreams = streams.slice(0, 6);
      const svgW = 860;
      const svgH = 290;
      const topY = 44;
      const plotH = 216;
      const svg = svgEl("svg", { viewBox: "0 0 " + svgW + " " + svgH, class: "adash-svg", role: "img", "aria-label": "선행 일정과 후속 업무 갈래 생키 다이어그램" });

      svg.appendChild(svgEl("text", { x: 24, y: 24, class: "adash-svg-sub" }, "1단계: ~1/3 선행 상태"));
      svg.appendChild(svgEl("text", { x: 350, y: 24, class: "adash-svg-sub" }, "2단계: 핵심 업무 갈래 (클릭)"));
      svg.appendChild(svgEl("text", { x: 700, y: 24, class: "adash-svg-sub" }, "3단계: 1/4 이후 마감 시기"));

      const totalFlow = Math.max(1, activeStreams.reduce(function (acc, s) { return acc + Math.max(1, s.pre_count + s.post_count); }, 0));
      const midGap = 8;
      const usableMidH = plotH - midGap * Math.max(0, activeStreams.length - 1);

      let curMidY = topY;
      const midNodes = activeStreams.map(function (ws) {
        const w = Math.max(1, ws.pre_count + ws.post_count);
        const h = Math.max(22, (w / totalFlow) * usableMidH);
        const node = { ws: ws, x: 340, y: curMidY, w: 18, h: h };
        curMidY += h + midGap;
        return node;
      });

      const leftBuckets = [
        { lbl: "선행 완료 포함", y: topY, h: 64, fill: brandHex() },
        { lbl: "선행 진행·확인", y: topY + 76, h: 68, fill: midHex() },
        { lbl: "1/4 신규 착수", y: topY + 156, h: 56, fill: softHex() },
      ];
      const rightBuckets = [
        { lbl: "1월 1주 긴급", y: topY, h: 72, fill: brandHex() },
        { lbl: "1월 2주 진행", y: topY + 84, h: 64, fill: midHex() },
        { lbl: "1월 하순~3월", y: topY + 160, h: 52, fill: softHex() },
      ];

      leftBuckets.forEach(function (lb) {
        svg.appendChild(svgEl("rect", { x: 24, y: lb.y, width: 16, height: lb.h, rx: 4, fill: lb.fill }));
        svg.appendChild(svgEl("text", { x: 48, y: lb.y + lb.h / 2 + 4, class: "adash-svg-label" }, lb.lbl));
      });
      rightBuckets.forEach(function (rb) {
        svg.appendChild(svgEl("rect", { x: 700, y: rb.y, width: 16, height: rb.h, rx: 4, fill: rb.fill }));
        svg.appendChild(svgEl("text", { x: 724, y: rb.y + rb.h / 2 + 4, class: "adash-svg-label" }, rb.lbl));
      });

      midNodes.forEach(function (mn) {
        const ws = mn.ws;
        const isSel = state.category === ws.stream_name;
        const op = isSel ? "0.62" : "0.26";
        const lbIdx = ws.completed_pre_count > 0 ? 0 : (ws.pre_count > 0 ? 1 : 2);
        const lb = leftBuckets[lbIdx];
        const ly1 = lb.y + (lb.h * 0.25);
        const ly2 = lb.y + (lb.h * 0.75);

        const g = svgEl("g", { class: "adash-svg-clickable" });
        g.addEventListener("click", function () {
          state.category = state.category === ws.stream_name ? "ALL" : ws.stream_name;
          render();
        });
        const pathL = "M 40 " + ly1 + " C 180 " + ly1 + ", 210 " + mn.y + ", 340 " + mn.y +
          " L 340 " + (mn.y + mn.h) + " C 210 " + (mn.y + mn.h) + ", 180 " + ly2 + ", 40 " + ly2 + " Z";
        g.appendChild(svgEl("path", { d: pathL, fill: lb.fill, "fill-opacity": op }));

        const rbIdx = ws.first_week_count > 0 ? 0 : (ws.post_count >= 3 ? 1 : 2);
        const rb = rightBuckets[rbIdx];
        const ry1 = rb.y + rb.h * 0.2;
        const ry2 = rb.y + rb.h * 0.8;
        const pathR = "M 358 " + mn.y + " C 510 " + mn.y + ", 550 " + ry1 + ", 700 " + ry1 +
          " L 700 " + ry2 + " C 550 " + ry2 + ", 510 " + (mn.y + mn.h) + ", 358 " + (mn.y + mn.h) + " Z";
        g.appendChild(svgEl("path", { d: pathR, fill: brandHex(), "fill-opacity": op }));

        g.appendChild(svgEl("rect", { x: mn.x, y: mn.y, width: mn.w, height: mn.h, rx: 4, fill: isSel ? brandHex() : midHex() }));
        g.appendChild(svgEl("text", { x: mn.x + 26, y: mn.y + mn.h / 2 + 4, class: "adash-svg-label" }, ws.stream_name + " (선행 " + ws.pre_count + " → 예정 " + ws.post_count + ")"));
        svg.appendChild(g);
      });

      const wrap = el("div", "adash-svg-wrap");
      wrap.appendChild(svg);
      card.appendChild(wrap);
      return card;
    }

    function renderHeatmapChart(dash) {
      const card = el("article", "adash-card");
      card.appendChild(el("h2", "adash-sec-title", "시기 × 업무 갈래 집중도 히트맵 (Heatmap)"));
      const rows = dash.heatmap_rows || [];
      const cols = dash.heatmap_cols || [];
      const mat = dash.heatmap_matrix || [];
      if (rows.length === 0 || cols.length === 0) {
        card.appendChild(el("p", "adash-muted", "히트맵 데이터가 없습니다."));
        return card;
      }

      let maxV = 1;
      mat.forEach(function (r) { r.forEach(function (v) { if (v > maxV) maxV = v; }); });

      const rowH = 38;
      const colW = 76;
      const leftPad = 148;
      const w = leftPad + cols.length * colW + 12;
      const h = 44 + rows.length * rowH;
      const svg = svgEl("svg", { viewBox: "0 0 " + w + " " + h, class: "adash-svg", role: "img", "aria-label": "시기별 업무 집중도 히트맵" });

      cols.forEach(function (cLbl, ci) {
        const shortLbl = cLbl.replace("1월 ", "1/").replace("주차 ", "").replace(" 이후", "~");
        svg.appendChild(svgEl("text", { x: leftPad + ci * colW + colW / 2, y: 20, "text-anchor": "middle", class: "adash-svg-sub" }, shortLbl));
      });

      rows.forEach(function (rLbl, ri) {
        const y = 34 + ri * rowH;
        svg.appendChild(svgEl("text", { x: 6, y: y + 20, class: "adash-svg-label" }, rLbl));
        cols.forEach(function (cLbl, ci) {
          const val = (mat[ri] && mat[ri][ci]) || 0;
          const lvl = val === 0 ? 0 : Math.min(4, Math.ceil((val / maxV) * 4));
          const x = leftPad + ci * colW + 4;
          const g = svgEl("g", { class: "adash-svg-clickable" });
          g.addEventListener("click", function () {
            state.category = rLbl;
            state.period = cLbl === "2월~3월 이후" ? "2027-02" : cLbl;
            render();
          });
          g.appendChild(svgEl("rect", { x: x, y: y, width: colW - 8, height: 30, rx: 6, fill: heatHex(lvl) }));
          if (val > 0) {
            g.appendChild(svgEl("text", {
              x: x + (colW - 8) / 2,
              y: y + 19,
              "text-anchor": "middle",
              "font-size": "12",
              "font-weight": "700",
              fill: lvl >= 3 ? fgContrastHex() : (state.theme === "dark" ? "#f1f5f9" : "#0f172a"),
            }, val + "건"));
          }
          svg.appendChild(g);
        });
      });

      const wrap = el("div", "adash-svg-wrap");
      wrap.appendChild(svg);
      card.appendChild(wrap);
      return card;
    }

    function renderScheduleSlopeChart(sched, dash) {
      const card = el("article", "adash-card");
      card.appendChild(el("h2", "adash-sec-title", "선행(~1/3) → 후속(1/4~) 비중 변화 슬로프 (Slope)"));
      const streams = ((dash.workstreams && dash.workstreams.length > 0 ? dash.workstreams : (sched && sched.workstreams)) || []).slice(0, 6);
      if (streams.length === 0) {
        card.appendChild(el("p", "adash-muted", "슬로프 데이터가 없습니다."));
        return card;
      }

      const maxCnt = Math.max.apply(null, streams.map(function (s) { return Math.max(s.pre_count, s.post_count, 1); }));
      const svgW = 540;
      const svgH = 260;
      const x1 = 150;
      const x2 = 380;
      const topY = 44;
      const botY = 224;
      const svg = svgEl("svg", { viewBox: "0 0 " + svgW + " " + svgH, class: "adash-svg", role: "img", "aria-label": "선행 대비 후속 과업 변화 슬로프 차트" });

      svg.appendChild(svgEl("line", { x1: x1, y1: 30, x2: x1, y2: botY + 10, stroke: trackHex(), "stroke-width": 2 }));
      svg.appendChild(svgEl("line", { x1: x2, y1: 30, x2: x2, y2: botY + 10, stroke: trackHex(), "stroke-width": 2 }));
      svg.appendChild(svgEl("text", { x: x1, y: 20, "text-anchor": "middle", class: "adash-svg-sub" }, "~1/3 선행 건수"));
      svg.appendChild(svgEl("text", { x: x2, y: 20, "text-anchor": "middle", class: "adash-svg-sub" }, "1/4 이후 예정 건수"));

      streams.forEach(function (s, idx) {
        const y1 = botY - ((s.pre_count / maxCnt) * (botY - topY)) + (idx % 2) * 3;
        const y2 = botY - ((s.post_count / maxCnt) * (botY - topY)) - (idx % 2) * 2;
        const growing = s.post_count >= s.pre_count;
        const isSel = state.category === s.stream_name;
        const g = svgEl("g", { class: "adash-svg-clickable" });
        g.addEventListener("click", function () {
          state.category = state.category === s.stream_name ? "ALL" : s.stream_name;
          render();
        });
        g.appendChild(svgEl("line", { x1: x1, y1: y1.toFixed(1), x2: x2, y2: y2.toFixed(1), stroke: growing ? brandHex() : softHex(), "stroke-width": isSel ? 4.5 : (growing ? 3 : 2) }));
        g.appendChild(svgEl("circle", { cx: x1, cy: y1.toFixed(1), r: 5, fill: growing ? brandHex() : softHex() }));
        g.appendChild(svgEl("circle", { cx: x2, cy: y2.toFixed(1), r: 6, fill: brandHex() }));
        g.appendChild(svgEl("text", { x: x1 - 10, y: (y1 + 4).toFixed(1), "text-anchor": "end", class: "adash-svg-sub" }, s.pre_count + "건"));
        g.appendChild(svgEl("text", { x: x2 + 10, y: (y2 + 4).toFixed(1), class: "adash-svg-label" }, s.stream_name + " (" + s.post_count + "건)"));
        svg.appendChild(g);
      });

      const wrap = el("div", "adash-svg-wrap");
      wrap.appendChild(svg);
      card.appendChild(wrap);
      return card;
    }

    // NEW: Date-Based Project-Left × Detail Timeline (3-Way Linked / Master-Only / Separated Mode)
    function renderProjectTimeline(sched, dash) {
      const card = el("section", "adash-card");
      card.id = "adash-timeline-section";

      const tb = el("div", "adash-tl-toolbar");
      tb.appendChild(el("h2", "adash-sec-title", "3단(3컷) · 날짜별 프로젝트 & 상세 업무 타임라인 (부서 필터 · 연결/분리 전환)"));
      const modeRow = el("div", "adash-pill-row");
      [
        ["linked", "🔗 연결 보기 (프로젝트+상세)"],
        ["projects", "📁 프로젝트 전체 기간만"],
        ["tasks", "📌 상세 업무만 분리 보기"],
      ].forEach(function (pair) {
        const b = el("button", "adash-pill-btn adash-tl-mode-btn", pair[1]);
        b.type = "button";
        b.setAttribute("aria-pressed", state.timelineMode === pair[0] ? "true" : "false");
        b.addEventListener("click", function () {
          state.timelineMode = pair[0];
          render();
        });
        modeRow.appendChild(b);
      });
      tb.appendChild(modeRow);
      card.appendChild(tb);

      // Synced Department Filter Pills inside Timeline header
      const allDated = allScheduleTasks(sched).filter(function (t) { return parseIsoDateMs(t.due_end || t.due_start) !== null; });
      const depts = [];
      allDated.forEach(function (t) {
        if (t.functional_dept && !depts.includes(t.functional_dept)) depts.push(t.functional_dept);
      });
      const deptBar = el("div", "adash-pill-row");
      const allDB = el("button", "adash-pill-btn adash-tl-dept-btn", "전체 부서");
      allDB.type = "button";
      allDB.setAttribute("aria-pressed", state.dept === "ALL" ? "true" : "false");
      allDB.addEventListener("click", function () { state.dept = "ALL"; render(); });
      deptBar.appendChild(allDB);
      depts.forEach(function (d) {
        const b = el("button", "adash-pill-btn adash-tl-dept-btn", d);
        b.type = "button";
        b.setAttribute("aria-pressed", state.dept === d ? "true" : "false");
        b.addEventListener("click", function () {
          state.dept = state.dept === d ? "ALL" : d;
          render();
        });
        deptBar.appendChild(b);
      });
      card.appendChild(deptBar);

      // Build Timeline Rows according to mode & dept/category filters
      const streams = (dash.workstreams && dash.workstreams.length > 0 ? dash.workstreams : (sched.workstreams || []));
      // Exclude ancient non-current-cycle prior tasks (>45d before anchor) from cluttering the active timeline
      const tlCutoffMs = (parseIsoDateMs(sched.anchor_date || "2027-01-04") || Date.UTC(2027, 0, 4)) - 45 * 86400000;
      const filteredAll = computeFilteredTasks(sched, true).filter(function (t) {
        const em = parseIsoDateMs(t.due_end || t.due_start);
        return em !== null && em >= tlCutoffMs;
      });

      const rows = [];
      if (state.timelineMode === "tasks") {
        const sortedTasks = filteredAll.slice().sort(function (a, b) {
          return (a.due_start || a.due_end || "").localeCompare(b.due_start || b.due_end || "");
        });
        sortedTasks.forEach(function (t) {
          const parentWs = streams.find(function (w) { return w.stream_name === t.category; });
          rows.push({ kind: "task", task: t, parentWs: parentWs || null });
        });
      } else {
        const streamList = streams.filter(function (ws) {
          if (state.category !== "ALL" && ws.stream_name !== state.category) return false;
          const wsTasks = filteredAll.filter(function (t) { return t.category === ws.stream_name; });
          if (state.dept !== "ALL" && wsTasks.length === 0 && ws.functional_dept !== state.dept) return false;
          return wsTasks.length > 0 || state.dept === "ALL";
        });
        streamList.forEach(function (ws) {
          const wsTasks = filteredAll
            .filter(function (t) { return t.category === ws.stream_name; })
            .sort(function (a, b) { return (a.due_start || a.due_end || "").localeCompare(b.due_start || b.due_end || ""); });
          rows.push({ kind: "project", ws: ws, taskCount: wsTasks.length });
          if (state.timelineMode === "linked" && !state.collapsedProjects[ws.stream_name]) {
            wsTasks.forEach(function (t) {
              rows.push({ kind: "task", task: t, parentWs: ws });
            });
          }
        });
      }

      if (rows.length === 0) {
        card.appendChild(el("div", "adash-empty", "선택한 부서·필터 조건에 해당하는 타임라인 일정이 없습니다."));
        return card;
      }

      // Compute calendar axis bounds centered around anchor (-21d .. +95d) so ancient 2025 dates never push bars off-screen
      const anchorIso = sched.anchor_date || "2027-01-04";
      const anchorMsVal = parseIsoDateMs(anchorIso) || Date.UTC(2027, 0, 4);
      const hardMinMs = anchorMsVal - 30 * 86400000;
      const hardMaxMs = anchorMsVal + 95 * 86400000;
      let minMs = anchorMsVal - 16 * 86400000;
      let maxMs = anchorMsVal + 75 * 86400000;
      filteredAll.forEach(function (t) {
        const s = parseIsoDateMs(t.due_start || t.due_end);
        const e = parseIsoDateMs(t.due_end || t.due_start);
        if (s !== null && s >= hardMinMs && s < minMs) minMs = s;
        if (e !== null && e <= hardMaxMs && e > maxMs) maxMs = e;
      });
      const padMs = 3 * 86400000;
      minMs -= padMs;
      maxMs += padMs;
      const totalDays = Math.max(21, Math.min(135, Math.ceil((maxMs - minMs) / 86400000)));
      const dayPx = 9.5;
      const svgW = Math.max(760, Math.round(totalDays * dayPx + 140));
      const headH = 44;
      const rowH = 48;
      const svgH = headH + rows.length * rowH;

      function xForIso(iso) {
        const ms = parseIsoDateMs(iso);
        if (ms === null) return 20;
        const clamped = Math.max(minMs, Math.min(maxMs, ms));
        return 20 + ((clamped - minMs) / 86400000) * dayPx;
      }

      const shell = el("div", "adash-tl-shell");
      const leftCol = el("div", "adash-tl-left");
      leftCol.appendChild(el("div", "adash-tl-left-head", state.timelineMode === "tasks" ? "상세 업무 (소속 프로젝트)" : "프로젝트 / 상세 일정"));

      const rightWrap = el("div", "adash-tl-right");
      const svg = svgEl("svg", { width: svgW, height: svgH, viewBox: "0 0 " + svgW + " " + svgH, class: "adash-tl-svg", role: "img", "aria-label": "날짜별 프로젝트 상세 타임라인" });

      // Header background & weekly ticks
      svg.appendChild(svgEl("rect", { x: 0, y: 0, width: svgW, height: headH, fill: heatHex(0), "fill-opacity": "0.45" }));
      svg.appendChild(svgEl("line", { x1: 0, y1: headH, x2: svgW, y2: headH, stroke: mutedHex(), "stroke-width": 1 }));
      for (let d = 0; d <= totalDays; d += 7) {
        const tickMs = minMs + d * 86400000;
        const dt = new Date(tickMs);
        const lbl = String(dt.getUTCMonth() + 1).padStart(2, "0") + "/" + String(dt.getUTCDate()).padStart(2, "0");
        const tx = 20 + d * dayPx;
        svg.appendChild(svgEl("line", { x1: tx, y1: headH, x2: tx, y2: svgH, stroke: trackHex(), "stroke-width": 1 }));
        svg.appendChild(svgEl("text", { x: tx + 3, y: 27, class: "adash-svg-sub" }, lbl));
      }

      // Anchor date line (★ 1/4 기준일)
      const ax = xForIso(anchorIso);
      svg.appendChild(svgEl("line", { x1: ax, y1: 0, x2: ax, y2: svgH, stroke: warnHex(), "stroke-dasharray": "4 3", "stroke-width": 2 }));
      svg.appendChild(svgEl("text", { x: ax + 4, y: 14, "font-size": "11", "font-weight": "700", fill: warnHex() }, "★ " + shortMmDd(anchorIso) + " 기준"));

      let lastProjectX = null;
      let lastProjectY = null;

      rows.forEach(function (row, idx) {
        const yTop = headH + idx * rowH;
        const yMid = yTop + rowH / 2;
        svg.appendChild(svgEl("line", { x1: 0, y1: yTop + rowH, x2: svgW, y2: yTop + rowH, stroke: trackHex(), "stroke-width": 1 }));

        if (row.kind === "project") {
          const ws = row.ws;
          const isCollapsed = Boolean(state.collapsedProjects[ws.stream_name]);
          const btn = el("button", "adash-tl-row-btn adash-tl-row-btn--project");
          btn.type = "button";
          const chevron = state.timelineMode === "linked" ? (isCollapsed ? "▸ " : "▾ ") : "📁 ";
          btn.appendChild(el("span", "adash-tl-row-title", chevron + ws.stream_name));
          btn.appendChild(el("span", "adash-tl-row-sub", shortMmDd(ws.span_start) + " ~ " + shortMmDd(ws.span_end) + " · " + ws.functional_dept + " (" + row.taskCount + "건)"));
          btn.addEventListener("click", function () {
            if (state.timelineMode === "projects") {
              state.timelineMode = "linked";
              state.category = ws.stream_name;
              state.collapsedProjects[ws.stream_name] = false;
            } else {
              state.collapsedProjects[ws.stream_name] = !isCollapsed;
            }
            render();
          });
          leftCol.appendChild(btn);

          const x1 = xForIso(ws.span_start || anchorIso);
          const x2 = Math.max(x1 + 18, xForIso(ws.span_end || ws.span_start || anchorIso) + dayPx);
          lastProjectX = x1;
          lastProjectY = yMid;
          const g = svgEl("g", { class: "adash-svg-clickable" });
          g.addEventListener("click", function () {
            if (state.timelineMode === "projects") {
              state.timelineMode = "linked";
              state.category = ws.stream_name;
              state.collapsedProjects[ws.stream_name] = false;
            } else {
              state.collapsedProjects[ws.stream_name] = !isCollapsed;
            }
            render();
          });
          g.appendChild(svgEl("rect", { x: x1.toFixed(1), y: (yMid - 10).toFixed(1), width: (x2 - x1).toFixed(1), height: 20, rx: 6, fill: brandHex(), "fill-opacity": "0.92" }));
          g.appendChild(svgEl("text", { x: (x2 + 6).toFixed(1), y: (yMid + 4).toFixed(1), class: "adash-svg-label" }, ws.stream_name + " 전체 (" + shortMmDd(ws.span_start) + "~" + shortMmDd(ws.span_end) + ")"));
          svg.appendChild(g);
        } else {
          const t = row.task;
          const isSel = state.selectedTaskId === t.asset_public_id;
          const btn = el("button", "adash-tl-row-btn" + (state.timelineMode === "linked" ? " adash-tl-row-btn--sub" : ""));
          btn.type = "button";
          btn.setAttribute("aria-pressed", isSel ? "true" : "false");
          btn.appendChild(el("span", "adash-tl-row-title", t.title));
          const subTxt = state.timelineMode === "tasks" && row.parentWs
            ? "[" + row.parentWs.stream_name + " " + shortMmDd(row.parentWs.span_start) + "~" + shortMmDd(row.parentWs.span_end) + "] " + t.functional_dept
            : shortMmDd(t.due_start || t.due_end) + "~" + shortMmDd(t.due_end) + " · " + (t.status || "예정");
          btn.appendChild(el("span", "adash-tl-row-sub", subTxt));
          btn.addEventListener("click", function () {
            state.selectedTaskId = t.asset_public_id;
            render();
          });
          leftCol.appendChild(btn);

          const x1 = xForIso(t.due_start || t.due_end);
          const x2 = Math.max(x1 + 14, xForIso(t.due_end || t.due_start) + dayPx);

          // In separated mode, draw subtle ghost bar of parent project span behind sub-task bar!
          if (state.timelineMode === "tasks" && row.parentWs && row.parentWs.span_start && row.parentWs.span_end) {
            const px1 = xForIso(row.parentWs.span_start);
            const px2 = Math.max(px1 + 18, xForIso(row.parentWs.span_end) + dayPx);
            svg.appendChild(svgEl("rect", { x: px1.toFixed(1), y: (yMid - 12).toFixed(1), width: (px2 - px1).toFixed(1), height: 24, rx: 6, fill: brandHex(), "fill-opacity": "0.13", stroke: brandHex(), "stroke-opacity": "0.3", "stroke-dasharray": "3 2" }));
          }

          // In linked mode, draw vertical/elbow connector from parent project bar
          if (state.timelineMode === "linked" && lastProjectX !== null && lastProjectY !== null) {
            const cx = Math.min(lastProjectX + 6, x1 - 4);
            svg.appendChild(svgEl("path", {
              d: "M " + (lastProjectX + 6).toFixed(1) + " " + (lastProjectY + 10).toFixed(1) + " L " + (lastProjectX + 6).toFixed(1) + " " + yMid.toFixed(1) + " L " + Math.max(cx, x1).toFixed(1) + " " + yMid.toFixed(1),
              fill: "none",
              stroke: softHex(),
              "stroke-width": 1.2,
              "stroke-dasharray": "3 2",
            }));
          }

          const g = svgEl("g", { class: "adash-svg-clickable" });
          g.addEventListener("click", function () {
            state.selectedTaskId = t.asset_public_id;
            render();
          });
          const fillCol = t.status === "완료" || t.status === "컨펌 완료/결과 정리" ? softHex() : quadColor(t.quadrant);
          g.appendChild(svgEl("rect", {
            x: x1.toFixed(1),
            y: (yMid - 8).toFixed(1),
            width: (x2 - x1).toFixed(1),
            height: 16,
            rx: 5,
            fill: fillCol,
            stroke: isSel ? fgContrastHex() : "none",
            "stroke-width": isSel ? 2 : 0,
          }));
          g.appendChild(svgEl("text", { x: (x2 + 6).toFixed(1), y: (yMid + 4).toFixed(1), class: "adash-svg-sub" }, shortMmDd(t.due_end) + " " + (t.title || "").slice(0, 26)));
          svg.appendChild(g);
        }
      });

      rightWrap.appendChild(svg);
      shell.appendChild(leftCol);
      shell.appendChild(rightWrap);
      card.appendChild(shell);

      const selTask = allScheduleTasks(sched).find(function (t) { return t.asset_public_id === state.selectedTaskId; });
      if (selTask) {
        const wrapInsp = el("div", "adash-followup-list");
        wrapInsp.appendChild(buildTaskInspectorCard(selTask, "adash-timeline-inspector"));
        card.appendChild(wrapInsp);
      }
      return card;
    }

    function renderMetricCharts(agg) {
      const frag = document.createDocumentFragment();
      const card = el("article", "adash-card adash-chart-card--wide");
      card.appendChild(el("h2", "adash-sec-title", "2단(2컷) · 월별 확정 추이 및 평균 기준선 (막대 클릭 시 필터)"));
      const months = (agg.monthly_rollups || []).filter(function (m) {
        return state.period === "ALL" || m.month.startsWith(state.period);
      });
      if (months.length > 0) {
        const maxV = Math.max.apply(null, months.map(function (m) { return m.total_krw || 0; }).concat([1]));
        const avgV = months.reduce(function (acc, m) { return acc + (m.total_krw || 0); }, 0) / months.length;
        const avgY = 175 - (avgV / maxV) * 145;
        const step = 760 / Math.max(1, months.length);
        const barW = Math.max(10, Math.min(44, step * 0.62));
        const svg = svgEl("svg", { viewBox: "0 0 820 215", class: "adash-svg", role: "img", "aria-label": "월별 추이 막대 차트" });
        svg.appendChild(svgEl("line", { x1: 24, y1: avgY.toFixed(1), x2: 796, y2: avgY.toFixed(1), stroke: softHex(), "stroke-dasharray": "5 4", "stroke-width": 2 }));
        months.forEach(function (m, idx) {
          const bh = ((m.total_krw || 0) / maxV) * 145;
          const x = 30 + idx * step + (step - barW) / 2;
          const y = 175 - bh;
          const g = svgEl("g", { class: "adash-svg-clickable" });
          g.addEventListener("click", function () {
            state.search = state.search === m.month ? "" : m.month;
            renderTier4Only();
          });
          g.appendChild(svgEl("rect", { x: x.toFixed(1), y: y.toFixed(1), width: barW.toFixed(1), height: bh.toFixed(1), rx: 4, fill: brandHex() }));
          g.appendChild(svgEl("text", { x: (x + barW / 2).toFixed(1), y: 196, "text-anchor": "middle", class: "adash-svg-sub" }, m.month.slice(2)));
          svg.appendChild(g);
        });
        const wrap = el("div", "adash-svg-wrap");
        wrap.appendChild(svg);
        card.appendChild(wrap);
      }
      frag.appendChild(card);

      if ((agg.annual_rollups || []).length > 0) {
        const wfCard = el("article", "adash-card adash-chart-card--wide");
        wfCard.appendChild(el("h2", "adash-sec-title", "연도별 누적 워터폴 브리지 (Waterfall)"));
        const yrs = agg.annual_rollups;
        const tot = Math.max(1, agg.grand_total_krw || 1);
        const svg = svgEl("svg", { viewBox: "0 0 640 190", class: "adash-svg", role: "img", "aria-label": "연도별 누적 워터폴 차트" });
        let run = 0;
        const colW = 540 / (yrs.length + 1);
        yrs.forEach(function (yr, idx) {
          const yBot = 155 - (run / tot) * 120;
          const h = Math.max(8, (yr.total_krw / tot) * 120);
          const x = 40 + idx * colW;
          svg.appendChild(svgEl("rect", { x: x, y: yBot - h, width: 52, height: h, rx: 4, fill: midHex() }));
          svg.appendChild(svgEl("text", { x: x + 26, y: 175, "text-anchor": "middle", class: "adash-svg-sub" }, yr.year + "년"));
          run += yr.total_krw;
        });
        const gx = 40 + yrs.length * colW;
        svg.appendChild(svgEl("rect", { x: gx, y: 35, width: 56, height: 120, rx: 4, fill: brandHex() }));
        svg.appendChild(svgEl("text", { x: gx + 28, y: 175, "text-anchor": "middle", class: "adash-svg-label" }, "총합계"));
        const wWrap = el("div", "adash-svg-wrap");
        wWrap.appendChild(svg);
        wfCard.appendChild(wWrap);
        frag.appendChild(wfCard);
      }
      return frag;
    }

    function renderTier2(isSchedule, isMetric, sched, agg, dash) {
      const grid = el("section", "adash-charts-grid");
      if (isSchedule && sched) {
        grid.appendChild(renderImportanceRankingChart(sched));
        grid.appendChild(renderQuadrantMatrix(sched));
        grid.appendChild(renderSankeyChart(sched, dash));
        grid.appendChild(renderHeatmapChart(dash));
        grid.appendChild(renderScheduleSlopeChart(sched, dash));
      } else if (isMetric && agg) {
        grid.appendChild(renderMetricCharts(agg));
      }
      return grid;
    }

    function buildTier4CardsNode(isSchedule, isMetric, sched, agg, dash) {
      const outer = el("div", "adash-stack");
      outer.id = "adash-tier4-section";

      const wrap = el("section", "adash-card");
      if (isSchedule && sched) {
        const items = computeFilteredTasks(sched, false);
        const hd = el("div", "adash-tier3-head");
        hd.appendChild(el("h2", "adash-sec-title", "4단(4컷) · 실행 과업 카드 & 체크리스트 (" + items.length + "건)"));
        hd.appendChild(el("span", "adash-muted", "부서: " + state.dept + " · 갈래: " + state.category + " · 시기: " + state.period));
        wrap.appendChild(hd);

        if (items.length === 0) {
          wrap.appendChild(el("div", "adash-empty", "선택한 필터 조건에 해당하는 과업이 없습니다."));
        } else {
          const grid = el("div", "adash-task-grid");
          items.forEach(function (t) {
            const card = el("article", "adash-task-card");
            const meta = el("div", "adash-task-meta");
            const qm = QUADRANT_META[t.quadrant] || QUADRANT_META.Q4_PLANNED;
            meta.appendChild(el("span", "adash-badge adash-badge--brand", qm.short + " · " + (t.importance_score || 0) + "점"));
            meta.appendChild(el("span", "adash-badge", t.functional_dept || "전략기획실"));
            meta.appendChild(el("span", t.is_urgent ? "adash-badge adash-badge--warn" : "adash-badge", t.status || "예정"));
            meta.appendChild(el("span", "adash-badge", t.due_raw || t.due_end || "-"));
            card.appendChild(meta);

            card.appendChild(el("h3", "adash-task-title", t.title));
            if (t.summary_line) card.appendChild(el("p", "adash-summary-text", t.summary_line));

            if ((t.predecessor_links || []).length > 0) {
              const preBox = el("div", "adash-pre-box");
              preBox.appendChild(el("div", "adash-pre-title", "🔗 연관 이전 일정 (~1/3 참고)"));
              const links = el("div", "adash-pre-links");
              t.predecessor_links.forEach(function (p) {
                const labelTxt = (p.due_end ? shortMmDd(p.due_end) + " " : "") + p.title + " [" + (p.status || "선행") + "]";
                if (p.asset_public_id) {
                  const a = el("a", "adash-link-chip", labelTxt + " ↗");
                  a.href = assetHref(p.asset_public_id);
                  a.addEventListener("click", function (ev) { openAssetLink(ev, p.asset_public_id); });
                  links.appendChild(a);
                } else {
                  links.appendChild(el("span", "adash-badge", labelTxt));
                }
              });
              preBox.appendChild(links);
              card.appendChild(preBox);
            }

            const acts = t.action_items || [];
            if (acts.length > 0) {
              const visibleActs = state.viewMode === "detail" ? acts : acts.slice(0, 2);
              const list = el("div", "adash-checklist");
              visibleActs.forEach(function (act, idx) {
                const key = t.asset_public_id + ":" + idx;
                const lbl = el("label", "adash-check-lbl");
                const cb = document.createElement("input");
                cb.type = "checkbox";
                cb.className = "adash-check-input";
                cb.checked = Boolean(state.checks[key]);
                const txt = el("span", cb.checked ? "adash-check-done" : "", act);
                cb.addEventListener("change", function () {
                  state.checks[key] = cb.checked;
                  saveChecks();
                  render();
                });
                lbl.appendChild(cb);
                lbl.appendChild(txt);
                list.appendChild(lbl);
              });
              card.appendChild(list);
            }

            const foot = el("div", "adash-actions");
            if (runId) {
              const askBtn = el("button", "adash-btn", "💬 AI 추가 질의");
              askBtn.type = "button";
              askBtn.addEventListener("click", function () { jumpToFollowupWithTask(t); });
              foot.appendChild(askBtn);
            }
            const openA = el("a", "adash-btn", "원문 ↗");
            openA.href = assetHref(t.asset_public_id);
            openA.addEventListener("click", function (ev) { openAssetLink(ev, t.asset_public_id); });
            foot.appendChild(openA);
            card.appendChild(foot);
            grid.appendChild(card);
          });
          wrap.appendChild(grid);
        }
      } else if (isMetric && agg) {
        const q = state.search.trim().toLowerCase();
        const rows = (agg.monthly_rollups || []).filter(function (m) {
          if (state.period !== "ALL" && !m.month.startsWith(state.period)) return false;
          if (q && !m.month.toLowerCase().includes(q) && !(m.sources || []).join(" ").toLowerCase().includes(q)) return false;
          return true;
        });
        wrap.appendChild(el("h2", "adash-sec-title", "월별 확정 내역 (" + rows.length + "개월)"));
        const grid = el("div", "adash-task-grid");
        rows.forEach(function (m) {
          const card = el("article", "adash-task-card");
          const meta = el("div", "adash-task-meta");
          meta.appendChild(el("span", "adash-badge adash-badge--brand", m.month));
          meta.appendChild(el("span", "adash-badge", m.row_count + "행"));
          card.appendChild(meta);
          card.appendChild(el("strong", "adash-kpi__val", formatKrw(m.total_krw)));
          card.appendChild(el("span", "adash-muted", "출처: " + (m.sources || []).join(", ")));
          grid.appendChild(card);
        });
        wrap.appendChild(grid);
      } else {
        const q = state.search.trim().toLowerCase();
        const cits = (report.citations || []).filter(function (c) {
          return !q || (c.asset_title + " " + c.snippet).toLowerCase().includes(q);
        });
        wrap.appendChild(el("h2", "adash-sec-title", "근거 문서 상세 (" + cits.length + "건)"));
        const grid = el("div", "adash-task-grid");
        cits.forEach(function (c) {
          const card = el("article", "adash-task-card");
          const meta = el("div", "adash-task-meta");
          meta.appendChild(el("span", "adash-badge adash-badge--brand", "[" + c.citation_no + "]"));
          meta.appendChild(el("span", "adash-badge", c.source_system));
          card.appendChild(meta);
          card.appendChild(el("h3", "adash-task-title", c.asset_title));
          card.appendChild(el("pre", "adash-pre", state.viewMode === "detail" ? c.snippet : (c.snippet || "").slice(0, 260)));
          const a = el("a", "adash-btn", "원문 열기 ↗");
          a.href = assetHref(c.asset_public_id);
          a.addEventListener("click", function (ev) { openAssetLink(ev, c.asset_public_id); });
          card.appendChild(a);
          grid.appendChild(card);
        });
        wrap.appendChild(grid);
      }
      outer.appendChild(wrap);

      if ((dash.dept_domains || []).length > 0) {
        const domWrap = el("section", "adash-card");
        domWrap.appendChild(el("h2", "adash-sec-title", "부서 · 업무 도메인별 현황 (클릭 시 필터링)"));
        const domGrid = el("div", "adash-domain-grid");
        dash.dept_domains.forEach(function (d) {
          const active = d.filter_category && state.category === d.filter_category;
          const btn = el("button", "adash-domain-card");
          btn.type = "button";
          btn.setAttribute("aria-pressed", active ? "true" : "false");
          const hd = el("div", "adash-domain-card__head");
          hd.appendChild(el("strong", "", d.domain_name));
          hd.appendChild(el("span", d.urgent_count > 0 ? "adash-badge adash-badge--warn" : "adash-badge adash-badge--brand", d.status_badge || (d.asset_count + "건")));
          btn.appendChild(hd);
          if (d.current_focus) btn.appendChild(el("span", "adash-muted", "현재: " + d.current_focus));
          if (d.filter_category) {
            btn.addEventListener("click", function () {
              state.category = state.category === d.filter_category ? "ALL" : d.filter_category;
              render();
            });
          }
          domGrid.appendChild(btn);
        });
        domWrap.appendChild(domGrid);
        outer.appendChild(domWrap);
      }

      if ((report.citations || []).length > 0) {
        const citCard = el("section", "adash-card");
        citCard.appendChild(el("h2", "adash-sec-title", "원천 근거 출처 계보 (" + report.citations.length + "건)"));
        const row = el("div", "adash-pre-links");
        report.citations.forEach(function (c) {
          const a = el("a", "adash-link-chip", "[" + c.citation_no + "] " + c.asset_title + " (" + c.source_system + ") ↗");
          a.href = assetHref(c.asset_public_id);
          a.addEventListener("click", function (ev) { openAssetLink(ev, c.asset_public_id); });
          row.appendChild(a);
        });
        citCard.appendChild(row);
        outer.appendChild(citCard);
      }
      return outer;
    }

    // NEW: In-Report AI Follow-up Query Section
    function renderFollowupSection() {
      const card = el("section", "adash-card");
      card.id = "adash-followup-section";
      card.appendChild(el("h2", "adash-sec-title", "💬 보고서 내 실시간 AI 추가 질의 (결과 자동 저장)"));
      card.appendChild(el("p", "adash-muted", "이 보고서의 맥락과 회사 원천 데이터를 바탕으로 궁금한 내용을 추가로 질문하면 바로 분석 결과가 아래에 누적됩니다."));

      if (state.followupFocusTitle) {
        const focusRow = el("div", "adash-task-meta");
        focusRow.appendChild(el("span", "adash-badge adash-badge--brand", "집중 과업: " + state.followupFocusTitle));
        const clrBtn = el("button", "adash-btn", "대상 해제");
        clrBtn.type = "button";
        clrBtn.addEventListener("click", function () {
          state.followupFocusTitle = "";
          render();
        });
        focusRow.appendChild(clrBtn);
        card.appendChild(focusRow);
      }

      const quickRow = el("div", "adash-pill-row adash-followup-prompts");
      [
        "Q1 최우선 과업만 실행 순서와 담당자 기준으로 정리해 줘",
        "선행 일정(~1/3) 미완료 시 지연 리스크와 대안을 알려 줘",
        "대표님께 오늘 보고·결정 요청해야 할 항목만 요약해 줘",
      ].forEach(function (pq) {
        const b = el("button", "adash-pill-btn", pq);
        b.type = "button";
        b.disabled = state.followupBusy || !runId;
        b.addEventListener("click", function () { submitFollowup(pq); });
        quickRow.appendChild(b);
      });
      card.appendChild(quickRow);

      const formRow = el("div", "adash-search-row");
      const qIn = el("input", "adash-input");
      qIn.id = "adash-followup-input";
      qIn.type = "search";
      qIn.placeholder = runId ? "추가 질의를 입력하세요 (예: 식약처 위탁제조사 선정 기준이 뭐야?)" : "이 보고서에는 실행 ID가 없어 추가 질의할 수 없습니다.";
      qIn.value = state.followupInput;
      qIn.disabled = state.followupBusy || !runId;
      qIn.addEventListener("input", function () { state.followupInput = qIn.value; });
      qIn.addEventListener("keydown", function (ev) {
        if (ev.isComposing || ev.keyCode === 229) return;
        if (ev.key === "Enter") submitFollowup(qIn.value);
      });

      const askBtn = el("button", "adash-btn adash-btn--primary", state.followupBusy ? "AI 분석 중…" : "✨ 추가 분석 실행");
      askBtn.type = "button";
      askBtn.id = "adash-followup-submit";
      askBtn.disabled = state.followupBusy || !runId;
      if (state.followupBusy) askBtn.setAttribute("aria-busy", "true");
      askBtn.addEventListener("click", function () { submitFollowup(qIn.value); });

      formRow.appendChild(qIn);
      formRow.appendChild(askBtn);
      card.appendChild(formRow);

      if (state.followupError) {
        card.appendChild(el("div", "adash-error", state.followupError));
      }

      const list = el("div", "adash-followup-list");
      const entries = (report.followups || []).slice().reverse();
      if (entries.length === 0) {
        list.appendChild(el("div", "adash-empty", "아직 추가 질의 이력이 없습니다. 위 추천 질문을 누르거나 직접 질문해 보세요."));
      } else {
        entries.forEach(function (f) {
          const fc = el("article", "adash-followup-card");
          const meta = el("div", "adash-task-meta");
          meta.appendChild(el("span", "adash-badge adash-badge--brand", "Q. " + f.question));
          if (f.focus_context) meta.appendChild(el("span", "adash-badge", "대상: " + f.focus_context));
          meta.appendChild(el("span", "adash-badge", f.ai_model || f.ai_mode || "AI"));
          fc.appendChild(meta);
          fc.appendChild(el("p", "adash-summary-text", f.answer_summary || ""));
          if ((f.bullet_points || []).length > 0) {
            const bl = el("div", "adash-takeaway-list");
            f.bullet_points.forEach(function (pt, idx) {
              const row = el("div", "adash-takeaway-item");
              row.appendChild(el("span", "adash-badge adash-badge--brand", String(idx + 1)));
              row.appendChild(el("span", "", pt));
              bl.appendChild(row);
            });
            fc.appendChild(bl);
          }
          if ((f.action_recommendations || []).length > 0) {
            const recBox = el("div", "adash-pre-box");
            recBox.appendChild(el("div", "adash-pre-title", "✅ 추천 실행·보고 액션"));
            f.action_recommendations.forEach(function (r) {
              recBox.appendChild(el("div", "adash-muted", "• " + r));
            });
            fc.appendChild(recBox);
          }
          if ((f.citations || []).length > 0) {
            const cRow = el("div", "adash-pre-links");
            f.citations.forEach(function (c) {
              const a = el("a", "adash-link-chip", "[" + c.citation_no + "] " + c.asset_title + " ↗");
              a.href = assetHref(c.asset_public_id);
              a.addEventListener("click", function (ev) { openAssetLink(ev, c.asset_public_id); });
              cRow.appendChild(a);
            });
            fc.appendChild(cRow);
          }
          list.appendChild(fc);
        });
      }
      card.appendChild(list);
      return card;
    }

    function renderTier4Only() {
      const existing = document.getElementById("adash-tier4-section");
      const isSchedule = report.report_mode === "schedule_briefing" && report.schedule;
      const isMetric = report.aggregation && (report.aggregation.total_aligned_rows || 0) > 0;
      const nextNode = buildTier4CardsNode(isSchedule, isMetric, report.schedule, report.aggregation, report.dashboard || {});
      if (existing && existing.parentNode) {
        existing.parentNode.replaceChild(nextNode, existing);
      } else {
        render();
      }
    }

    function formatKoreanDate(iso) {
      if (!iso || typeof iso !== "string") return "-";
      if (iso.length >= 10 && iso[4] === "-" && iso[7] === "-") {
        const m = Number(iso.slice(5, 7));
        const d = Number(iso.slice(8, 10));
        if (m >= 1 && m <= 12 && d >= 1 && d <= 31) return m + "월 " + d + "일";
      }
      return iso;
    }

    function renderPriorityTop3Block(items) {
      const list = el("div", "awb-priority-list");
      if (!items || items.length === 0) {
        list.appendChild(el("div", "adash-empty", "우선순위 항목이 없습니다."));
        return list;
      }
      items.forEach(function (it) {
        const tone = it.tone === "error" || it.tone === "warning" || it.tone === "positive" ? it.tone : "neutral";
        const row = el("div", "awb-priority-row awb-priority-row--" + tone);
        const left = el("div", "");
        left.appendChild(el("div", "awb-priority-rank awb-priority-rank--" + tone, it.rank || "1순위"));
        left.appendChild(el("div", "awb-priority-level", it.level || "핵심 확인"));

        const right = el("div", "awb-priority-body");
        const head = el("div", "awb-priority-head");
        head.appendChild(el("p", "awb-priority-title", it.title || ""));
        if (it.due) head.appendChild(el("span", "awb-priority-due", it.due));
        right.appendChild(head);
        if (it.risk) right.appendChild(el("p", "awb-priority-risk", "놓치면 · " + it.risk));
        if (it.action) right.appendChild(el("p", "awb-priority-action", "할 일 · " + it.action));
        if (it.asset_public_id) {
          const link = el("a", "adash-link-chip", "원천 문서 열기 ↗");
          link.href = assetHref(it.asset_public_id);
          link.addEventListener("click", function (ev) { openAssetLink(ev, it.asset_public_id); });
          const actWrap = el("div", "adash-pre-links");
          actWrap.appendChild(link);
          right.appendChild(actWrap);
        }
        row.appendChild(left);
        row.appendChild(right);
        list.appendChild(row);
      });
      return list;
    }

    function renderAdaptiveBlockBody(blockId, ab, agg, sched) {
      if (blockId === "priority_top3") {
        return renderPriorityTop3Block(ab.priority_top3 || []);
      }
      if (blockId === "kpi_strip") {
        const grid = el("div", "awb-flat-kpis");
        const k1 = el("div", "awb-flat-kpi");
        k1.appendChild(el("div", "awb-flat-kpi__lbl", (agg && agg.metric_label) || "확정 병합 합계"));
        k1.appendChild(el("div", "awb-flat-kpi__val", formatKrw((agg && agg.grand_total_krw) || 0)));
        k1.appendChild(el("div", "awb-flat-kpi__note", "정렬 행 " + ((agg && agg.total_aligned_rows) || 0) + "건 · 출처 " + (((agg && agg.source_rollups) || []).length) + "종"));
        grid.appendChild(k1);

        const yrs = (agg && agg.annual_rollups) || [];
        const k2 = el("div", "awb-flat-kpi");
        k2.appendChild(el("div", "awb-flat-kpi__lbl", yrs.length > 0 ? "연도별 확정 소계" : "집계 기간"));
        k2.appendChild(
          el(
            "div",
            "awb-flat-kpi__val",
            yrs.length > 0
              ? yrs.map(function (y) { return y.year + "년 " + ((Number(y.total_krw || 0) / 100000000).toFixed(2)) + "억"; }).join(" / ")
              : ((report.intent && report.intent.period_start) ? report.intent.period_start + " ~ " + report.intent.period_end : "전체 기간")
          )
        );
        k2.appendChild(
          el(
            "div",
            "awb-flat-kpi__note",
            yrs.map(function (y) { return y.year + "년 " + y.covered_months_count + "개월 확보"; }).join(" · ") || "월별 정본 기준"
          )
        );
        grid.appendChild(k2);

        const miss = (agg && agg.missing_months) || [];
        const k3 = el("div", "awb-flat-kpi");
        k3.appendChild(el("div", "awb-flat-kpi__lbl", "데이터 공백 · 중복 검증"));
        k3.appendChild(el("div", "awb-flat-kpi__val", miss.length > 0 ? "미확보 " + miss.length + "개월" : "전월 확보"));
        k3.appendChild(
          el(
            "div",
            "awb-flat-kpi__note",
            miss.length > 0 ? "공백: " + miss.slice(0, 6).join(", ") : "요청 기간 누락 없음"
          )
        );
        grid.appendChild(k3);
        return grid;
      }
      if (blockId === "monthly_ledger") {
        const months = (agg && agg.monthly_rollups) || [];
        if (months.length === 0) {
          return el("div", "adash-empty", "집계된 월별 표가 없습니다.");
        }
        const tw = el("div", "awb-table-wrap");
        const tbl = el("table", "awb-table");
        const thead = document.createElement("thead");
        const htr = document.createElement("tr");
        ["귀속월", "확정 금액", "행수 · 출처"].forEach(function (h, idx) {
          htr.appendChild(el("th", idx >= 1 ? "awb-num-col" : "", h));
        });
        thead.appendChild(htr);
        tbl.appendChild(thead);
        const tb = document.createElement("tbody");
        months.slice().reverse().forEach(function (m) {
          const tr = document.createElement("tr");
          tr.appendChild(el("td", "", m.month));
          tr.appendChild(el("td", "awb-num-col", formatKrw(m.total_krw)));
          tr.appendChild(el("td", "awb-num-col", m.row_count + "행 · " + (m.sources || []).join(", ")));
          tb.appendChild(tr);
        });
        tbl.appendChild(tb);
        tw.appendChild(tbl);
        return tw;
      }
      if (blockId === "source_split") {
        const srcs = (agg && agg.source_rollups) || [];
        if (srcs.length === 0) return el("div", "adash-empty", "출처별 비중 데이터가 없습니다.");
        const totalAbs = srcs.reduce(function (acc, s) { return acc + Math.abs(Number(s.total_krw || 0)); }, 0) || 1;
        const box = el("div", "adash-stack");
        const barSvg = svgEl("svg", { viewBox: "0 0 100 10", preserveAspectRatio: "none", class: "awb-split-svg", role: "img", "aria-label": "출처별 비중 막대" });
        const colors = [brandHex(), midHex(), softHex(), warnHex()];
        let cursorX = 0;
        srcs.forEach(function (s, idx) {
          const wPct = Math.max(4, Math.round((Math.abs(Number(s.total_krw || 0)) / totalAbs) * 100));
          const drawW = Math.min(100 - cursorX, wPct);
          if (drawW > 0) {
            barSvg.appendChild(svgEl("rect", { x: cursorX, y: 0, width: drawW, height: 10, rx: idx === 0 ? 3 : 0, fill: colors[idx % colors.length] }));
            cursorX += drawW;
          }
        });
        box.appendChild(barSvg);
        const list = el("div", "awb-kv-list");
        srcs.forEach(function (s) {
          const pct = Math.round((Math.abs(Number(s.total_krw || 0)) / totalAbs) * 100);
          const row = el("div", "awb-kv-row");
          row.appendChild(el("span", "awb-kv-key", s.source_system + " (" + s.row_count + "행)"));
          row.appendChild(el("span", "awb-kv-val", formatKrw(s.total_krw) + " · " + pct + "%"));
          list.appendChild(row);
        });
        box.appendChild(list);
        return box;
      }
      if (blockId === "compare_table") {
        const rows = ab.compare_rows || [];
        if (rows.length === 0) {
          return el("div", "adash-empty", "비교 항목이 충분하지 않습니다. 아래 '근거 문서' 블록을 추가해 원문을 확인하세요.");
        }
        const tw = el("div", "awb-table-wrap");
        const tbl = el("table", "awb-table");
        const thead = document.createElement("thead");
        const htr = document.createElement("tr");
        ["비교 기준", "A안", "B안"].forEach(function (h) { htr.appendChild(el("th", "", h)); });
        thead.appendChild(htr);
        tbl.appendChild(thead);
        const tb = document.createElement("tbody");
        rows.forEach(function (r) {
          const tr = document.createElement("tr");
          tr.appendChild(el("td", "", r.metric));
          const tdA = el("td", "", r.option_a + (r.winner === "A" ? " (유리)" : ""));
          const tdB = el("td", "", r.option_b + (r.winner === "B" ? " (유리)" : ""));
          tr.appendChild(tdA);
          tr.appendChild(tdB);
          tb.appendChild(tr);
        });
        tbl.appendChild(tb);
        tw.appendChild(tbl);
        return tw;
      }
      if (blockId === "key_facts") {
        const facts = ab.key_facts || [];
        if (facts.length === 0) return el("div", "adash-empty", "추출된 핵심 항목이 없습니다.");
        const list = el("div", "awb-kv-list");
        facts.forEach(function (pair) {
          const row = el("div", "awb-kv-row");
          row.appendChild(el("span", "awb-kv-key", pair[0] || ""));
          row.appendChild(el("span", "awb-kv-val", pair[1] || ""));
          list.appendChild(row);
        });
        return list;
      }
      if (blockId === "quadrant_map" && sched) {
        return renderTier2(true, false, sched, agg, report.dashboard || {});
      }
      if (blockId === "project_timeline" && sched) {
        return renderProjectTimeline(sched, report.dashboard || {});
      }
      if (blockId === "checklist") {
        const items = ab.checklist_items || [];
        if (items.length === 0) return el("div", "adash-empty", "체크리스트 항목이 없습니다.");
        const box = el("div", "");
        items.forEach(function (pair, idx) {
          const key = "rag_chk_" + idx + "_" + String(pair[0] || "").slice(0, 24);
          const done = Boolean(state.checks[key]);
          const btn = el("button", "awb-check-btn");
          btn.type = "button";
          btn.setAttribute("aria-pressed", String(done));
          btn.appendChild(el("span", "awb-check-box", done ? "✓" : ""));
          const col = el("div", "");
          col.appendChild(el("span", "awb-check-title", pair[0] || ""));
          if (pair[1]) col.appendChild(el("span", "awb-check-sub", pair[1]));
          btn.appendChild(col);
          btn.addEventListener("click", function () {
            state.checks[key] = !state.checks[key];
            saveChecks();
            render();
          });
          box.appendChild(btn);
        });
        return box;
      }
      if (blockId === "kakao_copy") {
        const box = el("div", "adash-stack");
        box.appendChild(el("pre", "adash-pre", report.kakao_summary || ""));
        const cBtn = el("button", "adash-btn adash-btn--primary", "카톡 보고 문구 복사");
        cBtn.type = "button";
        cBtn.addEventListener("click", function () {
          if (navigator.clipboard && navigator.clipboard.writeText) {
            navigator.clipboard.writeText(report.kakao_summary || "").then(function () {
              state.statusMsg = "카톡 보고 문구를 복사했습니다.";
              render();
            });
          }
        });
        box.appendChild(cBtn);
        return box;
      }
      if (blockId === "sources_list") {
        const cits = report.citations || [];
        if (cits.length === 0) return el("div", "adash-empty", "연결된 원천 문서가 없습니다.");
        const row = el("div", "adash-pre-links");
        cits.forEach(function (c) {
          const a = el("a", "adash-link-chip", "[" + c.citation_no + "] " + c.asset_title + " (" + c.source_system + ") ↗");
          a.href = assetHref(c.asset_public_id);
          a.addEventListener("click", function (ev) { openAssetLink(ev, c.asset_public_id); });
          row.appendChild(a);
        });
        return row;
      }
      return el("div", "adash-empty", "표시할 블록 내용이 없습니다.");
    }

    function renderAdaptiveView() {
      const ab = report.adaptive_blocks;
      const wrap = el("div", "awb-wrap");

      // Top recipe strip + export / legacy toggle
      const topbar = el("div", "awb-topbar");
      const meta = el("div", "awb-topbar__meta");
      meta.appendChild(el("span", "", "자동 진단 · " + (ab.situation_label || "종합형")));
      meta.appendChild(el("span", "", "·"));
      meta.appendChild(el("span", "", report.ai_mode === "gemini_hybrid" ? "AI 정리 (" + (report.ai_model || "Gemini") + ")" : "규칙 병합 (0원)"));
      topbar.appendChild(meta);

      const acts = el("div", "adash-actions");
      const legacyBtn = el("button", "adash-btn", "4컷 상세 뷰");
      legacyBtn.type = "button";
      legacyBtn.addEventListener("click", function () {
        state.useLegacy4Cut = true;
        render();
      });
      acts.appendChild(legacyBtn);

      if (cfg.xlsxUrl) {
        const xA = el("a", "adash-btn", "엑셀(.xlsx)");
        xA.href = cfg.xlsxUrl;
        acts.appendChild(xA);
      }
      if (cfg.fullReportUrl) {
        const fA = el("a", "adash-btn", "새 창 크게 보기 ↗");
        fA.href = cfg.fullReportUrl;
        fA.target = "_blank";
        fA.rel = "noopener noreferrer";
        acts.appendChild(fA);
      }
      if (typeof cfg.onSubmitReview === "function") {
        const revBtn = el("button", "adash-btn", "문서 리뷰 상신");
        revBtn.type = "button";
        revBtn.addEventListener("click", cfg.onSubmitReview);
        acts.appendChild(revBtn);
      }
      topbar.appendChild(acts);
      wrap.appendChild(topbar);

      // Verdict (Answer-First)
      const verdict = el("section", "awb-verdict");
      verdict.appendChild(el("p", "awb-verdict__kicker", report.title || ab.situation_label || "보고서"));
      const h1 = el("h1", "awb-verdict__headline");
      const vLines = (ab.verdict_lines && ab.verdict_lines.length > 0) ? ab.verdict_lines : [report.title || "분석 결과"];
      vLines.forEach(function (line, idx) {
        if (idx > 0) h1.appendChild(document.createElement("br"));
        h1.appendChild(document.createTextNode(line));
      });
      verdict.appendChild(h1);
      (ab.sub_lines || []).forEach(function (sl) {
        verdict.appendChild(el("p", "awb-verdict__sub", sl));
      });
      wrap.appendChild(verdict);

      if (state.statusMsg) {
        const st = el("p", "adash-status", state.statusMsg);
        st.setAttribute("role", "status");
        wrap.appendChild(st);
      }

      // Dynamic Mounted Blocks
      const avail = ab.available_blocks || [];
      const defs = ab.default_blocks || [];
      const labelOf = function (id) {
        const found = avail.find(function (b) { return b.id === id; });
        return found ? found.label : id;
      };

      if (state.mountedBlocks.length === 0) {
        wrap.appendChild(el("div", "adash-empty", "아래에서 필요한 블록을 눌러 추가하세요."));
      } else {
        state.mountedBlocks.forEach(function (blockId) {
          const blk = el("section", "awb-block");
          const head = el("div", "awb-block__head");
          const left = el("div", "awb-block__head-left");
          left.appendChild(el("h2", "awb-block__title", labelOf(blockId)));
          left.appendChild(el("span", "awb-block__origin", defs.indexOf(blockId) !== -1 ? "자동 선택" : "직접 추가"));
          head.appendChild(left);

          const remBtn = el("button", "adash-btn", "빼기");
          remBtn.type = "button";
          remBtn.addEventListener("click", function () {
            state.mountedBlocks = state.mountedBlocks.filter(function (id) { return id !== blockId; });
            render();
          });
          head.appendChild(remBtn);
          blk.appendChild(head);
          blk.appendChild(renderAdaptiveBlockBody(blockId, ab, report.aggregation, report.schedule));
          wrap.appendChild(blk);
        });
      }

      // Add/Remove Block Dock (0-KRW)
      const dock = el("section", "awb-dock");
      const dHead = el("div", "awb-dock__head");
      dHead.appendChild(el("h3", "awb-dock__title", "블록 추가 · 빼기 (API 추가 호출 없음 · 0원)"));
      const resetBtn = el("button", "adash-btn", "기본 조합으로");
      resetBtn.type = "button";
      resetBtn.addEventListener("click", function () {
        state.mountedBlocks = defs.slice();
        render();
      });
      dHead.appendChild(resetBtn);
      dock.appendChild(dHead);

      const dBtns = el("div", "awb-dock__buttons");
      avail.forEach(function (b) {
        const on = state.mountedBlocks.indexOf(b.id) !== -1;
        const btn = el("button", "adash-btn", (on ? "✓ " : "+ ") + b.label);
        btn.type = "button";
        btn.setAttribute("aria-pressed", String(on));
        btn.addEventListener("click", function () {
          if (on) {
            state.mountedBlocks = state.mountedBlocks.filter(function (id) { return id !== b.id; });
          } else {
            state.mountedBlocks = state.mountedBlocks.concat([b.id]);
          }
          render();
        });
        dBtns.appendChild(btn);
      });
      dock.appendChild(dBtns);
      wrap.appendChild(dock);

      // In-Report Follow-up Query
      wrap.appendChild(renderFollowupSection());
      return wrap;
    }

    function render() {
      syncThemeAttr();
      clearNode(container);

      if (report.adaptive_blocks && !state.useLegacy4Cut) {
        container.appendChild(renderAdaptiveView());
        return;
      }

      const isSchedule = report.report_mode === "schedule_briefing" && report.schedule;
      const isMetric = report.aggregation && (report.aggregation.total_aligned_rows || 0) > 0;
      const dash = report.dashboard || {};

      if (report.adaptive_blocks) {
        const backBar = el("div", "adash-actions");
        const backBtn = el("button", "adash-btn adash-btn--primary", "← 가변 블록 뷰로 돌아가기 (0원)");
        backBtn.type = "button";
        backBtn.addEventListener("click", function () {
          state.useLegacy4Cut = false;
          render();
        });
        backBar.appendChild(backBtn);
        container.appendChild(backBar);
      }

      container.appendChild(renderHeader());
      if (report.gemini_hint && report.ai_mode !== "gemini_hybrid") {
        container.appendChild(el("div", "adash-notice", report.gemini_hint));
      }
      if (state.statusMsg) {
        const st = el("p", "adash-status", state.statusMsg);
        st.setAttribute("role", "status");
        container.appendChild(st);
      }
      container.appendChild(renderControls(isSchedule, isMetric, report.schedule, report.aggregation));

      if (state.cut === "ALL" || state.cut === "CUT1") {
        container.appendChild(renderTier1(isSchedule, isMetric, report.schedule, report.aggregation, dash));
      }
      if (state.cut === "ALL" || state.cut === "CUT2") {
        container.appendChild(renderTier2(isSchedule, isMetric, report.schedule, report.aggregation, dash));
      }
      if ((state.cut === "ALL" || state.cut === "CUT3") && isSchedule && report.schedule) {
        container.appendChild(renderProjectTimeline(report.schedule, dash));
      }
      if (state.cut === "ALL" || state.cut === "CUT4") {
        container.appendChild(buildTier4CardsNode(isSchedule, isMetric, report.schedule, report.aggregation, dash));
      }
      if (state.cut === "ALL" || state.cut === "FOLLOWUP") {
        container.appendChild(renderFollowupSection());
      }
    }

    render();
  }

  function mountWorkboard(container, data, opts) {
    if (!container || !data || !data.board) return;
    const cfg = opts || {};
    const snap = data.snapshot || {};
    const board = data.board || {};
    const checks = Object.assign({}, data.checks || {});
    const fakeReport = { schedule: board.schedule, dashboard: { workstreams: (board.schedule && board.schedule.workstreams) || [] } };
    enrichScheduleClientSide(fakeReport);

    const upcoming = (board.schedule && board.schedule.upcoming_tasks) || [];
    const sortedUpcoming = upcoming.slice().sort(function (a, b) {
      return (b.is_urgent ? 1 : 0) - (a.is_urgent ? 1 : 0) || (b.importance_score || 0) - (a.importance_score || 0);
    });
    const wbState = {
      dept: "ALL",
      selectedTaskId: sortedUpcoming[0] ? sortedUpcoming[0].asset_public_id : "",
      timelineMode: "linked",
      collapsedProjects: {},
    };

    function formatKoDate(iso) {
      if (!iso || typeof iso !== "string") return "-";
      if (iso.length >= 10 && iso[4] === "-" && iso[7] === "-") {
        return Number(iso.slice(5, 7)) + "월 " + Number(iso.slice(8, 10)) + "일";
      }
      return iso;
    }

    function formatSyncTs(iso) {
      if (!iso) return "-";
      try {
        const d = new Date(iso);
        return (d.getMonth() + 1) + "월 " + d.getDate() + "일 " + String(d.getHours()).padStart(2, "0") + ":" + String(d.getMinutes()).padStart(2, "0");
      } catch (_e) {
        return String(iso).slice(0, 16);
      }
    }

    function renderWb() {
      clearNode(container);
      const wrap = el("div", "awb-wrap");

      // 1. Top Status Bar (Shows 0-KRW read + incremental refresh)
      const top = el("div", "awb-topbar");
      const meta = el("div", "awb-topbar__meta");
      meta.appendChild(el("span", "", "고정 업무 보드 · 평소 조회 0원"));
      meta.appendChild(el("span", "", "·"));
      meta.appendChild(
        el(
          "span",
          "",
          (snap.ai_mode === "gemini_hybrid" ? "AI 정리됨 (" + (snap.ai_model || "Flash") + ")" : "규칙 정리") +
            " · 기준 " +
            formatSyncTs(snap.synced_at) +
            " · 문서 " +
            (snap.asset_count || 0) +
            "건"
        )
      );
      top.appendChild(meta);

      const acts = el("div", "adash-actions");
      const syncBtn = el("button", "adash-btn adash-btn--primary", cfg.busy ? "정리 중…" : (snap.stale ? "변경분 AI 재정리" : "변경분 확인 · 재정리"));
      syncBtn.type = "button";
      syncBtn.disabled = Boolean(cfg.busy);
      if (cfg.busy) syncBtn.setAttribute("aria-busy", "true");
      syncBtn.addEventListener("click", function () {
        if (typeof cfg.onRefresh === "function") cfg.onRefresh(false);
      });
      acts.appendChild(syncBtn);

      const forceBtn = el("button", "adash-btn", "AI 다시 다듬기");
      forceBtn.type = "button";
      forceBtn.disabled = Boolean(cfg.busy);
      forceBtn.addEventListener("click", function () {
        if (typeof cfg.onRefresh === "function") cfg.onRefresh(true);
      });
      acts.appendChild(forceBtn);
      top.appendChild(acts);
      wrap.appendChild(top);

      if (snap.stale) {
        wrap.appendChild(
          el(
            "div",
            "adash-notice",
            "새로 수집·변경된 문서가 감지되었습니다. '변경분 AI 재정리'를 누르면 변경분만 Flash로 1회 정리해 저장합니다."
          )
        );
      }

      // 2. Verdict Lines
      const verdict = el("section", "awb-verdict");
      verdict.appendChild(el("p", "awb-verdict__kicker", "출근 기준일 " + formatKoDate(board.anchor_date || "2027-01-04")));
      const h1 = el("h1", "awb-verdict__headline");
      (board.verdict_lines || []).forEach(function (line, i) {
        if (i > 0) h1.appendChild(document.createElement("br"));
        h1.appendChild(document.createTextNode(line));
      });
      verdict.appendChild(h1);
      (board.sub_lines || []).forEach(function (s) {
        verdict.appendChild(el("p", "awb-verdict__sub", s));
      });
      wrap.appendChild(verdict);

      // 3. Priority TOP 3 Block
      const pBlk = el("section", "awb-block");
      const pHead = el("div", "awb-block__head");
      const pLeft = el("div", "awb-block__head-left");
      pLeft.appendChild(el("h2", "awb-block__title", "지금 먼저 챙길 1·2·3순위"));
      pLeft.appendChild(el("span", "awb-block__origin", "막힘 위험 순"));
      pHead.appendChild(pLeft);
      pBlk.appendChild(pHead);

      const pList = el("div", "awb-priority-list");
      (board.priority_top3 || []).forEach(function (it) {
        const tone = it.tone === "error" || it.tone === "warning" || it.tone === "positive" ? it.tone : "neutral";
        const row = el("div", "awb-priority-row awb-priority-row--" + tone);
        const left = el("div", "");
        left.appendChild(el("div", "awb-priority-rank awb-priority-rank--" + tone, it.rank || "1순위"));
        left.appendChild(el("div", "awb-priority-level", it.level || ""));
        const right = el("div", "awb-priority-body");
        const rHead = el("div", "awb-priority-head");
        rHead.appendChild(el("p", "awb-priority-title", it.title || ""));
        if (it.due) rHead.appendChild(el("span", "awb-priority-due", it.due));
        right.appendChild(rHead);
        if (it.risk) right.appendChild(el("p", "awb-priority-risk", "놓치면 · " + it.risk));
        if (it.action) right.appendChild(el("p", "awb-priority-action", "할 일 · " + it.action));
        if (it.asset_public_id && typeof cfg.onOpenAsset === "function") {
          const btnRow = el("div", "adash-pre-links");
          const openBtn = el("button", "adash-btn", "원문 보기");
          openBtn.type = "button";
          openBtn.addEventListener("click", function () { cfg.onOpenAsset(it.asset_public_id); });
          btnRow.appendChild(openBtn);
          right.appendChild(btnRow);
        }
        row.appendChild(left);
        row.appendChild(right);
        pList.appendChild(row);
      });
      pBlk.appendChild(pList);
      wrap.appendChild(pBlk);

      // 4. Pinned Real-Data Briefings (1-click jump to RAG)
      if ((board.briefings || []).length > 0) {
        const bGrid = el("section", "awb-brief-cards");
        board.briefings.forEach(function (b) {
          const card = el("article", "awb-brief-card");
          const topPart = el("div", "");
          topPart.appendChild(el("p", "awb-brief-card__kicker", b.kicker || ""));
          topPart.appendChild(el("h3", "awb-brief-card__head", b.headline || ""));
          topPart.appendChild(el("p", "awb-brief-card__sub", b.subline || ""));
          card.appendChild(topPart);

          const bot = el("div", "adash-stack");
          const met = el("div", "awb-brief-card__metric");
          const tone = b.tone === "error" || b.tone === "warning" || b.tone === "positive" ? b.tone : "neutral";
          met.appendChild(el("strong", "awb-brief-card__val awb-brief-card__val--" + tone, b.metric_value || ""));
          met.appendChild(el("span", "awb-block__origin", b.metric_note || ""));
          bot.appendChild(met);

          const ragBtn = el("button", "adash-btn", "RAG로 자세히 보기 →");
          ragBtn.type = "button";
          ragBtn.addEventListener("click", function () {
            if (typeof cfg.onRunRag === "function") cfg.onRunRag(b.rag_preset_query || b.headline);
          });
          bot.appendChild(ragBtn);
          card.appendChild(bot);
          bGrid.appendChild(card);
        });
        wrap.appendChild(bGrid);
      }

      // 5. Department Filter Strip + 4-Quadrant Matrix (Click dot -> detail)
      const deptSet = {};
      sortedUpcoming.forEach(function (t) {
        const d = t.functional_dept || "전략기획실";
        deptSet[d] = (deptSet[d] || 0) + 1;
      });
      const deptNames = Object.keys(deptSet).sort(function (a, b) { return deptSet[b] - deptSet[a]; });

      const filtered = sortedUpcoming.filter(function (t) {
        return wbState.dept === "ALL" || (t.functional_dept || "전략기획실") === wbState.dept;
      });
      let selectedTask = filtered.find(function (t) { return t.asset_public_id === wbState.selectedTaskId; }) || filtered[0] || null;
      if (selectedTask) wbState.selectedTaskId = selectedTask.asset_public_id;

      const qBlk = el("section", "awb-block");
      const qHead = el("div", "awb-block__head");
      const qLeft = el("div", "awb-block__head-left");
      qLeft.appendChild(el("h2", "awb-block__title", "속도 × 정확성 4분면 우선순위"));
      qLeft.appendChild(el("span", "awb-block__origin", filtered.length + "건 표시 · 점 클릭 시 상세"));
      qHead.appendChild(qLeft);
      qBlk.appendChild(qHead);

      const dRow = el("div", "adash-pill-row");
      ["ALL"].concat(deptNames).forEach(function (dn) {
        const btn = el("button", "adash-pill-btn", dn === "ALL" ? "전체 부서 (" + sortedUpcoming.length + ")" : dn + " (" + deptSet[dn] + ")");
        btn.type = "button";
        btn.setAttribute("aria-pressed", String(wbState.dept === dn));
        btn.addEventListener("click", function () {
          wbState.dept = dn;
          renderWb();
        });
        dRow.appendChild(btn);
      });
      qBlk.appendChild(dRow);

      const quadSplit = el("div", "adash-quad-split");
      const svgWrap = el("div", "adash-svg-wrap");
      const svg = svgEl("svg", { viewBox: "0 0 540 330", class: "adash-svg adash-svg--quad", role: "img", "aria-label": "속도와 정확성 4분면 우선순위 표" });
      const px = 48, py = 20, pw = 468, ph = 264;
      svg.appendChild(svgEl("rect", { x: px, y: py, width: pw, height: ph, rx: 8, fill: "var(--adash-surface-2)", stroke: "var(--adash-line)", "stroke-width": 1 }));
      svg.appendChild(svgEl("rect", { x: px + pw / 2, y: py, width: pw / 2, height: ph / 2, fill: "var(--adash-brand-tint)", opacity: 0.45 }));
      svg.appendChild(svgEl("line", { x1: px + pw / 2, y1: py, x2: px + pw / 2, y2: py + ph, stroke: "var(--adash-line)", "stroke-dasharray": "4 4" }));
      svg.appendChild(svgEl("line", { x1: px, y1: py + ph / 2, x2: px + pw, y2: py + ph / 2, stroke: "var(--adash-line)", "stroke-dasharray": "4 4" }));
      svg.appendChild(svgEl("text", { x: px + pw - 10, y: py + 20, "text-anchor": "end", class: "adash-svg-label" }, "Q1 최우선 집중"));
      svg.appendChild(svgEl("text", { x: px + 10, y: py + 20, class: "adash-svg-label" }, "Q2 정밀 설계"));
      svg.appendChild(svgEl("text", { x: px + pw - 10, y: py + ph - 10, "text-anchor": "end", class: "adash-svg-label" }, "Q3 빠른 실행"));
      svg.appendChild(svgEl("text", { x: px + 10, y: py + ph - 10, class: "adash-svg-label" }, "Q4 계획 관리"));
      svg.appendChild(svgEl("text", { x: px + pw / 2, y: 312, "text-anchor": "middle", class: "adash-svg-label" }, "속도 · 마감 임박도 →"));
      svg.appendChild(svgEl("text", { x: 18, y: py + ph / 2, "text-anchor": "middle", class: "adash-svg-label", transform: "rotate(-90 18 " + (py + ph / 2) + ")" }, "정확성 · 막힘 영향 →"));

      filtered.slice(0, 28).forEach(function (t) {
        const cx = px + ((Math.max(10, Math.min(96, t.speed_score || 50)) - 10) / 86) * pw;
        const cy = py + ph - ((Math.max(10, Math.min(96, t.accuracy_score || 50)) - 10) / 86) * ph;
        const sel = selectedTask && selectedTask.asset_public_id === t.asset_public_id;
        const isDone = Boolean(checks[t.asset_public_id]);
        const dotFill = isDone ? "var(--adash-muted)" : (t.quadrant === "Q1_URGENT_PRECISE" ? "var(--adash-miss)" : t.quadrant === "Q2_DEEP_PRECISE" ? "var(--adash-brand)" : "var(--adash-warn)");
        const g = svgEl("g", { class: "adash-svg-clickable", tabindex: 0, role: "button", "aria-label": t.title });
        if (sel) {
          g.appendChild(svgEl("circle", { cx: cx, cy: cy, r: 14, fill: dotFill, opacity: 0.22 }));
        }
        g.appendChild(svgEl("circle", { cx: cx, cy: cy, r: sel ? 7.5 : 5.5, fill: dotFill, stroke: "var(--adash-surface)", "stroke-width": 2 }));
        const pick = function () {
          wbState.selectedTaskId = t.asset_public_id;
          renderWb();
        };
        g.addEventListener("click", pick);
        g.addEventListener("keydown", function (ev) {
          if (ev.key === "Enter" || ev.key === " ") { ev.preventDefault(); pick(); }
        });
        svg.appendChild(g);
      });
      svgWrap.appendChild(svg);
      quadSplit.appendChild(svgWrap);

      // Selected Task Detail Card
      const insp = el("div", "adash-inspector-card");
      if (!selectedTask) {
        insp.appendChild(el("p", "adash-muted", "표시할 과업이 없습니다."));
      } else {
        const qMeta = QUADRANT_META[selectedTask.quadrant] || QUADRANT_META.Q4_PLANNED;
        insp.appendChild(el("p", "awb-verdict__kicker", qMeta.short + " · " + (selectedTask.functional_dept || "전략기획실")));
        insp.appendChild(el("h3", "adash-task-title", selectedTask.title));
        const kv = el("div", "awb-kv-list");
        [
          ["마감일", formatKoDate(selectedTask.due_end || selectedTask.due_start) + " (" + (selectedTask.status || "예정") + ")"],
          ["중요도 점수", "중요도 " + (selectedTask.importance_score || 50) + " · 속도 " + (selectedTask.speed_score || 50) + " · 정확성 " + (selectedTask.accuracy_score || 50)],
          ["근거 요약", selectedTask.summary_line || selectedTask.matrix_rationale || "-"],
        ].forEach(function (pair) {
          const r = el("div", "awb-kv-row");
          r.appendChild(el("span", "awb-kv-key", pair[0]));
          r.appendChild(el("span", "awb-kv-val", pair[1]));
          kv.appendChild(r);
        });
        insp.appendChild(kv);

        const btnRow = el("div", "adash-actions");
        const isDone = Boolean(checks[selectedTask.asset_public_id]);
        const chkBtn = el("button", "adash-btn", isDone ? "✓ 완료 해제" : "완료 체크");
        chkBtn.type = "button";
        chkBtn.setAttribute("aria-pressed", String(isDone));
        chkBtn.addEventListener("click", function () {
          const next = !Boolean(checks[selectedTask.asset_public_id]);
          checks[selectedTask.asset_public_id] = next;
          if (typeof cfg.onToggleCheck === "function") cfg.onToggleCheck(selectedTask.asset_public_id, next);
          renderWb();
        });
        btnRow.appendChild(chkBtn);

        const ragQBtn = el("button", "adash-btn adash-btn--primary", "이 과업 RAG 질의");
        ragQBtn.type = "button";
        ragQBtn.addEventListener("click", function () {
          if (typeof cfg.onRunRag === "function") {
            cfg.onRunRag(selectedTask.title + " 선행 조건과 실행 체크리스트 정리해 줘");
          }
        });
        btnRow.appendChild(ragQBtn);

        if (typeof cfg.onOpenAsset === "function") {
          const docBtn = el("button", "adash-btn", "원문 열기");
          docBtn.type = "button";
          docBtn.addEventListener("click", function () { cfg.onOpenAsset(selectedTask.asset_public_id); });
          btnRow.appendChild(docBtn);
        }
        insp.appendChild(btnRow);
      }
      quadSplit.appendChild(insp);
      qBlk.appendChild(quadSplit);
      wrap.appendChild(qBlk);

      // 6. Project x Schedule Checklist / Timeline (Server-Persisted Checks)
      const sBlk = el("section", "awb-block");
      const sHead = el("div", "awb-block__head");
      const sLeft = el("div", "awb-block__head-left");
      const doneCnt = filtered.filter(function (t) { return Boolean(checks[t.asset_public_id]); }).length;
      sLeft.appendChild(el("h2", "awb-block__title", "프로젝트별 스케줄러 · 체크리스트"));
      sLeft.appendChild(el("span", "awb-block__origin", doneCnt + " / " + filtered.length + " 완료 (DB 자동 저장)"));
      sHead.appendChild(sLeft);

      const modeActs = el("div", "adash-actions");
      [["linked", "상세 연결 보기"], ["projects", "프로젝트별 요약"]].forEach(function (pair) {
        const mb = el("button", "adash-btn", pair[1]);
        mb.type = "button";
        mb.setAttribute("aria-pressed", String(wbState.timelineMode === pair[0]));
        mb.addEventListener("click", function () {
          wbState.timelineMode = pair[0];
          renderWb();
        });
        modeActs.appendChild(mb);
      });
      sHead.appendChild(modeActs);
      sBlk.appendChild(sHead);

      const groups = {};
      filtered.forEach(function (t) {
        const gName = t.category || "일반 기획·협업";
        if (!groups[gName]) groups[gName] = [];
        groups[gName].push(t);
      });
      const gNames = Object.keys(groups);
      if (gNames.length === 0) {
        sBlk.appendChild(el("div", "adash-empty", "선택한 부서의 예정 일정이 없습니다."));
      } else {
        gNames.forEach(function (gn) {
          const tasks = groups[gn].slice().sort(function (a, b) { return (a.due_end || "").localeCompare(b.due_end || ""); });
          const minD = tasks[0] && (tasks[0].due_start || tasks[0].due_end);
          const maxD = tasks[tasks.length - 1] && (tasks[tasks.length - 1].due_end || tasks[tasks.length - 1].due_start);
          const isCollapsed = wbState.timelineMode === "projects" && !wbState.collapsedProjects[gn];

          const pBtn = el("button", "awb-group-btn");
          pBtn.type = "button";
          pBtn.appendChild(el("span", "awb-check-title", (isCollapsed ? "▸ " : "▾ ") + gn + " (" + tasks.length + "건 · " + formatKoDate(minD) + " ~ " + formatKoDate(maxD) + ")"));
          pBtn.addEventListener("click", function () {
            wbState.collapsedProjects[gn] = !wbState.collapsedProjects[gn];
            if (wbState.timelineMode === "linked") {
              wbState.timelineMode = "projects";
              wbState.collapsedProjects[gn] = false;
            }
            renderWb();
          });
          sBlk.appendChild(pBtn);

          if (!isCollapsed) {
            tasks.forEach(function (t) {
              const checked = Boolean(checks[t.asset_public_id]);
              const rowBtn = el("button", "awb-check-btn");
              rowBtn.type = "button";
              rowBtn.setAttribute("aria-pressed", String(checked));
              rowBtn.appendChild(el("span", "awb-check-box", checked ? "✓" : ""));
              const col = el("div", "");
              col.appendChild(el("span", "awb-check-title", t.title));
              col.appendChild(
                el(
                  "span",
                  "awb-check-sub",
                  formatKoDate(t.due_end || t.due_start) + " · " + (t.functional_dept || "") + (t.summary_line ? " · " + t.summary_line.slice(0, 60) : "")
                )
              );
              rowBtn.appendChild(col);
              rowBtn.addEventListener("click", function () {
                const next = !Boolean(checks[t.asset_public_id]);
                checks[t.asset_public_id] = next;
                if (typeof cfg.onToggleCheck === "function") cfg.onToggleCheck(t.asset_public_id, next);
                renderWb();
              });
              sBlk.appendChild(rowBtn);
            });
          }
        });
      }
      wrap.appendChild(sBlk);

      container.appendChild(wrap);
    }

    renderWb();
  }

  window.MoaAtlasDashboard = { mount: mountDashboard, mountWorkboard: mountWorkboard };

  const standaloneRoot = document.getElementById("atlas-dash-root");
  const dataNode = document.getElementById("atlas-dashboard-data");
  if (standaloneRoot && dataNode) {
    try {
      const payload = JSON.parse(dataNode.textContent || "{}");
      mountDashboard(standaloneRoot, payload, {
        inline: false,
        includeRef: standaloneRoot.getAttribute("data-include-ref") === "1",
        runId: standaloneRoot.getAttribute("data-run-id") || "",
        csrfToken: standaloneRoot.getAttribute("data-csrf") || "",
      });
    } catch (_e) {
      /* keep SSR fallback */
    }
  }
})();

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

      const quickRow = el("div", "adash-pill-row");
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

    function render() {
      syncThemeAttr();
      clearNode(container);
      const isSchedule = report.report_mode === "schedule_briefing" && report.schedule;
      const isMetric = report.aggregation && (report.aggregation.total_aligned_rows || 0) > 0;
      const dash = report.dashboard || {};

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

  window.MoaAtlasDashboard = { mount: mountDashboard };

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

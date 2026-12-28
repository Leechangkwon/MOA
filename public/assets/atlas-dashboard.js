(function () {
  "use strict";

  const SVG_NS = "http://www.w3.org/2000/svg";
  const THEME_KEY = "moa_adash_theme";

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

  function mountDashboard(container, report, opts) {
    if (!container || !report) return;
    const cfg = opts || {};
    const inline = Boolean(cfg.inline);
    const includeRef = Boolean(cfg.includeRef);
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

    const state = {
      cut: "ALL",
      category: "ALL",
      period: "ALL",
      search: "",
      viewMode: "summary",
      filtersCollapsed: false,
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

    function brandHex() {
      return state.theme === "dark" ? "#5eead4" : "#0f6a5c";
    }

    function softHex() {
      return state.theme === "dark" ? "#2dd4bf" : "#7ecbb9";
    }

    function midHex() {
      return state.theme === "dark" ? "#14b8a6" : "#2a9582";
    }

    function trackHex() {
      return state.theme === "dark" ? "#1e293b" : "#e2e8f0";
    }

    function fgContrastHex() {
      return state.theme === "dark" ? "#042f2e" : "#ffffff";
    }

    function heatHex(level) {
      const light = ["#e2e8f0", "#ccebe4", "#7ecbb9", "#2a9582", "#0f6a5c"];
      const dark = ["#1e293b", "#134e4a", "#0f766e", "#14b8a6", "#5eead4"];
      const idx = Math.max(0, Math.min(4, level));
      return state.theme === "dark" ? dark[idx] : light[idx];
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

    function computeFilteredTasks(sched) {
      const upcoming = (sched && sched.upcoming_tasks) || [];
      const prior = (sched && sched.prior_tasks) || [];
      const pool = state.period === "선행 (~1/3)" ? prior : upcoming;
      const q = state.search.trim().toLowerCase();
      return pool.filter(function (t) {
        if (state.category !== "ALL" && t.category !== state.category) return false;
        if (state.period !== "ALL" && state.period !== "선행 (~1/3)" && t.period_bucket !== state.period) return false;
        if (q) {
          const hay = [t.title, t.category, t.assignee, t.summary_line, (t.action_items || []).join(" ")]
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
      const pct = total > 0 ? Math.round((done / total) * 100) : 0;
      return { total: total, done: done, pct: pct };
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
        el("span", "adash-badge", "필터 · 갈래: " + state.category + " · 시기: " + state.period)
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

      // 4-Cut Quick-Jump Switcher
      const cutRow = el("div", "adash-pill-row");
      [
        ["ALL", "전체 3단 대시보드"],
        ["CUT1", "1컷 · KPI·브리핑"],
        ["CUT2", "2컷 · 상황별 차트 4종"],
        ["CUT3", "3컷 · 선후연계·체크리스트"],
        ["CUT4", "4컷 · 부서·원천근거"],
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
        const catCounts = {};
        (sched.upcoming_tasks || []).forEach(function (t) {
          catCounts[t.category] = (catCounts[t.category] || 0) + 1;
        });
        const catRow = el("div", "adash-pill-row");
        const allBtn = el("button", "adash-pill-btn", "전체 갈래 (" + (sched.upcoming_tasks || []).length + ")");
        allBtn.type = "button";
        allBtn.setAttribute("aria-pressed", state.category === "ALL" ? "true" : "false");
        allBtn.addEventListener("click", function () {
          state.category = "ALL";
          render();
        });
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
        allY.addEventListener("click", function () {
          state.period = "ALL";
          render();
        });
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
      sIn.placeholder = isSchedule ? "과업명 · 담당 주체 · 선행 일정 검색…" : "월 · 항목 · 출처 검색…";
      sIn.value = state.search;
      let composing = false;
      sIn.addEventListener("compositionstart", function () { composing = true; });
      sIn.addEventListener("compositionend", function () {
        composing = false;
        state.search = sIn.value;
        renderTier3Only();
      });
      sIn.addEventListener("input", function () {
        if (composing) return;
        state.search = sIn.value;
        renderTier3Only();
      });
      sIn.addEventListener("keydown", function (ev) {
        if (ev.isComposing || ev.keyCode === 229) return;
        if (ev.key === "Enter") {
          state.search = sIn.value;
          renderTier3Only();
        }
      });
      sRow.appendChild(sIn);

      if (state.category !== "ALL" || state.period !== "ALL" || state.search || state.cut !== "ALL") {
        const resetBtn = el("button", "adash-btn", "필터 초기화");
        resetBtn.type = "button";
        resetBtn.addEventListener("click", function () {
          state.category = "ALL";
          state.period = "ALL";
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
        const fwCnt = Number(sched.first_week_count || 0);
        const preCnt = (sched.prior_tasks || []).length;
        const preDone = (sched.prior_tasks || []).filter(function (p) {
          return p.status === "완료" || p.status === "컨펌 완료/결과 정리";
        }).length;
        const fwPct = upCnt > 0 ? Math.round((fwCnt / upCnt) * 100) : 0;
        const prePct = preCnt > 0 ? Math.round((preDone / preCnt) * 100) : 100;
        const chk = checklistStats(sched);
        kpiItems.push(["1/4 이후 예정·진행", upCnt + "건", "기준일 " + (sched.anchor_date || "-"), 100]);
        kpiItems.push(["출근 첫 주 긴급 마감", fwCnt + "건", "전체의 " + fwPct + "% 우선 착수", fwPct]);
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

    // Chart 1 (Schedule): True 3-Column Filled-Ribbon Sankey Diagram
    function renderSankeyChart(sched, dash) {
      const card = el("article", "adash-card adash-chart-card--wide");
      card.appendChild(el("h2", "adash-sec-title", "2단(2컷) · 선행(~1/3) ➔ 업무 갈래 ➔ 1/4 이후 마감 생키 흐름도 (Sankey · 클릭 시 필터)"));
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

      const leftDone = activeStreams.filter(function (s) { return s.completed_pre_count > 0; }).length;
      const leftPending = activeStreams.filter(function (s) { return s.pre_count > s.completed_pre_count; }).length;
      const leftNew = activeStreams.filter(function (s) { return s.pre_count === 0; }).length;
      const leftBuckets = [
        { lbl: "선행 완료 포함", cnt: Math.max(1, leftDone), y: topY, h: 64, fill: brandHex() },
        { lbl: "선행 진행·확인", cnt: Math.max(1, leftPending), y: topY + 76, h: 68, fill: midHex() },
        { lbl: "1/4 신규 착수", cnt: Math.max(1, leftNew), y: topY + 156, h: 56, fill: softHex() },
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

        // Left -> Center Ribbon
        const pathL = "M 40 " + ly1 + " C 180 " + ly1 + ", 210 " + mn.y + ", 340 " + mn.y +
          " L 340 " + (mn.y + mn.h) + " C 210 " + (mn.y + mn.h) + ", 180 " + ly2 + ", 40 " + ly2 + " Z";
        g.appendChild(svgEl("path", { d: pathL, fill: lb.fill, "fill-opacity": op }));

        // Center -> Right Ribbon (split into urgent vs later)
        const rbIdx = ws.first_week_count > 0 ? 0 : (ws.post_count >= 3 ? 1 : 2);
        const rb = rightBuckets[rbIdx];
        const ry1 = rb.y + rb.h * 0.2;
        const ry2 = rb.y + rb.h * 0.8;
        const pathR = "M 358 " + mn.y + " C 510 " + mn.y + ", 550 " + ry1 + ", 700 " + ry1 +
          " L 700 " + ry2 + " C 550 " + ry2 + ", 510 " + (mn.y + mn.h) + ", 358 " + (mn.y + mn.h) + " Z";
        g.appendChild(svgEl("path", { d: pathR, fill: brandHex(), "fill-opacity": op }));

        // Center Node Bar + Label
        g.appendChild(svgEl("rect", {
          x: mn.x,
          y: mn.y,
          width: mn.w,
          height: mn.h,
          rx: 4,
          fill: isSel ? brandHex() : midHex(),
        }));
        g.appendChild(svgEl("text", {
          x: mn.x + 26,
          y: mn.y + mn.h / 2 + 4,
          class: "adash-svg-label",
        }, ws.stream_name + " (선행 " + ws.pre_count + " → 예정 " + ws.post_count + ")"));
        svg.appendChild(g);
      });

      const wrap = el("div", "adash-svg-wrap");
      wrap.appendChild(svg);
      card.appendChild(wrap);
      return card;
    }

    // Chart 2: Tonal Intensity Heatmap
    function renderHeatmapChart(dash) {
      const card = el("article", "adash-card");
      card.appendChild(el("h2", "adash-sec-title", "시기 × 업무 갈래 집중도 히트맵 (Heatmap · 셀 클릭 시 필터)"));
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

    // Chart 3: Priority-Shift Slope Chart (Pre-Jan-4 vs Post-Jan-4)
    function renderScheduleSlopeChart(sched, dash) {
      const card = el("article", "adash-card");
      card.appendChild(el("h2", "adash-sec-title", "선행(~1/3) → 후속(1/4~) 비중 변화 슬로프 (Slope · 클릭 시 필터)"));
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
        g.appendChild(svgEl("line", {
          x1: x1,
          y1: y1.toFixed(1),
          x2: x2,
          y2: y2.toFixed(1),
          stroke: growing ? brandHex() : softHex(),
          "stroke-width": isSel ? 4.5 : (growing ? 3 : 2),
        }));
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

    // Chart 4: Stacked Urgency Comparison Bar Chart
    function renderComparisonBarChart(streams) {
      const card = el("article", "adash-card adash-chart-card--wide");
      card.appendChild(el("h2", "adash-sec-title", "갈래별 긴급도 비교 막대 (1주차 긴급 vs 1월 중하순 이후 · 클릭 시 필터)"));
      if (!streams || streams.length === 0) {
        card.appendChild(el("p", "adash-muted", "비교 데이터가 없습니다."));
        return card;
      }
      const maxTot = Math.max.apply(null, streams.map(function (s) { return s.post_count || 1; }).concat([1]));
      const rowH = 38;
      const h = 36 + streams.length * rowH;
      const svg = svgEl("svg", { viewBox: "0 0 740 " + h, class: "adash-svg", role: "img", "aria-label": "갈래별 긴급도 비교 막대 차트" });

      svg.appendChild(svgEl("rect", { x: 180, y: 6, width: 14, height: 10, rx: 2, fill: brandHex() }));
      svg.appendChild(svgEl("text", { x: 200, y: 15, class: "adash-svg-sub" }, "1주차 긴급 (~1/10)"));
      svg.appendChild(svgEl("rect", { x: 330, y: 6, width: 14, height: 10, rx: 2, fill: softHex() }));
      svg.appendChild(svgEl("text", { x: 350, y: 15, class: "adash-svg-sub" }, "1월 중순~3월 이후"));

      streams.forEach(function (s, idx) {
        const y = 26 + idx * rowH;
        const g = svgEl("g", { class: "adash-svg-clickable" });
        g.addEventListener("click", function () {
          state.category = state.category === s.stream_name ? "ALL" : s.stream_name;
          render();
        });
        g.appendChild(svgEl("text", { x: 4, y: y + 17, class: "adash-svg-label" }, s.stream_name));
        const bw = Math.round(((s.post_count || 0) / maxTot) * 420);
        const uw = Math.round(((s.first_week_count || 0) / maxTot) * 420);
        g.appendChild(svgEl("rect", { x: 180, y: y + 2, width: 420, height: 20, rx: 5, fill: trackHex() }));
        if (bw > 0) g.appendChild(svgEl("rect", { x: 180, y: y + 2, width: bw, height: 20, rx: 5, fill: softHex() }));
        if (uw > 0) g.appendChild(svgEl("rect", { x: 180, y: y + 2, width: uw, height: 20, rx: 5, fill: brandHex() }));
        g.appendChild(svgEl("text", { x: 612, y: y + 16, class: "adash-svg-sub" }, "긴급 " + s.first_week_count + " / 총 " + s.post_count + "건"));
        svg.appendChild(g);
      });

      const wrap = el("div", "adash-svg-wrap");
      wrap.appendChild(svg);
      card.appendChild(wrap);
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
            renderTier3Only();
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

      // Waterfall Bridge Card (Annual -> Grand Total)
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
        grid.appendChild(renderSankeyChart(sched, dash));
        grid.appendChild(renderHeatmapChart(dash));
        grid.appendChild(renderScheduleSlopeChart(sched, dash));
        grid.appendChild(renderComparisonBarChart(dash.workstreams || sched.workstreams || []));
      } else if (isMetric && agg) {
        grid.appendChild(renderMetricCharts(agg));
      }
      return grid;
    }

    function buildTier3Node(isSchedule, isMetric, sched, agg, dash) {
      const wrap = el("section", "adash-card");
      wrap.id = "adash-tier3-section";

      if (isSchedule && sched) {
        const streams = (dash.workstreams && dash.workstreams.length > 0 ? dash.workstreams : (sched.workstreams || []));
        if (streams.length > 0 && state.category === "ALL") {
          wrap.appendChild(el("h2", "adash-sec-title", "3단(3컷) · 업무 갈래별 선행(~1/3) ↔ 후속(1/4~) 연계 로드맵"));
          const fcGrid = el("div", "adash-flow-cards");
          streams.forEach(function (ws) {
            const fc = el("div", "adash-flow-card");
            const hd = el("div", "adash-flow-row");
            hd.appendChild(el("strong", "", ws.stream_name));
            hd.appendChild(el("span", "adash-badge adash-badge--brand", ws.owner_hint));
            fc.appendChild(hd);
            fc.appendChild(el("div", "adash-muted", "선행(~1/3): " + ws.pre_summary));
            fc.appendChild(el("div", "adash-muted", "후속(1/4~): " + ws.post_summary));
            fc.appendChild(el("div", "adash-muted", "연계: " + ws.dependency_note));
            fcGrid.appendChild(fc);
          });
          wrap.appendChild(fcGrid);
        }

        const items = computeFilteredTasks(sched);
        const hd = el("div", "adash-tier3-head");
        hd.appendChild(el("h2", "adash-sec-title", "실행 과업 · 연관 선행 일정 & 체크리스트 (" + items.length + "건)"));
        hd.appendChild(el("span", "adash-muted", "갈래: " + state.category + " · 시기: " + state.period));
        wrap.appendChild(hd);

        if (items.length === 0) {
          wrap.appendChild(el("div", "adash-empty", "선택한 필터 조건에 해당하는 과업이 없습니다."));
          return wrap;
        }

        const grid = el("div", "adash-task-grid");
        items.forEach(function (t) {
          const card = el("article", "adash-task-card");
          const meta = el("div", "adash-task-meta");
          meta.appendChild(el("span", "adash-badge adash-badge--brand", t.category || "기타"));
          meta.appendChild(el("span", t.is_urgent ? "adash-badge adash-badge--warn" : "adash-badge", t.status || "예정"));
          meta.appendChild(el("span", "adash-badge", t.due_raw || t.due_end || "-"));
          if (t.assignee) meta.appendChild(el("span", "adash-badge", t.assignee));
          card.appendChild(meta);

          card.appendChild(el("h3", "adash-task-title", t.title));
          if (t.summary_line) {
            card.appendChild(el("p", "adash-summary-text", t.summary_line));
          }

          if ((t.predecessor_links || []).length > 0) {
            const preBox = el("div", "adash-pre-box");
            preBox.appendChild(el("div", "adash-pre-title", "🔗 연관 이전 일정 (~1/3 참고)"));
            const links = el("div", "adash-pre-links");
            t.predecessor_links.forEach(function (p) {
              const labelTxt = (p.due_end ? p.due_end.slice(5) + " " : "") + p.title + " [" + (p.status || "선행") + "]";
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
            if (state.viewMode === "summary" && acts.length > 2) {
              card.appendChild(el("span", "adash-muted", "+ 세부 할 일 " + (acts.length - 2) + "개 (상세 보기에서 전체 확인)"));
            }
          }

          const foot = el("div", "adash-task-meta");
          const openA = el("a", "adash-btn", "데이터 지도 원문 ↗");
          openA.href = assetHref(t.asset_public_id);
          openA.addEventListener("click", function (ev) { openAssetLink(ev, t.asset_public_id); });
          foot.appendChild(openA);
          card.appendChild(foot);
          grid.appendChild(card);
        });
        wrap.appendChild(grid);
        return wrap;
      }

      if (isMetric && agg) {
        const q = state.search.trim().toLowerCase();
        const rows = (agg.monthly_rollups || []).filter(function (m) {
          if (state.period !== "ALL" && !m.month.startsWith(state.period)) return false;
          if (q && !m.month.toLowerCase().includes(q) && !(m.sources || []).join(" ").toLowerCase().includes(q)) return false;
          return true;
        });
        wrap.appendChild(el("h2", "adash-sec-title", "3단(3컷) · 월별 확정 내역 (" + rows.length + "개월)"));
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
        return wrap;
      }

      const q = state.search.trim().toLowerCase();
      const cits = (report.citations || []).filter(function (c) {
        if (!q) return true;
        return (c.asset_title + " " + c.snippet).toLowerCase().includes(q);
      });
      wrap.appendChild(el("h2", "adash-sec-title", "3단(3컷) · 근거 문서 상세 (" + cits.length + "건)"));
      const grid = el("div", "adash-task-grid");
      cits.forEach(function (c) {
        const card = el("article", "adash-task-card");
        const meta = el("div", "adash-task-meta");
        meta.appendChild(el("span", "adash-badge adash-badge--brand", "[" + c.citation_no + "]"));
        meta.appendChild(el("span", "adash-badge", c.source_system));
        meta.appendChild(el("span", "adash-badge", c.dept_code));
        card.appendChild(meta);
        card.appendChild(el("h3", "adash-task-title", c.asset_title));
        card.appendChild(el("pre", "adash-pre", state.viewMode === "detail" ? c.snippet : (c.snippet || "").slice(0, 260)));
        const a = el("a", "adash-btn", "원문 인스펙터 열기 ↗");
        a.href = assetHref(c.asset_public_id);
        a.addEventListener("click", function (ev) { openAssetLink(ev, c.asset_public_id); });
        card.appendChild(a);
        grid.appendChild(card);
      });
      wrap.appendChild(grid);
      return wrap;
    }

    function renderTier4(dash) {
      const frag = document.createDocumentFragment();
      if ((dash.dept_domains || []).length > 0) {
        const domWrap = el("section", "adash-card");
        domWrap.appendChild(el("h2", "adash-sec-title", "4컷 · 부서 · 업무 도메인별 현황 (클릭 시 3단 필터링)"));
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
          if (d.recent_or_past && state.viewMode === "detail") btn.appendChild(el("span", "adash-muted", "선행/기존: " + d.recent_or_past));
          if (d.filter_category) {
            btn.addEventListener("click", function () {
              state.category = state.category === d.filter_category ? "ALL" : d.filter_category;
              render();
            });
          }
          domGrid.appendChild(btn);
        });
        domWrap.appendChild(domGrid);
        frag.appendChild(domWrap);
      }

      if ((report.citations || []).length > 0) {
        const citCard = el("section", "adash-card");
        citCard.appendChild(el("h2", "adash-sec-title", "원천 근거 출처 계보 (" + report.citations.length + "건 · 클릭 시 원문 열기)"));
        const row = el("div", "adash-pre-links");
        report.citations.forEach(function (c) {
          const a = el("a", "adash-link-chip", "[" + c.citation_no + "] " + c.asset_title + " (" + c.source_system + ") ↗");
          a.href = assetHref(c.asset_public_id);
          a.addEventListener("click", function (ev) { openAssetLink(ev, c.asset_public_id); });
          row.appendChild(a);
        });
        citCard.appendChild(row);
        frag.appendChild(citCard);
      }
      return frag;
    }

    function renderTier3Only() {
      const existing = document.getElementById("adash-tier3-section");
      const isSchedule = report.report_mode === "schedule_briefing" && report.schedule;
      const isMetric = report.aggregation && (report.aggregation.total_aligned_rows || 0) > 0;
      const nextNode = buildTier3Node(isSchedule, isMetric, report.schedule, report.aggregation, report.dashboard || {});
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
      if (state.cut === "ALL" || state.cut === "CUT3") {
        container.appendChild(buildTier3Node(isSchedule, isMetric, report.schedule, report.aggregation, dash));
      }
      if (state.cut === "ALL" || state.cut === "CUT4") {
        container.appendChild(renderTier4(dash));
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
      });
    } catch (_e) {
      /* keep SSR fallback */
    }
  }
})();

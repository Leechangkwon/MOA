(function () {
  "use strict";

  const root = document.getElementById("atlas-dash-root");
  const dataNode = document.getElementById("atlas-dashboard-data");
  if (!root || !dataNode) return;

  let report = {};
  try {
    report = JSON.parse(dataNode.textContent || "{}");
  } catch (_e) {
    return;
  }

  const includeRef = root.getAttribute("data-include-ref") === "1";
  const SVG_NS = "http://www.w3.org/2000/svg";
  const CHECK_KEY = "moa_adash_checks_" + String((report.title || "run").slice(0, 32));
  const THEME_KEY = "moa_adash_theme";

  const state = {
    category: "ALL",
    period: "ALL",
    search: "",
    viewMode: "summary",
    theme: localStorage.getItem(THEME_KEY) || "light",
    checks: loadChecks(),
    statusMsg: "",
  };

  document.documentElement.setAttribute("data-theme", state.theme);

  function loadChecks() {
    try {
      return JSON.parse(localStorage.getItem(CHECK_KEY) || "{}");
    } catch (_e) {
      return {};
    }
  }

  function saveChecks() {
    try {
      localStorage.setItem(CHECK_KEY, JSON.stringify(state.checks));
    } catch (_e) {
      /* ignore quota */
    }
  }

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
    const n = Number(v || 0);
    return n.toLocaleString("ko-KR") + "원";
  }

  function assetHref(uuid) {
    if (!uuid) return "/atlas/#explorer";
    return "/atlas/?asset=" + encodeURIComponent(uuid) + "&ref=" + (includeRef ? "1" : "0") + "#explorer";
  }

  function brandHex() {
    return state.theme === "dark" ? "#5eead4" : "#0f6a5c";
  }

  function softHex() {
    return state.theme === "dark" ? "#2dd4bf" : "#99d5c9";
  }

  function trackHex() {
    return state.theme === "dark" ? "#1e293b" : "#e2e8f0";
  }

  function heatHex(level) {
    const light = ["#e2e8f0", "#ccebe4", "#7ecbb9", "#2a9582", "#0f6a5c"];
    const dark = ["#1e293b", "#134e4a", "#0f766e", "#14b8a6", "#5eead4"];
    const idx = Math.max(0, Math.min(4, level));
    return state.theme === "dark" ? dark[idx] : light[idx];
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
    const svg = svgEl("svg", { viewBox: "0 0 200 8", class: "adash-kpi__bar", role: "img", "aria-label": clamped + "%" });
    svg.appendChild(svgEl("rect", { x: 0, y: 0, width: 200, height: 8, rx: 4, fill: trackHex() }));
    if (clamped > 0) {
      svg.appendChild(svgEl("rect", { x: 0, y: 0, width: Math.round(clamped * 2), height: 8, rx: 4, fill: brandHex() }));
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

    const themeBtn = el("button", "adash-btn", state.theme === "dark" ? "☀️ 라이트 모드" : "🌙 다크 모드");
    themeBtn.type = "button";
    themeBtn.id = "adash-theme-toggle";
    themeBtn.addEventListener("click", function () {
      state.theme = state.theme === "dark" ? "light" : "dark";
      localStorage.setItem(THEME_KEY, state.theme);
      document.documentElement.setAttribute("data-theme", state.theme);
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

    const printBtn = el("button", "adash-btn adash-btn--primary", "🖨 PDF 저장 / 인쇄");
    printBtn.type = "button";
    printBtn.addEventListener("click", function () {
      window.print();
    });

    const backA = el("a", "adash-btn", "← 데이터 지도");
    backA.href = "/atlas/#rag";

    acts.appendChild(themeBtn);
    acts.appendChild(viewBtn);
    acts.appendChild(copyBtn);
    acts.appendChild(printBtn);
    acts.appendChild(backA);

    card.appendChild(left);
    card.appendChild(acts);
    return card;
  }

  function renderControls(isSchedule, isMetric, sched, agg) {
    const box = el("section", "adash-card adash-controls");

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
      box.appendChild(catRow);

      const perRow = el("div", "adash-pill-row");
      [
        ["ALL", "전체 시기"],
        ["선행 (~1/3)", "🔗 선행 (~1/3 · " + ((sched.prior_tasks || []).length) + "건)"],
        ["1월 1주차 (~1/10)", "1월 1주차 (~1/10)"],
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
      box.appendChild(perRow);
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
      box.appendChild(yrRow);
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

    if (state.category !== "ALL" || state.period !== "ALL" || state.search) {
      const resetBtn = el("button", "adash-btn", "필터 초기화");
      resetBtn.type = "button";
      resetBtn.addEventListener("click", function () {
        state.category = "ALL";
        state.period = "ALL";
        state.search = "";
        render();
      });
      sRow.appendChild(resetBtn);
    }
    box.appendChild(sRow);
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
      kpiItems.push([
        "1/4 이후 예정·진행",
        upCnt + "건",
        "기준일 " + (sched.anchor_date || "-"),
        100,
      ]);
      kpiItems.push([
        "출근 첫 주 긴급 마감",
        fwCnt + "건",
        "전체의 " + fwPct + "% 우선 착수",
        fwPct,
      ]);
      kpiItems.push([
        "연관 선행 일정 (~1/3)",
        preCnt + "건",
        "완료 " + preDone + "건 · 확인/컨펌 " + ((sched.pending_decisions || []).length) + "건",
        prePct,
      ]);
      kpiItems.push([
        "실행 체크리스트 진척률",
        chk.pct + "%",
        chk.done + " / " + chk.total + "개 완료 (클릭 저장)",
        chk.pct,
      ]);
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
    execCard.appendChild(el("h2", "adash-sec-title", "1단 · 핵심 인사이트 브리핑"));
    execCard.appendChild(el("p", "adash-summary-text", dash.executive_summary || ""));
    if ((dash.key_takeaways || []).length > 0) {
      const ul = el("ul", "adash-takeaways");
      dash.key_takeaways.forEach(function (k) {
        ul.appendChild(el("li", "", k));
      });
      execCard.appendChild(ul);
    }
    const kkCard = el("article", "adash-card");
    kkCard.appendChild(el("h2", "adash-sec-title", "카톡 공유용 요약"));
    kkCard.appendChild(el("pre", "adash-pre", report.kakao_summary || ""));
    briefGrid.appendChild(execCard);
    briefGrid.appendChild(kkCard);
    frag.appendChild(briefGrid);

    if ((dash.dept_domains || []).length > 0) {
      const domWrap = el("section", "adash-card");
      domWrap.appendChild(el("h2", "adash-sec-title", "부서 · 업무 도메인별 현황 (클릭 시 아래 목록 필터링)"));
      const domGrid = el("div", "adash-domain-grid");
      dash.dept_domains.forEach(function (d) {
        const active = d.filter_category && state.category === d.filter_category;
        const btn = el("button", "adash-domain-card");
        btn.type = "button";
        btn.setAttribute("aria-pressed", active ? "true" : "false");
        const hd = el("div", "adash-domain-card__head");
        hd.appendChild(el("strong", "", d.domain_name));
        hd.appendChild(
          el(
            "span",
            d.urgent_count > 0 ? "adash-badge adash-badge--warn" : "adash-badge adash-badge--brand",
            d.status_badge || (d.asset_count + "건")
          )
        );
        btn.appendChild(hd);
        if (d.current_focus) {
          btn.appendChild(el("span", "adash-muted", "현재: " + d.current_focus));
        }
        if (d.recent_or_past && state.viewMode === "detail") {
          btn.appendChild(el("span", "adash-muted", "선행/기존: " + d.recent_or_past));
        }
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

    return frag;
  }

  function renderScheduleFlowChart(sched, dash) {
    const card = el("article", "adash-card adash-chart-card--wide");
    card.appendChild(el("h2", "adash-sec-title", "2단 · 선행 일정(~1/3) → 1/4 이후 후속 연계 흐름도 (갈래 클릭 시 필터링)"));
    const streams = (dash.workstreams && dash.workstreams.length > 0 ? dash.workstreams : (sched && sched.workstreams)) || [];
    if (streams.length === 0) {
      card.appendChild(el("p", "adash-muted", "연계 흐름 데이터가 없습니다."));
      return card;
    }

    const rowH = 54;
    const h = 44 + streams.length * rowH;
    const svg = svgEl("svg", { viewBox: "0 0 860 " + h, class: "adash-svg", role: "img", "aria-label": "업무 갈래별 선행 후속 연계 흐름도" });
    svg.appendChild(svgEl("text", { x: 22, y: 22, class: "adash-svg-sub" }, "업무 갈래"));
    svg.appendChild(svgEl("text", { x: 260, y: 22, class: "adash-svg-sub" }, "~1/3 선행 일정"));
    svg.appendChild(svgEl("text", { x: 520, y: 22, class: "adash-svg-sub" }, "1/4~17 단기 집중"));
    svg.appendChild(svgEl("text", { x: 740, y: 22, class: "adash-svg-sub" }, "전체 예정"));

    streams.forEach(function (ws, idx) {
      const cy = 54 + idx * rowH;
      const g = svgEl("g", { class: "adash-svg-clickable", role: "button", tabindex: "0" });
      g.addEventListener("click", function () {
        state.category = state.category === ws.stream_name ? "ALL" : ws.stream_name;
        render();
      });

      const isSel = state.category === ws.stream_name;
      if (isSel) {
        g.appendChild(svgEl("rect", { x: 8, y: cy - 22, width: 844, height: 44, rx: 10, fill: heatHex(1) }));
      }
      g.appendChild(svgEl("text", { x: 22, y: cy + 4, class: "adash-svg-label" }, ws.stream_name));

      const wPre = Math.max(2, Math.min(14, ws.pre_count * 2 + 2));
      const wPost = Math.max(2, Math.min(14, ws.post_count * 2 + 2));
      g.appendChild(
        svgEl("path", {
          d: "M 285 " + cy + " C 380 " + cy + ", 420 " + cy + ", 520 " + cy,
          fill: "none",
          stroke: brandHex(),
          "stroke-width": wPre,
          "stroke-opacity": ws.pre_count > 0 ? "0.75" : "0.25",
        })
      );
      g.appendChild(
        svgEl("path", {
          d: "M 545 " + cy + " C 630 " + cy + ", 660 " + cy + ", 740 " + cy,
          fill: "none",
          stroke: softHex(),
          "stroke-width": wPost,
          "stroke-opacity": "0.8",
        })
      );

      g.appendChild(svgEl("circle", { cx: 280, cy: cy, r: 15, fill: ws.pre_count > 0 ? brandHex() : trackHex() }));
      g.appendChild(
        svgEl("text", {
          x: 280,
          y: cy + 4,
          "text-anchor": "middle",
          "font-size": "11",
          "font-weight": "700",
          fill: ws.pre_count > 0 ? (state.theme === "dark" ? "#042f2e" : "#ffffff") : (state.theme === "dark" ? "#cbd5e1" : "#334155"),
        }, String(ws.pre_count))
      );

      g.appendChild(svgEl("circle", { cx: 535, cy: cy, r: 15, fill: ws.first_week_count > 0 ? brandHex() : softHex() }));
      g.appendChild(
        svgEl("text", {
          x: 535,
          y: cy + 4,
          "text-anchor": "middle",
          "font-size": "11",
          "font-weight": "700",
          fill: state.theme === "dark" ? "#042f2e" : "#ffffff",
        }, String(ws.first_week_count))
      );

      g.appendChild(svgEl("circle", { cx: 755, cy: cy, r: 16, fill: brandHex() }));
      g.appendChild(
        svgEl("text", {
          x: 755,
          y: cy + 4,
          "text-anchor": "middle",
          "font-size": "12",
          "font-weight": "700",
          fill: state.theme === "dark" ? "#042f2e" : "#ffffff",
        }, String(ws.post_count))
      );

      svg.appendChild(g);
    });

    const wrap = el("div", "adash-svg-wrap");
    wrap.appendChild(svg);
    card.appendChild(wrap);

    const flowCards = el("div", "adash-flow-cards");
    streams.forEach(function (ws) {
      const fc = el("div", "adash-flow-card");
      const hd = el("div", "adash-flow-row");
      hd.appendChild(el("strong", "", ws.stream_name));
      hd.appendChild(el("span", "adash-badge adash-badge--brand", ws.owner_hint));
      fc.appendChild(hd);
      fc.appendChild(el("div", "adash-muted", "선행(~1/3): " + ws.pre_summary));
      fc.appendChild(el("div", "adash-muted", "후속(1/4~): " + ws.post_summary));
      fc.appendChild(el("div", "adash-muted", "연계: " + ws.dependency_note));
      flowCards.appendChild(fc);
    });
    card.appendChild(flowCards);
    return card;
  }

  function renderHeatmapChart(dash) {
    const card = el("article", "adash-card");
    card.appendChild(el("h2", "adash-sec-title", "시기 × 업무 갈래 집중도 히트맵 (셀 클릭 시 필터)"));
    const rows = dash.heatmap_rows || [];
    const cols = dash.heatmap_cols || [];
    const mat = dash.heatmap_matrix || [];
    if (rows.length === 0 || cols.length === 0) {
      card.appendChild(el("p", "adash-muted", "히트맵 데이터가 없습니다."));
      return card;
    }

    let maxV = 1;
    mat.forEach(function (r) {
      r.forEach(function (v) { if (v > maxV) maxV = v; });
    });

    const rowH = 38;
    const colW = 92;
    const leftPad = 156;
    const w = leftPad + cols.length * colW + 12;
    const h = 42 + rows.length * rowH;
    const svg = svgEl("svg", { viewBox: "0 0 " + w + " " + h, class: "adash-svg", role: "img", "aria-label": "시기별 업무 집중도 히트맵" });

    cols.forEach(function (cLbl, ci) {
      const shortLbl = cLbl.replace("1월 ", "1/").replace("주차 ", "").replace(" 이후", "~");
      svg.appendChild(
        svgEl("text", { x: leftPad + ci * colW + colW / 2, y: 20, "text-anchor": "middle", class: "adash-svg-sub" }, shortLbl)
      );
    });

    rows.forEach(function (rLbl, ri) {
      const y = 34 + ri * rowH;
      svg.appendChild(svgEl("text", { x: 8, y: y + 20, class: "adash-svg-label" }, rLbl));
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
          g.appendChild(
            svgEl("text", {
              x: x + (colW - 8) / 2,
              y: y + 19,
              "text-anchor": "middle",
              "font-size": "12",
              "font-weight": "700",
              fill: lvl >= 3 ? (state.theme === "dark" ? "#042f2e" : "#ffffff") : (state.theme === "dark" ? "#f1f5f9" : "#0f172a"),
            }, val + "건")
          );
        }
        svg.appendChild(g);
      });
    });

    const wrap = el("div", "adash-svg-wrap");
    wrap.appendChild(svg);
    card.appendChild(wrap);
    return card;
  }

  function renderComparisonBarChart(streams) {
    const card = el("article", "adash-card");
    card.appendChild(el("h2", "adash-sec-title", "갈래별 전체 과업 대 1주차 긴급 비중"));
    if (!streams || streams.length === 0) {
      card.appendChild(el("p", "adash-muted", "비교 데이터가 없습니다."));
      return card;
    }
    const maxTot = Math.max.apply(null, streams.map(function (s) { return s.post_count || 1; }).concat([1]));
    const rowH = 38;
    const h = 28 + streams.length * rowH;
    const svg = svgEl("svg", { viewBox: "0 0 540 " + h, class: "adash-svg", role: "img", "aria-label": "갈래별 과업 비교 차트" });

    streams.forEach(function (s, idx) {
      const y = 16 + idx * rowH;
      const g = svgEl("g", { class: "adash-svg-clickable" });
      g.addEventListener("click", function () {
        state.category = state.category === s.stream_name ? "ALL" : s.stream_name;
        render();
      });
      g.appendChild(svgEl("text", { x: 4, y: y + 17, class: "adash-svg-label" }, s.stream_name));
      const bw = Math.round(((s.post_count || 0) / maxTot) * 280);
      const uw = Math.round(((s.first_week_count || 0) / maxTot) * 280);
      g.appendChild(svgEl("rect", { x: 160, y: y + 2, width: 280, height: 18, rx: 5, fill: trackHex() }));
      if (bw > 0) g.appendChild(svgEl("rect", { x: 160, y: y + 2, width: bw, height: 18, rx: 5, fill: softHex() }));
      if (uw > 0) g.appendChild(svgEl("rect", { x: 160, y: y + 2, width: uw, height: 18, rx: 5, fill: brandHex() }));
      g.appendChild(
        svgEl("text", { x: 448, y: y + 16, class: "adash-svg-sub" }, "긴급 " + s.first_week_count + " / " + s.post_count + "건")
      );
      svg.appendChild(g);
    });

    const wrap = el("div", "adash-svg-wrap");
    wrap.appendChild(svg);
    card.appendChild(wrap);
    return card;
  }

  function renderMetricCharts(agg) {
    const card = el("article", "adash-card adash-chart-card--wide");
    card.appendChild(el("h2", "adash-sec-title", "2단 · 월별 확정 추이 및 평균 기준선 (막대 클릭 시 월 필터)"));
    const months = (agg.monthly_rollups || []).filter(function (m) {
      return state.period === "ALL" || m.month.startsWith(state.period);
    });
    if (months.length === 0) {
      card.appendChild(el("p", "adash-muted", "표시할 월별 집계 데이터가 없습니다."));
      return card;
    }
    const maxV = Math.max.apply(null, months.map(function (m) { return m.total_krw || 0; }).concat([1]));
    const avgV = months.reduce(function (acc, m) { return acc + (m.total_krw || 0); }, 0) / months.length;
    const avgY = 175 - (avgV / maxV) * 145;
    const step = 760 / Math.max(1, months.length);
    const barW = Math.max(10, Math.min(44, step * 0.62));
    const svg = svgEl("svg", { viewBox: "0 0 820 215", class: "adash-svg", role: "img", "aria-label": "월별 추이 막대 차트" });

    svg.appendChild(
      svgEl("line", { x1: 24, y1: avgY.toFixed(1), x2: 796, y2: avgY.toFixed(1), stroke: softHex(), "stroke-dasharray": "5 4", "stroke-width": 2 })
    );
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
    return card;
  }

  function renderTier2(isSchedule, isMetric, sched, agg, dash) {
    const grid = el("section", "adash-charts-grid");
    if (isSchedule && sched) {
      grid.appendChild(renderScheduleFlowChart(sched, dash));
      grid.appendChild(renderHeatmapChart(dash));
      grid.appendChild(renderComparisonBarChart(dash.workstreams || sched.workstreams || []));
    } else if (isMetric && agg) {
      grid.appendChild(renderMetricCharts(agg));
    }
    return grid;
  }

  function buildTier3Node(isSchedule, isMetric, sched, agg) {
    const wrap = el("section", "adash-card");
    wrap.id = "adash-tier3-section";

    if (isSchedule && sched) {
      const items = computeFilteredTasks(sched);
      const hd = el("div", "adash-tier3-head");
      hd.appendChild(el("h2", "adash-sec-title", "3단 · 실행 과업 & 연관 선행 일정 (" + items.length + "건)"));
      const fInfo = el("span", "adash-muted", "갈래: " + state.category + " · 시기: " + state.period);
      hd.appendChild(fInfo);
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
      wrap.appendChild(el("h2", "adash-sec-title", "3단 · 월별 확정 내역 (" + rows.length + "개월)"));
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
    wrap.appendChild(el("h2", "adash-sec-title", "3단 · 근거 문서 상세 (" + cits.length + "건)"));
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
      card.appendChild(a);
      grid.appendChild(card);
    });
    wrap.appendChild(grid);
    return wrap;
  }

  function renderTier3Only() {
    const existing = document.getElementById("adash-tier3-section");
    const isSchedule = report.report_mode === "schedule_briefing" && report.schedule;
    const isMetric = report.aggregation && (report.aggregation.total_aligned_rows || 0) > 0;
    const nextNode = buildTier3Node(isSchedule, isMetric, report.schedule, report.aggregation);
    if (existing && existing.parentNode) {
      existing.parentNode.replaceChild(nextNode, existing);
    } else {
      render();
    }
  }

  function render() {
    clearNode(root);
    const isSchedule = report.report_mode === "schedule_briefing" && report.schedule;
    const isMetric = report.aggregation && (report.aggregation.total_aligned_rows || 0) > 0;
    const dash = report.dashboard || {};

    root.appendChild(renderHeader());
    if (report.gemini_hint && report.ai_mode !== "gemini_hybrid") {
      root.appendChild(el("div", "adash-notice", report.gemini_hint));
    }
    if (state.statusMsg) {
      const st = el("p", "adash-status", state.statusMsg);
      st.setAttribute("role", "status");
      root.appendChild(st);
    }
    root.appendChild(renderControls(isSchedule, isMetric, report.schedule, report.aggregation));
    root.appendChild(renderTier1(isSchedule, isMetric, report.schedule, report.aggregation, dash));
    root.appendChild(renderTier2(isSchedule, isMetric, report.schedule, report.aggregation, dash));
    root.appendChild(buildTier3Node(isSchedule, isMetric, report.schedule, report.aggregation));
  }

  render();
})();

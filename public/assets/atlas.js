(function () {
  "use strict";

  const root = document.getElementById("atlas-app");
  if (!root) return;

  const csrfToken = root.getAttribute("data-csrf") || "";
  const canToggleRef = root.getAttribute("data-can-toggle-reference") === "1";

  const state = {
    tab: "departments",
    includeReference: false,
    canToggleReference: canToggleRef,
    referenceTotalCount: 0,
    googleOauthReady: false,
    bootstrap: null,
    coverage: null,
    coverageYear: "all",
    coverageDept: "",
    assets: [],
    assetsTotal: 0,
    selectedAsset: null,
    selectedBlockIdx: 0,
    lineage: [],
    filters: { q: "", dept: "", source: "", topic: "", month: "" },
    ragStatus: null,
    ragQuery: "25~26년 기공료 집계해서 보고해 줘",
    ragStart: "",
    ragEnd: "",
    ragDept: "",
    ragUseGemini: true,
    ragBusy: false,
    ragResult: null,
    ragScheduleCategoryFilter: "ALL",
    loading: false,
    error: "",
  };

  function el(tag, className, text) {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (text !== undefined && text !== null) node.textContent = String(text);
    return node;
  }

  function clearNode(node) {
    while (node.firstChild) {
      node.removeChild(node.firstChild);
    }
  }

  function refParam() {
    return state.includeReference ? "1" : "0";
  }

  async function apiJson(url, opts) {
    const headers = Object.assign({ Accept: "application/json" }, (opts && opts.headers) || {});
    if (opts && opts.method && opts.method !== "GET") {
      headers["X-CSRF-Token"] = csrfToken;
      if (opts.body && !headers["Content-Type"]) {
        headers["Content-Type"] = "application/json";
      }
    }
    const res = await fetch(url, Object.assign({}, opts, { headers, credentials: "same-origin" }));
    const data = await res.json().catch(function () {
      return {};
    });
    if (!res.ok) {
      throw new Error(data.error || "요청 처리 실패 (HTTP " + res.status + ")");
    }
    return data;
  }

  function setStatus(msg, isError) {
    const bar = document.getElementById("atlas-status-bar");
    if (!bar) return;
    bar.textContent = msg || "";
    bar.setAttribute("data-error", isError ? "1" : "0");
  }

  function syncSidebarTabs() {
    const links = document.querySelectorAll("[data-atlas-tab]");
    links.forEach(function (a) {
      const t = a.getAttribute("data-atlas-tab");
      if (t === state.tab) {
        a.classList.add("is-active");
        a.setAttribute("aria-current", "page");
      } else {
        a.classList.remove("is-active");
        a.removeAttribute("aria-current");
      }
    });
  }

  function switchTab(nextTab) {
    state.tab = nextTab;
    syncSidebarTabs();
    if (nextTab === "coverage" && !state.coverage) {
      loadCoverage();
      return;
    }
    if (nextTab === "explorer" && state.assets.length === 0) {
      loadAssets();
      return;
    }
    if (nextTab === "connectors") {
      loadLineage();
      return;
    }
    if (nextTab === "rag") {
      loadRagStatus();
      return;
    }
    render();
  }

  async function loadRagStatus() {
    try {
      state.ragStatus = await apiJson("/atlas/api/rag/status?include_reference=" + refParam());
      render();
    } catch (err) {
      setStatus(err.message, true);
    }
  }

  async function runRagQuery(customQuery) {
    const q = (customQuery !== undefined ? customQuery : state.ragQuery).trim();
    if (!q) {
      setStatus("질의를 입력해 주세요.", true);
      return;
    }
    state.ragQuery = q;
    state.ragBusy = true;
    render();
    try {
      const data = await apiJson("/atlas/api/rag/query", {
        method: "POST",
        body: JSON.stringify({
          query: q,
          dept_code: state.ragDept,
          period_start: state.ragStart,
          period_end: state.ragEnd,
          include_reference: state.includeReference,
          use_gemini: state.ragUseGemini,
        }),
      });
      state.ragResult = data;
      state.ragBusy = false;
      await loadRagStatus();
    } catch (err) {
      state.ragBusy = false;
      setStatus(err.message, true);
      render();
    }
  }

  async function runDeptBriefing() {
    const dept = state.ragDept || "strategy";
    state.ragBusy = true;
    render();
    try {
      const data = await apiJson("/atlas/api/rag/dept-briefing", {
        method: "POST",
        body: JSON.stringify({
          dept_code: dept,
          include_reference: state.includeReference,
          use_gemini: state.ragUseGemini,
        }),
      });
      state.ragResult = data;
      state.ragBusy = false;
      await loadRagStatus();
    } catch (err) {
      state.ragBusy = false;
      setStatus(err.message, true);
      render();
    }
  }

  async function submitRagToReview(runId, report, usedRef) {
    try {
      setStatus("4슬라이드 보고서를 문서 리뷰(/review/)로 상신하는 중…", false);
      const htmlRes = await fetch(
        "/atlas/api/rag/runs/" + encodeURIComponent(runId) + "/report.html?format=slides&include_reference=" + refParam(),
        { credentials: "same-origin" }
      );
      if (!htmlRes.ok) throw new Error("보고서 HTML 생성 실패");
      const htmlBlob = await htmlRes.blob();
      const fd = new FormData();
      fd.append("file", htmlBlob, "atlas_report_" + String(runId).slice(0, 8) + ".html");
      fd.append("title", report.title || "MOA 데이터 지도 보고서");
      fd.append("description", "MOA 데이터 지도 RAG · 결정론적 병합 보고서 (" + (report.ai_mode || "deterministic") + ")");
      const vis = usedRef ? "private" : "private";
      fd.append("visibility", vis);

      const res = await fetch("/review/api/docs", {
        method: "POST",
        credentials: "same-origin",
        headers: { "X-CSRF-Token": csrfToken },
        body: fd,
      });
      const data = await res.json().catch(function () { return {}; });
      if (!res.ok) throw new Error(data.error || "상신 실패 (HTTP " + res.status + ")");
      const doc = data.doc || {};
      if (doc.public_id) {
        await apiJson("/atlas/api/rag/runs/" + encodeURIComponent(runId) + "/review-link", {
          method: "PATCH",
          body: JSON.stringify({
            review_doc_public_id: doc.public_id,
            include_reference: state.includeReference,
          }),
        });
        state.ragResult.review_doc_public_id = doc.public_id;
        setStatus("문서 리뷰 상신 완료 (/review/" + doc.public_id + ")", false);
        render();
      }
    } catch (err) {
      setStatus("문서 리뷰 상신 실패: " + err.message, true);
    }
  }

  async function loadBootstrap() {
    state.loading = true;
    state.error = "";
    render();
    try {
      const data = await apiJson("/atlas/api/bootstrap?include_reference=" + refParam());
      state.bootstrap = data;
      state.canToggleReference = Boolean(data.can_toggle_reference);
      state.referenceTotalCount = Number(data.reference_total_count || 0);
      state.googleOauthReady = Boolean(data.google_oauth_ready);
      state.loading = false;
      render();
    } catch (err) {
      state.loading = false;
      state.error = err.message;
      render();
    }
  }

  async function loadCoverage() {
    state.loading = true;
    state.error = "";
    render();
    try {
      const qs = new URLSearchParams({
        include_reference: refParam(),
        year: state.coverageYear,
        dept: state.coverageDept,
      });
      state.coverage = await apiJson("/atlas/api/coverage?" + qs.toString());
      state.loading = false;
      render();
    } catch (err) {
      state.loading = false;
      state.error = err.message;
      render();
    }
  }

  async function loadAssets() {
    state.loading = true;
    state.error = "";
    render();
    try {
      const qs = new URLSearchParams({
        include_reference: refParam(),
        q: state.filters.q,
        dept: state.filters.dept,
        source: state.filters.source,
        topic: state.filters.topic,
        month: state.filters.month,
        limit: "50",
      });
      const data = await apiJson("/atlas/api/assets?" + qs.toString());
      state.assets = data.items || [];
      state.assetsTotal = Number(data.total || 0);
      state.loading = false;
      render();
    } catch (err) {
      state.loading = false;
      state.error = err.message;
      render();
    }
  }

  async function loadAssetDetail(publicId) {
    try {
      const data = await apiJson(
        "/atlas/api/assets/" + encodeURIComponent(publicId) + "?include_reference=" + refParam()
      );
      state.selectedAsset = data;
      state.selectedBlockIdx = 0;
      render();
    } catch (err) {
      setStatus(err.message, true);
    }
  }

  async function loadLineage() {
    try {
      const data = await apiJson("/atlas/api/lineage?include_reference=" + refParam());
      state.lineage = data.edges || [];
      render();
    } catch (err) {
      setStatus(err.message, true);
    }
  }

  function openDeptEditDialog(dept) {
    const dlg = el("dialog", "atlas-dialog");
    const h = el("h3", "", dept.dept_name + " 업무 요약 편집");
    const form = el("form", "atlas-form");

    const f1 = el("label", "atlas-field", "부서 역할 · 미션");
    const i1 = el("textarea", "atlas-textarea");
    i1.rows = 2;
    i1.value = dept.mission_summary || "";
    f1.appendChild(i1);

    const f2 = el("label", "atlas-field", "그동안 해온 업무 · 주요 산출물");
    const i2 = el("textarea", "atlas-textarea");
    i2.rows = 2;
    i2.value = dept.past_work_summary || "";
    f2.appendChild(i2);

    const f3 = el("label", "atlas-field", "현재 중점 업무 · 정기 루틴");
    const i3 = el("textarea", "atlas-textarea");
    i3.rows = 2;
    i3.value = dept.current_focus_summary || "";
    f3.appendChild(i3);

    const foot = el("div", "atlas-dialog__foot");
    const cancelBtn = el("button", "btn btn--quiet", "취소");
    cancelBtn.type = "button";
    cancelBtn.addEventListener("click", function () {
      dlg.close();
      dlg.remove();
    });
    const saveBtn = el("button", "btn", "저장");
    saveBtn.type = "submit";
    foot.appendChild(cancelBtn);
    foot.appendChild(saveBtn);

    form.appendChild(f1);
    form.appendChild(f2);
    form.appendChild(f3);
    form.appendChild(foot);
    form.addEventListener("submit", async function (ev) {
      ev.preventDefault();
      saveBtn.disabled = true;
      saveBtn.setAttribute("aria-busy", "true");
      try {
        await apiJson("/atlas/api/departments/" + encodeURIComponent(dept.dept_code), {
          method: "PATCH",
          body: JSON.stringify({
            mission_summary: i1.value,
            past_work_summary: i2.value,
            current_focus_summary: i3.value,
          }),
        });
        dlg.close();
        dlg.remove();
        await loadBootstrap();
        if (state.tab === "rag") {
          await loadRagStatus();
        }
      } catch (err) {
        saveBtn.disabled = false;
        saveBtn.removeAttribute("aria-busy");
        setStatus(err.message, true);
      }
    });

    dlg.appendChild(h);
    dlg.appendChild(form);
    document.body.appendChild(dlg);
    dlg.showModal();
  }

  function openNewConnectionDialog(defaultProvider) {
    const presetProv = typeof defaultProvider === "string" ? defaultProvider : "";
    const dlg = el("dialog", "atlas-dialog");
    const h = el("h3", "", "외부 데이터 소스 연결 (읽기 전용)");
    const form = el("form", "atlas-form");

    const fProv = el("label", "atlas-field", "커넥터 유형");
    const sProv = el("select", "atlas-select");
    [
      ["notion", "Notion API (페이지 + 데이터베이스)"],
      ["google_sa", "Google Workspace Service Account (Drive · Sheets · Slides · Docs)"],
      ["bigquery", "GCP BigQuery (가공본 테이블 · VIEW · 저장 쿼리)"],
      ["looker_studio", "무료 Looker Studio 대시보드 URL 등록"],
      ["gemini", "Google Gemini API 키 (하이브리드 RAG · 임베딩)"],
    ].forEach(function (pair) {
      const opt = el("option", "", pair[1]);
      opt.value = pair[0];
      sProv.appendChild(opt);
    });
    if (presetProv) {
      sProv.value = presetProv;
    }
    fProv.appendChild(sProv);

    const fLabel = el("label", "atlas-field", "연결 이름");
    const iLabel = el("input", "atlas-input");
    iLabel.required = true;
    fLabel.appendChild(iLabel);

    const fDept = el("label", "atlas-field", "기본 부서");
    const sDept = el("select", "atlas-select");
    const depts = (state.bootstrap && state.bootstrap.departments) || [];
    depts.forEach(function (d) {
      const opt = el("option", "", d.dept_name);
      opt.value = d.dept_code;
      sDept.appendChild(opt);
    });
    fDept.appendChild(sDept);

    const fExtra = el("label", "atlas-field", "추가 설정 (폴더 ID / BQ project_id / Looker URL)");
    const iExtra = el("input", "atlas-input");
    fExtra.appendChild(iExtra);

    const fSecret = el("label", "atlas-field", "인증 토큰 또는 Service Account JSON (Looker URL은 비워둠)");
    const iSecret = el("textarea", "atlas-textarea");
    iSecret.rows = 4;
    fSecret.appendChild(iSecret);

    function syncProviderHints() {
      if (sProv.value === "gemini") {
        iLabel.placeholder = "예: MOA Gemini 하이브리드 RAG 키";
        iExtra.placeholder = "Gemini는 비워두세요 (입력 불필요)";
        iSecret.placeholder = "Google AI Studio에서 발급한 AIza... 형식의 Gemini API 키";
      } else if (sProv.value === "looker_studio") {
        iLabel.placeholder = "예: 월간 경영 Looker Studio 대시보드";
        iExtra.placeholder = "https://lookerstudio.google.com/reporting/...";
        iSecret.placeholder = "무료 Looker URL 등록 시 비워두세요";
      } else {
        iLabel.placeholder = "예: 전략기획 노션 / 재무 Google Sheets / 치과 BQ 마트";
        iExtra.placeholder = "BQ: project_id | Google SA: Drive 폴더 ID (선택)";
        iSecret.placeholder = "Notion secret_... 또는 Google Service Account JSON 전문";
      }
    }
    sProv.addEventListener("change", syncProviderHints);
    syncProviderHints();

    const foot = el("div", "atlas-dialog__foot");
    const cancelBtn = el("button", "btn btn--quiet", "닫기");
    cancelBtn.type = "button";
    cancelBtn.addEventListener("click", function () {
      dlg.close();
      dlg.remove();
    });
    const saveBtn = el("button", "btn", "암호화 저장");
    saveBtn.type = "submit";
    foot.appendChild(cancelBtn);
    foot.appendChild(saveBtn);

    form.appendChild(fProv);
    form.appendChild(fLabel);
    form.appendChild(fDept);
    form.appendChild(fExtra);
    form.appendChild(fSecret);
    form.appendChild(foot);

    form.addEventListener("submit", async function (ev) {
      ev.preventDefault();
      saveBtn.disabled = true;
      const prov = sProv.value;
      const extraVal = iExtra.value.trim();
      const cfg = {};
      if (prov === "looker_studio") {
        cfg.looker_report_url = extraVal;
      } else if (prov === "bigquery") {
        cfg.project_id = extraVal;
      } else if (prov === "google_sa") {
        cfg.root_folder_id = extraVal;
      }
      try {
        await apiJson("/atlas/api/connections", {
          method: "POST",
          body: JSON.stringify({
            provider: prov,
            label: iLabel.value.trim(),
            default_dept_code: sDept.value,
            config_json: cfg,
            secret: iSecret.value.trim(),
          }),
        });
        dlg.close();
        dlg.remove();
        await loadBootstrap();
        if (state.tab === "rag") {
          await loadRagStatus();
        }
      } catch (err) {
        saveBtn.disabled = false;
        setStatus(err.message, true);
      }
    });

    dlg.appendChild(h);
    dlg.appendChild(form);
    document.body.appendChild(dlg);
    dlg.showModal();
  }

  function openLookerSnapshotDialog(asset) {
    const dlg = el("dialog", "atlas-dialog");
    const h = el("h3", "", "Looker Studio 스냅샷 첨부: " + asset.title);
    const desc = el(
      "p",
      "atlas-header__sub",
      "무료 Looker Studio에서 내보낸 PDF 또는 CSV 파일을 첨부하면 표와 본문을 추출해 검색할 수 있습니다."
    );
    const form = el("form", "atlas-form");
    const fileInput = el("input", "atlas-input");
    fileInput.type = "file";
    fileInput.accept = ".pdf,.csv,.tsv";
    fileInput.required = true;

    const foot = el("div", "atlas-dialog__foot");
    const cancelBtn = el("button", "btn btn--quiet", "취소");
    cancelBtn.type = "button";
    cancelBtn.addEventListener("click", function () {
      dlg.close();
      dlg.remove();
    });
    const upBtn = el("button", "btn", "스냅샷 업로드");
    upBtn.type = "submit";
    foot.appendChild(cancelBtn);
    foot.appendChild(upBtn);

    form.appendChild(fileInput);
    form.appendChild(foot);
    form.addEventListener("submit", function (ev) {
      ev.preventDefault();
      const file = fileInput.files && fileInput.files[0];
      if (!file) return;
      upBtn.disabled = true;
      const reader = new FileReader();
      reader.onload = async function () {
        const resStr = String(reader.result || "");
        const b64 = resStr.includes(",") ? resStr.split(",")[1] : resStr;
        try {
          await apiJson("/atlas/api/looker-studio/" + encodeURIComponent(asset.public_id) + "/snapshot", {
            method: "POST",
            body: JSON.stringify({ filename: file.name, content_base64: b64 }),
          });
          dlg.close();
          dlg.remove();
          await loadAssetDetail(asset.public_id);
        } catch (err) {
          upBtn.disabled = false;
          setStatus(err.message, true);
        }
      };
      reader.readAsDataURL(file);
    });

    dlg.appendChild(h);
    dlg.appendChild(desc);
    dlg.appendChild(form);
    document.body.appendChild(dlg);
    dlg.showModal();
  }

  function renderHeader() {
    const header = el("header", "atlas-header");
    const left = el("div");
    const title = el("h1", "atlas-header__title", "MOA 데이터 지도 · 멀티 수집 콘솔");
    const sub = el(
      "p",
      "atlas-header__sub",
      "부서별 업무 현황 · Notion · Google Sheets/Slides/Docs · BigQuery 가공본 · 무료 Looker Studio 통합 카탈로그"
    );
    left.appendChild(title);
    left.appendChild(sub);

    const ctrls = el("div", "atlas-header__controls");
    if (state.canToggleReference) {
      const sw = el(
        "button",
        "atlas-ref-switch",
        (state.includeReference ? "🔓 이전 직장 참고자료 표시 중 (" : "🔒 이전 직장 참고자료 보기 (") +
          state.referenceTotalCount +
          "건)"
      );
      sw.type = "button";
      sw.setAttribute("role", "switch");
      sw.setAttribute("aria-checked", state.includeReference ? "true" : "false");
      sw.addEventListener("click", async function () {
        state.includeReference = !state.includeReference;
        state.coverage = null;
        state.selectedAsset = null;
        await loadBootstrap();
        if (state.tab === "coverage") await loadCoverage();
        if (state.tab === "explorer") await loadAssets();
        if (state.tab === "connectors") await loadLineage();
      });
      ctrls.appendChild(sw);
    }

    const refreshBtn = el("button", "btn btn--quiet", "새로고침");
    refreshBtn.type = "button";
    refreshBtn.addEventListener("click", loadBootstrap);
    ctrls.appendChild(refreshBtn);

    header.appendChild(left);
    header.appendChild(ctrls);
    return header;
  }

  function renderKpis() {
    const sum = (state.bootstrap && state.bootstrap.summary) || {
      total_assets: 0,
      sheet_bq_assets: 0,
      doc_slide_assets: 0,
      looker_assets: 0,
    };
    const grid = el("section", "atlas-kpis");
    [
      ["전체 수집 자산", sum.total_assets + "건"],
      ["정형 표 (Sheets · BQ · Notion DB)", sum.sheet_bq_assets + "건"],
      ["문서 · 슬라이드 (Notion · Docs · PPT)", sum.doc_slide_assets + "건"],
      ["무료 Looker Studio 대시보드", sum.looker_assets + "건"],
    ].forEach(function (pair) {
      const card = el("div", "atlas-kpi");
      card.appendChild(el("span", "atlas-kpi__label", pair[0]));
      card.appendChild(el("strong", "atlas-kpi__value", pair[1]));
      grid.appendChild(card);
    });
    return grid;
  }

  function renderTabBar() {
    const nav = el("div", "atlas-tabs");
    nav.setAttribute("role", "tablist");
    [
      ["departments", "1. 부서별 업무 · 데이터 지도"],
      ["coverage", "2. '24~'26 커버리지 레이더"],
      ["explorer", "3. 통합 검색 · 표 인스펙터"],
      ["connectors", "4. 계보 · 커넥터 연동"],
      ["rag", "5. AI 인사이트 · 병합 보고"],
    ].forEach(function (pair) {
      const btn = el("button", "atlas-tab", pair[1]);
      btn.type = "button";
      btn.setAttribute("role", "tab");
      btn.setAttribute("aria-selected", state.tab === pair[0] ? "true" : "false");
      btn.addEventListener("click", function () {
        switchTab(pair[0]);
      });
      nav.appendChild(btn);
    });
    return nav;
  }

  function renderDepartmentsTab() {
    const depts = (state.bootstrap && state.bootstrap.departments) || [];
    if (depts.length === 0) {
      return el("div", "atlas-state-box", "등록된 부서가 없습니다.");
    }
    const canEdit = Boolean(state.bootstrap && state.bootstrap.user && state.bootstrap.user.can_edit_dept);
    const grid = el("section", "atlas-dept-grid");
    depts.forEach(function (d) {
      const card = el("article", "atlas-dept-card");
      const head = el("div", "atlas-dept-card__head");
      const left = el("div");
      left.appendChild(el("h2", "atlas-dept-card__title", d.dept_name));
      left.appendChild(
        el(
          "div",
          "atlas-dept-card__meta",
          d.dept_code + (d.latest_period_max ? " · 최신 " + d.latest_period_max : "")
        )
      );
      head.appendChild(left);
      if (canEdit) {
        const editBtn = el("button", "btn btn--quiet btn--small", "업무 요약 편집");
        editBtn.type = "button";
        editBtn.addEventListener("click", function () {
          openDeptEditDialog(d);
        });
        head.appendChild(editBtn);
      }
      card.appendChild(head);

      card.appendChild(el("p", "atlas-dept-card__summary", "미션: " + (d.mission_summary || "-")));
      card.appendChild(el("p", "atlas-dept-card__summary", "기존 업무: " + (d.past_work_summary || "-")));
      card.appendChild(el("p", "atlas-dept-card__summary", "현재 업무: " + (d.current_focus_summary || "-")));

      const badges = el("div", "atlas-badges");
      badges.appendChild(el("span", "atlas-badge", "전체 " + d.total_assets));
      badges.appendChild(el("span", "atlas-badge", "시트/BQ " + d.sheet_bq_assets));
      badges.appendChild(el("span", "atlas-badge", "문서/PPT " + d.doc_slide_assets));
      if (d.looker_assets > 0) {
        badges.appendChild(el("span", "atlas-badge", "Looker " + d.looker_assets));
      }
      if (d.reference_assets > 0) {
        badges.appendChild(el("span", "atlas-badge atlas-badge--ref", "이전직장 " + d.reference_assets));
      }
      card.appendChild(badges);

      const openBtn = el("button", "btn btn--quiet btn--small", "이 부서 자료 보기 →");
      openBtn.type = "button";
      openBtn.addEventListener("click", function () {
        state.filters.dept = d.dept_code;
        state.filters.q = "";
        state.filters.topic = "";
        state.filters.month = "";
        state.tab = "explorer";
        syncSidebarTabs();
        loadAssets();
      });
      card.appendChild(openBtn);
      grid.appendChild(card);
    });
    return grid;
  }

  function renderCoverageTab() {
    const wrap = el("section", "atlas-app");
    const bar = el("div", "atlas-toolbar");
    const sYear = el("select", "atlas-select");
    [
      ["all", "2024~2026 전체 (36개월)"],
      ["2024", "2024년"],
      ["2025", "2025년"],
      ["2026", "2026년"],
    ].forEach(function (p) {
      const o = el("option", "", p[1]);
      o.value = p[0];
      if (state.coverageYear === p[0]) o.selected = true;
      sYear.appendChild(o);
    });
    sYear.addEventListener("change", function () {
      state.coverageYear = sYear.value;
      loadCoverage();
    });

    const sDept = el("select", "atlas-select");
    const allOpt = el("option", "", "전사 전체 부서");
    allOpt.value = "";
    sDept.appendChild(allOpt);
    ((state.bootstrap && state.bootstrap.departments) || []).forEach(function (d) {
      const o = el("option", "", d.dept_name);
      o.value = d.dept_code;
      if (state.coverageDept === d.dept_code) o.selected = true;
      sDept.appendChild(o);
    });
    sDept.addEventListener("change", function () {
      state.coverageDept = sDept.value;
      loadCoverage();
    });

    bar.appendChild(sYear);
    bar.appendChild(sDept);
    bar.appendChild(el("span", "atlas-badge", "🟢 정형 확보 · 🟡 문서 산재 · 🔴 미수집 공백"));
    wrap.appendChild(bar);

    if (!state.coverage || !state.coverage.rows) {
      wrap.appendChild(el("div", "atlas-state-box", "커버리지 데이터를 불러오는 중…"));
      return wrap;
    }

    const tblWrap = el("div", "atlas-table-wrap");
    const tbl = el("table", "atlas-matrix");
    const thead = el("thead");
    const hr = el("tr");
    hr.appendChild(el("th", "", "주제 / 연월"));
    (state.coverage.months || []).forEach(function (m) {
      hr.appendChild(el("th", "", m.slice(2)));
    });
    thead.appendChild(hr);
    tbl.appendChild(thead);

    const tbody = el("tbody");
    state.coverage.rows.forEach(function (row) {
      const tr = el("tr");
      tr.appendChild(el("td", "", row.label));
      (row.cells || []).forEach(function (cell) {
        const td = el("td");
        const btn = el(
          "button",
          "atlas-cell-btn atlas-cell-btn--" + cell.status,
          cell.asset_count > 0 ? String(cell.asset_count) : "·"
        );
        btn.type = "button";
        btn.title = row.label + " / " + cell.month + " (" + cell.status + ", " + cell.asset_count + "건)";
        btn.addEventListener("click", function () {
          state.filters.topic = row.topic;
          state.filters.month = cell.month;
          state.filters.dept = state.coverageDept;
          state.filters.q = "";
          state.tab = "explorer";
          syncSidebarTabs();
          loadAssets();
        });
        td.appendChild(btn);
        tr.appendChild(td);
      });
      tbody.appendChild(tr);
    });
    tbl.appendChild(tbody);
    tblWrap.appendChild(tbl);
    wrap.appendChild(tblWrap);
    return wrap;
  }

  function renderExplorerTab() {
    const wrap = el("section", "atlas-app");
    const bar = el("div", "atlas-toolbar");

    const qIn = el("input", "atlas-input atlas-input--grow");
    qIn.type = "search";
    qIn.placeholder = "검색어 (예: 기공료, 2025-03, 강남본원, Looker...)";
    qIn.value = state.filters.q;
    qIn.addEventListener("keydown", function (ev) {
      if (ev.isComposing || ev.keyCode === 229) return;
      if (ev.key === "Enter") {
        state.filters.q = qIn.value;
        loadAssets();
      }
    });

    const sDept = el("select", "atlas-select");
    const oAllDept = el("option", "", "전체 부서");
    oAllDept.value = "";
    sDept.appendChild(oAllDept);
    ((state.bootstrap && state.bootstrap.departments) || []).forEach(function (d) {
      const o = el("option", "", d.dept_name);
      o.value = d.dept_code;
      if (state.filters.dept === d.dept_code) o.selected = true;
      sDept.appendChild(o);
    });

    const sTopic = el("select", "atlas-select");
    const oAllTopic = el("option", "", "전체 주제");
    oAllTopic.value = "";
    sTopic.appendChild(oAllTopic);
    ((state.bootstrap && state.bootstrap.topics) || []).forEach(function (t) {
      const o = el("option", "", t.label);
      o.value = t.key;
      if (state.filters.topic === t.key) o.selected = true;
      sTopic.appendChild(o);
    });

    const mIn = el("input", "atlas-input");
    mIn.placeholder = "YYYY-MM";
    mIn.maxLength = 7;
    mIn.value = state.filters.month;

    const searchBtn = el("button", "btn", "검색");
    searchBtn.type = "button";
    searchBtn.addEventListener("click", function () {
      state.filters.q = qIn.value;
      state.filters.dept = sDept.value;
      state.filters.topic = sTopic.value;
      state.filters.month = mIn.value.trim();
      loadAssets();
    });

    const presetBtn = el("button", "btn btn--quiet", "기공료 빠른조회");
    presetBtn.type = "button";
    presetBtn.addEventListener("click", function () {
      state.filters.q = "기공";
      state.filters.topic = "";
      state.filters.month = "";
      loadAssets();
    });

    bar.appendChild(qIn);
    bar.appendChild(sDept);
    bar.appendChild(sTopic);
    bar.appendChild(mIn);
    bar.appendChild(searchBtn);
    bar.appendChild(presetBtn);
    wrap.appendChild(bar);

    const split = el("div", "atlas-split");
    const listPane = el("div", "atlas-list");
    if (state.assets.length === 0) {
      listPane.appendChild(el("div", "atlas-state-box", "조건에 맞는 수집 자산이 없습니다."));
    } else {
      state.assets.forEach(function (a) {
        const item = el("button", "atlas-asset-item");
        item.type = "button";
        const isSel = state.selectedAsset && state.selectedAsset.asset.public_id === a.public_id;
        item.setAttribute("aria-pressed", isSel ? "true" : "false");

        item.appendChild(el("strong", "", a.title));
        const meta = el("div", "atlas-badges");
        meta.appendChild(el("span", "atlas-badge", a.source_system));
        meta.appendChild(el("span", "atlas-badge", a.dept_code));
        if (a.period_min) {
          meta.appendChild(el("span", "atlas-badge", a.period_min + "~" + (a.period_max || a.period_min)));
        }
        if (a.is_reference_archive) {
          meta.appendChild(el("span", "atlas-badge atlas-badge--ref", "이전직장 owner_only"));
        }
        item.appendChild(meta);
        if (a.summary) {
          item.appendChild(el("span", "atlas-dept-card__meta", a.summary));
        }
        item.addEventListener("click", function () {
          loadAssetDetail(a.public_id);
        });
        listPane.appendChild(item);
      });
    }

    const insp = el("div", "atlas-inspector");
    if (!state.selectedAsset) {
      insp.appendChild(el("div", "atlas-state-box", "왼쪽 목록에서 자산을 선택하면 시트 표 · 슬라이드 · 문서 내용을 확인할 수 있습니다."));
    } else {
      const a = state.selectedAsset.asset;
      const blocks = state.selectedAsset.blocks || [];
      insp.appendChild(el("h2", "atlas-dept-card__title", a.title));
      insp.appendChild(el("div", "atlas-dept-card__meta", (a.folder_trail || a.source_system) + " · " + a.block_count + "블록"));

      const actions = el("div", "atlas-badges");
      if (a.external_url) {
        const extA = el("a", "btn btn--quiet btn--small", "원본 열기 ↗");
        extA.href = a.external_url;
        extA.target = "_blank";
        extA.rel = "noopener noreferrer";
        actions.appendChild(extA);
      }
      if (a.source_system === "looker_studio") {
        const snapBtn = el("button", "btn btn--small", "PDF/CSV 스냅샷 첨부");
        snapBtn.type = "button";
        snapBtn.addEventListener("click", function () {
          openLookerSnapshotDialog(a);
        });
        actions.appendChild(snapBtn);
      }
      insp.appendChild(actions);

      if (blocks.length > 0) {
        const bSel = el("select", "atlas-select");
        blocks.forEach(function (b, idx) {
          const o = el("option", "", (b.block_title || b.location_label || "블록 " + (idx + 1)) + " [" + b.block_kind + "]");
          o.value = String(idx);
          if (idx === state.selectedBlockIdx) o.selected = true;
          bSel.appendChild(o);
        });
        bSel.addEventListener("change", function () {
          state.selectedBlockIdx = Number(bSel.value || 0);
          render();
        });
        insp.appendChild(bSel);

        const blk = blocks[state.selectedBlockIdx] || blocks[0];
        const hdrs = Array.isArray(blk.headers_json) ? blk.headers_json : [];
        const rows = Array.isArray(blk.rows_json) ? blk.rows_json : [];

        if (hdrs.length > 0) {
          const bActions = el("div", "atlas-badges");
          const csvA = el("a", "btn btn--quiet btn--small", "CSV 다운로드");
          csvA.href =
            "/atlas/api/assets/" +
            encodeURIComponent(a.public_id) +
            "/export-csv?block_index=" +
            blk.block_index +
            "&include_reference=" +
            refParam();
          bActions.appendChild(csvA);

          const sqlBtn = el("button", "btn btn--small", "SQL 워크벤치(/sql/)에서 분석");
          sqlBtn.type = "button";
          sqlBtn.addEventListener("click", function () {
            const targetUrl =
              "/sql/?import=atlas&asset_id=" +
              encodeURIComponent(a.public_id) +
              "&block=" +
              encodeURIComponent(String(blk.block_index)) +
              "&ref=" +
              encodeURIComponent(refParam());
            window.open(targetUrl, "_blank", "noopener");
          });
          bActions.appendChild(sqlBtn);
          insp.appendChild(bActions);

          const tw = el("div", "atlas-table-wrap");
          const tbl = el("table", "atlas-data-table");
          const thd = el("thead");
          const htr = el("tr");
          hdrs.forEach(function (h) {
            htr.appendChild(el("th", "", h));
          });
          thd.appendChild(htr);
          tbl.appendChild(thd);
          const tb = el("tbody");
          rows.slice(0, 100).forEach(function (r) {
            const tr = el("tr");
            if (Array.isArray(r)) {
              r.forEach(function (c) {
                tr.appendChild(el("td", "", c));
              });
            }
            tb.appendChild(tr);
          });
          tbl.appendChild(tb);
          tw.appendChild(tbl);
          insp.appendChild(tw);
        } else {
          insp.appendChild(el("pre", "atlas-pre", blk.plain_text || "(본문 없음)"));
        }
      }
    }

    split.appendChild(listPane);
    split.appendChild(insp);
    wrap.appendChild(split);
    return wrap;
  }

  function renderConnectorsTab() {
    const wrap = el("section", "atlas-app");
    const bar = el("div", "atlas-toolbar");
    const addBtn = el("button", "btn", "＋ 새 커넥터 · Gemini 키 등록");
    addBtn.type = "button";
    addBtn.addEventListener("click", function () {
      openNewConnectionDialog();
    });
    bar.appendChild(addBtn);

    if (state.googleOauthReady) {
      const oauthBtn = el("button", "btn btn--quiet", "Google OAuth 2.0 (개인 회사계정) 연결");
      oauthBtn.type = "button";
      oauthBtn.addEventListener("click", async function () {
        try {
          const res = await apiJson("/atlas/api/oauth/google/start", {
            method: "POST",
            body: JSON.stringify({ label: "Google Workspace (OAuth)", default_dept_code: "strategy" }),
          });
          if (res.authorize_url) {
            window.location.href = res.authorize_url;
          }
        } catch (err) {
          setStatus(err.message, true);
        }
      });
      bar.appendChild(oauthBtn);
    }
    wrap.appendChild(bar);

    const conns = (state.bootstrap && state.bootstrap.connections) || [];
    const cGrid = el("div", "atlas-dept-grid");
    if (conns.length === 0) {
      cGrid.appendChild(el("div", "atlas-state-box", "등록된 외부 커넥터가 없습니다. 상단 버튼으로 Notion, Google, BigQuery, Looker Studio를 연결하세요."));
    } else {
      conns.forEach(function (c) {
        const card = el("article", "atlas-dept-card");
        card.appendChild(el("h3", "atlas-dept-card__title", c.label));
        card.appendChild(el("div", "atlas-dept-card__meta", c.provider + " · 부서 " + c.default_dept_code + " · 상태 " + c.status));
        if (c.last_error) {
          card.appendChild(el("p", "atlas-dept-card__summary", "최근 오류: " + c.last_error));
        }
        const acts = el("div", "atlas-badges");
        const tBtn = el("button", "btn btn--quiet btn--small", "연결 테스트");
        tBtn.type = "button";
        tBtn.addEventListener("click", async function () {
          try {
            const r = await apiJson("/atlas/api/connections/" + encodeURIComponent(c.public_id) + "/test", { method: "POST" });
            setStatus(r.message || "연결 성공", false);
            await loadBootstrap();
          } catch (err) {
            setStatus(err.message, true);
          }
        });
        const sBtn = el("button", "btn btn--small", "지금 수집");
        sBtn.type = "button";
        sBtn.addEventListener("click", async function () {
          sBtn.disabled = true;
          try {
            const r = await apiJson("/atlas/api/connections/" + encodeURIComponent(c.public_id) + "/sync", { method: "POST" });
            setStatus("수집 완료: " + r.synced + "건", false);
            await loadBootstrap();
          } catch (err) {
            sBtn.disabled = false;
            setStatus(err.message, true);
          }
        });
        const dBtn = el("button", "btn btn--quiet btn--small", "삭제");
        dBtn.type = "button";
        dBtn.addEventListener("click", async function () {
          try {
            await apiJson("/atlas/api/connections/" + encodeURIComponent(c.public_id), { method: "DELETE" });
            await loadBootstrap();
          } catch (err) {
            setStatus(err.message, true);
          }
        });
        acts.appendChild(tBtn);
        acts.appendChild(sBtn);
        acts.appendChild(dBtn);
        card.appendChild(acts);
        cGrid.appendChild(card);
      });
    }
    wrap.appendChild(cGrid);

    const linTitle = el("h2", "atlas-dept-card__title", "데이터 계보 (Sheets → BigQuery 가공본 → Looker Studio / 문서)");
    wrap.appendChild(linTitle);
    if (state.lineage.length === 0) {
      wrap.appendChild(el("div", "atlas-state-box", "연결된 계보가 아직 없습니다. 노션/문서/BQ VIEW 수집 시 자동으로 연결됩니다."));
    } else {
      const tw = el("div", "atlas-table-wrap");
      const tbl = el("table", "atlas-data-table");
      const thd = el("thead");
      const htr = el("tr");
      ["상류 원천", "관계", "하류 자산", "근거"].forEach(function (t) {
        htr.appendChild(el("th", "", t));
      });
      thd.appendChild(htr);
      tbl.appendChild(thd);
      const tb = el("tbody");
      state.lineage.forEach(function (e) {
        const tr = el("tr");
        tr.appendChild(el("td", "", e.upstream_title + " [" + e.upstream_source + "]"));
        tr.appendChild(el("td", "", e.relation_kind));
        tr.appendChild(el("td", "", e.downstream_title + " [" + e.downstream_source + "]"));
        tr.appendChild(el("td", "", e.evidence_note));
        tb.appendChild(tr);
      });
      tbl.appendChild(tb);
      tw.appendChild(tbl);
      wrap.appendChild(tw);
    }
    return wrap;
  }

  function formatKrw(v) {
    const n = Number(v || 0);
    return n.toLocaleString("ko-KR") + "원";
  }

  function renderRagTab() {
    const wrap = el("section", "atlas-app");
    const st = state.ragStatus || { gemini_configured: false, total_blocks: 0, embedded_blocks: 0, runs: [] };

    const statusBar = el("div", "atlas-toolbar");
    statusBar.appendChild(
      el(
        "span",
        "atlas-badge",
        st.gemini_configured
          ? "✨ Gemini 하이브리드 모드 활성 (임베딩 " + st.embedded_blocks + "/" + st.total_blocks + "블록)"
          : "🧮 결정론적 병합 모드 (Gemini 키 미등록 시에도 전표 합산 · 엑셀 · 4슬라이드 즉시 작동)"
      )
    );
    const isAdmin = Boolean(state.bootstrap && state.bootstrap.user && state.bootstrap.user.is_admin);
    if (isAdmin && !st.gemini_configured) {
      const keyBtn = el("button", "btn btn--small", "🔑 Gemini API 키 등록");
      keyBtn.type = "button";
      keyBtn.id = "atlas-open-gemini-dialog";
      keyBtn.addEventListener("click", function () {
        openNewConnectionDialog("gemini");
      });
      statusBar.appendChild(keyBtn);
    }
    if (isAdmin && st.gemini_configured) {
      const idxBtn = el("button", "btn btn--quiet btn--small", "✨ 미색인 블록 전체 임베딩 색인");
      idxBtn.type = "button";
      idxBtn.addEventListener("click", async function () {
        idxBtn.disabled = true;
        idxBtn.setAttribute("aria-busy", "true");
        let totalEmbedded = 0;
        let totalSkipped = 0;
        try {
          for (let i = 0; i < 30; i++) {
            const r = await apiJson("/atlas/api/rag/embed-sync", {
              method: "POST",
              body: JSON.stringify({ batch_size: 40, include_reference: state.includeReference }),
            });
            totalEmbedded += Number(r.embedded || 0);
            totalSkipped += Number(r.skipped_sensitive || 0);
            setStatus("벡터 임베딩 색인 중… 누적 " + totalEmbedded + "건", false);
            if (!r.embedded || r.embedded === 0) break;
          }
          setStatus("임베딩 색인 완료: 총 " + totalEmbedded + "건 (민감제외 " + totalSkipped + "건)", false);
          await loadRagStatus();
        } catch (err) {
          idxBtn.disabled = false;
          idxBtn.removeAttribute("aria-busy");
          setStatus(err.message, true);
        }
      });
      statusBar.appendChild(idxBtn);
    }
    wrap.appendChild(statusBar);
    if (!st.gemini_configured && st.gemini_hint) {
      wrap.appendChild(el("div", "atlas-notice", st.gemini_hint));
    }

    const bar = el("div", "atlas-toolbar");
    const qIn = el("input", "atlas-input atlas-input--grow");
    qIn.type = "search";
    qIn.placeholder = "질의 예: 25~26년 기공료 집계해서 보고해 줘";
    qIn.value = state.ragQuery;
    qIn.addEventListener("input", function () { state.ragQuery = qIn.value; });
    qIn.addEventListener("keydown", function (ev) {
      if (ev.isComposing || ev.keyCode === 229) return;
      if (ev.key === "Enter") runRagQuery(qIn.value);
    });

    const sDept = el("select", "atlas-select");
    const oAll = el("option", "", "전사 전체 부서");
    oAll.value = "";
    sDept.appendChild(oAll);
    ((state.bootstrap && state.bootstrap.departments) || []).forEach(function (d) {
      const o = el("option", "", d.dept_name);
      o.value = d.dept_code;
      if (state.ragDept === d.dept_code) o.selected = true;
      sDept.appendChild(o);
    });
    sDept.addEventListener("change", function () { state.ragDept = sDept.value; });

    const runBtn = el("button", "btn", state.ragBusy ? "분석·집계 중…" : "집계 · 인사이트 생성");
    runBtn.type = "button";
    runBtn.disabled = state.ragBusy;
    if (state.ragBusy) runBtn.setAttribute("aria-busy", "true");
    runBtn.addEventListener("click", function () { runRagQuery(qIn.value); });

    const briefBtn = el("button", "btn btn--quiet", "부서 인수인계 브리핑");
    briefBtn.type = "button";
    briefBtn.disabled = state.ragBusy;
    briefBtn.addEventListener("click", runDeptBriefing);

    bar.appendChild(qIn);
    bar.appendChild(sDept);
    bar.appendChild(runBtn);
    bar.appendChild(briefBtn);
    wrap.appendChild(bar);

    const presets = el("div", "atlas-badges");
    [
      "부서별 업무 현황 정리해 줘 특히 기획실의 1월 4일 이후 일정과 이전 연관 일정도 함께 정리해 줘",
      "25~26년 기공료 집계해서 보고해 줘",
      "24~26년 매출 수납 월별 추이",
      "마케팅 광고비 및 DB 단가 정리",
      "개원 준비 및 인수인계 매뉴얼 요약",
    ].forEach(function (pq) {
      const pb = el("button", "btn btn--quiet btn--small", pq);
      pb.type = "button";
      pb.disabled = state.ragBusy;
      pb.addEventListener("click", function () { runRagQuery(pq); });
      presets.appendChild(pb);
    });
    wrap.appendChild(presets);

    if (state.ragResult && state.ragResult.report) {
      const resObj = state.ragResult;
      const rep = resObj.report;
      const agg = rep.aggregation || {};
      const runId = resObj.run_public_id;

      const delivBar = el("div", "atlas-toolbar");
      const copyBtn = el("button", "btn btn--quiet btn--small", "💬 카톡 3줄 보고 복사");
      copyBtn.type = "button";
      copyBtn.addEventListener("click", async function () {
        try {
          await navigator.clipboard.writeText(rep.kakao_summary || "");
          setStatus("카톡 보고 요약이 클립보드에 복사되었습니다.", false);
        } catch (_e) {
          setStatus("아래 요약 상자에서 직접 복사하세요.", false);
        }
      });
      const xlsxA = el("a", "btn btn--quiet btn--small", "📊 검증용 Excel(.xlsx) 다운로드");
      xlsxA.href = "/atlas/api/rag/runs/" + encodeURIComponent(runId) + "/export.xlsx?include_reference=" + refParam();

      const dashA = el("a", "btn btn--small", "📊 인터랙티브 AI 대시보드 열기");
      dashA.href = "/atlas/api/rag/runs/" + encodeURIComponent(runId) + "/report.html?include_reference=" + refParam();
      dashA.target = "_blank";
      dashA.rel = "noopener noreferrer";

      const slideA = el("a", "btn btn--quiet btn--small", "🖥 4슬라이드 인쇄본");
      slideA.href = "/atlas/api/rag/runs/" + encodeURIComponent(runId) + "/report.html?format=slides&include_reference=" + refParam();
      slideA.target = "_blank";
      slideA.rel = "noopener noreferrer";

      const revBtn = el("button", "btn btn--quiet btn--small", "📤 문서 리뷰(/review/)로 상신");
      revBtn.type = "button";
      revBtn.addEventListener("click", function () {
        submitRagToReview(runId, rep, Boolean(resObj.used_reference_archive));
      });

      delivBar.appendChild(dashA);
      delivBar.appendChild(copyBtn);
      delivBar.appendChild(xlsxA);
      delivBar.appendChild(slideA);
      delivBar.appendChild(revBtn);
      if (resObj.review_doc_public_id) {
        const revLink = el("a", "atlas-badge", "리뷰 보드 열기 ↗");
        revLink.href = "/review/" + encodeURIComponent(resObj.review_doc_public_id);
        revLink.target = "_blank";
        revLink.rel = "noopener noreferrer";
        delivBar.appendChild(revLink);
      }
      wrap.appendChild(delivBar);

      const isScheduleMode = rep.report_mode === "schedule_briefing" && rep.schedule;
      const isMetricMode = (agg.total_aligned_rows || 0) > 0;

      const kpiGrid = el("div", "atlas-kpis");
      if (isScheduleMode) {
        const sched = rep.schedule;
        const k1 = el("div", "atlas-kpi");
        k1.appendChild(el("span", "atlas-kpi__label", "예정·진행 과업 (기준 " + (sched.anchor_date || "-") + ")"));
        k1.appendChild(el("strong", "atlas-kpi__value", ((sched.upcoming_tasks || []).length) + "건"));
        kpiGrid.appendChild(k1);

        const k2 = el("div", "atlas-kpi");
        k2.appendChild(el("span", "atlas-kpi__label", "첫 주 긴급 마감"));
        k2.appendChild(el("strong", "atlas-kpi__value", (sched.first_week_count || 0) + "건"));
        kpiGrid.appendChild(k2);

        const k3 = el("div", "atlas-kpi");
        k3.appendChild(el("span", "atlas-kpi__label", "미결·컨펌 대기 / 인수인계"));
        k3.appendChild(el("strong", "atlas-kpi__value", ((sched.pending_decisions || []).length) + "건 / " + ((sched.handover_docs || []).length) + "건"));
        kpiGrid.appendChild(k3);
      } else if (isMetricMode) {
        const k1 = el("div", "atlas-kpi");
        k1.appendChild(el("span", "atlas-kpi__label", "확정 병합 합계 (" + (agg.metric_label || "-") + ")"));
        k1.appendChild(el("strong", "atlas-kpi__value", formatKrw(agg.grand_total_krw || 0)));
        kpiGrid.appendChild(k1);

        const k2 = el("div", "atlas-kpi");
        k2.appendChild(el("span", "atlas-kpi__label", "정렬 행 / 출처 수"));
        k2.appendChild(el("strong", "atlas-kpi__value", (agg.total_aligned_rows || 0) + "행 / " + (rep.citations || []).length + "건"));
        kpiGrid.appendChild(k2);

        const k3 = el("div", "atlas-kpi");
        k3.appendChild(el("span", "atlas-kpi__label", "요청 기간 미확보 공백"));
        k3.appendChild(el("strong", "atlas-kpi__value", ((agg.missing_months || []).length) + "개월"));
        kpiGrid.appendChild(k3);
      } else {
        const k1 = el("div", "atlas-kpi");
        k1.appendChild(el("span", "atlas-kpi__label", "분석 유형"));
        k1.appendChild(el("strong", "atlas-kpi__value", (rep.intent && rep.intent.target_label) || "문서 종합 요약"));
        kpiGrid.appendChild(k1);

        const k2 = el("div", "atlas-kpi");
        k2.appendChild(el("span", "atlas-kpi__label", "참조 원천 문서"));
        k2.appendChild(el("strong", "atlas-kpi__value", ((rep.citations || []).length) + "건"));
        kpiGrid.appendChild(k2);

        const k3 = el("div", "atlas-kpi");
        k3.appendChild(el("span", "atlas-kpi__label", "사용 모델"));
        k3.appendChild(el("strong", "atlas-kpi__value", rep.ai_model || "deterministic"));
        kpiGrid.appendChild(k3);
      }

      const k4 = el("div", "atlas-kpi");
      k4.appendChild(el("span", "atlas-kpi__label", "실행 모드"));
      k4.appendChild(el("strong", "atlas-kpi__value", rep.ai_mode === "gemini_hybrid" ? "Gemini 하이브리드" : "결정론적 분석"));
      kpiGrid.appendChild(k4);
      wrap.appendChild(kpiGrid);

      const kakaoBox = el("pre", "atlas-pre", rep.kakao_summary || "");
      wrap.appendChild(kakaoBox);

      if (isMetricMode && (agg.missing_months || []).length > 0) {
        const missBar = el("div", "atlas-badges");
        missBar.appendChild(el("span", "atlas-badge atlas-badge--ref", "미확보 공백: " + agg.missing_months.join(", ")));
        wrap.appendChild(missBar);
      }

      const insBox = el("pre", "atlas-pre", rep.insight_markdown || "");
      wrap.appendChild(insBox);

      const dash = rep.dashboard || {};
      if ((dash.dept_domains || []).length > 0) {
        wrap.appendChild(el("h3", "atlas-dept-card__title", "부서 · 업무 도메인 현황"));
        const domGrid = el("div", "atlas-task-grid");
        dash.dept_domains.slice(0, 6).forEach(function (d) {
          const dc = el("article", "atlas-task-card");
          const meta = el("div", "atlas-task-card__meta");
          meta.appendChild(el("strong", "", d.domain_name));
          meta.appendChild(el("span", "atlas-badge atlas-pill-nowrap", d.status_badge || (d.asset_count + "건")));
          dc.appendChild(meta);
          if (d.current_focus) dc.appendChild(el("p", "atlas-dept-card__summary", d.current_focus));
          domGrid.appendChild(dc);
        });
        wrap.appendChild(domGrid);
      }

      if (isScheduleMode && ((rep.schedule.upcoming_tasks || []).length > 0)) {
        wrap.appendChild(el("h3", "atlas-dept-card__title", "예정 업무 · 연관 선행 일정 (모바일 카드형)"));
        const catSet = ["ALL"];
        rep.schedule.upcoming_tasks.forEach(function (t) {
          if (t.category && !catSet.includes(t.category)) catSet.push(t.category);
        });
        const filterRow = el("div", "atlas-badges");
        catSet.forEach(function (cat) {
          const fb = el("button", "btn btn--quiet btn--small atlas-pill-nowrap", cat === "ALL" ? "전체" : cat);
          fb.type = "button";
          fb.setAttribute("aria-pressed", state.ragScheduleCategoryFilter === cat ? "true" : "false");
          fb.addEventListener("click", function () {
            state.ragScheduleCategoryFilter = cat;
            render();
          });
          filterRow.appendChild(fb);
        });
        wrap.appendChild(filterRow);

        const taskGrid = el("div", "atlas-task-grid");
        rep.schedule.upcoming_tasks
          .filter(function (t) {
            return state.ragScheduleCategoryFilter === "ALL" || t.category === state.ragScheduleCategoryFilter;
          })
          .forEach(function (t) {
            const card = el("article", "atlas-task-card");
            const meta = el("div", "atlas-task-card__meta");
            meta.appendChild(el("span", "atlas-badge atlas-pill-nowrap", t.category || "기타"));
            meta.appendChild(el("span", "atlas-badge atlas-pill-nowrap", t.status || "예정"));
            meta.appendChild(el("span", "atlas-badge atlas-pill-nowrap", t.due_raw || t.due_end || "-"));
            card.appendChild(meta);
            card.appendChild(el("strong", "", t.title));
            const actTxt = t.summary_line || ((t.action_items && t.action_items.length > 0) ? t.action_items[0] : "");
            if (actTxt) card.appendChild(el("p", "atlas-dept-card__summary", actTxt));
            if ((t.predecessor_links || []).length > 0) {
              const preLine = t.predecessor_links
                .map(function (p) { return (p.due_end ? p.due_end.slice(5) + " " : "") + p.title; })
                .join(" · ");
              card.appendChild(el("div", "atlas-pre-links", "🔗 이전 연관: " + preLine));
            }
            const openBtn = el("button", "btn btn--quiet btn--small", "원문 열기 ↗");
            openBtn.type = "button";
            openBtn.addEventListener("click", async function () {
              state.tab = "explorer";
              syncSidebarTabs();
              await loadAssets();
              await loadAssetDetail(t.asset_public_id);
            });
            card.appendChild(openBtn);
            taskGrid.appendChild(card);
          });
        wrap.appendChild(taskGrid);
      }

      if ((agg.monthly_rollups || []).length > 0) {
        const tw = el("div", "atlas-table-wrap");
        const tbl = el("table", "atlas-data-table");
        const thd = el("thead");
        const htr = el("tr");
        ["연월", "집계 금액(원)", "행수", "출처", "근거"].forEach(function (h) { htr.appendChild(el("th", "", h)); });
        thd.appendChild(htr);
        tbl.appendChild(thd);
        const tb = el("tbody");
        agg.monthly_rollups.forEach(function (m) {
          const tr = el("tr");
          tr.appendChild(el("td", "", m.month));
          tr.appendChild(el("td", "", formatKrw(m.total_krw)));
          tr.appendChild(el("td", "", m.row_count));
          tr.appendChild(el("td", "", (m.sources || []).join(", ")));
          tr.appendChild(el("td", "", (m.citation_nos || []).map(function (n) { return "[" + n + "]"; }).join(" ")));
          tb.appendChild(tr);
        });
        tbl.appendChild(tb);
        tw.appendChild(tbl);
        wrap.appendChild(tw);
      }

      const citTitle = el("h3", "atlas-dept-card__title", "근거 출처 (클릭 시 인스펙터 열기)");
      wrap.appendChild(citTitle);
      const citList = el("div", "atlas-badges");
      (rep.citations || []).forEach(function (c) {
        const cb = el(
          "button",
          "btn btn--quiet btn--small",
          "[" + c.citation_no + "] " + c.asset_title + " (" + c.source_system + ")"
        );
        cb.type = "button";
        cb.addEventListener("click", async function () {
          state.tab = "explorer";
          syncSidebarTabs();
          await loadAssets();
          await loadAssetDetail(c.asset_public_id);
        });
        citList.appendChild(cb);
      });
      wrap.appendChild(citList);
    }

    if ((st.runs || []).length > 0) {
      wrap.appendChild(el("h3", "atlas-dept-card__title", "최근 실행 이력"));
      const rList = el("div", "atlas-badges");
      st.runs.forEach(function (r) {
        const rb = el("button", "btn btn--quiet btn--small", r.target_metric + " · " + r.query_text.slice(0, 28));
        rb.type = "button";
        rb.addEventListener("click", async function () {
          try {
            const det = await apiJson("/atlas/api/rag/runs/" + encodeURIComponent(r.public_id) + "?include_reference=" + refParam());
            if (det.run) {
              state.ragResult = {
                run_public_id: det.run.public_id,
                used_reference_archive: det.run.used_reference_archive,
                visibility: det.run.visibility,
                review_doc_public_id: det.run.review_doc_public_id,
                report: det.run.result_json,
              };
              render();
            }
          } catch (err) {
            setStatus(err.message, true);
          }
        });
        rList.appendChild(rb);
      });
      wrap.appendChild(rList);
    }

    return wrap;
  }

  function render() {
    clearNode(root);
    root.appendChild(renderHeader());
    const statusP = el("p", "atlas-header__sub");
    statusP.id = "atlas-status-bar";
    statusP.setAttribute("role", "status");
    root.appendChild(statusP);

    if (state.loading && !state.bootstrap) {
      root.appendChild(el("div", "atlas-state-box", "데이터 지도를 불러오는 중입니다…"));
      return;
    }
    if (state.error) {
      const errBox = el("div", "atlas-state-box");
      errBox.appendChild(el("p", "", "오류: " + state.error));
      const retry = el("button", "btn btn--quiet", "다시 시도");
      retry.type = "button";
      retry.addEventListener("click", loadBootstrap);
      errBox.appendChild(retry);
      root.appendChild(errBox);
      return;
    }

    root.appendChild(renderKpis());
    root.appendChild(renderTabBar());

    if (state.tab === "departments") {
      root.appendChild(renderDepartmentsTab());
    } else if (state.tab === "coverage") {
      root.appendChild(renderCoverageTab());
    } else if (state.tab === "explorer") {
      root.appendChild(renderExplorerTab());
    } else if (state.tab === "connectors") {
      root.appendChild(renderConnectorsTab());
    } else {
      root.appendChild(renderRagTab());
    }
  }

  document.querySelectorAll("[data-atlas-tab]").forEach(function (a) {
    a.addEventListener("click", function (ev) {
      ev.preventDefault();
      const target = a.getAttribute("data-atlas-tab");
      if (target) switchTab(target);
    });
  });

  const urlParams = new URLSearchParams(window.location.search);
  const deepAsset = urlParams.get("asset");
  if (urlParams.get("ref") === "1" && state.canToggleReference) {
    state.includeReference = true;
  }
  if (deepAsset) {
    state.tab = "explorer";
    syncSidebarTabs();
    loadBootstrap().then(async function () {
      await loadAssets();
      await loadAssetDetail(deepAsset);
    });
    return;
  }

  if (window.location.hash === "#coverage") state.tab = "coverage";
  else if (window.location.hash === "#explorer") state.tab = "explorer";
  else if (window.location.hash === "#connectors") state.tab = "connectors";
  else if (window.location.hash === "#rag") state.tab = "rag";
  syncSidebarTabs();
  loadBootstrap();
})();

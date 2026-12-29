(function () {
  "use strict";

  const root = document.getElementById("atlas-app");
  if (!root) return;

  const csrfToken = root.getAttribute("data-csrf") || "";
  const canToggleRef = root.getAttribute("data-can-toggle-reference") === "1";

  const state = {
    tab: "workboard",
    includeReference: false,
    canToggleReference: canToggleRef,
    referenceTotalCount: 0,
    googleOauthReady: false,
    notionOauthReady: false,
    notionOauthRedirectUri: "",
    bootstrap: null,
    workboard: null,
    workboardBusy: false,
    coverage: null,
    coverageYear: "all",
    coverageDept: "",
    assets: [],
    assetsTotal: 0,
    selectedAsset: null,
    selectedBlockIdx: 0,
    editorMode: "preview",
    editorWide: false,
    editorData: null,
    editorLoading: false,
    wbModPromise: null,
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
    collector: null,
    collectorBusy: false,
    collectorDept: "strategy",
    collectorConnId: "",
    collectorDiscover: null,
    collectorMode: "auto",
    collectorLastResult: null,
    collectorMsg: "",
    collectorErr: false,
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
    if (nextTab === "workboard" && !state.workboard) {
      loadWorkboard();
      return;
    }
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
    if (nextTab === "collector") {
      loadCollectorStatus();
      return;
    }
    if (nextTab === "rag") {
      loadRagStatus();
      return;
    }
    render();
  }

  async function loadCollectorStatus() {
    state.collectorBusy = true;
    render();
    try {
      state.collector = await apiJson("/atlas/api/collector/status");
      state.collectorBusy = false;
      render();
    } catch (err) {
      state.collectorBusy = false;
      setStatus("수집기 상태 조회 실패: " + err.message, true);
      render();
    }
  }

  function openCollectorDeptDialog(dept) {
    const dlg = el("dialog", "atlas-dialog");
    const head = el("div", "atlas-dialog__head");
    head.appendChild(el("h3", "", dept ? "부서 수집 규칙 편집 — " + dept.dept_name : "새 부서 수집 규칙 추가"));
    const xBtn = el("button", "btn btn--icon", "✕");
    xBtn.type = "button";
    xBtn.setAttribute("aria-label", "닫기");
    xBtn.addEventListener("click", function () { dlg.close(); dlg.remove(); });
    head.appendChild(xBtn);
    dlg.appendChild(head);

    const form = el("form", "atlas-form");
    const body = el("div", "atlas-dialog__body");

    const fCode = el("label", "atlas-field", "부서 코드 (영소문자·숫자·밑줄)");
    const iCode = el("input", "atlas-input");
    iCode.required = true;
    iCode.value = dept ? dept.dept_code : "";
    if (dept) iCode.readOnly = true;
    fCode.appendChild(iCode);

    const fName = el("label", "atlas-field", "부서명");
    const iName = el("input", "atlas-input");
    iName.required = true;
    iName.value = dept ? dept.dept_name : "";
    fName.appendChild(iName);

    const fRoot = el("label", "atlas-field", "전용 노션 루트 페이지 ID 또는 URL (1루트 1부서)");
    const iRoot = el("input", "atlas-input");
    iRoot.placeholder = "32자리 Hex ID 또는 https://www.notion.so/...";
    iRoot.value = dept ? (dept.notion_root_id || "") : "";
    fRoot.appendChild(iRoot);

    const fEx = el("label", "atlas-field", "추가 보안 제외 키워드 (쉼표 구분)");
    const iEx = el("input", "atlas-input");
    iEx.placeholder = "예: TU 계정, 급여대장";
    iEx.value = dept && Array.isArray(dept.exclude_keywords) ? dept.exclude_keywords.join(", ") : "";
    fEx.appendChild(iEx);

    const fSens = el("label", "atlas-field", "기본 공개 범위");
    const sSens = el("select", "atlas-select");
    [["company", "전사 공유 (company)"], ["team", "팀 전용 (team)"], ["private", "관리자/비공개 (private)"]].forEach(function (pair) {
      const o = el("option", "", pair[1]);
      o.value = pair[0];
      if ((dept ? dept.default_sensitivity : "company") === pair[0]) o.selected = true;
      sSens.appendChild(o);
    });
    fSens.appendChild(sSens);

    const foot = el("div", "atlas-dialog__foot");
    const cancelBtn = el("button", "btn btn--quiet", "닫기");
    cancelBtn.type = "button";
    cancelBtn.addEventListener("click", function () { dlg.close(); dlg.remove(); });
    const saveBtn = el("button", "btn", "규칙 저장");
    saveBtn.type = "submit";
    foot.appendChild(cancelBtn);
    foot.appendChild(saveBtn);

    body.appendChild(fCode);
    body.appendChild(fName);
    body.appendChild(fRoot);
    body.appendChild(fEx);
    body.appendChild(fSens);
    form.appendChild(body);
    form.appendChild(foot);

    form.addEventListener("submit", async function (ev) {
      ev.preventDefault();
      saveBtn.disabled = true;
      const exList = iEx.value.split(",").map(function (s) { return s.trim(); }).filter(Boolean);
      try {
        await apiJson("/atlas/api/collector/departments", {
          method: "POST",
          body: JSON.stringify({
            dept_code: iCode.value.trim(),
            dept_name: iName.value.trim(),
            domain: dept ? dept.domain : "general",
            notion_root_id: iRoot.value.trim(),
            exclude_keywords: exList,
            default_sensitivity: sSens.value,
          }),
        });
        dlg.close();
        dlg.remove();
        setStatus("부서 수집 규칙을 저장했습니다.", false);
        await loadCollectorStatus();
      } catch (err) {
        saveBtn.disabled = false;
        setStatus(err.message, true);
      }
    });

    dlg.appendChild(form);
    document.body.appendChild(dlg);
    dlg.showModal();
  }

  async function openNotionOAuthAppDialog(onSaved) {
    let cur = {
      configured: false,
      client_id: "",
      redirect_uri: state.notionOauthRedirectUri || (window.location.origin + "/atlas/oauth/notion/callback"),
      default_redirect_uri: window.location.origin + "/atlas/oauth/notion/callback",
    };
    try {
      cur = await apiJson("/atlas/api/oauth/notion/app");
    } catch (_e) {
      // keep defaults
    }

    const dlg = el("dialog", "atlas-dialog");
    const head = el("div", "atlas-dialog__head");
    head.appendChild(el("h3", "", "Notion OAuth 2.0 앱 설정"));
    const xBtn = el("button", "btn btn--icon", "✕");
    xBtn.type = "button";
    xBtn.setAttribute("aria-label", "닫기");
    xBtn.addEventListener("click", function () { dlg.close(); dlg.remove(); });
    head.appendChild(xBtn);
    dlg.appendChild(head);

    const form = el("form", "atlas-form");
    const body = el("div", "atlas-dialog__body");
    body.appendChild(
      el(
        "p",
        "atlas-dept-card__meta",
        "노션 개발자 포털(공개 통합)의 '리디렉션 URI'에 아래 주소를 추가하고, 클라이언트 ID와 시크릿을 저장하세요. 시크릿은 AES-256-GCM으로 암호화됩니다."
      )
    );

    const fRedir = el("label", "atlas-field", "리디렉션 URI (노션 개발자 포털에 동일하게 등록)");
    const redirRow = el("div", "atlas-inline-row");
    const iRedir = el("input", "atlas-input");
    iRedir.type = "url";
    iRedir.required = true;
    iRedir.value = cur.redirect_uri || cur.default_redirect_uri || (window.location.origin + "/atlas/oauth/notion/callback");
    const copyBtn = el("button", "btn btn--quiet btn--small", "주소 복사");
    copyBtn.type = "button";
    copyBtn.addEventListener("click", function () {
      if (navigator.clipboard && navigator.clipboard.writeText) {
        navigator.clipboard.writeText(iRedir.value.trim()).then(function () {
          copyBtn.textContent = "복사됨";
          setTimeout(function () { copyBtn.textContent = "주소 복사"; }, 1800);
        }).catch(function () {});
      }
    });
    redirRow.appendChild(iRedir);
    redirRow.appendChild(copyBtn);
    fRedir.appendChild(redirRow);

    const fCid = el("label", "atlas-field", "클라이언트 ID");
    const iCid = el("input", "atlas-input");
    iCid.required = true;
    iCid.placeholder = "예: 438d872b-594c-8154-9e47-003705a06cb3";
    iCid.value = cur.client_id || "";
    fCid.appendChild(iCid);

    const fSec = el(
      "label",
      "atlas-field",
      cur.configured
        ? "클라이언트 시크릿 (비워두면 기존 시크릿 유지)"
        : "클라이언트 시크릿 (필수)"
    );
    const iSec = el("input", "atlas-input");
    iSec.type = "password";
    iSec.autocomplete = "off";
    iSec.required = !cur.configured;
    iSec.placeholder = cur.configured ? "비워두면 저장된 시크릿 유지" : "secret_...";
    fSec.appendChild(iSec);

    body.appendChild(fRedir);
    body.appendChild(fCid);
    body.appendChild(fSec);
    form.appendChild(body);

    const foot = el("div", "atlas-dialog__foot");
    const cancel = el("button", "btn btn--quiet", "닫기");
    cancel.type = "button";
    cancel.addEventListener("click", function () { dlg.close(); dlg.remove(); });
    const save = el("button", "btn", "OAuth 앱 저장");
    save.type = "submit";
    foot.appendChild(cancel);
    foot.appendChild(save);
    form.appendChild(foot);

    form.addEventListener("submit", async function (ev) {
      ev.preventDefault();
      save.disabled = true;
      try {
        await apiJson("/atlas/api/oauth/notion/app", {
          method: "POST",
          body: JSON.stringify({
            client_id: iCid.value.trim(),
            client_secret: iSec.value.trim() || null,
            redirect_uri: iRedir.value.trim(),
          }),
        });
        dlg.close();
        dlg.remove();
        state.notionOauthReady = true;
        state.notionOauthRedirectUri = iRedir.value.trim();
        state.collectorMsg = "Notion OAuth 앱 설정이 암호화 저장되었습니다. 이제 '노션 OAuth 연결' 버튼을 눌러 페이지를 선택하세요.";
        state.collectorErr = false;
        setStatus(state.collectorMsg, false);
        await loadBootstrap();
        if (state.tab === "collector") {
          await loadCollectorStatus();
        }
        if (typeof onSaved === "function") {
          onSaved();
        }
      } catch (err) {
        save.disabled = false;
        setStatus("Notion OAuth 앱 저장 실패: " + err.message, true);
      }
    });

    dlg.appendChild(form);
    document.body.appendChild(dlg);
    dlg.showModal();
  }

  async function startNotionOAuthFlow(deptCode) {
    const oauthReady = Boolean(
      state.notionOauthReady ||
      (state.collector && state.collector.notion_oauth_app && state.collector.notion_oauth_app.configured)
    );
    if (!oauthReady) {
      openNotionOAuthAppDialog(function () {
        // user can click connect after verifying redirect URI in Notion portal
      });
      return;
    }
    try {
      const res = await apiJson("/atlas/api/oauth/notion/start", {
        method: "POST",
        body: JSON.stringify({
          label: "Notion Workspace (OAuth)",
          default_dept_code: deptCode || state.collectorDept || "strategy",
          max_pages: 60,
        }),
      });
      if (res.authorize_url && String(res.authorize_url).indexOf("https://api.notion.com/") === 0) {
        window.location.href = res.authorize_url;
      } else {
        setStatus("올바르지 않은 Notion 인증 URL입니다.", true);
      }
    } catch (err) {
      state.collectorMsg = "노션 OAuth 시작 실패: " + err.message;
      state.collectorErr = true;
      setStatus(state.collectorMsg, true);
      render();
    }
  }

  async function loadWorkboard() {
    state.workboardBusy = true;
    render();
    try {
      state.workboard = await apiJson("/atlas/api/workboard");
      state.workboardBusy = false;
      render();
    } catch (err) {
      state.workboardBusy = false;
      setStatus("업무 보드 조회 실패: " + err.message, true);
      render();
    }
  }

  async function refreshWorkboard(forceAi) {
    state.workboardBusy = true;
    setStatus(forceAi ? "AI(Flash)로 업무 보드를 다시 다듬는 중…" : "변경된 문서가 있는지 확인하는 중…", false);
    render();
    try {
      const res = await apiJson("/atlas/api/workboard/refresh", {
        method: "POST",
        body: JSON.stringify({ force_ai: Boolean(forceAi) }),
      });
      state.workboard = res;
      state.workboardBusy = false;
      setStatus(
        res.ai_skipped_unchanged
          ? "변경된 문서가 없어 AI 호출을 생략했습니다 (0원)."
          : "업무 보드 갱신 완료 (" + ((res.snapshot && res.snapshot.ai_model) || "정리 완료") + ").",
        false
      );
      render();
    } catch (err) {
      state.workboardBusy = false;
      setStatus("업무 보드 갱신 실패: " + err.message, true);
      render();
    }
  }

  async function toggleWorkboardCheck(itemKey, checked) {
    try {
      await apiJson("/atlas/api/workboard/checks", {
        method: "POST",
        body: JSON.stringify({ item_key: itemKey, checked: Boolean(checked) }),
      });
      if (state.workboard && state.workboard.checks) {
        state.workboard.checks[itemKey] = Boolean(checked);
      }
    } catch (err) {
      setStatus("체크 저장 실패: " + err.message, true);
    }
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
        "/atlas/api/rag/runs/" + encodeURIComponent(runId) + "/report.html?format=review_static&include_reference=" + refParam(),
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
      state.notionOauthReady = Boolean(data.notion_oauth_ready);
      state.notionOauthRedirectUri = data.notion_oauth_redirect_uri || "";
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
      state.editorMode = "preview";
      state.editorData = null;
      render();
    } catch (err) {
      setStatus(err.message, true);
    }
  }

  async function loadAssetEditor(publicId, desiredMode) {
    state.editorLoading = true;
    state.editorMode = desiredMode || "workbook";
    if (desiredMode === "workbook") {
      state.editorWide = true;
    }
    render();
    try {
      const data = await apiJson(
        "/atlas/api/assets/" + encodeURIComponent(publicId) + "/editor?include_reference=" + refParam()
      );
      state.editorData = data;
      state.editorLoading = false;
      render();
    } catch (err) {
      state.editorLoading = false;
      state.editorMode = "preview";
      setStatus("편집기 불러오기 실패: " + err.message, true);
      render();
    }
  }

  function loadWorkbookEditorModule() {
    if (!state.wbModPromise) {
      state.wbModPromise = import("/tbox/assets/atlas-workbook-editor.js");
    }
    return state.wbModPromise;
  }

  function openCreateAssetDialog(kind) {
    const isWb = kind === "workbook";
    const dlg = el("dialog", "atlas-dialog");
    const head = el("div", "atlas-dialog__head");
    head.appendChild(el("h3", "", isWb ? "새 웹 엑셀 시트 만들기" : "새 문서 만들기"));
    const xBtn = el("button", "btn btn--icon", "✕");
    xBtn.type = "button";
    xBtn.setAttribute("aria-label", "닫기");
    xBtn.addEventListener("click", function () { dlg.close(); dlg.remove(); });
    head.appendChild(xBtn);
    dlg.appendChild(head);

    const form = el("form", "atlas-form");
    const body = el("div", "atlas-dialog__body");
    const fTitle = el("label", "atlas-field", isWb ? "시트 제목 (필수)" : "문서 제목 (필수)");
    const iTitle = el("input", "atlas-input");
    iTitle.required = true;
    iTitle.placeholder = isWb ? "예: 2026년 월별 기공료 집계표" : "예: 1월 4일 AI PoC 미팅 회의록";
    fTitle.appendChild(iTitle);

    const fDept = el("label", "atlas-field", "소속 부서");
    const sDept = el("select", "atlas-select");
    ((state.bootstrap && state.bootstrap.departments) || []).forEach(function (d) {
      const o = el("option", "", d.dept_name + " (" + d.dept_code + ")");
      o.value = d.dept_code;
      if ((state.filters.dept || "strategy") === d.dept_code) o.selected = true;
      sDept.appendChild(o);
    });
    fDept.appendChild(sDept);

    const fVis = el("label", "atlas-field", "공개 범위");
    const sVis = el("select", "atlas-select");
    [["company", "전사 공유"], ["team", "팀 전용"], ["private", "나만 보기 (비공개)"]].forEach(function (p) {
      const o = el("option", "", p[1]);
      o.value = p[0];
      sVis.appendChild(o);
    });
    fVis.appendChild(sVis);

    body.appendChild(fTitle);
    body.appendChild(fDept);
    body.appendChild(fVis);
    form.appendChild(body);

    const foot = el("div", "atlas-dialog__foot");
    const closeBtn = el("button", "btn btn--quiet", "닫기");
    closeBtn.type = "button";
    closeBtn.addEventListener("click", function () { dlg.close(); dlg.remove(); });
    const createBtn = el("button", "btn", isWb ? "만들고 엑셀 열기" : "만들고 편집 열기");
    createBtn.type = "submit";
    foot.appendChild(closeBtn);
    foot.appendChild(createBtn);
    form.appendChild(foot);

    form.addEventListener("submit", async function (ev) {
      ev.preventDefault();
      createBtn.disabled = true;
      try {
        const ep = isWb ? "/atlas/api/assets/new-workbook" : "/atlas/api/assets/new-document";
        const res = await apiJson(ep, {
          method: "POST",
          body: JSON.stringify({
            title: iTitle.value.trim(),
            dept_code: sDept.value || "strategy",
            visibility: sVis.value || "company",
          }),
        });
        dlg.close();
        dlg.remove();
        state.tab = "explorer";
        syncSidebarTabs();
        await loadBootstrap();
        await loadAssets();
        if (res.public_id) {
          await loadAssetDetail(res.public_id);
          await loadAssetEditor(res.public_id, isWb ? "workbook" : "document");
        }
      } catch (err) {
        createBtn.disabled = false;
        setStatus(err.message, true);
      }
    });

    dlg.appendChild(form);
    document.body.appendChild(dlg);
    dlg.showModal();
  }

  function openCollectorUploadDialog() {
    const depts = (state.collector && state.collector.departments) || [];
    const dlg = el("dialog", "atlas-dialog");
    const head = el("div", "atlas-dialog__head");
    head.appendChild(el("h3", "", "파일 업로드 수집 (.zip · 카톡 .txt · .csv · .md)"));
    const xBtn = el("button", "btn btn--icon", "✕");
    xBtn.type = "button";
    xBtn.setAttribute("aria-label", "닫기");
    xBtn.addEventListener("click", function () { dlg.close(); dlg.remove(); });
    head.appendChild(xBtn);
    dlg.appendChild(head);

    const form = el("form", "atlas-form");
    const body = el("div", "atlas-dialog__body");
    body.appendChild(
      el(
        "p",
        "atlas-dept-card__meta",
        "노션 내보내기(.zip · 중첩 ZIP), 카카오톡 대화(.txt · 화자 가명화), 텔레그램(.json/.zip), 마크다운·CSV를 중복·보안 검사 후 적재합니다."
      )
    );

    const fDept = el("label", "atlas-field", "대상 부서");
    const sDept = el("select", "atlas-select");
    depts.forEach(function (d) {
      const o = el("option", "", d.dept_name + " (" + d.dept_code + ")");
      o.value = d.dept_code;
      if (state.collectorDept === d.dept_code) o.selected = true;
      sDept.appendChild(o);
    });
    fDept.appendChild(sDept);

    const fMode = el("label", "atlas-field", "파일 유형");
    const sMode = el("select", "atlas-select");
    [
      ["auto", "자동 감지 (.zip · .md · .csv · 카톡 .txt · 텔레그램 .json)"],
      ["notion_zip", "노션 내보내기 ZIP (중첩 Export 지원)"],
      ["kakao_txt", "카카오톡 내보내기 .txt (화자 가명화)"],
      ["telegram_json", "텔레그램 데스크톱 내보내기 (.json / .zip)"],
    ].forEach(function (pair) {
      const o = el("option", "", pair[1]);
      o.value = pair[0];
      if (state.collectorMode === pair[0]) o.selected = true;
      sMode.appendChild(o);
    });
    fMode.appendChild(sMode);

    const fFiles = el("label", "atlas-field", "파일 선택 (최대 50MB · 매크로·경로탈출 자동 차단)");
    const iFiles = el("input", "atlas-input");
    iFiles.type = "file";
    iFiles.multiple = true;
    iFiles.accept = ".zip,.md,.markdown,.txt,.csv,.json";
    fFiles.appendChild(iFiles);

    body.appendChild(fDept);
    body.appendChild(fMode);
    body.appendChild(fFiles);
    form.appendChild(body);

    const foot = el("div", "atlas-dialog__foot");
    const closeBtn = el("button", "btn btn--quiet", "닫기");
    closeBtn.type = "button";
    closeBtn.addEventListener("click", function () { dlg.close(); dlg.remove(); });
    const upBtn = el("button", "btn", "파일 올리기");
    upBtn.type = "submit";
    foot.appendChild(closeBtn);
    foot.appendChild(upBtn);
    form.appendChild(foot);

    form.addEventListener("submit", async function (ev) {
      ev.preventDefault();
      const files = Array.from(iFiles.files || []);
      if (files.length === 0) {
        setStatus("먼저 업로드할 파일을 선택해 주세요.", true);
        return;
      }
      state.collectorDept = sDept.value;
      state.collectorMode = sMode.value;
      upBtn.disabled = true;
      upBtn.textContent = "수집 중…";
      try {
        const fd = new FormData();
        fd.append("dept_code", state.collectorDept);
        fd.append("mode", state.collectorMode);
        files.forEach(function (f) { fd.append("file", f, f.name); });
        const res = await fetch("/atlas/api/collector/upload", {
          method: "POST",
          headers: { "X-CSRF-Token": csrfToken, Accept: "application/json" },
          credentials: "same-origin",
          body: fd,
        });
        const data = await res.json().catch(function () { return {}; });
        if (!res.ok) throw new Error(data.error || "수집 업로드 실패 (HTTP " + res.status + ")");
        dlg.close();
        dlg.remove();
        state.collectorLastResult = data;
        state.collectorMsg =
          "수집 완료: 신규 " + data.counts.inserted + " · 갱신 " + data.counts.updated +
          " · 변경없음 " + data.counts.skipped_unchanged + " · 중복/보안차단 " +
          (data.counts.skipped_cross_dept + data.counts.skipped_duplicate_content + data.counts.skipped_security);
        state.collectorErr = false;
        await loadBootstrap();
        await loadCollectorStatus();
      } catch (err) {
        upBtn.disabled = false;
        upBtn.textContent = "파일 올리기";
        setStatus(err.message, true);
      }
    });

    dlg.appendChild(form);
    document.body.appendChild(dlg);
    dlg.showModal();
  }

  function openCollectorManualDialog() {
    const depts = (state.collector && state.collector.departments) || [];
    const dlg = el("dialog", "atlas-dialog");
    const head = el("div", "atlas-dialog__head");
    head.appendChild(el("h3", "", "회의록 · 메신저 내용 직접 입력"));
    const xBtn = el("button", "btn btn--icon", "✕");
    xBtn.type = "button";
    xBtn.setAttribute("aria-label", "닫기");
    xBtn.addEventListener("click", function () { dlg.close(); dlg.remove(); });
    head.appendChild(xBtn);
    dlg.appendChild(head);

    const form = el("form", "atlas-form");
    const body = el("div", "atlas-dialog__body");

    const fDept = el("label", "atlas-field", "대상 부서");
    const sDept = el("select", "atlas-select");
    depts.forEach(function (d) {
      const o = el("option", "", d.dept_name + " (" + d.dept_code + ")");
      o.value = d.dept_code;
      if (state.collectorDept === d.dept_code) o.selected = true;
      sDept.appendChild(o);
    });
    fDept.appendChild(sDept);

    const fTitle = el("label", "atlas-field", "문서 제목 (필수)");
    const iTitle = el("input", "atlas-input");
    iTitle.required = true;
    iTitle.placeholder = "예: 2027년 1월 4일 AI PoC 대면 보고 메모";
    fTitle.appendChild(iTitle);

    const fBody = el("label", "atlas-field", "본문 내용 (필수)");
    const iBody = el("textarea", "atlas-textarea");
    iBody.rows = 7;
    iBody.required = true;
    iBody.placeholder = "일정, 합의사항, 금액, 담당자를 그대로 붙여넣으세요…";
    fBody.appendChild(iBody);

    body.appendChild(fDept);
    body.appendChild(fTitle);
    body.appendChild(fBody);
    form.appendChild(body);

    const foot = el("div", "atlas-dialog__foot");
    const closeBtn = el("button", "btn btn--quiet", "닫기");
    closeBtn.type = "button";
    closeBtn.addEventListener("click", function () { dlg.close(); dlg.remove(); });
    const saveBtn = el("button", "btn", "부서로 저장하기");
    saveBtn.type = "submit";
    foot.appendChild(closeBtn);
    foot.appendChild(saveBtn);
    form.appendChild(foot);

    form.addEventListener("submit", async function (ev) {
      ev.preventDefault();
      saveBtn.disabled = true;
      state.collectorDept = sDept.value;
      try {
        const res = await apiJson("/atlas/api/collector/manual", {
          method: "POST",
          body: JSON.stringify({
            dept_code: state.collectorDept,
            title: iTitle.value.trim(),
            content: iBody.value.trim(),
            source_hint: "웹 직접 입력",
          }),
        });
        dlg.close();
        dlg.remove();
        state.collectorLastResult = res;
        state.collectorMsg = "직접 입력 수집 완료 (신규 " + res.counts.inserted + " · 갱신 " + res.counts.updated + ")";
        state.collectorErr = false;
        await loadBootstrap();
        await loadCollectorStatus();
      } catch (err) {
        saveBtn.disabled = false;
        setStatus(err.message, true);
      }
    });

    dlg.appendChild(form);
    document.body.appendChild(dlg);
    dlg.showModal();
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

  function openEditConnectionDialog(conn) {
    const dlg = el("dialog", "atlas-dialog");
    dlg.appendChild(el("h3", "", "외부 커넥터 수정 — " + conn.label + " (" + conn.provider + ")"));
    const form = el("form", "atlas-form");

    const fLabel = el("label", "atlas-field", "연결 이름");
    const iLabel = el("input", "atlas-input");
    iLabel.required = true;
    iLabel.value = conn.label || "";
    fLabel.appendChild(iLabel);

    const fDept = el("label", "atlas-field", "기본 부서");
    const sDept = el("select", "atlas-select");
    const depts = (state.bootstrap && state.bootstrap.departments) || [];
    depts.forEach(function (d) {
      const o = el("option", "", d.dept_name + " (" + d.dept_code + ")");
      o.value = d.dept_code;
      if (conn.default_dept_code === d.dept_code) o.selected = true;
      sDept.appendChild(o);
    });
    fDept.appendChild(sDept);

    const fSec = el("label", "atlas-field", "새 API 키 / 토큰 (변경 시에만 입력, 비워두면 기존 키 유지)");
    const iSec = el("textarea", "atlas-textarea");
    iSec.rows = 3;
    iSec.placeholder = conn.provider === "notion"
      ? "새 Notion 통합 시크릿 (ntn_... 또는 secret_...)"
      : "새 API 키 또는 JSON (미입력 시 기존 유지)";
    fSec.appendChild(iSec);

    const foot = el("div", "atlas-dialog__foot");
    const cancelBtn = el("button", "btn btn--quiet", "닫기");
    cancelBtn.type = "button";
    cancelBtn.addEventListener("click", function () { dlg.close(); dlg.remove(); });
    const saveBtn = el("button", "btn", "변경 저장");
    saveBtn.type = "submit";
    foot.appendChild(cancelBtn);
    foot.appendChild(saveBtn);

    form.appendChild(fLabel);
    form.appendChild(fDept);
    form.appendChild(fSec);
    form.appendChild(foot);

    form.addEventListener("submit", async function (ev) {
      ev.preventDefault();
      saveBtn.disabled = true;
      try {
        await apiJson("/atlas/api/connections/" + encodeURIComponent(conn.public_id), {
          method: "PATCH",
          body: JSON.stringify({
            label: iLabel.value.trim(),
            default_dept_code: sDept.value,
            secret: iSec.value.trim(),
          }),
        });
        dlg.close();
        dlg.remove();
        setStatus("커넥터 '" + iLabel.value.trim() + "' 정보를 수정했습니다.", false);
        await loadBootstrap();
        if (state.tab === "collector") await loadCollectorStatus();
      } catch (err) {
        saveBtn.disabled = false;
        setStatus(err.message, true);
      }
    });

    dlg.appendChild(form);
    document.body.appendChild(dlg);
    dlg.showModal();
  }

  function renderHeader() {
    const metaByTab = {
      workboard: ["업무 보드", "수집된 사내 문서를 기준으로 마감·우선순위를 정리합니다."],
      rag: ["질의 · 보고서", "흩어진 노션·시트·문서를 근거 중심으로 종합해 보고서를 만듭니다."],
      departments: ["부서별 데이터 지도", "부서별 보유 자산, 주요 업무, 최신 수집 시점을 한눈에 확인합니다."],
      coverage: ["'24~'26 커버리지", "주제별·월별 정형 데이터 확보 여부와 공백 구간을 점검합니다."],
      explorer: ["문서 · 웹 엑셀", "수집된 스프레드시트와 문서를 조회·편집하고 .xlsx로 내보냅니다."],
      collector: ["데이터 수집기", "노션 OAuth·부서 루트·파일 업로드·직접 입력을 중복 없이 적재합니다."],
      connectors: ["계보 · 커넥터", "외부 API·OAuth 연동과 데이터 출처 계보를 관리합니다."],
    };
    const tabMeta = metaByTab[state.tab] || metaByTab.workboard;

    const header = el("header", "atlas-header");
    const left = el("div");
    left.appendChild(el("h1", "atlas-header__title", tabMeta[0]));
    left.appendChild(el("p", "atlas-header__sub", tabMeta[1]));

    const ctrls = el("div", "atlas-header__controls");
    if (state.canToggleReference) {
      const sw = el(
        "button",
        "atlas-ref-switch",
        (state.includeReference ? "이전 자료 ON (" : "이전 자료 (") +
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
        state.editorData = null;
        await loadBootstrap();
        if (state.tab === "coverage") await loadCoverage();
        if (state.tab === "explorer") await loadAssets();
        if (state.tab === "connectors") await loadLineage();
      });
      ctrls.appendChild(sw);
    }

    // Contextual single primary CTA + quiet secondary actions (DESIGN.md 0.3 & 2.9)
    if (state.tab === "explorer") {
      const newDocBtn = el("button", "btn btn--quiet", "새 문서");
      newDocBtn.type = "button";
      newDocBtn.addEventListener("click", function () { openCreateAssetDialog("document"); });
      ctrls.appendChild(newDocBtn);

      const newWbBtn = el("button", "btn", "새 웹 엑셀");
      newWbBtn.type = "button";
      newWbBtn.addEventListener("click", function () { openCreateAssetDialog("workbook"); });
      ctrls.appendChild(newWbBtn);
    } else if (state.tab === "collector") {
      const manBtn = el("button", "btn btn--quiet", "직접 입력");
      manBtn.type = "button";
      manBtn.addEventListener("click", openCollectorManualDialog);
      ctrls.appendChild(manBtn);

      const upBtn = el("button", "btn btn--quiet", "파일 올리기");
      upBtn.type = "button";
      upBtn.addEventListener("click", openCollectorUploadDialog);
      ctrls.appendChild(upBtn);

      const isAdmin = Boolean(state.collector && state.collector.is_admin);
      const nReady = Boolean(state.collector && state.collector.notion_ready);
      if (isAdmin) {
        const oaBtn = el("button", "btn", nReady ? "노션 OAuth 연결" : "노션 연결하기");
        oaBtn.type = "button";
        oaBtn.addEventListener("click", function () { startNotionOAuthFlow(state.collectorDept); });
        ctrls.appendChild(oaBtn);
      }
    } else if (state.tab === "connectors") {
      const addBtn = el("button", "btn", "새 커넥터 등록");
      addBtn.type = "button";
      addBtn.addEventListener("click", function () { openNewConnectionDialog(); });
      ctrls.appendChild(addBtn);
    } else if (state.tab !== "workboard") {
      const refreshBtn = el("button", "btn btn--quiet", "새로고침");
      refreshBtn.type = "button";
      refreshBtn.addEventListener("click", loadBootstrap);
      ctrls.appendChild(refreshBtn);
    }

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
      ["정형 표 (Sheets · BQ · DB)", sum.sheet_bq_assets + "건"],
      ["문서 · 슬라이드", sum.doc_slide_assets + "건"],
      ["Looker Studio", sum.looker_assets + "건"],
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
    let activeBtn = null;
    [
      ["workboard", "업무 보드"],
      ["rag", "질의·보고"],
      ["departments", "부서 지도"],
      ["coverage", "커버리지"],
      ["explorer", "웹 엑셀"],
      ["collector", "수집기"],
      ["connectors", "커넥터"],
    ].forEach(function (pair) {
      const btn = el("button", "atlas-tab", pair[1]);
      btn.type = "button";
      btn.setAttribute("role", "tab");
      const isAct = state.tab === pair[0];
      btn.setAttribute("aria-selected", isAct ? "true" : "false");
      if (isAct) activeBtn = btn;
      btn.addEventListener("click", function () {
        switchTab(pair[0]);
      });
      nav.appendChild(btn);
    });
    if (activeBtn && window.innerWidth <= 960) {
      window.requestAnimationFrame(function () {
        if (activeBtn.isConnected && typeof activeBtn.scrollIntoView === "function") {
          activeBtn.scrollIntoView({ inline: "center", block: "nearest" });
        }
      });
    }
    return nav;
  }

  function renderWorkboardTab() {
    const wrap = el("section", "atlas-app");
    if (!state.workboard && state.workboardBusy) {
      wrap.appendChild(el("div", "atlas-state-box", "업무 보드 스냅샷을 불러오는 중입니다…"));
      return wrap;
    }
    if (!state.workboard) {
      const box = el("div", "atlas-state-box");
      box.appendChild(el("p", "", "업무 보드를 불러오지 못했습니다."));
      const btn = el("button", "btn btn--quiet", "다시 불러오기");
      btn.type = "button";
      btn.addEventListener("click", loadWorkboard);
      box.appendChild(btn);
      wrap.appendChild(box);
      return wrap;
    }
    const mountEl = el("div", "adash adash--inline");
    wrap.appendChild(mountEl);
    if (window.MoaAtlasDashboard && typeof window.MoaAtlasDashboard.mountWorkboard === "function") {
      window.MoaAtlasDashboard.mountWorkboard(mountEl, state.workboard, {
        busy: state.workboardBusy,
        onRefresh: refreshWorkboard,
        onToggleCheck: toggleWorkboardCheck,
        onRunRag: function (q) {
          state.tab = "rag";
          syncSidebarTabs();
          runRagQuery(q);
        },
        onOpenAsset: async function (uuid) {
          state.tab = "explorer";
          syncSidebarTabs();
          await loadAssets();
          await loadAssetDetail(uuid);
        },
      });
    }
    return wrap;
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

    const searchBtn = el("button", "btn btn--quiet", "검색");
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
    if (!(state.editorWide && state.selectedAsset)) {
      wrap.appendChild(bar);
    }

    const split = el("div", state.editorWide && state.selectedAsset ? "atlas-split atlas-split--editor-wide" : "atlas-split");
    const listPane = el("div", "atlas-list");
    if (state.editorWide && state.selectedAsset) {
      listPane.hidden = true;
    }
    if (state.assets.length === 0) {
      listPane.appendChild(el("div", "atlas-state-box", "조건에 맞는 문서나 시트가 없습니다."));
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
          meta.appendChild(el("span", "atlas-badge atlas-badge--ref", "이전 직장"));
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
      const emptyBox = el("div", "atlas-state-box");
      emptyBox.appendChild(el("p", "", "왼쪽 목록에서 시트나 문서를 고르면 여기서 바로 열람하고 편집할 수 있습니다."));
      const quickBtns = el("div", "atlas-badges");
      const qb1 = el("button", "btn btn--quiet btn--small", "새 웹 엑셀 만들기");
      qb1.type = "button";
      qb1.addEventListener("click", function () { openCreateAssetDialog("workbook"); });
      const qb2 = el("button", "btn btn--quiet btn--small", "새 문서 만들기");
      qb2.type = "button";
      qb2.addEventListener("click", function () { openCreateAssetDialog("document"); });
      quickBtns.appendChild(qb1);
      quickBtns.appendChild(qb2);
      emptyBox.appendChild(quickBtns);
      insp.appendChild(emptyBox);
    } else {
      const a = state.selectedAsset.asset;
      const blocks = state.selectedAsset.blocks || [];

      const iHead = el("div", "atlas-inspector__head");
      const iTitleWrap = el("div", "atlas-inspector__meta-wrap");
      iTitleWrap.appendChild(el("h2", "atlas-dept-card__title atlas-inspector__title", a.title));
      iTitleWrap.appendChild(
        el("div", "atlas-dept-card__meta", (a.folder_trail || a.source_system) + " · " + a.block_count + "개 영역")
      );
      iHead.appendChild(iTitleWrap);

      const iActions = el("div", "atlas-badges");
      const wideBtn = el("button", "btn btn--quiet btn--small", state.editorWide ? "← 목록 보기" : "넓게 보기");
      wideBtn.type = "button";
      wideBtn.addEventListener("click", function () {
        state.editorWide = !state.editorWide;
        render();
      });
      iActions.appendChild(wideBtn);

      const seg = el("div", "atlas-segmented");
      [
        ["preview", "미리보기"],
        ["workbook", "웹 엑셀"],
        ["document", "문서 편집"],
      ].forEach(function (pair) {
        const sb = el("button", "atlas-seg-btn", pair[1]);
        sb.type = "button";
        sb.setAttribute("aria-pressed", state.editorMode === pair[0] ? "true" : "false");
        sb.addEventListener("click", function () {
          if (pair[0] === "preview") {
            state.editorMode = "preview";
            render();
          } else {
            loadAssetEditor(a.public_id, pair[0]);
          }
        });
        seg.appendChild(sb);
      });
      iActions.appendChild(seg);

      if (a.external_url) {
        const extA = el("a", "btn btn--quiet btn--small", "원본 ↗");
        extA.href = a.external_url;
        extA.target = "_blank";
        extA.rel = "noopener noreferrer";
        iActions.appendChild(extA);
      }
      if (state.editorMode === "workbook" || state.editorMode === "document") {
        const sbToggle = el(
          "button",
          "btn btn--quiet btn--small atlas-desktop-only",
          document.body.getAttribute("data-sidebar") === "collapsed" ? "사이드바 펼치기" : "전체 화면"
        );
        sbToggle.type = "button";
        sbToggle.addEventListener("click", function () {
          const btn = document.getElementById("sidebar-collapse");
          if (btn) btn.click();
          window.requestAnimationFrame(function () {
            sbToggle.textContent =
              document.body.getAttribute("data-sidebar") === "collapsed" ? "사이드바 펼치기" : "전체 화면";
          });
        });
        iActions.appendChild(sbToggle);
      }
      if (a.source_system === "looker_studio") {
        const snapBtn = el("button", "btn btn--quiet btn--small", "스냅샷 첨부");
        snapBtn.type = "button";
        snapBtn.addEventListener("click", function () { openLookerSnapshotDialog(a); });
        iActions.appendChild(snapBtn);
      }
      iHead.appendChild(iActions);
      insp.appendChild(iHead);

      if (state.editorMode === "workbook") {
        if (state.editorLoading || !state.editorData) {
          insp.appendChild(el("div", "atlas-state-box", "웹 엑셀 편집기를 불러오는 중입니다…"));
        } else {
          const wbHost = el("div", "atlas-wb-host");
          insp.appendChild(wbHost);
          const ed = state.editorData;
          const saveUrl = "/atlas/api/assets/" + encodeURIComponent(a.public_id) + "/workbook";
          const xlsxUrl =
            "/atlas/api/assets/" + encodeURIComponent(a.public_id) + "/export-xlsx?include_reference=" + refParam();
          loadWorkbookEditorModule()
            .then(function (mod) {
              if (!wbHost.isConnected) return;
              const wbRoot = mod.mountMoaWorkbookEditor(wbHost, {
                canEdit: Boolean(ed.can_edit),
                workbook: ed.workbook,
                title: (ed.asset && ed.asset.title) || a.title,
                saveUrl: saveUrl,
                exportXlsxUrl: xlsxUrl,
                csrfToken: csrfToken,
                versionNo: Number(ed.editor_version || 1),
                includeReference: state.includeReference,
              });
              if (wbRoot) {
                wbRoot.addEventListener("moa:wb-saved", function (ev) {
                  const det = (ev && ev.detail) || {};
                  if (det.title && state.selectedAsset && state.selectedAsset.asset) {
                    state.selectedAsset.asset.title = det.title;
                  }
                  setStatus("웹 엑셀 변경사항을 저장했습니다 (v" + String(det.version_no || 1) + ").", false);
                });
              }
            })
            .catch(function (err) {
              wbHost.textContent = "웹 엑셀 편집기 로드 실패: " + (err && err.message ? err.message : String(err));
            });
        }
      } else if (state.editorMode === "document") {
        if (state.editorLoading || !state.editorData) {
          insp.appendChild(el("div", "atlas-state-box", "문서 편집기를 불러오는 중입니다…"));
        } else {
          const ed = state.editorData;
          const doc = ed.document || { title: a.title, body_markdown: "" };
          const canEditDoc = Boolean(ed.can_edit);
          const docForm = el("form", "wb-doc-editor");

          const docBar = el("div", "wb-save-bar");
          const dtWrap = el("div", "wb-title-field");
          const dtIn = document.createElement("input");
          dtIn.type = "text";
          dtIn.required = true;
          dtIn.readOnly = !canEditDoc;
          dtIn.value = doc.title || a.title;
          dtIn.setAttribute("aria-label", "문서 제목");
          dtWrap.appendChild(dtIn);
          docBar.appendChild(dtWrap);

          const dnWrap = el("div", "wb-note-field");
          const dnIn = document.createElement("input");
          dnIn.type = "text";
          dnIn.readOnly = !canEditDoc;
          dnIn.placeholder = "변경 메모 (선택)";
          dnIn.setAttribute("aria-label", "변경 메모");
          dnWrap.appendChild(dnIn);
          if (canEditDoc) docBar.appendChild(dnWrap);

          const verMeta = el("span", "wb-status-meta", canEditDoc ? "v" + String(ed.editor_version || 1) : "열람 전용");
          docBar.appendChild(verMeta);
          if (canEditDoc) {
            const dSaveBtn = el("button", "btn btn--small", "문서 저장");
            dSaveBtn.type = "submit";
            docBar.appendChild(dSaveBtn);
          }
          docForm.appendChild(docBar);

          const dTa = el("textarea", "wb-doc-textarea");
          dTa.readOnly = !canEditDoc;
          dTa.value = doc.body_markdown || "";
          dTa.placeholder = "마크다운 본문을 작성하세요…";
          docForm.appendChild(dTa);

          docForm.addEventListener("submit", async function (ev) {
            ev.preventDefault();
            if (!canEditDoc) return;
            try {
              const res = await apiJson(
                "/atlas/api/assets/" + encodeURIComponent(a.public_id) + "/document",
                {
                  method: "PUT",
                  body: JSON.stringify({
                    title: dtIn.value.trim(),
                    body_markdown: dTa.value,
                    change_note: dnIn.value.trim(),
                    include_reference: state.includeReference,
                  }),
                }
              );
              ed.editor_version = res.version_no || ed.editor_version;
              verMeta.textContent = "v" + String(ed.editor_version) + " · 저장됨";
              state.selectedAsset.asset.title = res.title || dtIn.value.trim();
              setStatus("문서를 저장했습니다 (v" + String(ed.editor_version) + ").", false);
              await loadAssets();
            } catch (err) {
              setStatus("문서 저장 실패: " + err.message, true);
            }
          });
          insp.appendChild(docForm);
        }
      } else if (blocks.length > 0) {
        if (blocks.length > 1) {
          const bSel = el("select", "atlas-select");
          blocks.forEach(function (b, idx) {
            const o = el("option", "", (b.block_title || b.location_label || "영역 " + (idx + 1)) + " (" + b.block_kind + ")");
            o.value = String(idx);
            if (idx === state.selectedBlockIdx) o.selected = true;
            bSel.appendChild(o);
          });
          bSel.addEventListener("change", function () {
            state.selectedBlockIdx = Number(bSel.value || 0);
            render();
          });
          insp.appendChild(bSel);
        }

        const blk = blocks[state.selectedBlockIdx] || blocks[0];
        const hdrs = Array.isArray(blk.headers_json) ? blk.headers_json : [];
        const rows = Array.isArray(blk.rows_json) ? blk.rows_json : [];

        if (hdrs.length > 0) {
          const bActions = el("div", "atlas-badges");
          const openWbBtn = el("button", "btn btn--small", "웹 엑셀로 편집");
          openWbBtn.type = "button";
          openWbBtn.addEventListener("click", function () { loadAssetEditor(a.public_id, "workbook"); });
          bActions.appendChild(openWbBtn);

          const xlsxA = el("a", "btn btn--quiet btn--small", "엑셀(.xlsx) 받기");
          xlsxA.href =
            "/atlas/api/assets/" + encodeURIComponent(a.public_id) + "/export-xlsx?include_reference=" + refParam();
          bActions.appendChild(xlsxA);

          const csvA = el("a", "btn btn--quiet btn--small", "CSV 받기");
          csvA.href =
            "/atlas/api/assets/" +
            encodeURIComponent(a.public_id) +
            "/export-csv?block_index=" +
            blk.block_index +
            "&include_reference=" +
            refParam();
          bActions.appendChild(csvA);

          const sqlBtn = el("button", "btn btn--quiet btn--small", "SQL 분석 ↗");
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
    const bar = el("div", "atlas-toolbar atlas-toolbar--bare");
    const gemBtn = el("button", "btn btn--quiet btn--small", "Gemini API 키 등록");
    gemBtn.type = "button";
    gemBtn.addEventListener("click", function () {
      openNewConnectionDialog("gemini");
    });
    bar.appendChild(gemBtn);

    if (state.bootstrap && state.bootstrap.user && state.bootstrap.user.is_admin) {
      const nOAuthBtn = el(
        "button",
        "btn btn--quiet btn--small",
        state.notionOauthReady ? "Notion OAuth 2.0 연결" : "Notion OAuth 앱 설정"
      );
      nOAuthBtn.type = "button";
      nOAuthBtn.addEventListener("click", function () {
        startNotionOAuthFlow(state.collectorDept || "strategy");
      });
      bar.appendChild(nOAuthBtn);

      if (state.notionOauthReady) {
        const nCfgBtn = el("button", "btn btn--quiet btn--small", "Notion OAuth 앱 편집");
        nCfgBtn.type = "button";
        nCfgBtn.addEventListener("click", function () { openNotionOAuthAppDialog(); });
        bar.appendChild(nCfgBtn);
      }
    }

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
            state.workboard = null;
            setStatus(
              "수집 완료: " + r.synced + "건" + (r.workboard_refreshed ? " (업무 보드 자동 갱신됨)" : " (업무 보드 변동 없음)"),
              false
            );
            await loadBootstrap();
          } catch (err) {
            sBtn.disabled = false;
            setStatus(err.message, true);
          }
        });
        const eBtn = el("button", "btn btn--quiet btn--small", "수정");
        eBtn.type = "button";
        eBtn.addEventListener("click", function () {
          openEditConnectionDialog(c);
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
        acts.appendChild(eBtn);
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

    const statusBar = el("div", "atlas-toolbar atlas-toolbar--bare");
    statusBar.appendChild(
      el(
        "span",
        "atlas-badge",
        st.gemini_configured
          ? "Gemini 하이브리드 활성 · 임베딩 " + st.embedded_blocks + "/" + st.total_blocks + "블록"
          : "결정론적 병합 모드 (전표 합산 · 엑셀 · 4슬라이드 즉시 작동)"
      )
    );
    const isAdmin = Boolean(state.bootstrap && state.bootstrap.user && state.bootstrap.user.is_admin);
    if (isAdmin && !st.gemini_configured) {
      const keyBtn = el("button", "btn btn--quiet btn--small", "Gemini API 키 등록");
      keyBtn.type = "button";
      keyBtn.id = "atlas-open-gemini-dialog";
      keyBtn.addEventListener("click", function () {
        openNewConnectionDialog("gemini");
      });
      statusBar.appendChild(keyBtn);
    }
    if (isAdmin && st.gemini_configured) {
      const idxBtn = el("button", "btn btn--quiet btn--small", "미색인 블록 임베딩 색인");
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

    const presets = el("div", "atlas-presets");
    [
      "25~26년 기공료 집계해서 보고해 줘",
      "돈패닉 AI PoC 계약 조건과 1월 4일 미팅 확인 사항 정리해 줘",
      "본기공소 제로랩 운영 구조 현행 유지안과 전액 부담안 비교해 줘",
      "전략기획실 1월 4일 이후 예정 일정과 이전 연관 일정 정리해 줘",
    ].forEach(function (pq) {
      const pb = el("button", "btn btn--quiet btn--small atlas-preset-btn", pq);
      pb.type = "button";
      pb.disabled = state.ragBusy;
      pb.addEventListener("click", function () { runRagQuery(pq); });
      presets.appendChild(pb);
    });
    wrap.appendChild(presets);

    if (state.ragResult && state.ragResult.report) {
      const resObj = state.ragResult;
      const rep = resObj.report;
      const runId = resObj.run_public_id;
      const fullUrl = "/atlas/api/rag/runs/" + encodeURIComponent(runId) + "/report.html?include_reference=" + refParam();
      const xlsxUrl = "/atlas/api/rag/runs/" + encodeURIComponent(runId) + "/export.xlsx?include_reference=" + refParam();

      if (resObj.review_doc_public_id) {
        const revBar = el("div", "atlas-badges");
        const revLink = el("a", "atlas-badge", "문서 리뷰 보드 열기 ↗");
        revLink.href = "/review/" + encodeURIComponent(resObj.review_doc_public_id);
        revLink.target = "_blank";
        revLink.rel = "noopener noreferrer";
        revBar.appendChild(revLink);
        wrap.appendChild(revBar);
      }

      const mountEl = el("div", "adash adash--inline");
      wrap.appendChild(mountEl);
      if (window.MoaAtlasDashboard && typeof window.MoaAtlasDashboard.mount === "function") {
        window.MoaAtlasDashboard.mount(mountEl, rep, {
          inline: true,
          includeRef: state.includeReference,
          runId: runId,
          csrfToken: csrfToken,
          fullReportUrl: fullUrl,
          xlsxUrl: xlsxUrl,
          onOpenAsset: async function (uuid) {
            state.tab = "explorer";
            syncSidebarTabs();
            await loadAssets();
            await loadAssetDetail(uuid);
          },
          onSubmitReview: function () {
            submitRagToReview(runId, rep, Boolean(resObj.used_reference_archive));
          },
        });
      }
    }

    if ((st.runs || []).length > 0) {
      wrap.appendChild(el("h3", "atlas-dept-card__title", "최근 실행 이력"));
      const rList = el("div", "atlas-history-list");
      st.runs.slice(0, 8).forEach(function (r) {
        const rb = el("button", "atlas-history-row");
        rb.type = "button";
        const left = el("span", "atlas-history-row__main");
        left.appendChild(el("span", "atlas-badge", r.target_metric || "질의"));
        left.appendChild(el("span", "atlas-history-row__title", r.query_text || ""));
        rb.appendChild(left);
        rb.appendChild(
          el(
            "span",
            "atlas-history-row__meta",
            String(r.created_at || "").slice(0, 16).replace("T", " ")
          )
        );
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

  function renderCollectorTab() {
    const wrap = el("section", "atlas-app");
    if (!state.collector && state.collectorBusy) {
      wrap.appendChild(el("div", "atlas-state-box", "데이터 수집기 상태를 불러오는 중입니다…"));
      return wrap;
    }
    const cData = state.collector || { departments: [], runs: [], registry: [], default_security_keywords: [], notion_connections: [], notion_oauth_app: {} };
    const depts = cData.departments || [];
    const isAdmin = Boolean(cData.is_admin);
    const nConns = cData.notion_connections || [];
    const oauthApp = cData.notion_oauth_app || {};
    if (!state.collectorConnId && nConns.length > 0) {
      const preferred = nConns.find(function (x) { return x.auth_mode === "oauth"; }) || nConns[0];
      state.collectorConnId = preferred.public_id;
    } else if (state.collectorConnId && !nConns.some(function (x) { return x.public_id === state.collectorConnId; })) {
      state.collectorConnId = nConns.length > 0 ? nConns[0].public_id : "";
    }
    const activeNConn = nConns.find(function (x) { return x.public_id === state.collectorConnId; }) || nConns[0] || null;

    // Compact connection summary strip (DESIGN.md: calm hairline, 1 primary action)
    const inlineMsg = el("div", "atlas-notice", state.collectorMsg || "");
    inlineMsg.id = "atlas-collector-inline-msg";
    inlineMsg.hidden = !state.collectorMsg;
    inlineMsg.setAttribute("data-error", state.collectorErr ? "1" : "0");
    wrap.appendChild(inlineMsg);

    function showCollectorMsg(txt, isErr) {
      state.collectorMsg = txt || "";
      state.collectorErr = Boolean(isErr);
      setStatus(txt, isErr);
      const box = document.getElementById("atlas-collector-inline-msg");
      if (box) {
        box.textContent = state.collectorMsg;
        box.hidden = !state.collectorMsg;
        box.setAttribute("data-error", state.collectorErr ? "1" : "0");
      }
    }

    async function runDeptNotionSync(deptCode, syncMode) {
      if (!cData.notion_ready) {
        startNotionOAuthFlow(deptCode);
        return;
      }
      const mode = syncMode || "auto";
      state.collectorDept = deptCode;
      state.collectorBusy = true;
      showCollectorMsg(
        mode === "accessible"
          ? "현재 노션 연결로 접근 가능한 전체 페이지를 '" + deptCode + "' 부서로 수집하는 중…"
          : "'" + deptCode + "' 부서 노션 루트 하위 문서를 수집하는 중…",
        false
      );
      render();
      try {
        const res = await apiJson("/atlas/api/collector/notion-sync", {
          method: "POST",
          body: JSON.stringify({
            dept_code: deptCode,
            connection_id: state.collectorConnId || null,
            sync_mode: mode,
          }),
        });
        state.collectorLastResult = res;
        state.collectorBusy = false;
        const c = res.counts || {};
        showCollectorMsg(
          "노션 수집 완료 (" + deptCode + " · " + (res.connection_label || "Notion") + "): 총 " + (c.total_seen || 0) +
          "건 · 신규 " + (c.inserted || 0) + " · 갱신 " + (c.updated || 0) +
          " · 변경없음 " + (c.skipped_unchanged || 0) + " · 보안제외 " + (c.skipped_security || 0),
          false
        );
        await loadBootstrap();
        await loadCollectorStatus();
      } catch (err) {
        state.collectorBusy = false;
        showCollectorMsg("노션 수집 안내: " + err.message, true);
        render();
      }
    }

    async function runNotionDiscover() {
      if (!cData.notion_ready) {
        startNotionOAuthFlow(state.collectorDept);
        return;
      }
      state.collectorBusy = true;
      showCollectorMsg("현재 노션 연결로 접근 가능한 페이지 목록을 확인하는 중…", false);
      render();
      try {
        const qs = new URLSearchParams({ max_items: "50" });
        if (state.collectorConnId) qs.set("connection_id", state.collectorConnId);
        const res = await apiJson("/atlas/api/collector/notion-discover?" + qs.toString());
        state.collectorDiscover = res;
        state.collectorBusy = false;
        const cnt = Number(res.accessible_count || 0);
        showCollectorMsg(
          cnt > 0
            ? "진단 완료 (" + (res.bot_name || "Notion") + (res.workspace_name ? " · " + res.workspace_name : "") + "): 접근 가능 " + cnt + "건 확인."
            : "진단 완료 (" + (res.bot_name || "Notion") + "): 접근 가능한 페이지 0건. '노션 OAuth 연결'로 공유 페이지를 선택해 주세요.",
          cnt === 0
        );
        render();
      } catch (err) {
        state.collectorBusy = false;
        showCollectorMsg("노션 진단 실패: " + err.message, true);
        render();
      }
    }

    // 1. Calm Live Sync Panel (no stacked upload/paste walls — those open cleanly in modals)
    const apiCard = el("article", "atlas-dept-card");
    const apiHead = el("div", "atlas-dept-card__head");
    const apiHeadLeft = el("div");
    apiHeadLeft.appendChild(el("h2", "atlas-dept-card__title", "실시간 노션 · 텔레그램 수집"));
    const statusDesc = activeNConn
      ? "연결됨: " + activeNConn.label + " (" + (activeNConn.auth_mode === "oauth" ? "OAuth 2.0" : "내부 API 키") + ")" + (cData.telegram_ready ? " · 텔레그램 활성" : "")
      : "노션 OAuth 연결 후 접근 가능한 페이지 전체 또는 부서별 루트를 수집할 수 있습니다.";
    apiHeadLeft.appendChild(el("p", "atlas-dept-card__meta", statusDesc));
    apiHead.appendChild(apiHeadLeft);

    if (isAdmin) {
      const headActs = el("div", "atlas-badges");
      const oaCfgBtn = el("button", "btn btn--quiet btn--small", oauthApp.configured ? "OAuth 앱 설정" : "노션 OAuth 앱 설정");
      oaCfgBtn.type = "button";
      oaCfgBtn.addEventListener("click", function () { openNotionOAuthAppDialog(); });
      headActs.appendChild(oaCfgBtn);

      const tgBtn = el("button", "btn btn--quiet btn--small", cData.telegram_ready ? "텔레그램 수집" : "텔레그램 설정 ↗");
      tgBtn.type = "button";
      tgBtn.disabled = state.collectorBusy;
      tgBtn.addEventListener("click", async function () {
        if (!cData.telegram_ready) {
          window.location.href = "/hub/";
          return;
        }
        state.collectorBusy = true;
        showCollectorMsg("텔레그램 봇 최근 대화를 수집하는 중…", false);
        render();
        try {
          const res = await apiJson("/atlas/api/collector/telegram-sync", {
            method: "POST",
            body: JSON.stringify({ dept_code: state.collectorDept }),
          });
          state.collectorLastResult = res;
          state.collectorBusy = false;
          showCollectorMsg("텔레그램 동기화 완료: 수신 " + (res.updates_fetched || 0) + "건", false);
          await loadBootstrap();
          await loadCollectorStatus();
        } catch (err) {
          state.collectorBusy = false;
          showCollectorMsg(err.message, true);
          render();
        }
      });
      headActs.appendChild(tgBtn);
      apiHead.appendChild(headActs);
    }
    apiCard.appendChild(apiHead);

    const apiBar = el("div", "atlas-toolbar atlas-toolbar--bare");
    const apiDeptSel = el("select", "atlas-select");
    depts.forEach(function (d) {
      const o = el("option", "", d.dept_name + " (" + d.dept_code + ")");
      o.value = d.dept_code;
      if (state.collectorDept === d.dept_code) o.selected = true;
      apiDeptSel.appendChild(o);
    });
    apiDeptSel.addEventListener("change", function () { state.collectorDept = apiDeptSel.value; });
    apiBar.appendChild(apiDeptSel);

    if (nConns.length > 1) {
      const connSel = el("select", "atlas-select");
      nConns.forEach(function (nc) {
        const tag = nc.auth_mode === "oauth" ? "[OAuth] " : "[API 키] ";
        const opt = el("option", "", tag + nc.label);
        opt.value = nc.public_id;
        if (state.collectorConnId === nc.public_id) opt.selected = true;
        connSel.appendChild(opt);
      });
      connSel.addEventListener("change", function () {
        state.collectorConnId = connSel.value;
        state.collectorDiscover = null;
        render();
      });
      apiBar.appendChild(connSel);
    }

    if (isAdmin && cData.notion_ready) {
      const nAccBtn = el("button", "btn btn--quiet btn--small", state.collectorBusy ? "수집 중…" : "접근 가능 페이지 전체 수집");
      nAccBtn.type = "button";
      nAccBtn.disabled = state.collectorBusy;
      nAccBtn.addEventListener("click", function () { runDeptNotionSync(state.collectorDept, "accessible"); });
      apiBar.appendChild(nAccBtn);

      const nOneBtn = el("button", "btn btn--quiet btn--small", "부서 루트 수집");
      nOneBtn.type = "button";
      nOneBtn.disabled = state.collectorBusy;
      nOneBtn.addEventListener("click", function () { runDeptNotionSync(state.collectorDept, "auto"); });
      apiBar.appendChild(nOneBtn);

      const nAllBtn = el("button", "btn btn--quiet btn--small", "전 부서 일괄 수집");
      nAllBtn.type = "button";
      nAllBtn.disabled = state.collectorBusy;
      nAllBtn.addEventListener("click", async function () {
        state.collectorBusy = true;
        showCollectorMsg("전 부서 노션 일괄 수집을 진행 중입니다…", false);
        render();
        try {
          const res = await apiJson("/atlas/api/collector/notion-sync-all", {
            method: "POST",
            body: JSON.stringify({ connection_id: state.collectorConnId || null }),
          });
          state.collectorBusy = false;
          const okList = (res.departments || []).filter(function (x) { return x.ok; });
          const errList = (res.departments || []).filter(function (x) { return !x.ok; });
          const errHint = errList.length > 0
            ? " · 미연결 " + errList.length + "개(" + errList.map(function (x) { return x.dept_name; }).join(", ") + ")"
            : "";
          showCollectorMsg(
            "전 부서 수집 완료: 성공 " + okList.length + "개 · 신규 " + (res.total_inserted || 0) +
            " · 갱신 " + (res.total_updated || 0) + errHint,
            errList.length > 0 && okList.length === 0
          );
          await loadBootstrap();
          await loadCollectorStatus();
        } catch (err) {
          state.collectorBusy = false;
          showCollectorMsg("일괄 수집 실패: " + err.message, true);
          render();
        }
      });
      apiBar.appendChild(nAllBtn);

      const discBtn = el("button", "btn btn--quiet btn--small", "접근 가능 페이지 진단");
      discBtn.type = "button";
      discBtn.disabled = state.collectorBusy;
      discBtn.addEventListener("click", runNotionDiscover);
      apiBar.appendChild(discBtn);
    }
    apiCard.appendChild(apiBar);

    if (state.collectorDiscover) {
      const dr = state.collectorDiscover;
      const dBox = el("div", "atlas-discover-box");
      const dHead = el("div", "atlas-dept-card__head");
      dHead.appendChild(
        el(
          "p",
          "atlas-dept-card__meta",
          "진단: " + (dr.connection_label || "-") + " · " + (dr.bot_name || "-") +
          (dr.workspace_name ? " (" + dr.workspace_name + ")" : "") +
          " · 접근 가능 " + String(dr.accessible_count || 0) + "건"
        )
      );
      const closeDisc = el("button", "btn btn--quiet btn--small", "진단 닫기");
      closeDisc.type = "button";
      closeDisc.addEventListener("click", function () { state.collectorDiscover = null; render(); });
      dHead.appendChild(closeDisc);
      dBox.appendChild(dHead);

      const dItems = dr.items || [];
      if (dItems.length > 0) {
        const tw = el("div", "atlas-table-wrap");
        const tbl = el("table", "atlas-data-table");
        const th = el("thead");
        const htr = el("tr");
        ["유형", "제목", "페이지 ID", "최근 수정", "작업"].forEach(function (t) {
          htr.appendChild(el("th", "", t));
        });
        th.appendChild(htr);
        tbl.appendChild(th);
        const tb = el("tbody");
        dItems.slice(0, 20).forEach(function (it) {
          const tr = el("tr");
          tr.appendChild(el("td", "", it.object_type === "database" ? "DB" : "페이지"));
          tr.appendChild(el("td", "", it.title || it.id));
          tr.appendChild(el("td", "", (it.id_compact || it.id || "").slice(0, 14) + "…"));
          tr.appendChild(el("td", "", String(it.last_edited_time || "").slice(0, 16).replace("T", " ")));
          const tdA = el("td");
          const setRootBtn = el("button", "btn btn--quiet btn--small", "부서 루트 지정");
          setRootBtn.type = "button";
          setRootBtn.addEventListener("click", async function () {
            const curDept = depts.find(function (x) { return x.dept_code === state.collectorDept; });
            if (!curDept) return;
            try {
              await apiJson("/atlas/api/collector/departments", {
                method: "POST",
                body: JSON.stringify({
                  dept_code: curDept.dept_code,
                  dept_name: curDept.dept_name,
                  domain: curDept.domain || "general",
                  notion_root_id: it.id_compact || it.id,
                  notion_root_label: it.title || curDept.dept_name,
                  exclude_keywords: curDept.exclude_keywords || [],
                }),
              });
              showCollectorMsg("'" + curDept.dept_name + "' 부서 루트를 '" + it.title + "'(으)로 지정했습니다.", false);
              await loadCollectorStatus();
            } catch (err) {
              showCollectorMsg("부서 루트 지정 실패: " + err.message, true);
            }
          });
          tdA.appendChild(setRootBtn);
          tr.appendChild(tdA);
          tb.appendChild(tr);
        });
        tbl.appendChild(tb);
        tw.appendChild(tbl);
        dBox.appendChild(tw);
      }
      apiCard.appendChild(dBox);
    }

    wrap.appendChild(apiCard);

    // Last run outcome banner
    if (state.collectorLastResult && state.collectorLastResult.counts) {
      const c = state.collectorLastResult.counts;
      const outCard = el("div", "atlas-dept-card");
      outCard.appendChild(el("h3", "atlas-dept-card__title", "방금 실행한 무중복 수집 결과"));
      const pills = el("div", "atlas-badges");
      pills.appendChild(el("span", "atlas-badge", "총 스캔 " + c.total_seen));
      pills.appendChild(el("span", "atlas-badge", "신규 적재 " + c.inserted));
      pills.appendChild(el("span", "atlas-badge", "내용 갱신 " + c.updated));
      pills.appendChild(el("span", "atlas-badge", "변경없음 " + c.skipped_unchanged));
      pills.appendChild(el("span", "atlas-badge", "타부서 차단 " + c.skipped_cross_dept));
      pills.appendChild(el("span", "atlas-badge", "본문중복 차단 " + c.skipped_duplicate_content));
      pills.appendChild(el("span", "atlas-badge atlas-badge--ref", "보안 키워드 제외 " + c.skipped_security));
      outCard.appendChild(pills);
      if (Array.isArray(c.items) && c.items.length > 0) {
        const ul = el("ul", "atlas-collector-outcomes");
        c.items.slice(0, 12).forEach(function (it) {
          ul.appendChild(el("li", "", "[" + it.status + "] " + it.title + (it.detail ? " — " + it.detail : "")));
        });
        outCard.appendChild(ul);
      }
      wrap.appendChild(outCard);
    }

    // 2. Department 1-Root-1-Dept Matrix
    const dBar = el("div", "atlas-toolbar atlas-toolbar--bare");
    dBar.appendChild(el("strong", "", "부서별 1루트-1부서 수집 범위 & 보안 제외 키워드"));
    if (isAdmin) {
      const addDeptBtn = el("button", "btn btn--quiet btn--small", "+ 부서 규칙 추가");
      addDeptBtn.type = "button";
      addDeptBtn.addEventListener("click", function () { openCollectorDeptDialog(null); });
      dBar.appendChild(addDeptBtn);
    }
    wrap.appendChild(dBar);

    const dTw = el("div", "atlas-table-wrap");
    const dTbl = el("table", "atlas-data-table");
    const dTh = el("thead");
    const dHtr = el("tr");
    ["부서", "전용 노션 루트 ID", "제외 키워드", "적재 문서", "관리"].forEach(function (t) {
      dHtr.appendChild(el("th", "", t));
    });
    dTh.appendChild(dHtr);
    dTbl.appendChild(dTh);
    const dTb = el("tbody");
    depts.forEach(function (d) {
      const tr = el("tr");
      tr.appendChild(el("td", "", d.dept_name + " (" + d.dept_code + ")"));
      tr.appendChild(el("td", "", d.notion_root_id ? d.notion_root_id.slice(0, 12) + "…" : "(미배정)"));
      tr.appendChild(el("td", "", (d.exclude_keywords || []).join(", ") || "기본 보안키워드"));
      tr.appendChild(el("td", "", String(d.asset_count || 0) + "건 (레지스트리 " + String(d.registry_count || 0) + ")"));
      const tdAct = el("td");
      if (isAdmin) {
        const actWrap = el("div", "atlas-badges");
        if (cData.notion_ready && d.notion_root_id) {
          const sb = el("button", "btn btn--quiet btn--small", "노션 수집");
          sb.type = "button";
          sb.disabled = state.collectorBusy;
          sb.addEventListener("click", function () { runDeptNotionSync(d.dept_code); });
          actWrap.appendChild(sb);
        }
        const eb = el("button", "btn btn--quiet btn--small", "규칙 편집");
        eb.type = "button";
        eb.addEventListener("click", function () { openCollectorDeptDialog(d); });
        actWrap.appendChild(eb);
        tdAct.appendChild(actWrap);
      } else {
        tdAct.textContent = "-";
      }
      tr.appendChild(tdAct);
      dTb.appendChild(tr);
    });
    dTbl.appendChild(dTb);
    dTw.appendChild(dTbl);
    wrap.appendChild(dTw);

    // 3. Recent Collection Runs
    const runs = cData.runs || [];
    wrap.appendChild(el("h3", "atlas-dept-card__title", "최근 수집 실행 감사 이력 (" + runs.length + "건)"));
    if (runs.length === 0) {
      wrap.appendChild(el("div", "atlas-state-box", "아직 수집기 실행 이력이 없습니다. 위에서 .zip/.txt 파일을 업로드해 보세요."));
    } else {
      const rTw = el("div", "atlas-table-wrap");
      const rTbl = el("table", "atlas-data-table");
      const rTh = el("thead");
      const rHtr = el("tr");
      ["실행 시각", "부서", "방식", "신규", "갱신", "변경없음", "중복차단", "보안제외"].forEach(function (t) {
        rHtr.appendChild(el("th", "", t));
      });
      rTh.appendChild(rHtr);
      rTbl.appendChild(rTh);
      const rTb = el("tbody");
      runs.forEach(function (r) {
        const tr = el("tr");
        tr.appendChild(el("td", "", String(r.created_at || "").slice(0, 16).replace("T", " ")));
        tr.appendChild(el("td", "", r.dept_code));
        tr.appendChild(el("td", "", r.source_mode));
        tr.appendChild(el("td", "", String(r.inserted_count)));
        tr.appendChild(el("td", "", String(r.updated_count)));
        tr.appendChild(el("td", "", String(r.skipped_unchanged)));
        tr.appendChild(el("td", "", String(Number(r.skipped_cross_dept || 0) + Number(r.skipped_duplicate_content || 0))));
        tr.appendChild(el("td", "", String(r.skipped_security)));
        rTb.appendChild(tr);
      });
      rTbl.appendChild(rTb);
      rTw.appendChild(rTbl);
      wrap.appendChild(rTw);
    }

    return wrap;
  }

  function render() {
    const isSheetFocus =
      state.tab === "explorer" &&
      Boolean(state.selectedAsset) &&
      state.editorWide &&
      (state.editorMode === "workbook" || state.editorMode === "document");
    document.body.classList.toggle("atlas-sheet-focus", isSheetFocus);

    clearNode(root);
    root.appendChild(renderHeader());
    const statusP = el("p", "atlas-status-line");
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

    root.appendChild(renderTabBar());
    if (state.tab === "departments" || state.tab === "coverage") {
      root.appendChild(renderKpis());
    }

    if (state.tab === "workboard") {
      root.appendChild(renderWorkboardTab());
    } else if (state.tab === "departments") {
      root.appendChild(renderDepartmentsTab());
    } else if (state.tab === "coverage") {
      root.appendChild(renderCoverageTab());
    } else if (state.tab === "explorer") {
      root.appendChild(renderExplorerTab());
    } else if (state.tab === "collector") {
      root.appendChild(renderCollectorTab());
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
      const dlg = document.getElementById("mobile-nav-dialog");
      if (dlg && dlg.open && typeof dlg.close === "function") dlg.close();
      if (target) switchTab(target);
    });
  });

  document.querySelectorAll('[data-atlas-action="new-workbook"]').forEach(function (btn) {
    btn.addEventListener("click", function () {
      const dlg = document.getElementById("mobile-nav-dialog");
      if (dlg && dlg.open && typeof dlg.close === "function") dlg.close();
      openCreateAssetDialog("workbook");
    });
  });

  const urlParams = new URLSearchParams(window.location.search);
  const deepAsset = urlParams.get("asset");
  if (urlParams.get("ref") === "1" && state.canToggleReference) {
    state.includeReference = true;
  }
  if (urlParams.get("notion_oauth") === "ok") {
    state.collectorMsg = "노션 OAuth 연결이 완료되었습니다! 지금 '접근 가능 페이지 전체 수집' 또는 '접근 가능 페이지 진단'을 눌러 바로 수집해 보세요.";
    state.collectorErr = false;
    try {
      window.history.replaceState(null, "", window.location.pathname + "#collector");
    } catch (_e) {}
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

  function applyHashTab() {
    if (window.location.hash === "#departments") return "departments";
    if (window.location.hash === "#coverage") return "coverage";
    if (window.location.hash === "#explorer") return "explorer";
    if (window.location.hash === "#collector") return "collector";
    if (window.location.hash === "#connectors") return "connectors";
    if (window.location.hash === "#rag") return "rag";
    return "workboard";
  }

  window.addEventListener("hashchange", function () {
    const next = applyHashTab();
    if (next !== state.tab) switchTab(next);
  });

  state.tab = applyHashTab();
  syncSidebarTabs();
  loadBootstrap().then(function () {
    if (state.tab === "workboard") loadWorkboard();
    else if (state.tab === "coverage") loadCoverage();
    else if (state.tab === "explorer") loadAssets();
    else if (state.tab === "collector") loadCollectorStatus();
    else if (state.tab === "connectors") loadLineage();
    else if (state.tab === "rag") loadRagStatus();
  });
})();

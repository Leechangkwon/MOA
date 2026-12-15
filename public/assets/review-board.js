/* MOA Document Review Board (/review/{id}) */
(function () {
  'use strict';

  var ROOT = document.getElementById('review-board-app');
  if (!ROOT) {
    return;
  }

  var DOC_ID = ROOT.getAttribute('data-doc-id') || '';
  var CSRF = ROOT.getAttribute('data-csrf') || '';
  var USER_ID = Number(ROOT.getAttribute('data-user-id') || '0');
  var USER_NAME = ROOT.getAttribute('data-user-name') || '';
  var CAN_EDIT = ROOT.getAttribute('data-can-edit') === '1';
  var CAN_MANAGE = ROOT.getAttribute('data-can-manage') === '1';
  var VENDOR_VER = ROOT.getAttribute('data-vendor-version') || '';

  var STATUS_LABELS = {
    unreviewed: '미검토',
    skip: '스킵 (문제없음)',
    feedback: '피드백 있음',
    changes_requested: '수정 요청',
    approved: '승인'
  };
  var PRESET_TAGS = ['#수정필요', '#오타', '#레이아웃', '#질문', '#눈높이'];

  var app = {
    doc: null,
    versions: [],
    activeVersion: null,
    pages: [],
    editLogs: [],
    currentPageNo: 1,
    activeTab: 'comments',
    interactMode: false,
    thumbsHidden: typeof window !== 'undefined' && window.innerWidth <= 1120,
    inspectorHidden: typeof window !== 'undefined' && window.innerWidth <= 1120,
    moreOpen: false,
    htmlNonce: Date.now(),

    adapter: null,
    engine: null,
    applying: false,
    drawDown: false,
    durable: [],
    knownStamps: new Map(),
    dirtyElements: new Map(),
    lastSeq: 0,
    saving: false,
    commitTimer: null,
    pollTimer: null,
    previewTimer: null,
    ws: null,
    wsReady: false,
    renewTimer: null,
    wsGeneration: 0,
    pointerAt: 0,
    lastPointer: null,
    collaborators: new Map(),
    closed: false,

    comments: [],
    replyToId: null,
    blocks: [],
    dirtyBlocks: new Map(),
    compareVerA: 1,
    compareVerB: 1,

    underlayWrap: null,
    stageWrap: null,
    iframeEl: null,
    iframeVersionKey: '',
    statusEl: null,
    connEl: null,
    connDotEl: null,
    moreMenuEl: null,
    moreBtnEl: null,
    panelBtnEl: null,
    thumbsBtnEl: null,
    modeBtnEl: null,
    zoomLabelEl: null,
    fullscreenBtns: [],
    fitMode: 'auto',
    userZoomed: false,
    lastFitZoom: 1,
    lastStageW: 0,
    lastStageH: 0,
    isFullscreen: false,
    resizeObserver: null,
    resizeRaf: null
  };

  function el(tag, cls, text) {
    var node = document.createElement(tag);
    if (cls) {
      node.className = cls;
    }
    if (text !== undefined && text !== null) {
      node.textContent = String(text);
    }
    return node;
  }

  function svgIconNode(tag, attrs) {
    var node = document.createElementNS('http://www.w3.org/2000/svg', tag);
    if (attrs) {
      Object.keys(attrs).forEach(function (k) {
        node.setAttribute(k, String(attrs[k]));
      });
    }
    return node;
  }

  function makeIconSvg(name) {
    var svg = svgIconNode('svg', {
      viewBox: '0 0 16 16',
      width: '16',
      height: '16',
      fill: 'none',
      stroke: 'currentColor',
      'stroke-width': '1.7',
      'stroke-linecap': 'round',
      'stroke-linejoin': 'round',
      'aria-hidden': 'true'
    });
    if (name === 'back') {
      svg.appendChild(svgIconNode('path', { d: 'M10 3.5 5.5 8 10 12.5' }));
    } else if (name === 'prev') {
      svg.appendChild(svgIconNode('path', { d: 'M9.5 4 5.5 8l4 4' }));
    } else if (name === 'next') {
      svg.appendChild(svgIconNode('path', { d: 'M6.5 4 10.5 8l-4 4' }));
    } else if (name === 'minus') {
      svg.appendChild(svgIconNode('path', { d: 'M3.5 8h9' }));
    } else if (name === 'plus') {
      svg.appendChild(svgIconNode('path', { d: 'M8 3.5v9M3.5 8h9' }));
    } else if (name === 'expand') {
      svg.appendChild(svgIconNode('path', { d: 'M2.5 6V2.5H6M10 2.5h3.5V6M13.5 10v3.5H10M6 13.5H2.5V10' }));
    } else if (name === 'compress') {
      svg.appendChild(svgIconNode('path', { d: 'M6 2.5V6H2.5M10 6h3.5V2.5M10 13.5V10h3.5M2.5 10H6v3.5' }));
    } else if (name === 'panel') {
      svg.appendChild(svgIconNode('rect', { x: '2', y: '2.5', width: '12', height: '11', rx: '1.5' }));
      svg.appendChild(svgIconNode('path', { d: 'M10 2.5v11' }));
    } else if (name === 'cursor') {
      svg.appendChild(svgIconNode('path', { d: 'M3.5 2.5 12.5 8l-4 1.2L7 13.5z' }));
    } else if (name === 'pen') {
      svg.appendChild(svgIconNode('path', { d: 'M11.5 2.5 13.5 4.5 5.5 12.5H3.5v-2z' }));
    } else if (name === 'more') {
      svg.appendChild(svgIconNode('circle', { cx: '3.5', cy: '8', r: '1.1', fill: 'currentColor', stroke: 'none' }));
      svg.appendChild(svgIconNode('circle', { cx: '8', cy: '8', r: '1.1', fill: 'currentColor', stroke: 'none' }));
      svg.appendChild(svgIconNode('circle', { cx: '12.5', cy: '8', r: '1.1', fill: 'currentColor', stroke: 'none' }));
    }
    return svg;
  }

  function setBtnIcon(btn, iconName) {
    if (!btn) return;
    btn.replaceChildren(makeIconSvg(iconName));
  }

  function formatWhen(iso) {
    if (!iso) {
      return '';
    }
    try {
      var d = new Date(iso);
      if (Number.isNaN(d.getTime())) {
        return '';
      }
      return d.toLocaleString('ko-KR', {
        month: 'short',
        day: 'numeric',
        hour: '2-digit',
        minute: '2-digit'
      });
    } catch (_) {
      return '';
    }
  }

  function apiFetch(url, opts) {
    var options = opts || {};
    var headers = new Headers(options.headers || {});
    var method = String(options.method || 'GET').toUpperCase();
    if (method !== 'GET' && method !== 'HEAD') {
      headers.set('X-CSRF-Token', CSRF);
    }
    return fetch(url, {
      method: method,
      headers: headers,
      body: options.body,
      credentials: 'same-origin',
      cache: 'no-store'
    }).then(function (res) {
      if (res.status === 401) {
        location.href = '/tbox/login?to=' + encodeURIComponent(location.pathname);
        throw new Error('로그인이 필요합니다');
      }
      return res
        .json()
        .catch(function () {
          return {};
        })
        .then(function (data) {
          if (!res.ok) {
            throw new Error((data && data.error) || '요청을 처리하지 못했습니다');
          }
          return data;
        });
    });
  }

  function currentPage() {
    for (var i = 0; i < app.pages.length; i += 1) {
      if (app.pages[i].page_no === app.currentPageNo) {
        return app.pages[i];
      }
    }
    return app.pages[0] || null;
  }

  function updateConnDot() {
    if (!app.connDotEl) {
      return;
    }
    var connTxt = app.connEl ? app.connEl.textContent : '';
    var statTxt = app.statusEl ? app.statusEl.textContent : '';
    var cls = 'review-conn-dot';
    if (connTxt.indexOf('실시간') >= 0) {
      cls += ' is-ok';
    } else if (connTxt.indexOf('정지') >= 0 || connTxt.indexOf('폴링') >= 0) {
      cls += ' is-off';
    } else {
      cls += ' is-warn';
    }
    app.connDotEl.className = cls;
    var summary = [connTxt, statTxt].filter(Boolean).join(' · ');
    app.connDotEl.setAttribute('title', summary);
    app.connDotEl.setAttribute('aria-label', summary);
  }

  function setStatus(txt) {
    if (app.statusEl) {
      app.statusEl.textContent = txt;
    }
    updateConnDot();
  }

  function setConnection(txt) {
    if (app.connEl) {
      app.connEl.textContent = txt;
    }
    updateConnDot();
  }

  function elemStamp(e) {
    return String(e.version || 0) + ':' + String(e.versionNonce || 0) + ':' + (e.isDeleted ? '1' : '0');
  }

  function syncUnderlayTransform(appState) {
    if (!app.underlayWrap || !appState) {
      return;
    }
    var zoom = appState.zoom && typeof appState.zoom.value === 'number' ? appState.zoom.value : 1;
    var sx = typeof appState.scrollX === 'number' ? appState.scrollX : 0;
    var sy = typeof appState.scrollY === 'number' ? appState.scrollY : 0;
    app.underlayWrap.style.transform =
      'translate(' + String(sx * zoom) + 'px, ' + String(sy * zoom) + 'px) scale(' + String(zoom) + ')';
    if (app.zoomLabelEl) {
      app.zoomLabelEl.textContent = String(Math.round(zoom * 100)) + '%';
    }
  }

  function fitStageToPage(page, modeOverride) {
    if (!app.engine || !app.stageWrap || !page) {
      return;
    }
    if (modeOverride === 'width' || modeOverride === 'contain' || modeOverride === 'auto') {
      app.fitMode = modeOverride;
      app.userZoomed = false;
    }
    var w = Math.max(320, Number(page.width || 1360));
    var h = Math.max(240, Number(page.height || 765));
    if (app.underlayWrap) {
      app.underlayWrap.style.width = String(w) + 'px';
      app.underlayWrap.style.height = String(h) + 'px';
    }
    var rect = app.stageWrap.getBoundingClientRect();
    var vw = Math.max(300, rect.width || 960);
    var vh = Math.max(300, rect.height || 620);
    app.lastStageW = vw;
    app.lastStageH = vh;

    var isCompact = vw < 960;
    var padX = isCompact ? 8 : 20;
    var padTop = isCompact ? 64 : 52;
    var padBot = isCompact ? 62 : 24;
    var availW = Math.max(240, vw - padX * 2);
    var availH = Math.max(200, vh - padTop - padBot);

    var useWidthFit = app.fitMode === 'width' || (app.fitMode === 'auto' && isCompact);
    var zoom = useWidthFit
      ? Math.max(0.25, Math.min(2.2, availW / w))
      : Math.max(0.25, Math.min(2.2, Math.min(availW / w, availH / h)));
    var scrollX = (vw / zoom - w) / 2;
    var scrollY =
      isCompact
        ? padTop / zoom
        : h * zoom <= availH
          ? (padTop + (availH - h * zoom) / 2) / zoom
          : padTop / zoom;
    app.lastFitZoom = zoom;

    app.applying = true;
    app.engine.api.updateScene({
      appState: {
        scrollX: scrollX,
        scrollY: scrollY,
        zoom: { value: zoom },
        viewBackgroundColor: 'transparent',
        currentItemStrokeColor: '#e03131',
        currentItemStrokeWidth: 2
      },
      captureUpdate: app.adapter.CaptureUpdateAction.NEVER
    });
    syncUnderlayTransform({ scrollX: scrollX, scrollY: scrollY, zoom: { value: zoom } });
    app.applying = false;
  }

  function stepZoom(deltaFactor) {
    if (!app.engine) {
      return;
    }
    app.userZoomed = true;
    var st = app.engine.api.getAppState();
    var cur = st.zoom && typeof st.zoom.value === 'number' ? st.zoom.value : 1;
    var next = deltaFactor === 1 ? 1 : Math.max(0.25, Math.min(3.0, cur * deltaFactor));
    app.applying = true;
    app.engine.api.updateScene({
      appState: { zoom: { value: next } },
      captureUpdate: app.adapter.CaptureUpdateAction.NEVER
    });
    syncUnderlayTransform({ scrollX: st.scrollX, scrollY: st.scrollY, zoom: { value: next } });
    app.applying = false;
  }

  function setThumbsHidden(hidden) {
    app.thumbsHidden = Boolean(hidden);
    var ws = document.getElementById('review-workspace');
    if (ws) {
      ws.classList.toggle('is-thumbs-hidden', app.thumbsHidden);
    }
    if (app.thumbsBtnEl) {
      app.thumbsBtnEl.classList.toggle('is-active', !app.thumbsHidden);
      app.thumbsBtnEl.setAttribute('aria-expanded', app.thumbsHidden ? 'false' : 'true');
    }
    window.requestAnimationFrame(function () {
      if (!app.userZoomed) fitStageToPage(currentPage());
    });
  }

  function setInspectorHidden(hidden) {
    app.inspectorHidden = Boolean(hidden);
    var ws = document.getElementById('review-workspace');
    if (ws) {
      ws.classList.toggle('is-inspector-hidden', app.inspectorHidden);
    }
    ROOT.classList.toggle('is-inspector-open', !app.inspectorHidden);
    if (app.panelBtnEl) {
      app.panelBtnEl.classList.toggle('is-active', !app.inspectorHidden);
      app.panelBtnEl.setAttribute('aria-pressed', app.inspectorHidden ? 'false' : 'true');
    }
    window.requestAnimationFrame(function () {
      if (!app.userZoomed) fitStageToPage(currentPage());
    });
  }

  function setMoreMenuOpen(open) {
    app.moreOpen = Boolean(open);
    if (app.moreMenuEl) {
      app.moreMenuEl.hidden = !app.moreOpen;
    }
    if (app.moreBtnEl) {
      app.moreBtnEl.classList.toggle('is-active', app.moreOpen);
      app.moreBtnEl.setAttribute('aria-expanded', app.moreOpen ? 'true' : 'false');
    }
  }

  function toggleFullscreen(forceVal) {
    app.isFullscreen = typeof forceVal === 'boolean' ? forceVal : !app.isFullscreen;
    ROOT.classList.toggle('is-fullscreen', app.isFullscreen);
    if (document.body) {
      document.body.classList.toggle('review-fullscreen-lock', app.isFullscreen);
    }
    app.fullscreenBtns.forEach(function (btn) {
      if (!btn) return;
      setBtnIcon(btn, app.isFullscreen ? 'compress' : 'expand');
      var lbl = app.isFullscreen ? '전체화면 닫기' : '크게 보기';
      btn.setAttribute('title', lbl);
      btn.setAttribute('aria-label', lbl);
      btn.setAttribute('aria-pressed', app.isFullscreen ? 'true' : 'false');
    });
    app.userZoomed = false;
    window.requestAnimationFrame(function () {
      fitStageToPage(currentPage());
    });
  }

  function bindStageResizeObserver() {
    if (app.resizeObserver) {
      app.resizeObserver.disconnect();
      app.resizeObserver = null;
    }
    if (!app.stageWrap || typeof ResizeObserver !== 'function') {
      return;
    }
    app.resizeObserver = new ResizeObserver(function () {
      if (app.resizeRaf) {
        window.cancelAnimationFrame(app.resizeRaf);
      }
      app.resizeRaf = window.requestAnimationFrame(function () {
        app.resizeRaf = null;
        if (!app.stageWrap || !app.engine || app.userZoomed) {
          return;
        }
        var r = app.stageWrap.getBoundingClientRect();
        if (Math.abs(r.width - app.lastStageW) > 8 || Math.abs(r.height - app.lastStageH) > 8) {
          fitStageToPage(currentPage());
        }
      });
    });
    app.resizeObserver.observe(app.stageWrap);
  }

  function renderUnderlay(page) {
    if (!app.underlayWrap || !app.activeVersion || !page) {
      return;
    }
    var verNo = app.activeVersion.version_no;
    var kind = app.activeVersion.file_kind;
    var verKey = String(verNo) + ':' + kind + ':' + String(page.page_no) + ':' + String(app.htmlNonce);

    if (page.image_rel_path) {
      app.iframeEl = null;
      app.iframeVersionKey = '';
      app.underlayWrap.replaceChildren();
      var img = el('img', 'review-underlay-img');
      img.alt = page.title || '페이지 이미지';
      img.src =
        '/review/api/docs/' +
        encodeURIComponent(DOC_ID) +
        '/versions/' +
        String(verNo) +
        '/pages/' +
        String(page.page_no) +
        '/image';
      app.underlayWrap.appendChild(img);
      return;
    }

    if (kind === 'html') {
      if (app.iframeEl && app.iframeVersionKey === verKey) {
        return;
      }
      app.underlayWrap.replaceChildren();
      var frame = document.createElement('iframe');
      frame.className = 'review-underlay-iframe';
      frame.setAttribute('sandbox', '');
      frame.setAttribute('referrerpolicy', 'no-referrer');
      frame.setAttribute('title', app.doc.title || 'HTML 슬라이드 미리보기');
      frame.src =
        '/review/api/docs/' +
        encodeURIComponent(DOC_ID) +
        '/versions/' +
        String(verNo) +
        '/raw-html?page=' +
        String(page.page_no) +
        '&r=' +
        String(app.htmlNonce);
      app.iframeEl = frame;
      app.iframeVersionKey = verKey;
      app.underlayWrap.appendChild(frame);
      return;
    }

    if (kind === 'pdf') {
      if (app.iframeEl && app.iframeVersionKey === verKey) {
        return;
      }
      app.underlayWrap.replaceChildren();
      var pdfFrame = document.createElement('iframe');
      pdfFrame.className = 'review-underlay-iframe';
      pdfFrame.setAttribute('referrerpolicy', 'no-referrer');
      pdfFrame.setAttribute('title', app.doc.title || 'PDF 미리보기');
      pdfFrame.src =
        '/review/api/docs/' +
        encodeURIComponent(DOC_ID) +
        '/versions/' +
        String(verNo) +
        '/source';
      app.iframeEl = pdfFrame;
      app.iframeVersionKey = verKey;
      app.underlayWrap.appendChild(pdfFrame);
      return;
    }

    app.iframeEl = null;
    app.iframeVersionKey = '';
    app.underlayWrap.replaceChildren();
    var card = el('div', 'review-slide-card');
    card.appendChild(el('span', 'review-slide-card__badge', page.label || '슬라이드'));
    card.appendChild(el('h2', 'review-slide-card__title', page.title || '제목 없음'));
    var lines = page.meta && Array.isArray(page.meta.lines) ? page.meta.lines : [];
    if (lines.length > 0) {
      var ul = el('ul', 'review-slide-card__list');
      lines.forEach(function (line) {
        ul.appendChild(el('li', '', line));
      });
      card.appendChild(ul);
    } else {
      card.appendChild(
        el(
          'p',
          'muted',
          '텍스트가 없거나 변환 도구가 설치되지 않은 슬라이드입니다. 위에 Excalidraw 도형/메모나 댓글로 피드백을 남길 수 있습니다.'
        )
      );
    }
    app.underlayWrap.appendChild(card);
  }

  function applyDurableScene(elementsList) {
    if (!app.engine || !app.adapter) {
      return;
    }
    app.applying = true;
    var activeScene = app.engine.api.getSceneElementsIncludingDeleted();
    var merged = app.adapter.reconcileElements(activeScene, elementsList, app.engine.api.getAppState());
    app.engine.api.updateScene({
      elements: merged,
      captureUpdate: app.adapter.CaptureUpdateAction.NEVER
    });
    app.applying = false;
  }

  function flushElements() {
    if (!CAN_EDIT || app.saving || app.dirtyElements.size === 0 || !app.activeVersion) {
      return Promise.resolve();
    }
    var page = currentPage();
    if (!page) {
      return Promise.resolve();
    }
    var verNo = app.activeVersion.version_no;
    var pageNo = page.page_no;
    var batch = Array.from(app.dirtyElements.values());
    app.dirtyElements.clear();
    app.saving = true;
    setStatus('저장 중…');

    return apiFetch(
      '/review/api/docs/' +
        encodeURIComponent(DOC_ID) +
        '/versions/' +
        String(verNo) +
        '/pages/' +
        String(pageNo) +
        '/elements',
      {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ elements: batch })
      }
    )
      .then(function (data) {
        if (typeof data.last_seq === 'number') {
          app.lastSeq = Math.max(app.lastSeq, data.last_seq);
        }
        var accepted = Array.isArray(data.accepted) ? data.accepted : [];
        accepted.forEach(function (row) {
          if (row && row.data && row.data.id) {
            app.knownStamps.set(row.data.id, elemStamp(row.data));
          }
        });
        var conflicts = Array.isArray(data.conflicts) ? data.conflicts : [];
        if (conflicts.length > 0) {
          var serverConflictEls = conflicts
            .map(function (c) {
              return c.data;
            })
            .filter(Boolean);
          applyDurableScene(serverConflictEls);
        }
        if (app.wsReady && app.ws && app.ws.readyState === WebSocket.OPEN) {
          try {
            app.ws.send(JSON.stringify({ type: 'committed' }));
          } catch (_) {}
        }
        var p = currentPage();
        if (p) {
          p.element_count = app.engine
            ? app.engine.api.getSceneElementsIncludingDeleted().filter(function (x) {
                return !x.isDeleted;
              }).length
            : p.element_count;
          renderThumbList();
        }
        setStatus('저장됨 · ' + String(app.lastSeq) + '번째 기록');
      })
      .catch(function (err) {
        batch.forEach(function (item) {
          if (item && item.id && !app.dirtyElements.has(item.id)) {
            app.dirtyElements.set(item.id, item);
          }
        });
        setStatus('저장 오류: ' + err.message);
      })
      .finally(function () {
        app.saving = false;
        if (app.dirtyElements.size > 0) {
          scheduleCommit();
        }
      });
  }

  function scheduleCommit() {
    clearTimeout(app.commitTimer);
    app.commitTimer = setTimeout(flushElements, 350);
  }

  function schedulePreviewBroadcast() {
    if (!app.wsReady || !app.ws || app.ws.readyState !== WebSocket.OPEN) {
      return;
    }
    if (app.previewTimer !== null) {
      return;
    }
    app.previewTimer = setTimeout(function () {
      app.previewTimer = null;
      if (!app.wsReady || !app.ws || app.ws.readyState !== WebSocket.OPEN) {
        return;
      }
      var list = Array.from(app.dirtyElements.values()).slice(0, 100);
      if (list.length > 0) {
        try {
          app.ws.send(JSON.stringify({ type: 'preview', elements: list }));
        } catch (_) {}
      }
    }, 80);
  }

  function onSceneChange(elements, appState) {
    syncUnderlayTransform(appState);
    if (!app.applying && appState && appState.zoom && typeof appState.zoom.value === 'number') {
      if (Math.abs(appState.zoom.value - app.lastFitZoom) > 0.03) {
        app.userZoomed = true;
      }
    }
    if (app.applying || !CAN_EDIT) {
      return;
    }
    var changed = false;
    (elements || []).forEach(function (item) {
      if (!item || !item.id) {
        return;
      }
      var stamp = elemStamp(item);
      if (app.knownStamps.get(item.id) !== stamp) {
        app.dirtyElements.set(item.id, item);
        app.knownStamps.set(item.id, stamp);
        changed = true;
      }
    });
    if (changed) {
      schedulePreviewBroadcast();
      if (!app.drawDown) {
        scheduleCommit();
      }
    }
  }

  function onPointerUpdate(info) {
    if (!info || !info.pointer) {
      return;
    }
    var button = info.button || 'up';
    var released = app.drawDown && button !== 'down';
    app.drawDown = button === 'down';
    var now = performance.now();
    if (app.wsReady && app.ws && app.ws.readyState === WebSocket.OPEN) {
      if (
        !app.lastPointer ||
        app.lastPointer.button !== button ||
        (now - app.pointerAt >= 40 &&
          (app.lastPointer.x !== info.pointer.x || app.lastPointer.y !== info.pointer.y))
      ) {
        app.lastPointer = { x: info.pointer.x, y: info.pointer.y, button: button };
        app.pointerAt = now;
        try {
          app.ws.send(JSON.stringify({ type: 'pointer', x: info.pointer.x, y: info.pointer.y, button: button }));
        } catch (_) {}
      }
    }
    if (released) {
      scheduleCommit();
    }
  }

  function syncDeltaElements() {
    if (!app.activeVersion || app.closed) {
      return Promise.resolve();
    }
    var page = currentPage();
    if (!page) {
      return Promise.resolve();
    }
    return apiFetch(
      '/review/api/docs/' +
        encodeURIComponent(DOC_ID) +
        '/versions/' +
        String(app.activeVersion.version_no) +
        '/pages/' +
        String(page.page_no) +
        '/elements?since_seq=' +
        String(app.lastSeq)
    )
      .then(function (data) {
        if (typeof data.last_seq === 'number') {
          app.lastSeq = Math.max(app.lastSeq, data.last_seq);
        }
        var rows = Array.isArray(data.elements) ? data.elements : [];
        if (rows.length > 0) {
          var incoming = rows
            .map(function (r) {
              return r.data;
            })
            .filter(function (x) {
              return x && x.id && !app.dirtyElements.has(x.id);
            });
          incoming.forEach(function (x) {
            app.knownStamps.set(x.id, elemStamp(x));
          });
          applyDurableScene(incoming);
        }
      })
      .catch(function () {});
  }

  function pauseRelay() {
    app.wsGeneration += 1;
    app.wsReady = false;
    clearTimeout(app.renewTimer);
    clearTimeout(app.pollTimer);
    app.collaborators.clear();
    if (app.ws) {
      try {
        app.ws.close();
      } catch (_) {}
      app.ws = null;
    }
    if (app.engine) {
      app.applying = true;
      app.engine.api.updateScene({
        collaborators: new Map(),
        captureUpdate: app.adapter.CaptureUpdateAction.NEVER
      });
      app.applying = false;
    }
  }

  function schedulePoll() {
    clearTimeout(app.pollTimer);
    if (app.closed || document.hidden) {
      return;
    }
    var delay = app.wsReady ? 5000 : 3000;
    app.pollTimer = setTimeout(function () {
      syncDeltaElements().finally(function () {
        if (!app.closed) {
          schedulePoll();
        }
      });
    }, delay);
  }

  function connectRelayForCurrentPage() {
    pauseRelay();
    if (app.closed || document.hidden || !app.activeVersion) {
      return;
    }
    var page = currentPage();
    if (!page) {
      return;
    }
    var gen = ++app.wsGeneration;
    var verNo = app.activeVersion.version_no;
    var pageNo = page.page_no;

    setConnection('연결 중');
    apiFetch(
      '/review/api/docs/' +
        encodeURIComponent(DOC_ID) +
        '/versions/' +
        String(verNo) +
        '/pages/' +
        String(pageNo) +
        '/relay-ticket',
      { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: '{}' }
    )
      .then(function (info) {
        if (gen !== app.wsGeneration || app.closed) {
          return;
        }
        if (!info || info.available !== true || !info.ticket || !info.url) {
          setConnection('폴링 동기화');
          schedulePoll();
          return;
        }
        var wsUrl = new URL(info.url, location.origin);
        wsUrl.protocol = location.protocol === 'https:' ? 'wss:' : 'ws:';
        var sock = new WebSocket(wsUrl.toString());
        app.ws = sock;

        sock.addEventListener('open', function () {
          if (app.ws === sock) {
            sock.send(JSON.stringify({ type: 'auth', ticket: info.ticket }));
          }
        });
        sock.addEventListener('message', function (event) {
          if (app.ws !== sock || app.closed) {
            return;
          }
          try {
            var msg = JSON.parse(event.data);
            if (msg.type === 'ready') {
              app.wsReady = true;
              setConnection('실시간 연결됨');
              schedulePoll();
            } else if (
              msg.type === 'pointer' &&
              Number.isFinite(msg.x) &&
              Number.isFinite(msg.y)
            ) {
              app.collaborators.set(String(msg.uid), {
                username: String(msg.name || '동료'),
                pointer: { x: msg.x, y: msg.y, tool: 'pointer' },
                button: msg.button || 'up'
              });
              if (app.engine && app.adapter) {
                app.applying = true;
                app.engine.api.updateScene({
                  collaborators: new Map(app.collaborators),
                  captureUpdate: app.adapter.CaptureUpdateAction.NEVER
                });
                app.applying = false;
              }
            } else if (msg.type === 'preview' && Array.isArray(msg.elements)) {
              var safe = msg.elements.filter(function (x) {
                return (
                  x &&
                  typeof x.id === 'string' &&
                  /^[A-Za-z0-9_-]{1,64}$/.test(x.id) &&
                  !app.dirtyElements.has(x.id)
                );
              });
              if (safe.length > 0) {
                applyDurableScene(safe);
              }
            } else if (msg.type === 'committed') {
              syncDeltaElements();
            }
          } catch (_) {}
        });
        sock.addEventListener('close', function () {
          if (app.ws === sock) {
            app.wsReady = false;
            app.collaborators.clear();
            setConnection('폴링 동기화');
            schedulePoll();
            if (!app.closed && !document.hidden) {
              app.renewTimer = setTimeout(connectRelayForCurrentPage, 4000);
            }
          }
        });
        app.renewTimer = setTimeout(connectRelayForCurrentPage, 45000);
      })
      .catch(function () {
        if (gen === app.wsGeneration) {
          setConnection('폴링 동기화');
          schedulePoll();
        }
      });
  }

  function ensureExcalidrawMounted() {
    if (app.engine) {
      return Promise.resolve(app.engine);
    }
    window.EXCALIDRAW_ASSET_PATH = '/tbox/assets/community/vendor/excalidraw/';
    var editorUrl =
      '/tbox/assets/community/vendor/excalidraw/editor.js' +
      (VENDOR_VER ? '?v=' + encodeURIComponent(VENDOR_VER) : '');
    return import(editorUrl).then(function (mod) {
      app.adapter = mod;
      var canvasHost = document.getElementById('review-canvas-layer');
      var isDark =
        document.documentElement.dataset.theme === 'dark' ||
        (!document.documentElement.dataset.theme &&
          window.matchMedia('(prefers-color-scheme: dark)').matches);
      return mod
        .mount(canvasHost, {
          elements: [],
          readOnly: !CAN_EDIT,
          theme: isDark ? 'dark' : 'light',
          onChange: onSceneChange,
          onPointerUpdate: onPointerUpdate
        })
        .then(function (eng) {
          app.engine = eng;
          return eng;
        });
    });
  }

  function loadPageState(pageNo) {
    var page = null;
    for (var i = 0; i < app.pages.length; i += 1) {
      if (app.pages[i].page_no === pageNo) {
        page = app.pages[i];
        break;
      }
    }
    if (!page) {
      page = app.pages[0] || null;
    }
    if (!page || !app.activeVersion) {
      return Promise.resolve();
    }

    return flushElements().then(function () {
      app.currentPageNo = page.page_no;
      app.userZoomed = false;
      app.replyToId = null;
      app.dirtyBlocks.clear();
      app.dirtyElements.clear();
      app.knownStamps.clear();
      renderThumbList();
      updateToolbarControls();

      var verNo = app.activeVersion.version_no;
      var prefix =
        '/review/api/docs/' +
        encodeURIComponent(DOC_ID) +
        '/versions/' +
        String(verNo) +
        '/pages/' +
        String(page.page_no);

      var jobs = [
        apiFetch(prefix + '/elements'),
        apiFetch(prefix + '/comments'),
        app.activeVersion.file_kind === 'html'
          ? apiFetch(prefix + '/blocks').catch(function () {
              return { blocks: [] };
            })
          : Promise.resolve({ blocks: [] })
      ];

      return Promise.all(jobs).then(function (results) {
        var elData = results[0];
        var cmtData = results[1];
        var blkData = results[2];

        app.lastSeq = Number(elData.last_seq || 0);
        app.durable = (Array.isArray(elData.elements) ? elData.elements : [])
          .map(function (r) {
            return r.data;
          })
          .filter(Boolean);
        app.durable.forEach(function (d) {
          if (d && d.id) {
            app.knownStamps.set(d.id, elemStamp(d));
          }
        });
        app.comments = Array.isArray(cmtData.comments) ? cmtData.comments : [];
        app.blocks = Array.isArray(blkData.blocks) ? blkData.blocks : [];

        renderUnderlay(page);
        if (app.engine && app.adapter) {
          app.applying = true;
          app.engine.api.updateScene({
            elements: app.durable,
            collaborators: new Map(),
            captureUpdate: app.adapter.CaptureUpdateAction.NEVER
          });
          app.applying = false;
          fitStageToPage(page);
          window.requestAnimationFrame(function () {
            if (!app.userZoomed && app.currentPageNo === page.page_no) {
              fitStageToPage(page);
            }
          });
          window.setTimeout(function () {
            if (!app.userZoomed && app.currentPageNo === page.page_no) {
              fitStageToPage(page);
            }
          }, 180);
        }
        renderInspector();
        setStatus((CAN_EDIT ? '저장됨' : '보기 전용') + ' · ' + String(app.lastSeq) + '번째 기록');
        connectRelayForCurrentPage();
      });
    });
  }

  function renderThumbList() {
    var list = document.getElementById('review-thumbs');
    if (!list) {
      return;
    }
    list.replaceChildren();
    app.pages.forEach(function (p) {
      var btn = el('button', 'review-thumb' + (p.page_no === app.currentPageNo ? ' is-active' : ''));
      btn.type = 'button';
      btn.addEventListener('click', function () {
        if (p.page_no !== app.currentPageNo) {
          loadPageState(p.page_no);
        }
        if (window.innerWidth <= 1120) {
          setThumbsHidden(true);
        }
      });
      var head = el('div', 'review-thumb__head');
      head.appendChild(el('span', '', 'p.' + String(p.page_no)));
      var stCls =
        p.review_status === 'changes_requested'
          ? 'review-pill review-pill--danger'
          : p.review_status === 'approved'
          ? 'review-pill review-pill--ok'
          : p.review_status === 'feedback'
          ? 'review-pill review-pill--warn'
          : 'review-pill';
      head.appendChild(el('span', stCls, STATUS_LABELS[p.review_status] || p.review_status));
      btn.appendChild(head);
      btn.appendChild(el('div', 'review-thumb__title', p.title || p.label));
      var counts = el('div', 'review-thumb__counts');
      counts.appendChild(el('span', '', '판서 ' + String(p.element_count || 0)));
      counts.appendChild(
        el(
          'span',
          '',
          '댓글 ' + String(p.comment_count || 0) + (p.open_comment_count > 0 ? ' (미해결 ' + String(p.open_comment_count) + ')' : '')
        )
      );
      btn.appendChild(counts);
      list.appendChild(btn);
    });
  }

  function updateToolbarControls() {
    var pageLabel = document.getElementById('review-page-indicator');
    var total = app.pages.length || 1;
    if (pageLabel) {
      pageLabel.textContent = String(app.currentPageNo) + '/' + String(total) + ' ▾';
      pageLabel.setAttribute('aria-label', '페이지 ' + String(app.currentPageNo) + ' / ' + String(total) + ' · 페이지 목록 열기');
    }
    var prevBtn = document.getElementById('review-prev-page');
    var nextBtn = document.getElementById('review-next-page');
    if (prevBtn) {
      prevBtn.disabled = app.currentPageNo <= 1;
    }
    if (nextBtn) {
      nextBtn.disabled = app.currentPageNo >= app.pages.length;
    }
    var modeBtn = document.getElementById('review-mode-toggle');
    var hint = document.getElementById('review-mode-hint');
    var kind = app.activeVersion ? app.activeVersion.file_kind : '';
    var supportsInteract = kind === 'html' || (kind === 'pdf' && app.activeVersion.render_status === 'partial');
    if (modeBtn) {
      modeBtn.hidden = !supportsInteract;
      var activeInteract = Boolean(app.interactMode && supportsInteract);
      setBtnIcon(modeBtn, activeInteract ? 'pen' : 'cursor');
      modeBtn.classList.toggle('is-active', activeInteract);
      var modeLabel = activeInteract ? '그리기 모드로 돌아가기' : kind === 'html' ? 'HTML 시연 모드' : 'PDF 스크롤 조작';
      modeBtn.setAttribute('title', modeLabel);
      modeBtn.setAttribute('aria-label', modeLabel);
      modeBtn.setAttribute('aria-pressed', activeInteract ? 'true' : 'false');
    }
    if (app.stageWrap) {
      app.stageWrap.classList.toggle('is-interact', app.interactMode && supportsInteract);
    }
    if (hint) {
      hint.textContent =
        app.interactMode && supportsInteract
          ? '시연/조작 모드 — 아래 문서를 직접 클릭할 수 있습니다 (판서는 반투명 유지)'
          : 'Excalidraw 주석 모드 — 도형·화살표·글씨를 바로 그릴 수 있습니다';
    }
  }

  function patchPageMeta(newStatus, newTags) {
    var page = currentPage();
    if (!page || !app.activeVersion || !CAN_EDIT) {
      return;
    }
    apiFetch(
      '/review/api/docs/' +
        encodeURIComponent(DOC_ID) +
        '/versions/' +
        String(app.activeVersion.version_no) +
        '/pages/' +
        String(page.page_no) +
        '/meta',
      {
        method: 'PATCH',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ review_status: newStatus, tags: newTags })
      }
    )
      .then(function (data) {
        if (data && data.page) {
          page.review_status = data.page.review_status;
          page.tags = data.page.tags;
        } else {
          page.review_status = newStatus;
          page.tags = newTags;
        }
        renderThumbList();
        renderInspector();
      })
      .catch(function (err) {
        setStatus('상태 저장 실패: ' + err.message);
      });
  }

  function renderInspector() {
    var box = document.getElementById('review-inspector');
    if (!box) {
      return;
    }
    box.replaceChildren();
    var page = currentPage();
    if (!page || !app.activeVersion) {
      return;
    }

    var metaBox = el('div', 'review-meta-box');
    var metaTop = el('div', 'review-row');
    metaTop.appendChild(el('strong', '', 'p.' + String(page.page_no) + ' 상태'));
    var statusSel = document.createElement('select');
    statusSel.disabled = !CAN_EDIT;
    Object.keys(STATUS_LABELS).forEach(function (k) {
      var o = el('option', '', STATUS_LABELS[k]);
      o.value = k;
      if (page.review_status === k) {
        o.selected = true;
      }
      statusSel.appendChild(o);
    });
    statusSel.addEventListener('change', function () {
      var currentTags = Array.isArray(page.tags) ? page.tags.slice() : [];
      patchPageMeta(statusSel.value, currentTags);
    });
    metaTop.appendChild(statusSel);
    metaBox.appendChild(metaTop);

    var tagRow = el('div', 'review-tags');
    var pageTags = Array.isArray(page.tags) ? page.tags : [];
    var displayTags = PRESET_TAGS.slice();
    pageTags.forEach(function (t) {
      if (displayTags.indexOf(t) === -1) {
        displayTags.push(t);
      }
    });
    displayTags.forEach(function (t) {
      var active = pageTags.indexOf(t) !== -1;
      var tb = el('button', 'review-tag-btn' + (active ? ' is-active' : ''), t);
      tb.type = 'button';
      tb.disabled = !CAN_EDIT;
      tb.addEventListener('click', function () {
        var next = pageTags.slice();
        var idx = next.indexOf(t);
        if (idx === -1) {
          next.push(t);
        } else {
          next.splice(idx, 1);
        }
        patchPageMeta(page.review_status, next);
      });
      tagRow.appendChild(tb);
    });
    metaBox.appendChild(tagRow);

    if (CAN_EDIT) {
      var customWrap = el('form', 'review-row');
      var tagInput = document.createElement('input');
      tagInput.type = 'text';
      tagInput.placeholder = '태그 추가 (#키워드)';
      tagInput.maxLength = 30;
      var tagAddBtn = el('button', 'btn btn--quiet btn--small', '추가');
      tagAddBtn.type = 'submit';
      customWrap.appendChild(tagInput);
      customWrap.appendChild(tagAddBtn);
      customWrap.addEventListener('submit', function (e) {
        e.preventDefault();
        var raw = tagInput.value.trim();
        if (!raw) {
          return;
        }
        var formatted = raw.charAt(0) === '#' ? raw : '#' + raw;
        var next = pageTags.slice();
        if (next.indexOf(formatted) === -1) {
          next.push(formatted);
        }
        patchPageMeta(page.review_status, next);
      });
      metaBox.appendChild(customWrap);
    }
    box.appendChild(metaBox);

    var panelTabs = el('div', 'review-panel-tabs');
    [
      ['comments', '피드백 (' + String(app.comments.length) + ')'],
      ['blocks', '문구 수정' + (app.activeVersion.file_kind === 'html' ? ' (' + String(app.blocks.length) + ')' : '')],
      ['versions', '버전 (' + String(app.versions.length) + ')']
    ].forEach(function (pair) {
      var tb = el('button', 'review-tab' + (app.activeTab === pair[0] ? ' is-active' : ''), pair[1]);
      tb.type = 'button';
      tb.addEventListener('click', function () {
        app.activeTab = pair[0];
        renderInspector();
      });
      panelTabs.appendChild(tb);
    });
    box.appendChild(panelTabs);

    var panelBody = el('div', 'review-panel-body');
    if (app.activeTab === 'comments') {
      renderCommentsPanel(panelBody, page);
    } else if (app.activeTab === 'blocks') {
      renderBlocksPanel(panelBody, page);
    } else {
      renderVersionsPanel(panelBody);
    }
    box.appendChild(panelBody);
  }

  function renderCommentsPanel(panelBody, page) {
    var list = el('div', 'review-comment-list');
    var verNo = app.activeVersion.version_no;
    var prefix =
      '/review/api/docs/' +
      encodeURIComponent(DOC_ID) +
      '/versions/' +
      String(verNo) +
      '/pages/' +
      String(page.page_no);

    if (app.comments.length === 0) {
      list.appendChild(el('p', 'muted', '이 페이지에 등록된 피드백 댓글이 아직 없습니다.'));
    } else {
      var topLevel = [];
      var repliesByParent = new Map();
      app.comments.forEach(function (c) {
        if (c.parent_id) {
          var arr = repliesByParent.get(c.parent_id) || [];
          arr.push(c);
          repliesByParent.set(c.parent_id, arr);
        } else {
          topLevel.push(c);
        }
      });

      function renderSingleComment(c, isReply) {
        var card = el(
          'article',
          'review-comment' + (isReply ? ' is-reply' : '') + (c.resolved_at ? ' is-resolved' : '')
        );
        var head = el('div', 'review-comment__head');
        head.appendChild(el('strong', '', c.author_display_name || c.author_username || '사용자'));
        var metaText = formatWhen(c.created_at) + (c.resolved_at ? ' · 해결됨' : '');
        head.appendChild(el('span', 'muted', metaText));
        card.appendChild(head);

        card.appendChild(el('p', 'review-comment__body', c.body || ''));

        if (CAN_EDIT || c.author_id === USER_ID || CAN_MANAGE) {
          var actions = el('div', 'review-comment__actions');
          if (!isReply && CAN_EDIT) {
            var repBtn = el('button', 'btn btn--quiet btn--small', '답글');
            repBtn.type = 'button';
            repBtn.addEventListener('click', function () {
              app.replyToId = c.id;
              renderInspector();
            });
            actions.appendChild(repBtn);
          }
          if (CAN_EDIT) {
            var resBtn = el(
              'button',
              'btn btn--quiet btn--small',
              c.resolved_at ? '다시 열기' : '해결 표시'
            );
            resBtn.type = 'button';
            resBtn.addEventListener('click', function () {
              apiFetch('/review/api/comments/' + String(c.id), {
                method: 'PATCH',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ resolved: !c.resolved_at })
              }).then(function () {
                loadPageState(page.page_no);
              });
            });
            actions.appendChild(resBtn);
          }
          if (c.author_id === USER_ID || CAN_MANAGE) {
            var delBtn = el('button', 'btn btn--quiet btn--small', '삭제');
            delBtn.type = 'button';
            delBtn.addEventListener('click', function () {
              apiFetch('/review/api/comments/' + String(c.id), { method: 'DELETE' }).then(function () {
                loadPageState(page.page_no);
              });
            });
            actions.appendChild(delBtn);
          }
          card.appendChild(actions);
        }
        list.appendChild(card);
        var children = repliesByParent.get(c.id) || [];
        children.forEach(function (r) {
          renderSingleComment(r, true);
        });
      }

      topLevel.forEach(function (c) {
        renderSingleComment(c, false);
      });
    }
    panelBody.appendChild(list);

    if (CAN_EDIT) {
      var form = el('form', 'review-meta-box');
      if (app.replyToId !== null) {
        var repInfo = el('div', 'review-row');
        repInfo.appendChild(el('span', 'review-pill', '#' + String(app.replyToId) + ' 댓글에 답글 작성 중'));
        var clearRep = el('button', 'btn btn--quiet btn--small', '취소');
        clearRep.type = 'button';
        clearRep.addEventListener('click', function () {
          app.replyToId = null;
          renderInspector();
        });
        repInfo.appendChild(clearRep);
        form.appendChild(repInfo);
      }

      var ta = el('textarea', 'review-textarea');
      ta.placeholder = '페이지 피드백을 입력하세요 (Ctrl+Enter 등록)';
      ta.rows = 3;
      ta.maxLength = 4000;
      form.appendChild(ta);

      var submitRow = el('div', 'review-row');
      var sendBtn = el('button', 'btn btn--primary btn--small', '피드백 등록');
      sendBtn.type = 'submit';
      submitRow.appendChild(sendBtn);
      form.appendChild(submitRow);

      function submitComment() {
        var txt = ta.value.trim();
        if (!txt) {
          return;
        }
        sendBtn.disabled = true;
        apiFetch(prefix + '/comments', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({
            parent_id: app.replyToId,
            body: txt,
            tags: []
          })
        })
          .then(function () {
            app.replyToId = null;
            return apiFetch(prefix + '/comments').then(function (data) {
              app.comments = Array.isArray(data.comments) ? data.comments : [];
              page.comment_count = app.comments.length;
              page.open_comment_count = app.comments.filter(function (x) {
                return !x.resolved_at;
              }).length;
              if (page.review_status === 'unreviewed') {
                page.review_status = 'feedback';
              }
              renderThumbList();
              renderInspector();
            });
          })
          .catch(function (err) {
            setStatus('코멘트 저장 실패: ' + err.message);
          })
          .finally(function () {
            sendBtn.disabled = false;
          });
      }

      form.addEventListener('submit', function (e) {
        e.preventDefault();
        submitComment();
      });
      ta.addEventListener('keydown', function (e) {
        if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') {
          e.preventDefault();
          submitComment();
        }
      });
      panelBody.appendChild(form);
    }
  }

  function renderBlocksPanel(panelBody, page) {
    if (app.activeVersion.file_kind !== 'html') {
      panelBody.appendChild(
        el(
          'p',
          'muted',
          'HTML 문서에서만 브라우저 내 문구 직접 수정을 지원합니다. PDF · PPTX 파일은 「버전」 탭에서 수정한 파일을 v+1 새 버전으로 올려 비교해 주세요.'
        )
      );
      return;
    }

    var verNo = app.activeVersion.version_no;
    var dl = el('a', 'btn btn--quiet btn--small', '현재 HTML 파일 받기');
    dl.href =
      '/review/api/docs/' +
      encodeURIComponent(DOC_ID) +
      '/versions/' +
      String(verNo) +
      '/download';
    panelBody.appendChild(dl);

    if (app.blocks.length === 0) {
      panelBody.appendChild(el('p', 'muted', '이 페이지에서 추출된 단일 문구 블록이 없습니다.'));
      return;
    }

    var actionBar = el('div', 'review-meta-box');
    var countLabel = el('span', 'muted', '');
    function updateBlockBar() {
      countLabel.textContent =
        app.dirtyBlocks.size > 0
          ? '수정된 문구 ' + String(app.dirtyBlocks.size) + '곳'
          : '문구를 고친 뒤 현재 버전 또는 v+1로 저장할 수 있습니다.';
    }
    updateBlockBar();
    actionBar.appendChild(countLabel);

    if (CAN_EDIT) {
      var btnRow = el('div', 'review-row');
      var saveInPlace = el('button', 'btn btn--quiet btn--small', '현재 버전에 반영');
      saveInPlace.type = 'button';
      var saveNewVer = el('button', 'btn btn--primary btn--small', 'v+1 새 버전으로 저장');
      saveNewVer.type = 'button';

      function saveBlocks(mode) {
        if (app.dirtyBlocks.size === 0) {
          setStatus('변경된 문구가 없습니다.');
          return;
        }
        var edits = [];
        app.dirtyBlocks.forEach(function (val, key) {
          edits.push({ block_id: key, new_text: val });
        });
        saveInPlace.disabled = true;
        saveNewVer.disabled = true;
        apiFetch(
          '/review/api/docs/' +
            encodeURIComponent(DOC_ID) +
            '/versions/' +
            String(verNo) +
            '/pages/' +
            String(page.page_no) +
            '/blocks',
          {
            method: 'PATCH',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ save_mode: mode, edits: edits })
          }
        )
          .then(function (data) {
            app.dirtyBlocks.clear();
            app.htmlNonce = Date.now();
            var nextVer =
              data && data.mode === 'new_version' && data.version
                ? data.version.version_no
                : verNo;
            setStatus('HTML 문구 ' + String((data.diffs || []).length) + '곳을 저장했습니다.');
            return loadDocument(nextVer, page.page_no);
          })
          .catch(function (err) {
            setStatus('HTML 저장 실패: ' + err.message);
          })
          .finally(function () {
            saveInPlace.disabled = false;
            saveNewVer.disabled = false;
          });
      }

      saveInPlace.addEventListener('click', function () {
        saveBlocks('in_place');
      });
      saveNewVer.addEventListener('click', function () {
        saveBlocks('new_version');
      });
      btnRow.appendChild(saveInPlace);
      btnRow.appendChild(saveNewVer);
      actionBar.appendChild(btnRow);
    }
    panelBody.appendChild(actionBar);

    app.blocks.forEach(function (blk) {
      var isDirty = app.dirtyBlocks.has(blk.block_id);
      var card = el('div', 'review-block-card' + (isDirty ? ' is-dirty' : ''));
      var hd = el('div', 'review-block-card__head');
      hd.appendChild(el('span', '', '<' + blk.tag + '>'));
      hd.appendChild(el('span', '', blk.block_id));
      card.appendChild(hd);

      var ta = el('textarea', 'review-textarea');
      ta.value = isDirty ? app.dirtyBlocks.get(blk.block_id) : blk.text;
      ta.readOnly = !CAN_EDIT;
      ta.rows = Math.max(2, Math.min(6, Math.ceil((ta.value.length || 1) / 36)));
      ta.addEventListener('input', function () {
        if (ta.value === blk.text) {
          app.dirtyBlocks.delete(blk.block_id);
          card.classList.remove('is-dirty');
        } else {
          app.dirtyBlocks.set(blk.block_id, ta.value);
          card.classList.add('is-dirty');
        }
        updateBlockBar();
      });
      card.appendChild(ta);
      panelBody.appendChild(card);
    });
  }

  function findVersion(verNo) {
    for (var i = 0; i < app.versions.length; i += 1) {
      if (app.versions[i].version_no === verNo) {
        return app.versions[i];
      }
    }
    return app.versions[0] || null;
  }

  function renderVersionsPanel(panelBody) {
    if (CAN_EDIT) {
      var upVerBtn = el('button', 'btn btn--primary btn--small', '+ 새 버전(v+1) 업로드');
      upVerBtn.type = 'button';
      upVerBtn.addEventListener('click', openVersionDialog);
      panelBody.appendChild(upVerBtn);
    }

    if (app.versions.length > 0) {
      var cmpTitle = el('strong', '', '버전 비교');
      panelBody.appendChild(cmpTitle);
      var cmpPick = el('div', 'review-row');
      var selA = document.createElement('select');
      var selB = document.createElement('select');
      app.versions.forEach(function (v) {
        var optA = el('option', '', 'v' + String(v.version_no) + ' (' + v.original_name + ')');
        optA.value = String(v.version_no);
        if (v.version_no === app.compareVerA) {
          optA.selected = true;
        }
        selA.appendChild(optA);

        var optB = el('option', '', 'v' + String(v.version_no) + ' (' + v.original_name + ')');
        optB.value = String(v.version_no);
        if (v.version_no === app.compareVerB) {
          optB.selected = true;
        }
        selB.appendChild(optB);
      });
      selA.addEventListener('change', function () {
        app.compareVerA = Number(selA.value);
        renderInspector();
      });
      selB.addEventListener('change', function () {
        app.compareVerB = Number(selB.value);
        renderInspector();
      });
      cmpPick.appendChild(selA);
      cmpPick.appendChild(selB);
      panelBody.appendChild(cmpPick);

      var vA = findVersion(app.compareVerA);
      var vB = findVersion(app.compareVerB);
      if (vA && vB) {
        var grid = el('div', 'review-compare-grid');
        [vA, vB].forEach(function (vx) {
          var card = el('div', 'review-compare-box');
          card.appendChild(el('strong', '', 'v' + String(vx.version_no)));
          card.appendChild(el('div', '', vx.original_name));
          card.appendChild(
            el('div', 'muted', String(vx.page_count) + 'p · ' + String(Math.round(vx.byte_size / 1024)) + 'KB')
          );
          card.appendChild(el('div', 'muted', vx.change_summary || ''));
          var dlLink = el('a', 'btn btn--quiet btn--small', '받기');
          dlLink.href =
            '/review/api/docs/' +
            encodeURIComponent(DOC_ID) +
            '/versions/' +
            String(vx.version_no) +
            '/download';
          card.appendChild(dlLink);
          grid.appendChild(card);
        });
        panelBody.appendChild(grid);
      }
    }

    panelBody.appendChild(el('strong', '', '최근 수정 이력'));
    var logsWrap = el('div', 'review-log-list');
    if (app.editLogs.length === 0) {
      logsWrap.appendChild(el('p', 'muted', '아직 기록된 HTML 문구 수정 이력이 없습니다.'));
    } else {
      app.editLogs.slice(0, 20).forEach(function (lg) {
        var row = el('div', 'review-log-item');
        row.appendChild(
          el(
            'div',
            '',
            'v' +
              String(lg.from_version) +
              ' → v' +
              String(lg.to_version) +
              ' · p.' +
              String(lg.page_no) +
              ' · ' +
              lg.actor_name
          )
        );
        row.appendChild(el('div', 'muted', lg.summary || ''));
        var diffs = Array.isArray(lg.diff_json) ? lg.diff_json : [];
        diffs.slice(0, 3).forEach(function (d) {
          row.appendChild(
            el('div', 'muted', '[' + String(d.block_id || '') + '] ' + String(d.old_text || '') + ' → ' + String(d.new_text || ''))
          );
        });
        logsWrap.appendChild(row);
      });
    }
    panelBody.appendChild(logsWrap);
  }

  function ensureBoardDialogs() {
    if (!document.getElementById('review-version-dialog')) {
      var vDlg = el('dialog', 'modal modal--form');
      vDlg.id = 'review-version-dialog';
      var vHead = el('div', 'modal__head');
      vHead.appendChild(el('h2', 'modal__title', '새 버전(v+1) 업로드'));
      var vClose = el('button', 'btn btn--icon btn--plain', '×');
      vClose.type = 'button';
      vClose.addEventListener('click', function () {
        vDlg.close();
      });
      vHead.appendChild(vClose);

      var vForm = el('form', 'modal__body');
      var vMsg = el('p', 'msg');
      vForm.appendChild(vMsg);

      var l1 = el('label', 'field', '');
      l1.appendChild(el('span', 'field__label', '새 파일 (HTML · PDF · PPTX · 이미지)'));
      var vFile = document.createElement('input');
      vFile.type = 'file';
      vFile.accept = '.html,.htm,.pdf,.pptx,.ppt,.png,.jpg,.jpeg,.gif,.webp';
      vFile.required = true;
      l1.appendChild(vFile);
      vForm.appendChild(l1);

      var l2 = el('label', 'field', '');
      l2.appendChild(el('span', 'field__label', '변경 요약'));
      var vSum = document.createElement('input');
      vSum.type = 'text';
      vSum.maxLength = 300;
      vSum.placeholder = '예: 구매실 피드백 반영해 3~5페이지 예시 수정';
      l2.appendChild(vSum);
      vForm.appendChild(l2);

      var vFoot = el('div', 'form-actions');
      var vCancel = el('button', 'btn btn--quiet', '취소');
      vCancel.type = 'button';
      vCancel.addEventListener('click', function () {
        vDlg.close();
      });
      var vSubmit = el('button', 'btn btn--primary', '업로드');
      vSubmit.type = 'submit';
      vFoot.appendChild(vCancel);
      vFoot.appendChild(vSubmit);
      vForm.appendChild(vFoot);

      vForm.addEventListener('submit', function (e) {
        e.preventDefault();
        var file = vFile.files && vFile.files[0];
        if (!file) {
          return;
        }
        vMsg.textContent = '';
        vSubmit.disabled = true;
        var form = new FormData();
        form.append('file', file, file.name);
        form.append('change_summary', vSum.value.trim());

        apiFetch('/review/api/docs/' + encodeURIComponent(DOC_ID) + '/versions', {
          method: 'POST',
          body: form
        })
          .then(function (data) {
            vDlg.close();
            vFile.value = '';
            vSum.value = '';
            var nextVer = data && data.version ? data.version.version_no : null;
            return loadDocument(nextVer, 1);
          })
          .catch(function (err) {
            vMsg.textContent = err.message;
          })
          .finally(function () {
            vSubmit.disabled = false;
          });
      });

      vDlg.appendChild(vHead);
      vDlg.appendChild(vForm);
      document.body.appendChild(vDlg);
    }

    if (!document.getElementById('review-report-dialog')) {
      var rDlg = el('dialog', 'modal modal--form');
      rDlg.id = 'review-report-dialog';
      var rHead = el('div', 'modal__head');
      rHead.appendChild(el('h2', 'modal__title', '피드백 리포트 내보내기'));
      var rClose = el('button', 'btn btn--icon btn--plain', '×');
      rClose.type = 'button';
      rClose.addEventListener('click', function () {
        rDlg.close();
      });
      rHead.appendChild(rClose);

      var rBody = el('div', 'modal__body');
      var rPre = el('pre', 'review-report-pre', '불러오는 중…');
      rPre.id = 'review-report-preview';
      rBody.appendChild(rPre);

      var rFoot = el('div', 'form-actions');
      var copyBtn = el('button', 'btn btn--quiet', 'Markdown 복사');
      copyBtn.type = 'button';
      copyBtn.addEventListener('click', function () {
        if (navigator.clipboard && navigator.clipboard.writeText) {
          navigator.clipboard.writeText(rPre.textContent || '');
          copyBtn.textContent = '복사됨';
          setTimeout(function () {
            copyBtn.textContent = 'Markdown 복사';
          }, 1500);
        }
      });
      var mdDl = el('a', 'btn btn--quiet', '.md 받기');
      mdDl.id = 'review-report-md-dl';
      var htmlDl = el('a', 'btn btn--primary', '.html 리포트 받기');
      htmlDl.id = 'review-report-html-dl';
      rFoot.appendChild(copyBtn);
      rFoot.appendChild(mdDl);
      rFoot.appendChild(htmlDl);
      rBody.appendChild(rFoot);

      rDlg.appendChild(rHead);
      rDlg.appendChild(rBody);
      document.body.appendChild(rDlg);
    }
  }

  function openVersionDialog() {
    ensureBoardDialogs();
    var dlg = document.getElementById('review-version-dialog');
    if (dlg && typeof dlg.showModal === 'function') {
      dlg.showModal();
    }
  }

  function openReportDialog() {
    ensureBoardDialogs();
    var dlg = document.getElementById('review-report-dialog');
    var verNo = app.activeVersion ? app.activeVersion.version_no : 1;
    var base =
      '/review/api/docs/' + encodeURIComponent(DOC_ID) + '/versions/' + String(verNo) + '/report';
    document.getElementById('review-report-md-dl').href = base + '?format=md&download=1';
    document.getElementById('review-report-html-dl').href = base + '?format=html&download=1';
    var pre = document.getElementById('review-report-preview');
    pre.textContent = '리포트를 생성하는 중입니다…';
    if (dlg && typeof dlg.showModal === 'function') {
      dlg.showModal();
    }
    apiFetch(base + '?format=json')
      .then(function (data) {
        pre.textContent = data.markdown || '';
      })
      .catch(function (err) {
        pre.textContent = err.message;
      });
  }

  function buildBoardChrome() {
    ROOT.replaceChildren();
    app.moreOpen = false;
    ROOT.classList.toggle('is-fullscreen', app.isFullscreen);
    ROOT.classList.toggle('is-inspector-open', !app.inspectorHidden);

    var bar = el('header', 'review-bar');

    // Left: compact back icon + inline pager cluster (‹ [1/4 ▾] ›)
    var left = el('div', 'review-bar__left');
    var back = el('a', 'review-icon-btn');
    back.href = '/review/';
    back.setAttribute('aria-label', '문서 목록으로');
    back.setAttribute('title', '문서 목록');
    back.appendChild(makeIconSvg('back'));
    left.appendChild(back);

    var pager = el('div', 'review-pager');
    var prevBtn = el('button', 'review-icon-btn');
    prevBtn.type = 'button';
    prevBtn.id = 'review-prev-page';
    prevBtn.setAttribute('aria-label', '이전 페이지');
    prevBtn.setAttribute('title', '이전 페이지');
    prevBtn.appendChild(makeIconSvg('prev'));
    prevBtn.addEventListener('click', function () {
      if (app.currentPageNo > 1) {
        loadPageState(app.currentPageNo - 1);
      }
    });

    var indicator = el('button', 'review-pager__btn' + (!app.thumbsHidden ? ' is-active' : ''), '1/1 ▾');
    indicator.type = 'button';
    indicator.id = 'review-page-indicator';
    indicator.setAttribute('aria-expanded', app.thumbsHidden ? 'false' : 'true');
    indicator.setAttribute('title', '페이지 목록 펼치기/접기');
    indicator.addEventListener('click', function () {
      setThumbsHidden(!app.thumbsHidden);
    });
    app.thumbsBtnEl = indicator;

    var nextBtn = el('button', 'review-icon-btn');
    nextBtn.type = 'button';
    nextBtn.id = 'review-next-page';
    nextBtn.setAttribute('aria-label', '다음 페이지');
    nextBtn.setAttribute('title', '다음 페이지');
    nextBtn.appendChild(makeIconSvg('next'));
    nextBtn.addEventListener('click', function () {
      if (app.currentPageNo < app.pages.length) {
        loadPageState(app.currentPageNo + 1);
      }
    });

    pager.appendChild(prevBtn);
    pager.appendChild(indicator);
    pager.appendChild(nextBtn);
    left.appendChild(pager);
    bar.appendChild(left);

    // Middle: document title (visible cleanly on wider screens; mobile appbar already shows title)
    var title = el('h1', 'review-bar__title', app.doc.title || '');
    bar.appendChild(title);

    // Right: status dot + compact action icons (Mode, Fullscreen, Inspector Panel, More ⋯)
    var right = el('div', 'review-bar__right');
    var connDot = el('span', 'review-conn-dot is-warn');
    connDot.setAttribute('aria-label', '연결 상태');
    app.connDotEl = connDot;

    var modeBtn = el('button', 'review-icon-btn');
    modeBtn.type = 'button';
    modeBtn.id = 'review-mode-toggle';
    modeBtn.hidden = true;
    modeBtn.setAttribute('aria-label', 'HTML 시연 모드');
    modeBtn.setAttribute('title', 'HTML 시연 모드');
    modeBtn.appendChild(makeIconSvg('cursor'));
    modeBtn.addEventListener('click', function () {
      app.interactMode = !app.interactMode;
      updateToolbarControls();
    });
    app.modeBtnEl = modeBtn;

    var fullBtn = el('button', 'review-icon-btn');
    fullBtn.type = 'button';
    fullBtn.setAttribute('aria-label', app.isFullscreen ? '전체화면 닫기' : '크게 보기');
    fullBtn.setAttribute('title', app.isFullscreen ? '전체화면 닫기' : '크게 보기');
    fullBtn.setAttribute('aria-pressed', app.isFullscreen ? 'true' : 'false');
    fullBtn.appendChild(makeIconSvg(app.isFullscreen ? 'compress' : 'expand'));
    fullBtn.addEventListener('click', function () {
      toggleFullscreen();
    });

    var toggleInspector = el('button', 'review-icon-btn' + (!app.inspectorHidden ? ' is-active' : ''));
    toggleInspector.type = 'button';
    toggleInspector.setAttribute('aria-label', '피드백 · 댓글 패널');
    toggleInspector.setAttribute('title', '피드백 · 댓글 패널 열기/닫기');
    toggleInspector.setAttribute('aria-pressed', app.inspectorHidden ? 'false' : 'true');
    toggleInspector.appendChild(makeIconSvg('panel'));
    toggleInspector.addEventListener('click', function () {
      setInspectorHidden(!app.inspectorHidden);
    });
    app.panelBtnEl = toggleInspector;

    var moreBtn = el('button', 'review-icon-btn');
    moreBtn.type = 'button';
    moreBtn.setAttribute('aria-label', '더보기 메뉴');
    moreBtn.setAttribute('title', '버전 · 내보내기 · 화면 맞춤');
    moreBtn.setAttribute('aria-haspopup', 'menu');
    moreBtn.setAttribute('aria-expanded', 'false');
    moreBtn.appendChild(makeIconSvg('more'));
    moreBtn.addEventListener('click', function (ev) {
      ev.stopPropagation();
      setMoreMenuOpen(!app.moreOpen);
    });
    app.moreBtnEl = moreBtn;

    right.appendChild(connDot);
    right.appendChild(modeBtn);
    right.appendChild(fullBtn);
    right.appendChild(toggleInspector);
    right.appendChild(moreBtn);
    bar.appendChild(right);

    // Popover overflow menu for secondary controls (title, sync status, version, fit, report, download)
    var moreMenu = el('div', 'review-more-menu');
    moreMenu.hidden = true;
    moreMenu.addEventListener('click', function (ev) {
      ev.stopPropagation();
    });
    moreMenu.appendChild(el('div', 'review-more-menu__title', app.doc.title || '문서 리뷰'));

    var statusRow = el('div', 'review-more-menu__status');
    app.connEl = el('span', 'review-pill', '연결 중');
    app.statusEl = el('span', 'muted', '준비 중');
    statusRow.appendChild(app.connEl);
    statusRow.appendChild(app.statusEl);
    moreMenu.appendChild(statusRow);

    var verRow = el('div', 'review-more-menu__row');
    verRow.appendChild(el('span', 'muted', '문서 버전'));
    var verSel = document.createElement('select');
    verSel.className = 'review-select';
    verSel.setAttribute('aria-label', '버전 선택');
    app.versions.forEach(function (v) {
      var o = el('option', '', 'v' + String(v.version_no) + ' · ' + v.file_kind.toUpperCase());
      o.value = String(v.version_no);
      if (v.version_no === app.activeVersion.version_no) {
        o.selected = true;
      }
      verSel.appendChild(o);
    });
    verSel.addEventListener('change', function () {
      setMoreMenuOpen(false);
      app.htmlNonce = Date.now();
      loadDocument(Number(verSel.value), 1);
    });
    verRow.appendChild(verSel);
    moreMenu.appendChild(verRow);

    var fitRow = el('div', 'review-more-menu__actions');
    var fitWBtn = el('button', 'btn btn--quiet btn--small', '가로 맞춤');
    fitWBtn.type = 'button';
    fitWBtn.addEventListener('click', function () {
      setMoreMenuOpen(false);
      fitStageToPage(currentPage(), 'width');
    });
    var fitCBtn = el('button', 'btn btn--quiet btn--small', '전체 페이지');
    fitCBtn.type = 'button';
    fitCBtn.addEventListener('click', function () {
      setMoreMenuOpen(false);
      fitStageToPage(currentPage(), 'contain');
    });
    fitRow.appendChild(fitWBtn);
    fitRow.appendChild(fitCBtn);
    moreMenu.appendChild(fitRow);

    var actRow = el('div', 'review-more-menu__actions');
    var reportBtn = el('button', 'btn btn--primary btn--small', '리포트 내보내기');
    reportBtn.type = 'button';
    reportBtn.addEventListener('click', function () {
      setMoreMenuOpen(false);
      openReportDialog();
    });
    var dlBtn = el('a', 'btn btn--quiet btn--small', '파일 받기');
    dlBtn.href =
      '/review/api/docs/' +
      encodeURIComponent(DOC_ID) +
      '/versions/' +
      String(app.activeVersion.version_no) +
      '/download';
    actRow.appendChild(dlBtn);
    actRow.appendChild(reportBtn);
    moreMenu.appendChild(actRow);

    app.moreMenuEl = moreMenu;
    bar.appendChild(moreMenu);
    ROOT.appendChild(bar);
    updateConnDot();

    if (app.activeVersion.render_status === 'partial' && app.activeVersion.render_note) {
      ROOT.appendChild(el('div', 'review-banner', app.activeVersion.render_note));
    }

    var workspace = el('div', 'review-workspace');
    workspace.id = 'review-workspace';
    workspace.classList.toggle('is-thumbs-hidden', app.thumbsHidden);
    workspace.classList.toggle('is-inspector-hidden', app.inspectorHidden);

    var thumbs = el('aside', 'review-thumbs');
    thumbs.id = 'review-thumbs';
    thumbs.setAttribute('aria-label', '페이지 목록');
    workspace.appendChild(thumbs);

    var stageWrap = el('div', 'review-stage-wrap');
    app.stageWrap = stageWrap;

    var underlayBox = el('div', 'review-underlay-box');
    var underlayWrap = el('div', 'review-underlay-frame-wrap');
    app.underlayWrap = underlayWrap;
    underlayBox.appendChild(underlayWrap);
    stageWrap.appendChild(underlayBox);

    var canvasLayer = el('div', 'review-canvas-layer');
    canvasLayer.id = 'review-canvas-layer';
    stageWrap.appendChild(canvasLayer);

    var modeHint = el('div', 'review-mode-hint', '');
    modeHint.id = 'review-mode-hint';
    stageWrap.appendChild(modeHint);

    // Compact 4-item floating zoom/fullscreen pill
    var fab = el('div', 'review-stage-fab');
    var fabOut = el('button', 'review-stage-fab__btn');
    fabOut.type = 'button';
    fabOut.setAttribute('aria-label', '축소');
    fabOut.appendChild(makeIconSvg('minus'));
    fabOut.addEventListener('click', function () {
      stepZoom(0.85);
    });
    var fabPct = el('button', 'review-stage-fab__pct', '100%');
    fabPct.type = 'button';
    fabPct.setAttribute('title', '눌러서 가로 맞춤 / 전체 페이지 전환');
    fabPct.addEventListener('click', function () {
      var nextMode = app.fitMode === 'contain' ? 'width' : 'contain';
      fitStageToPage(currentPage(), nextMode);
    });
    app.zoomLabelEl = fabPct;
    var fabIn = el('button', 'review-stage-fab__btn');
    fabIn.type = 'button';
    fabIn.setAttribute('aria-label', '확대');
    fabIn.appendChild(makeIconSvg('plus'));
    fabIn.addEventListener('click', function () {
      stepZoom(1.18);
    });
    var fabFull = el('button', 'review-stage-fab__btn review-stage-fab__btn--primary');
    fabFull.type = 'button';
    fabFull.setAttribute('aria-label', app.isFullscreen ? '전체화면 닫기' : '크게 보기');
    fabFull.setAttribute('title', app.isFullscreen ? '전체화면 닫기' : '크게 보기');
    fabFull.setAttribute('aria-pressed', app.isFullscreen ? 'true' : 'false');
    fabFull.appendChild(makeIconSvg(app.isFullscreen ? 'compress' : 'expand'));
    fabFull.addEventListener('click', function () {
      toggleFullscreen();
    });
    app.fullscreenBtns = [fullBtn, fabFull];
    fab.appendChild(fabOut);
    fab.appendChild(fabPct);
    fab.appendChild(fabIn);
    fab.appendChild(fabFull);
    stageWrap.appendChild(fab);

    workspace.appendChild(stageWrap);
    bindStageResizeObserver();

    var inspector = el('aside', 'review-inspector');
    inspector.id = 'review-inspector';
    inspector.setAttribute('aria-label', '피드백 및 수정 도구');
    workspace.appendChild(inspector);

    ROOT.appendChild(workspace);
  }

  function loadDocument(versionNo, initialPageNo) {
    var qs = typeof versionNo === 'number' && versionNo > 0 ? '?version_no=' + String(versionNo) : '';
    return apiFetch('/review/api/docs/' + encodeURIComponent(DOC_ID) + qs)
      .then(function (data) {
        app.doc = data.doc;
        app.versions = Array.isArray(data.versions) ? data.versions : [];
        app.activeVersion = data.active_version;
        app.pages = Array.isArray(data.pages) ? data.pages : [];
        app.editLogs = Array.isArray(data.edit_logs) ? data.edit_logs : [];
        if (app.versions.length > 0) {
          app.compareVerA = app.activeVersion.version_no;
          app.compareVerB =
            app.versions.length > 1 ? app.versions[1].version_no : app.activeVersion.version_no;
        }
        buildBoardChrome();
        return ensureExcalidrawMounted().then(function () {
          var targetPage = initialPageNo || 1;
          return loadPageState(targetPage);
        });
      })
      .catch(function (err) {
        ROOT.replaceChildren();
        ROOT.appendChild(el('p', 'msg', err.message));
      });
  }

  document.addEventListener('click', function (e) {
    if (app.moreOpen) {
      setMoreMenuOpen(false);
    }
    var t = e.target instanceof Element ? e.target.closest('[data-review-upload-open]') : null;
    if (t) {
      e.preventDefault();
      location.href = '/review/?upload=1';
    }
  });

  window.addEventListener('pointerup', function () {
    if (app.drawDown) {
      app.drawDown = false;
      scheduleCommit();
    }
  }, true);

  window.addEventListener('pagehide', function () {
    app.closed = true;
    pauseRelay();
  });

  document.addEventListener('visibilitychange', function () {
    if (document.hidden) {
      pauseRelay();
      setConnection('일시 정지');
    } else if (!app.closed && app.activeVersion) {
      connectRelayForCurrentPage();
    }
  });

  window.addEventListener('beforeunload', function (e) {
    if (app.dirtyElements.size > 0 || app.dirtyBlocks.size > 0 || app.saving) {
      e.preventDefault();
      e.returnValue = '';
    }
  });

  document.addEventListener('keydown', function (e) {
    if (e.key === 'Escape') {
      if (app.moreOpen) {
        setMoreMenuOpen(false);
        return;
      }
      if (app.isFullscreen && !document.querySelector('dialog[open]')) {
        toggleFullscreen(false);
      }
    }
  });

  window.addEventListener('resize', function () {
    if (app.engine && !app.userZoomed) {
      fitStageToPage(currentPage());
    }
  });

  loadDocument(null, 1);
})();

(function () {
  "use strict";

  const root = document.getElementById("mhub-app");
  if (!root) return;

  const csrfToken = root.getAttribute("data-csrf") || "";

  const state = {
    platforms: [],
    rooms: [],
    departments: [],
    packets: [],
    irisLiveOk: false,
    platformFilter: "all",
    roomScope: "all",
    roomSearch: "",
    activeRoomId: "",
    secondaryRoomId: "",
    messagesByRoom: {},
    inChatSearch: "",
    drawerOpen: window.innerWidth > 1180,
    drawerTab: "vault",
    vaultFilter: "all",
    mobileView: "rooms",
    pendingFiles: [],
    loading: true,
    syncing: false,
    sending: false,
    statusText: "",
    statusError: false,
    pollTimer: null,
  };

  function el(tag, className, text) {
    const n = document.createElement(tag);
    if (className) n.className = className;
    if (text !== undefined && text !== null) n.textContent = String(text);
    return n;
  }

  function clearNode(node) {
    while (node.firstChild) node.removeChild(node.firstChild);
  }

  function setStatus(msg, isErr) {
    state.statusText = msg || "";
    state.statusError = Boolean(isErr);
    const bar = document.getElementById("mhub-status-bar");
    if (bar) {
      bar.textContent = state.statusText;
      bar.setAttribute("data-error", state.statusError ? "1" : "0");
    }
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
    const data = await res.json().catch(function () { return {}; });
    if (!res.ok) {
      throw new Error(data.error || "요청 실패 (HTTP " + res.status + ")");
    }
    return data;
  }

  function formatShortTime(tsSec, isoFallback) {
    const d = tsSec > 0 ? new Date(tsSec * 1000) : (isoFallback ? new Date(isoFallback) : null);
    if (!d || Number.isNaN(d.getTime())) return "";
    const now = new Date();
    const sameDay = d.getFullYear() === now.getFullYear() && d.getMonth() === now.getMonth() && d.getDate() === now.getDate();
    if (sameDay) {
      return d.toLocaleTimeString("ko-KR", { hour: "2-digit", minute: "2-digit" });
    }
    return (d.getMonth() + 1) + "월 " + d.getDate() + "일";
  }

  function formatDateGroup(tsSec, isoFallback) {
    const d = tsSec > 0 ? new Date(tsSec * 1000) : (isoFallback ? new Date(isoFallback) : null);
    if (!d || Number.isNaN(d.getTime())) return "";
    return d.getFullYear() + "년 " + (d.getMonth() + 1) + "월 " + d.getDate() + "일";
  }

  function getRoom(roomId) {
    return state.rooms.find(function (r) { return r.room_id === roomId; }) || null;
  }

  function lastMsgId(roomId) {
    const list = state.messagesByRoom[roomId] || [];
    return list.length > 0 ? Number(list[list.length - 1].id || 0) : 0;
  }

  function mergeMessages(roomId, incoming) {
    if (!roomId || !Array.isArray(incoming) || incoming.length === 0) return false;
    const prev = state.messagesByRoom[roomId] || [];
    const map = new Map();
    prev.forEach(function (m) { map.set(m.id, m); });
    let changed = false;
    incoming.forEach(function (m) {
      const old = map.get(m.id);
      if (!old || old.is_pinned !== m.is_pinned || old.body !== m.body) {
        changed = true;
      }
      map.set(m.id, m);
    });
    const merged = Array.from(map.values()).sort(function (a, b) {
      return (a.msg_ts - b.msg_ts) || (a.id - b.id);
    });
    state.messagesByRoom[roomId] = merged;
    return changed;
  }

  function unreadForPlatform(plat) {
    return state.rooms.reduce(function (sum, r) {
      if (plat !== "all" && r.platform !== plat) return sum;
      return sum + Number(r.unread_count || 0);
    }, 0);
  }

  function filteredRooms() {
    const q = state.roomSearch.trim().toLowerCase();
    return state.rooms.filter(function (r) {
      if (state.platformFilter !== "all" && r.platform !== state.platformFilter) return false;
      if (state.roomScope === "favorite" && !r.is_favorite) return false;
      if (state.roomScope === "unread" && Number(r.unread_count || 0) <= 0) return false;
      if (q) {
        const hay = ((r.room_name || "") + " " + (r.last_preview || "") + " " + (r.room_note || "")).toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
  }

  async function loadBootstrap() {
    state.loading = true;
    render();
    try {
      const data = await apiJson("/hub/api/bootstrap");
      state.platforms = data.platforms || [];
      state.rooms = data.rooms || [];
      state.departments = data.departments || [];
      state.packets = data.packets || [];
      state.irisLiveOk = Boolean(data.iris_live_ok);
      state.activeRoomId = data.active_room_id || (state.rooms[0] ? state.rooms[0].room_id : "");
      if (state.activeRoomId) {
        state.messagesByRoom[state.activeRoomId] = data.messages || [];
      }
      state.loading = false;
      render();
      startPolling();
    } catch (err) {
      state.loading = false;
      setStatus("초기화 실패: " + err.message, true);
      render();
    }
  }

  async function selectRoom(roomId, isSecondary, forceRefresh) {
    if (!roomId) return;
    if (isSecondary) {
      state.secondaryRoomId = state.secondaryRoomId === roomId ? "" : roomId;
    } else {
      state.activeRoomId = roomId;
      state.mobileView = "chat";
    }
    render();
    if (!isSecondary || state.secondaryRoomId) {
      const targetId = isSecondary ? state.secondaryRoomId : state.activeRoomId;
      try {
        const url = "/hub/api/messages?room_id=" + encodeURIComponent(targetId) + (forceRefresh ? "&refresh=1" : "");
        const data = await apiJson(url);
        state.messagesByRoom[targetId] = data.messages || [];
        if (data.room) {
          state.rooms = state.rooms.map(function (r) {
            return r.room_id === targetId ? data.room : r;
          });
        }
        render();
      } catch (err) {
        setStatus("메시지 조회 실패: " + err.message, true);
      }
    }
  }

  async function syncAllRooms() {
    if (state.syncing) return;
    state.syncing = true;
    setStatus("카카오톡(Iris) · 텔레그램 채팅방을 동기화하는 중…", false);
    render();
    try {
      const res = await apiJson("/hub/api/rooms/sync", { method: "POST" });
      state.rooms = res.rooms || state.rooms;
      state.platforms = res.platforms || state.platforms;
      state.syncing = false;
      setStatus("동기화 완료: 카카오톡 " + (res.synced || 0) + "개 방 · 텔레그램 " + (res.tg_synced || 0) + "건", false);
      render();
    } catch (err) {
      state.syncing = false;
      setStatus("동기화 실패: " + err.message, true);
      render();
    }
  }

  async function pollTick() {
    if (document.hidden || state.loading) return;
    try {
      const params = new URLSearchParams();
      if (state.activeRoomId) {
        params.set("room_id", state.activeRoomId);
        params.set("after_id", String(lastMsgId(state.activeRoomId)));
      }
      if (state.secondaryRoomId) {
        params.set("secondary_room_id", state.secondaryRoomId);
        params.set("secondary_after_id", String(lastMsgId(state.secondaryRoomId)));
      }
      const data = await apiJson("/hub/api/poll?" + params.toString());
      state.platforms = data.platforms || state.platforms;
      state.rooms = data.rooms || state.rooms;
      state.packets = data.packets || state.packets;
      const c1 = mergeMessages(state.activeRoomId, data.messages || []);
      const c2 = mergeMessages(state.secondaryRoomId, data.secondary_messages || []);
      if (c1 || c2) {
        render();
      }
    } catch (_) {
      // Quiet background poll failure
    }
  }

  function startPolling() {
    if (state.pollTimer) clearInterval(state.pollTimer);
    state.pollTimer = setInterval(pollTick, 4500);
  }

  document.addEventListener("visibilitychange", function () {
    if (!document.hidden) pollTick();
  });

  async function toggleFavorite(room) {
    try {
      const res = await apiJson("/hub/api/rooms/favorite", {
        method: "POST",
        body: JSON.stringify({ room_id: room.room_id, is_favorite: !room.is_favorite }),
      });
      if (res.room) {
        state.rooms = state.rooms.map(function (r) {
          return r.room_id === room.room_id ? res.room : r;
        });
        render();
      }
    } catch (err) {
      setStatus(err.message, true);
    }
  }

  async function togglePin(msg) {
    try {
      const res = await apiJson("/hub/api/messages/pin", {
        method: "POST",
        body: JSON.stringify({ msg_id: msg.id, is_pinned: !msg.is_pinned }),
      });
      if (res.message) {
        mergeMessages(msg.room_id, [res.message]);
        render();
      }
    } catch (err) {
      setStatus(err.message, true);
    }
  }

  async function saveRoomNote(roomId, noteText) {
    try {
      const res = await apiJson("/hub/api/rooms/note", {
        method: "POST",
        body: JSON.stringify({ room_id: roomId, note: noteText }),
      });
      if (res.room) {
        state.rooms = state.rooms.map(function (r) {
          return r.room_id === roomId ? res.room : r;
        });
        setStatus("대화방 메모를 저장했습니다.", false);
        render();
      }
    } catch (err) {
      setStatus(err.message, true);
    }
  }

  async function sendMessage(roomId, textareaEl) {
    if (!roomId || state.sending) return;
    const text = (textareaEl ? textareaEl.value : "").trim();
    if (!text && state.pendingFiles.length === 0) return;

    const room = getRoom(roomId);
    if (room && room.source === "live") {
      const ok = window.confirm("실제 '" + room.room_name + "' 대화방으로 메시지를 전송합니다. 계속할까요?");
      if (!ok) return;
    }

    state.sending = true;
    try {
      const res = await apiJson("/hub/api/send", {
        method: "POST",
        body: JSON.stringify({
          room_id: roomId,
          text: text,
          attachments: state.pendingFiles,
        }),
      });
      if (textareaEl) textareaEl.value = "";
      state.pendingFiles = [];
      if (res.message) {
        mergeMessages(roomId, [res.message]);
      }
      state.sending = false;
      setStatus("메시지를 전송했습니다.", false);
      render();
    } catch (err) {
      state.sending = false;
      setStatus("전송 차단/실패: " + err.message, true);
      render();
    }
  }

  function readFileAsBase64(file) {
    return new Promise(function (resolve, reject) {
      const reader = new FileReader();
      reader.onload = function () {
        const res = String(reader.result || "");
        const idx = res.indexOf(",");
        resolve(idx >= 0 ? res.slice(idx + 1) : res);
      };
      reader.onerror = function () { reject(new Error("파일 읽기 실패")); };
      reader.readAsDataURL(file);
    });
  }

  async function triggerMockIncoming(platform, mediaKind) {
    try {
      const res = await apiJson("/hub/api/mock/incoming", {
        method: "POST",
        body: JSON.stringify({
          platform: platform,
          room_id: platform === "telegram" ? "sim_tg_ops" : "sim_kakao_hq",
          media_kind: mediaKind,
        }),
      });
      setStatus("시뮬레이터 수신 완료 (" + platform + " · " + mediaKind + ")", false);
      if (res.message) {
        mergeMessages(res.message.room_id, [res.message]);
        state.activeRoomId = res.message.room_id;
      }
      await pollTick();
      render();
    } catch (err) {
      setStatus(err.message, true);
    }
  }

  function openLightbox(srcUrl, caption) {
    let dlg = document.getElementById("mhub-lightbox-dlg");
    if (!dlg) {
      dlg = el("dialog", "mhub-dialog");
      dlg.id = "mhub-lightbox-dlg";
      document.body.appendChild(dlg);
    }
    clearNode(dlg);
    const hd = el("div", "mhub-dialog__head");
    hd.appendChild(el("h3", "mhub-dialog__title", caption || "이미지 미리보기"));
    const closeBtn = el("button", "mhub-btn mhub-btn--quiet", "닫기");
    closeBtn.type = "button";
    closeBtn.addEventListener("click", function () { dlg.close(); });
    hd.appendChild(closeBtn);
    dlg.appendChild(hd);
    const img = el("img", "mhub-lightbox-img");
    img.src = srcUrl;
    img.alt = caption || "첨부 이미지";
    dlg.appendChild(img);
    dlg.showModal();
  }

  function openConfigDialog() {
    let dlg = document.getElementById("mhub-config-dlg");
    if (!dlg) {
      dlg = el("dialog", "mhub-dialog");
      dlg.id = "mhub-config-dlg";
      document.body.appendChild(dlg);
    }
    clearNode(dlg);

    const kakaoP = state.platforms.find(function (p) { return p.platform === "kakao"; }) || {};
    const tgP = state.platforms.find(function (p) { return p.platform === "telegram"; }) || {};

    const hd = el("div", "mhub-dialog__head");
    hd.appendChild(el("h2", "mhub-dialog__title", "메신저 연결 설정 (KakaoTalk Iris · Telegram)"));
    const closeBtn = el("button", "mhub-btn mhub-btn--quiet", "닫기");
    closeBtn.type = "button";
    closeBtn.addEventListener("click", function () { dlg.close(); });
    hd.appendChild(closeBtn);
    dlg.appendChild(hd);

    const form = el("div", "mhub-form-grid");

    // KakaoTalk Iris section
    const kCard = el("div", "mhub-card");
    kCard.appendChild(el("h3", "mhub-card__title", "카카오톡 Redroid + Iris"));
    kCard.appendChild(el("p", "mhub-card__sub", kakaoP.last_status || "상태 미확인"));

    const fMode = el("label", "mhub-field", "동작 모드");
    const sMode = el("select", "mhub-input");
    [["live", "Live (WSL2 Redroid Iris 실제 연동)"], ["mock", "Mock (안전 시뮬레이터 테스트)"]].forEach(function (pair) {
      const o = el("option", "", pair[1]);
      o.value = pair[0];
      if ((kakaoP.mode || "live") === pair[0]) o.selected = true;
      sMode.appendChild(o);
    });
    fMode.appendChild(sMode);
    kCard.appendChild(fMode);

    const fIris = el("label", "mhub-field", "Iris 서버 주소 (로컬·도커 전용)");
    const iIris = el("input", "mhub-input");
    iIris.type = "url";
    iIris.value = kakaoP.endpoint_url || "http://127.0.0.1:3000";
    fIris.appendChild(iIris);
    kCard.appendChild(fIris);

    const fWh = el("label", "mhub-field", "MOA 수신 웹훅 주소");
    const iWh = el("input", "mhub-input");
    iWh.type = "url";
    iWh.value = kakaoP.webhook_url || "http://127.0.0.1:8080/api/webhooks/iris";
    fWh.appendChild(iWh);
    kCard.appendChild(fWh);

    const kSave = el("button", "mhub-btn", "카카오톡 Iris 연결 테스트 · 저장");
    kSave.type = "button";
    kSave.addEventListener("click", async function () {
      kSave.disabled = true;
      try {
        const res = await apiJson("/hub/api/config", {
          method: "POST",
          body: JSON.stringify({
            mode: sMode.value,
            iris_base_url: iIris.value.trim(),
            webhook_url: iWh.value.trim(),
            register_webhook: false,
          }),
        });
        setStatus("카카오톡 Iris 설정 저장 완료: " + (res.platform ? res.platform.last_status : ""), false);
        dlg.close();
        await loadBootstrap();
      } catch (err) {
        kSave.disabled = false;
        setStatus("Iris 설정 실패: " + err.message, true);
      }
    });
    kCard.appendChild(kSave);
    form.appendChild(kCard);

    // Telegram section
    const tCard = el("div", "mhub-card");
    tCard.appendChild(el("h3", "mhub-card__title", "텔레그램 공식 Bot API"));
    tCard.appendChild(el("p", "mhub-card__sub", (tgP.last_status || "") + (tgP.has_secret ? " (토큰 암호화 저장됨)" : "")));

    const fTMode = el("label", "mhub-field", "텔레그램 모드");
    const sTMode = el("select", "mhub-input");
    [["mock", "Mock (시뮬레이터)"], ["live", "Live (BotFather 토큰 연동)"]].forEach(function (pair) {
      const o = el("option", "", pair[1]);
      o.value = pair[0];
      if ((tgP.mode || "mock") === pair[0]) o.selected = true;
      sTMode.appendChild(o);
    });
    fTMode.appendChild(sTMode);
    tCard.appendChild(fTMode);

    const fTok = el("label", "mhub-field", "BotFather 토큰 (AES-256-GCM 암호화 저장)");
    const iTok = el("input", "mhub-input");
    iTok.type = "password";
    iTok.autocomplete = "off";
    iTok.placeholder = tgP.has_secret ? "새 토큰 입력 시에만 교체" : "123456789:AA...";
    fTok.appendChild(iTok);
    tCard.appendChild(fTok);

    const tSave = el("button", "mhub-btn mhub-btn--quiet", "텔레그램 설정 저장");
    tSave.type = "button";
    tSave.addEventListener("click", async function () {
      tSave.disabled = true;
      try {
        await apiJson("/hub/api/platforms/config", {
          method: "POST",
          body: JSON.stringify({
            platform: "telegram",
            mode: sTMode.value,
            secret_token: iTok.value.trim(),
          }),
        });
        setStatus("텔레그램 설정을 저장했습니다.", false);
        dlg.close();
        await loadBootstrap();
      } catch (err) {
        tSave.disabled = false;
        setStatus("텔레그램 설정 실패: " + err.message, true);
      }
    });
    tCard.appendChild(tSave);
    form.appendChild(tCard);

    dlg.appendChild(form);
    dlg.showModal();
  }

  function openAtlasPickerDialog(targetTextarea) {
    let dlg = document.getElementById("mhub-atlas-dlg");
    if (!dlg) {
      dlg = el("dialog", "mhub-dialog");
      dlg.id = "mhub-atlas-dlg";
      document.body.appendChild(dlg);
    }
    clearNode(dlg);

    const hd = el("div", "mhub-dialog__head");
    hd.appendChild(el("h2", "mhub-dialog__title", "✦ 데이터 지도 자료 찾기 (사내 공유 문서 전용)"));
    const closeBtn = el("button", "mhub-btn mhub-btn--quiet", "닫기");
    closeBtn.type = "button";
    closeBtn.addEventListener("click", function () { dlg.close(); });
    hd.appendChild(closeBtn);
    dlg.appendChild(hd);

    dlg.appendChild(el("p", "mhub-card__sub", "개인 참고 자료실 및 비공개 문서는 외부 유출 방지를 위해 자동 제외됩니다."));

    const searchRow = el("div", "mhub-composer__row");
    const sIn = el("input", "mhub-input");
    sIn.type = "search";
    sIn.placeholder = "검색어 (예: 기공료, AI PoC, 전략기획실)";
    const sBtn = el("button", "mhub-btn", "검색");
    sBtn.type = "button";
    searchRow.appendChild(sIn);
    searchRow.appendChild(sBtn);
    dlg.appendChild(searchRow);

    const resBox = el("div", "mhub-form-grid");
    dlg.appendChild(resBox);

    async function doSearch() {
      clearNode(resBox);
      resBox.appendChild(el("p", "mhub-card__sub", "검색 중…"));
      try {
        const data = await apiJson("/hub/api/atlas-search?q=" + encodeURIComponent(sIn.value.trim()));
        clearNode(resBox);
        const items = data.items || [];
        if (items.length === 0) {
          resBox.appendChild(el("p", "mhub-card__sub", "일치하는 사내 공유 문서가 없습니다."));
          return;
        }
        items.forEach(function (it) {
          const card = el("div", "mhub-card");
          card.appendChild(el("strong", "mhub-card__title", it.title));
          card.appendChild(el("p", "mhub-card__sub", it.dept_code + " · " + it.source_system + (it.summary ? " — " + it.summary.slice(0, 90) : "")));
          const insBtn = el("button", "mhub-btn mhub-btn--quiet", "입력창에 요약 삽입");
          insBtn.type = "button";
          insBtn.addEventListener("click", function () {
            if (targetTextarea) {
              const snippet = "[자료 공유] " + it.title + (it.summary ? "\n- 요약: " + it.summary.slice(0, 120) : "");
              targetTextarea.value = (targetTextarea.value ? targetTextarea.value + "\n" : "") + snippet;
              targetTextarea.focus();
            }
            dlg.close();
          });
          card.appendChild(insBtn);
          resBox.appendChild(card);
        });
      } catch (err) {
        clearNode(resBox);
        resBox.appendChild(el("p", "mhub-card__sub", "검색 오류: " + err.message));
      }
    }

    sBtn.addEventListener("click", doSearch);
    sIn.addEventListener("keydown", function (ev) {
      if (ev.isComposing || ev.keyCode === 229) return;
      if (ev.key === "Enter") doSearch();
    });

    dlg.showModal();
    doSearch();
  }

  function openSaveToAtlasDialog(room) {
    if (!room) return;
    let dlg = document.getElementById("mhub-save-atlas-dlg");
    if (!dlg) {
      dlg = el("dialog", "mhub-dialog");
      dlg.id = "mhub-save-atlas-dlg";
      document.body.appendChild(dlg);
    }
    clearNode(dlg);

    const hd = el("div", "mhub-dialog__head");
    hd.appendChild(el("h2", "mhub-dialog__title", "대화를 데이터 지도에 저장"));
    const closeBtn = el("button", "mhub-btn mhub-btn--quiet", "닫기");
    closeBtn.type = "button";
    closeBtn.addEventListener("click", function () { dlg.close(); });
    hd.appendChild(closeBtn);
    dlg.appendChild(hd);

    const form = el("div", "mhub-form-grid");
    form.appendChild(el("p", "mhub-card__sub", "발언자는 자동 가명화(SPK_*)되고 주민번호·카드번호는 자동 마스킹된 뒤 데이터 지도에 저장됩니다."));

    const fDept = el("label", "mhub-field", "귀속 부서");
    const sDept = el("select", "mhub-input");
    (state.departments.length > 0 ? state.departments : [{ dept_code: "strategy", dept_name: "기획실 · 경영전략" }]).forEach(function (d) {
      const o = el("option", "", d.dept_name + " (" + d.dept_code + ")");
      o.value = d.dept_code;
      if (d.dept_code === "strategy") o.selected = true;
      sDept.appendChild(o);
    });
    fDept.appendChild(sDept);
    form.appendChild(fDept);

    const fTitle = el("label", "mhub-field", "저장 문서 제목");
    const iTitle = el("input", "mhub-input");
    iTitle.type = "text";
    iTitle.value = "메신저 기록 — " + room.room_name;
    fTitle.appendChild(iTitle);
    form.appendChild(fTitle);

    const saveBtn = el("button", "mhub-btn", "데이터 지도에 저장");
    saveBtn.type = "button";
    saveBtn.addEventListener("click", async function () {
      saveBtn.disabled = true;
      try {
        const res = await apiJson("/hub/api/save-to-atlas", {
          method: "POST",
          body: JSON.stringify({
            room_id: room.room_id,
            dept_code: sDept.value,
            title: iTitle.value.trim(),
          }),
        });
        setStatus("데이터 지도에 저장 완료: " + res.title, false);
        dlg.close();
      } catch (err) {
        saveBtn.disabled = false;
        setStatus("저장 실패: " + err.message, true);
      }
    });
    form.appendChild(saveBtn);
    dlg.appendChild(form);
    dlg.showModal();
  }

  function renderRail() {
    const rail = el("nav", "mhub-rail");
    rail.setAttribute("aria-label", "메신저 플랫폼 전환");

    const top = el("div", "mhub-rail__group");
    [
      { id: "all", code: "ALL", label: "전체" },
      { id: "kakao", code: "카톡", label: "Iris" },
      { id: "telegram", code: "TG", label: "텔레그램" },
    ].forEach(function (item) {
      const b = el("button", "mhub-rail-btn");
      b.type = "button";
      b.setAttribute("aria-pressed", state.platformFilter === item.id ? "true" : "false");
      b.appendChild(el("span", "mhub-rail-btn__code", item.code));
      b.appendChild(el("span", "mhub-rail-btn__label", item.label));
      const unread = unreadForPlatform(item.id);
      if (unread > 0) {
        b.appendChild(el("span", "mhub-rail-badge", unread > 99 ? "99+" : String(unread)));
      }
      b.addEventListener("click", function () {
        state.platformFilter = item.id;
        state.mobileView = "rooms";
        render();
      });
      top.appendChild(b);
    });
    rail.appendChild(top);

    const bot = el("div", "mhub-rail__group");
    const syncBtn = el("button", "mhub-rail-btn");
    syncBtn.type = "button";
    syncBtn.disabled = state.syncing;
    syncBtn.setAttribute("aria-label", "대화방 동기화");
    syncBtn.appendChild(el("span", "mhub-rail-btn__code", "↻"));
    syncBtn.appendChild(el("span", "mhub-rail-btn__label", state.syncing ? "중…" : "동기화"));
    syncBtn.addEventListener("click", syncAllRooms);
    bot.appendChild(syncBtn);

    const cfgBtn = el("button", "mhub-rail-btn");
    cfgBtn.type = "button";
    cfgBtn.setAttribute("aria-label", "메신저 연결 설정");
    cfgBtn.appendChild(el("span", "mhub-rail-btn__code", "⚙"));
    cfgBtn.appendChild(el("span", "mhub-rail-btn__label", "연결"));
    cfgBtn.addEventListener("click", openConfigDialog);
    bot.appendChild(cfgBtn);

    rail.appendChild(bot);
    return rail;
  }

  function renderRoomsSidebar() {
    const aside = el("aside", "mhub-rooms");
    aside.setAttribute("aria-label", "대화방 목록");

    const top = el("div", "mhub-rooms__top");
    const sIn = el("input", "mhub-input");
    sIn.type = "search";
    sIn.placeholder = "대화방 · 메모 검색…";
    sIn.value = state.roomSearch;
    sIn.addEventListener("input", function () {
      state.roomSearch = sIn.value;
      renderRoomsListOnly();
    });
    top.appendChild(sIn);

    const scopeRow = el("div", "mhub-scope-row");
    [
      { id: "all", label: "전체" },
      { id: "favorite", label: "★ 즐겨찾기" },
      { id: "unread", label: "안읽음" },
    ].forEach(function (sc) {
      const sb = el("button", "mhub-chip-btn", sc.label);
      sb.type = "button";
      sb.setAttribute("aria-pressed", state.roomScope === sc.id ? "true" : "false");
      sb.addEventListener("click", function () {
        state.roomScope = sc.id;
        render();
      });
      scopeRow.appendChild(sb);
    });
    top.appendChild(scopeRow);
    aside.appendChild(top);

    const list = el("div", "mhub-rooms__list");
    list.id = "mhub-rooms-list";
    populateRoomsList(list);
    aside.appendChild(list);
    return aside;
  }

  function renderRoomsListOnly() {
    const list = document.getElementById("mhub-rooms-list");
    if (!list) return;
    clearNode(list);
    populateRoomsList(list);
  }

  function populateRoomsList(list) {
    const rooms = filteredRooms();
    if (rooms.length === 0) {
      list.appendChild(el("div", "mhub-state-box", "표시할 대화방이 없습니다. '동기화'를 눌러 방을 불러오세요."));
      return;
    }

    const favs = rooms.filter(function (r) { return r.is_favorite; });
    const rest = rooms.filter(function (r) { return !r.is_favorite; });

    function appendGroup(title, arr) {
      if (arr.length === 0) return;
      if (title) list.appendChild(el("div", "mhub-section-label", title));
      arr.forEach(function (r) {
        const row = el("div", "mhub-room-row");
        const btn = el("button", "mhub-room-btn");
        btn.type = "button";
        btn.setAttribute("aria-selected", r.room_id === state.activeRoomId ? "true" : "false");
        btn.addEventListener("click", function () { selectRoom(r.room_id, false, false); });

        const top = el("div", "mhub-room-top");
        const pTag = el(
          "span",
          "mhub-plat-tag " + (r.platform === "telegram" ? "mhub-plat-tag--telegram" : "mhub-plat-tag--kakao"),
          r.platform === "telegram" ? "TG" : "카톡"
        );
        top.appendChild(pTag);
        top.appendChild(el("span", "mhub-room-name", r.room_name));
        top.appendChild(el("span", "mhub-room-time", formatShortTime(r.last_ts, r.last_message_at)));
        btn.appendChild(top);

        const bot = el("div", "mhub-room-bottom");
        bot.appendChild(el("span", "mhub-room-preview", r.last_preview || "(메시지 없음)"));
        if (Number(r.unread_count || 0) > 0) {
          bot.appendChild(el("span", "mhub-unread-pill", r.unread_count > 99 ? "99+" : String(r.unread_count)));
        }
        btn.appendChild(bot);
        row.appendChild(btn);

        const favBtn = el("button", "mhub-icon-btn", r.is_favorite ? "★" : "☆");
        favBtn.type = "button";
        favBtn.setAttribute("aria-label", r.room_name + " 즐겨찾기");
        favBtn.setAttribute("aria-pressed", r.is_favorite ? "true" : "false");
        favBtn.addEventListener("click", function () { toggleFavorite(r); });
        row.appendChild(favBtn);

        const splitBtn = el("button", "mhub-icon-btn mhub-split-btn", "⧉");
        splitBtn.type = "button";
        splitBtn.title = "2분할 창으로 함께 보기";
        splitBtn.setAttribute("aria-label", r.room_name + " 2분할 보기");
        splitBtn.setAttribute("aria-pressed", r.room_id === state.secondaryRoomId ? "true" : "false");
        splitBtn.addEventListener("click", function () { selectRoom(r.room_id, true, false); });
        row.appendChild(splitBtn);

        list.appendChild(row);
      });
    }

    if (favs.length > 0 && state.roomScope === "all") {
      appendGroup("★ 즐겨찾기 (" + favs.length + ")", favs);
      appendGroup("전체 대화방 (" + rest.length + ")", rest);
    } else {
      appendGroup("", rooms);
    }
  }

  function renderChatPane(roomId, isSecondary) {
    const pane = el("section", "mhub-pane");
    const room = getRoom(roomId);
    if (!room) {
      pane.appendChild(el("div", "mhub-state-box", "좌측 목록에서 대화방을 선택해 주세요."));
      return pane;
    }

    const head = el("header", "mhub-pane__head");
    const titleWrap = el("div", "mhub-pane__title-wrap");

    if (!isSecondary) {
      const backBtn = el("button", "mhub-btn mhub-btn--quiet mhub-btn--back", "← 목록");
      backBtn.type = "button";
      backBtn.addEventListener("click", function () {
        state.mobileView = "rooms";
        render();
      });
      titleWrap.appendChild(backBtn);
    }

    titleWrap.appendChild(
      el(
        "span",
        "mhub-plat-tag " + (room.platform === "telegram" ? "mhub-plat-tag--telegram" : "mhub-plat-tag--kakao"),
        (room.platform === "telegram" ? "TG" : "카톡") + " · " + (room.source === "live" ? "Live" : "Mock")
      )
    );
    titleWrap.appendChild(el("h2", "mhub-pane__title", room.room_name + (room.member_count > 0 ? " (" + room.member_count + ")" : "")));
    head.appendChild(titleWrap);

    const tools = el("div", "mhub-pane__tools");
    if (!isSecondary) {
      const sIn = el("input", "mhub-inchat-search");
      sIn.type = "search";
      sIn.placeholder = "방 내 검색…";
      sIn.value = state.inChatSearch;
      sIn.addEventListener("input", function () {
        state.inChatSearch = sIn.value;
        render();
      });
      tools.appendChild(sIn);
    }

    const saveAtlasBtn = el("button", "mhub-btn mhub-btn--quiet", "지도 저장");
    saveAtlasBtn.type = "button";
    saveAtlasBtn.addEventListener("click", function () { openSaveToAtlasDialog(room); });
    tools.appendChild(saveAtlasBtn);

    const refBtn = el("button", "mhub-btn mhub-btn--quiet", "↻");
    refBtn.type = "button";
    refBtn.setAttribute("aria-label", "대화 내역 새로고침");
    refBtn.addEventListener("click", function () { selectRoom(room.room_id, isSecondary, true); });
    tools.appendChild(refBtn);

    if (isSecondary) {
      const closeSplit = el("button", "mhub-btn mhub-btn--quiet", "분할 닫기");
      closeSplit.type = "button";
      closeSplit.addEventListener("click", function () {
        state.secondaryRoomId = "";
        render();
      });
      tools.appendChild(closeSplit);
    } else {
      const drawerBtn = el("button", "mhub-btn mhub-btn--quiet", state.drawerOpen ? "패널 숨김" : "자료 · 메모");
      drawerBtn.type = "button";
      drawerBtn.addEventListener("click", function () {
        state.drawerOpen = !state.drawerOpen;
        render();
      });
      tools.appendChild(drawerBtn);
    }
    head.appendChild(tools);
    pane.appendChild(head);

    // Timeline
    const timeline = el("div", "mhub-timeline");
    const rawMsgs = state.messagesByRoom[roomId] || [];
    const q = (!isSecondary ? state.inChatSearch : "").trim().toLowerCase();
    const msgs = q
      ? rawMsgs.filter(function (m) {
          return ((m.body || "") + " " + (m.sender || "")).toLowerCase().includes(q);
        })
      : rawMsgs;

    if (msgs.length === 0) {
      timeline.appendChild(el("div", "mhub-state-box", q ? "검색어와 일치하는 메시지가 없습니다." : "표시할 메시지가 아직 없습니다."));
    } else {
      let prevDate = "";
      msgs.forEach(function (m) {
        const dg = formatDateGroup(m.msg_ts, m.created_at);
        if (dg && dg !== prevDate) {
          timeline.appendChild(el("div", "mhub-date-divider", dg));
          prevDate = dg;
        }
        const isOut = m.direction === "outbound";
        const box = el("article", "mhub-msg " + (isOut ? "mhub-msg--outbound" : "mhub-msg--inbound"));
        const meta = el("div", "mhub-msg__meta");
        meta.appendChild(el("strong", "", m.sender || (isOut ? "나" : "참여자")));
        meta.appendChild(el("span", "", formatShortTime(m.msg_ts, m.created_at)));
        if (m.is_pinned) meta.appendChild(el("span", "", "📌 고정"));
        box.appendChild(meta);

        const bubble = el("div", "mhub-bubble" + (m.is_pinned ? " mhub-bubble--pinned" : ""));
        bubble.appendChild(el("div", "", m.body || ""));

        const atts = Array.isArray(m.attachments_json) ? m.attachments_json : [];
        if (atts.length > 0) {
          const attWrap = el("div", "mhub-att-list");
          atts.forEach(function (a, idx) {
            if (!a || typeof a !== "object") return;
            if (a.kind === "image") {
              const thumbUrl = "/hub/api/media?msg_id=" + encodeURIComponent(m.id) + "&idx=" + idx + "&thumb=1";
              const fullUrl = "/hub/api/media?msg_id=" + encodeURIComponent(m.id) + "&idx=" + idx;
              const img = el("img", "mhub-att-img");
              img.src = thumbUrl;
              img.alt = a.name || "첨부 사진";
              img.loading = "lazy";
              img.addEventListener("click", function () { openLightbox(fullUrl, a.name || "사진"); });
              attWrap.appendChild(img);
            } else if (a.kind === "file") {
              const dl = el("a", "mhub-att-link", "📎 " + (a.name || "첨부파일"));
              dl.href = "/hub/api/media?msg_id=" + encodeURIComponent(m.id) + "&idx=" + idx + "&dl=1";
              dl.target = "_blank";
              dl.rel = "noopener noreferrer";
              attWrap.appendChild(dl);
            } else if (a.kind === "link" && a.url) {
              const lk = el("a", "mhub-att-link", "🔗 " + (a.name || a.url));
              lk.href = a.url;
              lk.target = "_blank";
              lk.rel = "noopener noreferrer";
              attWrap.appendChild(lk);
            } else if (a.kind === "reply" && a.quote_text) {
              attWrap.appendChild(el("span", "mhub-card__sub", "↩ " + a.quote_text));
            }
          });
          bubble.appendChild(attWrap);
        }
        box.appendChild(bubble);

        const acts = el("div", "mhub-msg__actions");
        const pinBtn = el("button", "mhub-tiny-btn", m.is_pinned ? "핀 해제" : "📌 핀");
        pinBtn.type = "button";
        pinBtn.addEventListener("click", function () { togglePin(m); });
        acts.appendChild(pinBtn);
        box.appendChild(acts);

        timeline.appendChild(box);
      });
    }
    pane.appendChild(timeline);

    // Composer
    const comp = el("div", "mhub-composer");
    const ta = el("textarea", "mhub-textarea");
    ta.placeholder = room.source === "live"
      ? "Live 대화방 메시지 입력 (전송 전 확인 · 주민번호/카드번호 자동 차단)…"
      : "메시지 입력 (Enter 전송 · Shift+Enter 줄바꿈)…";
    ta.rows = 2;

    const cBar = el("div", "mhub-composer__bar");
    const fileIn = el("input", "mhub-file-hidden");
    fileIn.type = "file";
    fileIn.multiple = true;
    fileIn.addEventListener("change", async function () {
      const files = Array.from(fileIn.files || []).slice(0, 4);
      for (let i = 0; i < files.length; i++) {
        const f = files[i];
        try {
          const b64 = await readFileAsBase64(f);
          state.pendingFiles.push({ name: f.name, mime: f.type || "application/octet-stream", b64: b64 });
        } catch (err) {
          setStatus(err.message, true);
        }
      }
      fileIn.value = "";
      render();
    });
    cBar.appendChild(fileIn);

    const attBtn = el("button", "mhub-btn mhub-btn--quiet", "📎 파일");
    attBtn.type = "button";
    attBtn.addEventListener("click", function () { fileIn.click(); });
    cBar.appendChild(attBtn);

    const atlasBtn = el("button", "mhub-btn mhub-btn--quiet", "✦ 자료 찾기");
    atlasBtn.type = "button";
    atlasBtn.addEventListener("click", function () { openAtlasPickerDialog(ta); });
    cBar.appendChild(atlasBtn);

    if (!isSecondary && state.pendingFiles.length > 0) {
      state.pendingFiles.forEach(function (pf, idx) {
        const chip = el("button", "mhub-tiny-btn", "✕ " + pf.name);
        chip.type = "button";
        chip.addEventListener("click", function () {
          state.pendingFiles.splice(idx, 1);
          render();
        });
        cBar.appendChild(chip);
      });
    }
    comp.appendChild(cBar);

    const cRow = el("div", "mhub-composer__row");
    ta.addEventListener("keydown", function (ev) {
      if (ev.isComposing || ev.keyCode === 229) return;
      if (ev.key === "Enter" && !ev.shiftKey) {
        ev.preventDefault();
        sendMessage(room.room_id, ta);
      }
    });
    cRow.appendChild(ta);

    const sendBtn = el("button", "mhub-btn", state.sending ? "전송 중…" : "전송");
    sendBtn.type = "button";
    sendBtn.disabled = state.sending;
    sendBtn.addEventListener("click", function () { sendMessage(room.room_id, ta); });
    cRow.appendChild(sendBtn);
    comp.appendChild(cRow);

    pane.appendChild(comp);

    // Scroll timeline to bottom on next microtask
    setTimeout(function () {
      timeline.scrollTop = timeline.scrollHeight;
    }, 0);

    return pane;
  }

  function renderDrawer() {
    const drawer = el("aside", "mhub-drawer");
    drawer.setAttribute("aria-label", "컨텍스트 패널");

    const closeRow = el("div", "mhub-drawer__mobile-head");
    closeRow.appendChild(el("strong", "", "자료 · 메모 · 패킷"));
    const closeDrwBtn = el("button", "mhub-btn mhub-btn--quiet", "닫기");
    closeDrwBtn.type = "button";
    closeDrwBtn.addEventListener("click", function () {
      state.drawerOpen = false;
      render();
    });
    closeRow.appendChild(closeDrwBtn);
    drawer.appendChild(closeRow);

    const tabs = el("div", "mhub-drawer__tabs");
    [
      { id: "vault", label: "자료함" },
      { id: "pins", label: "핀 · 메모" },
      { id: "packets", label: "패킷 · 상태" },
    ].forEach(function (t) {
      const tb = el("button", "mhub-chip-btn", t.label);
      tb.type = "button";
      tb.setAttribute("aria-pressed", state.drawerTab === t.id ? "true" : "false");
      tb.addEventListener("click", function () {
        state.drawerTab = t.id;
        render();
      });
      tabs.appendChild(tb);
    });
    drawer.appendChild(tabs);

    const body = el("div", "mhub-drawer__body");
    const room = getRoom(state.activeRoomId);
    const msgs = state.messagesByRoom[state.activeRoomId] || [];

    if (state.drawerTab === "vault") {
      const fRow = el("div", "mhub-scope-row");
      [["all", "전체"], ["image", "사진"], ["file", "파일/링크"]].forEach(function (pair) {
        const fb = el("button", "mhub-chip-btn", pair[1]);
        fb.type = "button";
        fb.setAttribute("aria-pressed", state.vaultFilter === pair[0] ? "true" : "false");
        fb.addEventListener("click", function () {
          state.vaultFilter = pair[0];
          render();
        });
        fRow.appendChild(fb);
      });
      body.appendChild(fRow);

      let found = 0;
      msgs.forEach(function (m) {
        const atts = Array.isArray(m.attachments_json) ? m.attachments_json : [];
        atts.forEach(function (a, idx) {
          if (!a || typeof a !== "object" || a.kind === "reply") return;
          if (state.vaultFilter === "image" && a.kind !== "image") return;
          if (state.vaultFilter === "file" && a.kind !== "file" && a.kind !== "link" && a.kind !== "video" && a.kind !== "audio") return;
          found++;
          const card = el("div", "mhub-card");
          card.appendChild(el("strong", "mhub-card__title", a.name || a.url || a.kind));
          card.appendChild(el("p", "mhub-card__sub", (m.sender || "") + " · " + formatShortTime(m.msg_ts, m.created_at)));
          if (a.kind === "link" && a.url) {
            const lk = el("a", "mhub-att-link", "링크 열기 ↗");
            lk.href = a.url;
            lk.target = "_blank";
            lk.rel = "noopener noreferrer";
            card.appendChild(lk);
          } else if (a.kind === "image" || a.kind === "file") {
            const lk = el("a", "mhub-att-link", a.kind === "image" ? "이미지 보기" : "다운로드");
            lk.href = "/hub/api/media?msg_id=" + encodeURIComponent(m.id) + "&idx=" + idx + (a.kind === "file" ? "&dl=1" : "");
            lk.target = "_blank";
            lk.rel = "noopener noreferrer";
            card.appendChild(lk);
          }
          body.appendChild(card);
        });
      });
      if (found === 0) {
        body.appendChild(el("div", "mhub-state-box", "이 대화방에서 추출된 사진·파일·링크가 없습니다."));
      }
    } else if (state.drawerTab === "pins") {
      if (room) {
        const noteCard = el("div", "mhub-card");
        noteCard.appendChild(el("h3", "mhub-card__title", "대화방 메모"));
        const noteTa = el("textarea", "mhub-textarea");
        noteTa.rows = 3;
        noteTa.placeholder = "이 대화방의 핵심 합의·담당자 메모 (PHI 자동 차단)…";
        noteTa.value = room.room_note || "";
        noteCard.appendChild(noteTa);
        const saveBtn = el("button", "mhub-btn mhub-btn--quiet", "메모 저장");
        saveBtn.type = "button";
        saveBtn.addEventListener("click", function () { saveRoomNote(room.room_id, noteTa.value); });
        noteCard.appendChild(saveBtn);
        body.appendChild(noteCard);
      }

      const pinned = msgs.filter(function (m) { return m.is_pinned; });
      body.appendChild(el("div", "mhub-section-label", "고정된 메시지 (" + pinned.length + ")"));
      if (pinned.length === 0) {
        body.appendChild(el("div", "mhub-state-box", "핀 고정된 메시지가 없습니다."));
      } else {
        pinned.forEach(function (pm) {
          const pc = el("div", "mhub-card");
          pc.appendChild(el("strong", "mhub-card__title", pm.sender || "참여자"));
          pc.appendChild(el("p", "mhub-card__sub", pm.body || ""));
          const unpin = el("button", "mhub-tiny-btn", "고정 해제");
          unpin.type = "button";
          unpin.addEventListener("click", function () { togglePin(pm); });
          pc.appendChild(unpin);
          body.appendChild(pc);
        });
      }
    } else {
      // Packets & Status + Safe Simulator
      const stCard = el("div", "mhub-card");
      stCard.appendChild(el("h3", "mhub-card__title", "플랫폼 연결 상태"));
      state.platforms.forEach(function (p) {
        const pLine = el("div", "");
        pLine.appendChild(el("span", "mhub-status-pill", p.label + " · " + p.mode.toUpperCase()));
        pLine.appendChild(el("p", "mhub-card__sub", p.last_status || "-"));
        stCard.appendChild(pLine);
      });
      body.appendChild(stCard);

      const simCard = el("div", "mhub-card");
      simCard.appendChild(el("h3", "mhub-card__title", "안전 모의 수신 테스트 (실제 발송 없음)"));
      const simBtns = el("div", "mhub-composer__bar");
      [
        ["카톡 텍스트", "kakao", "text"],
        ["카톡 사진", "kakao", "image"],
        ["카톡 파일", "kakao", "file"],
        ["텔레그램 수신", "telegram", "text"],
      ].forEach(function (spec) {
        const b = el("button", "mhub-tiny-btn", spec[0]);
        b.type = "button";
        b.addEventListener("click", function () { triggerMockIncoming(spec[1], spec[2]); });
        simBtns.appendChild(b);
      });
      simCard.appendChild(simBtns);
      body.appendChild(simCard);

      body.appendChild(el("div", "mhub-section-label", "최근 HTTP 패킷 로그 (" + state.packets.length + ")"));
      if (state.packets.length === 0) {
        body.appendChild(el("div", "mhub-state-box", "기록된 패킷이 아직 없습니다."));
      } else {
        state.packets.forEach(function (pk) {
          const pr = el("div", "mhub-packet-row");
          pr.appendChild(el("strong", "", pk.direction + " · " + pk.method + " " + pk.status_code));
          pr.appendChild(el("span", "", pk.endpoint));
          body.appendChild(pr);
        });
      }
    }

    drawer.appendChild(body);
    return drawer;
  }

  function closeMobileNavIfOpen() {
    const dlg = document.getElementById("mobile-nav-dialog");
    if (dlg && dlg.open && typeof dlg.close === "function") {
      dlg.close();
    }
  }

  function syncSidebarNav() {
    const platBtns = document.querySelectorAll("[data-hub-platform]");
    platBtns.forEach(function (btn) {
      const p = btn.getAttribute("data-hub-platform");
      const active = state.roomScope === "all" && state.platformFilter === p;
      btn.classList.toggle("is-active", active);
      if (active) btn.setAttribute("aria-current", "page");
      else btn.removeAttribute("aria-current");
    });

    const scopeBtns = document.querySelectorAll("[data-hub-scope]");
    scopeBtns.forEach(function (btn) {
      const sc = btn.getAttribute("data-hub-scope");
      const active = state.roomScope === sc;
      btn.classList.toggle("is-active", active);
      if (active) btn.setAttribute("aria-current", "page");
      else btn.removeAttribute("aria-current");
    });

    ["all", "kakao", "telegram"].forEach(function (plat) {
      const n = unreadForPlatform(plat);
      document.querySelectorAll('[data-hub-unread="' + plat + '"]').forEach(function (badge) {
        badge.textContent = n > 99 ? "99+" : String(n);
        badge.hidden = n <= 0;
      });
    });

    const favCount = state.rooms.filter(function (r) { return r.is_favorite; }).length;
    document.querySelectorAll("[data-hub-fav-count]").forEach(function (badge) {
      badge.textContent = String(favCount);
      badge.hidden = favCount <= 0;
    });

    document.querySelectorAll('[data-hub-action="sync"]').forEach(function (btn) {
      btn.disabled = Boolean(state.syncing);
    });
  }

  function bindSidebarNav() {
    document.querySelectorAll("[data-hub-platform]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        state.platformFilter = btn.getAttribute("data-hub-platform") || "all";
        state.roomScope = "all";
        state.mobileView = "rooms";
        closeMobileNavIfOpen();
        render();
      });
    });
    document.querySelectorAll("[data-hub-scope]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        const sc = btn.getAttribute("data-hub-scope") || "all";
        state.roomScope = state.roomScope === sc ? "all" : sc;
        state.mobileView = "rooms";
        closeMobileNavIfOpen();
        render();
      });
    });
    document.querySelectorAll('[data-hub-action="sync"]').forEach(function (btn) {
      btn.addEventListener("click", function () {
        closeMobileNavIfOpen();
        syncAllRooms();
      });
    });
    document.querySelectorAll('[data-hub-action="config"]').forEach(function (btn) {
      btn.addEventListener("click", function () {
        closeMobileNavIfOpen();
        openConfigDialog();
      });
    });
  }

  function render() {
    syncSidebarNav();
    clearNode(root);
    const bar = el("p", "mhub-status-bar", state.statusText);
    bar.id = "mhub-status-bar";
    bar.setAttribute("role", "status");
    bar.setAttribute("data-error", state.statusError ? "1" : "0");
    root.appendChild(bar);

    if (state.loading) {
      root.appendChild(el("div", "mhub-state-box", "통합 메신저 허브를 불러오는 중입니다…"));
      return;
    }

    const gridCls =
      "mhub-grid" +
      (state.drawerOpen ? " mhub-grid--mobile-drawer" : " mhub-grid--no-drawer");
    const grid = el("div", gridCls);
    grid.setAttribute("data-mobile-view", state.mobileView);

    grid.appendChild(renderRail());
    grid.appendChild(renderRoomsSidebar());

    const stage = el("div", "mhub-stage" + (state.secondaryRoomId ? " mhub-stage--split" : ""));
    stage.appendChild(renderChatPane(state.activeRoomId, false));
    if (state.secondaryRoomId) {
      stage.appendChild(renderChatPane(state.secondaryRoomId, true));
    }
    grid.appendChild(stage);

    if (state.drawerOpen) {
      grid.appendChild(renderDrawer());
    }

    root.appendChild(grid);
  }

  bindSidebarNav();
  loadBootstrap();
})();

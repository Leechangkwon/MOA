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
    mainView: "briefing", // "briefing" | "chat"
    briefingTab: "overview", // "overview" | "rooms" | "drafts"
    briefingSnapshot: null,
    briefingIsStale: false,
    briefingFavoriteRooms: [],
    briefingSelfRoom: null,
    briefingGeminiAvailable: false,
    briefingLoading: false,
    briefingRefreshing: false,
    briefingError: "",
    briefingMeta: {
      is_stale: false,
      favorite_count: 0,
      pending_decisions: 0,
      pending_drafts: 0,
      self_room: null,
    },
    lastAutoRefreshMs: 0,
    drafts: [],
    copilotLoading: false,
    copilotResult: null,
    copilotError: "",
    platformFilter: "all",
    roomScope: "all",
    roomSearch: "",
    activeRoomId: "",
    secondaryRoomId: "",
    messagesByRoom: {},
    inChatSearch: "",
    drawerOpen: window.innerWidth > 1180,
    drawerTab: "vault", // "vault" | "pins" | "copilot" | "packets"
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

  async function copyToClipboard(text, label) {
    const clean = String(text || "").trim();
    if (!clean) return;
    try {
      if (navigator.clipboard && navigator.clipboard.writeText) {
        await navigator.clipboard.writeText(clean);
      } else {
        const tmp = document.createElement("textarea");
        tmp.value = clean;
        tmp.setAttribute("readonly", "readonly");
        tmp.className = "mhub-sr-copy";
        document.body.appendChild(tmp);
        tmp.select();
        document.execCommand("copy");
        document.body.removeChild(tmp);
      }
      setStatus((label || "내용") + "을(를) 클립보드에 복사했습니다.", false);
    } catch (_) {
      setStatus("클립보드 복사에 실패했습니다. 텍스트를 직접 선택해 복사해 주세요.", true);
    }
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

  function resolveInitialView() {
    const h = (window.location.hash || "").toLowerCase();
    if (h === "#chat") {
      state.mainView = "chat";
      return;
    }
    if (h === "#drafts") {
      state.mainView = "briefing";
      state.briefingTab = "drafts";
      return;
    }
    if (h === "#briefing-rooms") {
      state.mainView = "briefing";
      state.briefingTab = "rooms";
      return;
    }
    const qs = new URLSearchParams(window.location.search);
    if (qs.get("room_id")) {
      state.mainView = "chat";
      return;
    }
    state.mainView = "briefing";
    state.briefingTab = "overview";
  }

  async function loadBriefing(silent) {
    if (!silent) {
      state.briefingLoading = true;
      state.briefingError = "";
      render();
    }
    try {
      const data = await apiJson("/hub/api/briefing");
      state.briefingSnapshot = data.snapshot || null;
      state.briefingIsStale = Boolean(data.is_stale);
      state.briefingFavoriteRooms = data.favorite_rooms || [];
      state.briefingSelfRoom = data.self_room || null;
      state.briefingGeminiAvailable = Boolean(data.gemini_available);
      state.drafts = data.drafts || [];
      state.briefingMeta.is_stale = state.briefingIsStale;
      state.briefingMeta.pending_drafts = state.drafts.filter(function (d) {
        return d.status === "pending" || d.status === "sent_self";
      }).length;
      const kpi = state.briefingSnapshot && state.briefingSnapshot.briefing_json && state.briefingSnapshot.briefing_json.kpi;
      if (kpi) {
        state.briefingMeta.pending_decisions = Number(kpi.pending_decisions || 0);
      }
      state.briefingLoading = false;
      render();
    } catch (err) {
      state.briefingLoading = false;
      state.briefingError = err.message || "브리핑을 불러오지 못했습니다";
      render();
    }
  }

  async function refreshBriefing(syncIris, useAi, forceAi, silent) {
    if (state.briefingRefreshing) return;
    state.briefingRefreshing = true;
    state.briefingError = "";
    if (!silent) {
      setStatus(
        useAi
          ? "즐겨찾기 방과 사내 노션·시트 근거를 Gemini AI로 심층 정리 중…"
          : "즐겨찾기 대화방의 최신 메시지와 노션 출처를 실시간 반영하는 중…",
        false
      );
    }
    render();
    try {
      const data = await apiJson("/hub/api/briefing/refresh", {
        method: "POST",
        body: JSON.stringify({
          sync_iris: Boolean(syncIris),
          use_ai: Boolean(useAi),
          force_ai: Boolean(forceAi),
        }),
      });
      state.briefingSnapshot = data.snapshot || state.briefingSnapshot;
      state.briefingIsStale = Boolean(data.is_stale);
      state.briefingFavoriteRooms = data.favorite_rooms || state.briefingFavoriteRooms;
      state.briefingSelfRoom = data.self_room || state.briefingSelfRoom;
      state.briefingGeminiAvailable = Boolean(data.gemini_available);
      state.drafts = data.drafts || state.drafts;
      state.briefingMeta.is_stale = false;
      const kpi = state.briefingSnapshot && state.briefingSnapshot.briefing_json && state.briefingSnapshot.briefing_json.kpi;
      if (kpi) {
        state.briefingMeta.pending_decisions = Number(kpi.pending_decisions || 0);
      }
      state.briefingRefreshing = false;
      if (!silent) {
        setStatus(
          data.skipped_ai
            ? "변경된 메시지가 없어 기존 브리핑을 그대로 유지했습니다 (추가 비용 0원)."
            : "실시간 대표 브리핑을 최신 대화와 노션 출처 기준으로 갱신했습니다.",
          false
        );
      }
      render();
    } catch (err) {
      state.briefingRefreshing = false;
      state.briefingError = err.message || "브리핑 갱신 실패";
      if (!silent) setStatus("브리핑 갱신 실패: " + err.message, true);
      render();
    }
  }

  async function sendToSelfChat(opts) {
    const bodyText = String((opts && opts.body_text) || "").trim();
    if (!bodyText) return;
    const selfName = (state.briefingSelfRoom && state.briefingSelfRoom.room_name) || "나와의 채팅";
    try {
      const res = await apiJson("/hub/api/briefing/send-self", {
        method: "POST",
        body: JSON.stringify({
          title: (opts && opts.title) || "실시간 대표 브리핑",
          body_text: bodyText,
          draft_kind: (opts && opts.draft_kind) || "ceo_digest",
          target_room_id: (opts && opts.target_room_id) || "",
          target_room_name: (opts && opts.target_room_name) || "",
          source_msg_id: (opts && opts.source_msg_id) || null,
          sources_json: (opts && opts.citations) || [],
        }),
      });
      if (res.draft) {
        state.drafts = [res.draft].concat(state.drafts.filter(function (d) { return d.public_id !== res.draft.public_id; }));
        state.briefingMeta.pending_drafts = state.drafts.filter(function (d) {
          return d.status === "pending" || d.status === "sent_self";
        }).length;
      }
      setStatus("'" + selfName + "' 방으로 보냈습니다. 카톡에서 먼저 확인 후 복사하거나 승인 대기함에서 전송하세요.", false);
      render();
    } catch (err) {
      setStatus("나와의 채팅 전송 실패: " + err.message, true);
    }
  }

  async function saveToDraftQueue(opts) {
    const bodyText = String((opts && opts.body_text) || "").trim();
    if (!bodyText) return;
    try {
      const res = await apiJson("/hub/api/drafts", {
        method: "POST",
        body: JSON.stringify({
          title: (opts && opts.title) || "보고 보완 초안",
          body_text: bodyText,
          draft_kind: (opts && opts.draft_kind) || "report_supplement",
          target_room_id: (opts && opts.target_room_id) || "",
          target_room_name: (opts && opts.target_room_name) || "",
          source_msg_id: (opts && opts.source_msg_id) || null,
          sources_json: (opts && opts.citations) || [],
        }),
      });
      if (res.draft) {
        state.drafts = [res.draft].concat(state.drafts);
        state.briefingMeta.pending_drafts = state.drafts.filter(function (d) {
          return d.status === "pending" || d.status === "sent_self";
        }).length;
      }
      setStatus("승인 대기함에 저장했습니다. 검토·수정 후 나와의 채팅으로 받거나 승인 전송할 수 있습니다.", false);
      if (opts && opts.openDrafts) {
        state.mainView = "briefing";
        state.briefingTab = "drafts";
      }
      render();
    } catch (err) {
      setStatus("승인 대기함 저장 실패: " + err.message, true);
    }
  }

  async function saveDraftEdit(draft, nextRoomId, nextBody) {
    try {
      const res = await apiJson("/hub/api/drafts/" + encodeURIComponent(draft.public_id), {
        method: "PATCH",
        body: JSON.stringify({ target_room_id: nextRoomId, body_text: nextBody }),
      });
      if (res.draft) {
        state.drafts = state.drafts.map(function (d) { return d.public_id === draft.public_id ? res.draft : d; });
      }
      setStatus("초안 수정 내용을 저장했습니다.", false);
      render();
    } catch (err) {
      setStatus("초안 수정 실패: " + err.message, true);
    }
  }

  async function sendDraftSelf(draft, editedBody) {
    try {
      const res = await apiJson("/hub/api/drafts/" + encodeURIComponent(draft.public_id) + "/send-self", {
        method: "POST",
        body: JSON.stringify({ body_text: editedBody }),
      });
      if (res.draft) {
        state.drafts = state.drafts.map(function (d) { return d.public_id === draft.public_id ? res.draft : d; });
      }
      setStatus("'나와의 채팅'으로 초안을 먼저 보냈습니다. 모바일/PC 카톡에서 확인해 보세요.", false);
      render();
    } catch (err) {
      setStatus("나와의 채팅 전송 실패: " + err.message, true);
    }
  }

  async function approveSendDraft(draft, targetRoomId, editedBody) {
    if (!targetRoomId) {
      setStatus("전송할 대상 대화방을 먼저 선택해 주세요.", true);
      return;
    }
    const targetRoom = getRoom(targetRoomId);
    const targetName = targetRoom ? targetRoom.room_name : (draft.target_room_name || targetRoomId);
    const ok = window.confirm(
      "최종 승인 확인:\n'" + targetName + "' 대화방으로 아래 초안을 실제 전송합니다.\n계속할까요?"
    );
    if (!ok) return;
    try {
      const res = await apiJson("/hub/api/drafts/" + encodeURIComponent(draft.public_id) + "/approve-send", {
        method: "POST",
        body: JSON.stringify({ confirm_room_id: targetRoomId, body_text: editedBody }),
      });
      if (res.draft) {
        state.drafts = state.drafts.map(function (d) { return d.public_id === draft.public_id ? res.draft : d; });
      }
      if (res.message) {
        mergeMessages(targetRoomId, [res.message]);
      }
      state.briefingMeta.pending_drafts = state.drafts.filter(function (d) {
        return d.status === "pending" || d.status === "sent_self";
      }).length;
      setStatus("관리자 승인 완료: '" + targetName + "' 방으로 전송했습니다.", false);
      render();
    } catch (err) {
      setStatus("승인 전송 실패: " + err.message, true);
    }
  }

  async function dismissDraft(draft) {
    try {
      await apiJson("/hub/api/drafts/" + encodeURIComponent(draft.public_id), { method: "DELETE" });
      state.drafts = state.drafts.filter(function (d) { return d.public_id !== draft.public_id; });
      state.briefingMeta.pending_drafts = state.drafts.filter(function (d) {
        return d.status === "pending" || d.status === "sent_self";
      }).length;
      setStatus("초안을 대기함에서 제거했습니다.", false);
      render();
    } catch (err) {
      setStatus("초안 삭제 실패: " + err.message, true);
    }
  }

  async function runMessageCopilot(msg, useAi) {
    if (!msg) return;
    state.drawerOpen = true;
    state.drawerTab = "copilot";
    state.copilotLoading = true;
    state.copilotError = "";
    render();
    try {
      const data = await apiJson("/hub/api/briefing/message-copilot", {
        method: "POST",
        body: JSON.stringify({ msg_id: msg.id, use_ai: Boolean(useAi) }),
      });
      state.copilotResult = data.result || null;
      state.copilotLoading = false;
      render();
    } catch (err) {
      state.copilotLoading = false;
      state.copilotError = err.message || "메시지 해독 실패";
      render();
    }
  }

  async function loadBootstrap() {
    state.loading = true;
    resolveInitialView();
    render();
    try {
      const data = await apiJson("/hub/api/bootstrap");
      state.platforms = data.platforms || [];
      state.rooms = data.rooms || [];
      state.departments = data.departments || [];
      state.packets = data.packets || [];
      state.irisLiveOk = Boolean(data.iris_live_ok);
      state.briefingMeta = data.briefing_meta || state.briefingMeta;
      state.briefingSelfRoom = (state.briefingMeta && state.briefingMeta.self_room) || state.briefingSelfRoom;
      state.activeRoomId = data.active_room_id || (state.rooms[0] ? state.rooms[0].room_id : "");
      if (state.activeRoomId) {
        state.messagesByRoom[state.activeRoomId] = data.messages || [];
      }
      state.loading = false;
      render();
      if (state.mainView === "briefing") {
        loadBriefing(false);
      }
      startPolling();
    } catch (err) {
      state.loading = false;
      setStatus("초기화 실패: " + err.message, true);
      render();
    }
  }

  async function selectRoom(roomId, isSecondary, forceRefresh) {
    if (!roomId) return;
    state.mainView = "chat";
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
      if (state.mainView === "briefing") {
        await refreshBriefing(true, false, false, true);
      } else {
        render();
      }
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
      if (data.briefing_meta) {
        state.briefingMeta = data.briefing_meta;
        state.briefingIsStale = Boolean(data.briefing_meta.is_stale);
        if (data.briefing_meta.self_room) {
          state.briefingSelfRoom = data.briefing_meta.self_room;
        }
      }
      const c1 = mergeMessages(state.activeRoomId, data.messages || []);
      const c2 = mergeMessages(state.secondaryRoomId, data.secondary_messages || []);
      // Zero-KRW automatic live refresh when user is watching the Executive Briefing and new messages land
      const nowMs = Date.now();
      if (
        state.mainView === "briefing" &&
        state.briefingIsStale &&
        !state.briefingRefreshing &&
        nowMs - state.lastAutoRefreshMs > 20000
      ) {
        state.lastAutoRefreshMs = nowMs;
        refreshBriefing(false, false, false, true);
        return;
      }
      if (c1 || c2) {
        render();
      } else {
        syncSidebarNav();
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
        state.briefingIsStale = true;
        state.briefingMeta.is_stale = true;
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
    hd.appendChild(el("h2", "mhub-dialog__title", "데이터 지도 자료 찾기 (사내 공유 문서 전용)"));
    const closeBtn = el("button", "mhub-btn mhub-btn--quiet", "닫기");
    closeBtn.type = "button";
    closeBtn.addEventListener("click", function () { dlg.close(); });
    hd.appendChild(closeBtn);
    dlg.appendChild(hd);

    dlg.appendChild(el("p", "mhub-card__sub", "개인 참고 자료실 및 비공개 문서는 외부 유출 방지를 위해 자동 제외됩니다."));

    const searchRow = el("div", "mhub-composer__row");
    const sIn = el("input", "mhub-input");
    sIn.type = "search";
    sIn.placeholder = "검색어 (예: 기공료, AI PoC, 상표)";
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

  function renderCitationChips(citations) {
    const list = Array.isArray(citations) ? citations : [];
    if (list.length === 0) return null;
    const wrap = el("div", "mhub-cite-list");
    wrap.setAttribute("aria-label", "연결된 사내 근거 문서");
    list.forEach(function (c) {
      const chip = el("div", "mhub-cite-chip");
      const openLink = el("a", "mhub-cite-chip__main");
      openLink.href = c.open_url || ("/atlas/?asset=" + encodeURIComponent(c.asset_public_id || ""));
      openLink.target = "_blank";
      openLink.rel = "noopener noreferrer";
      openLink.title = (c.match_reason ? c.match_reason + " · " : "") + (c.snippet || c.title || "");
      openLink.appendChild(el("span", "mhub-cite-tag", c.source_label || "노션"));
      openLink.appendChild(el("span", "mhub-cite-title", c.title || "근거 문서"));
      chip.appendChild(openLink);
      if (c.external_url) {
        const ext = el("a", "mhub-cite-ext", "원본 ↗");
        ext.href = c.external_url;
        ext.target = "_blank";
        ext.rel = "noopener noreferrer";
        ext.setAttribute("aria-label", (c.title || "문서") + " 외부 원본 열기");
        chip.appendChild(ext);
      }
      wrap.appendChild(chip);
    });
    return wrap;
  }

  function renderBriefingOverview(payload) {
    const body = el("div", "mhub-brief-body");
    const kpi = payload.kpi || {};

    // 1. Compact KPI strip
    const kpiGrid = el("div", "mhub-kpi-grid");
    [
      {
        label: "대표 결정 필요",
        val: String(kpi.pending_decisions || 0) + "건",
        sub: (kpi.overdue_decisions || 0) > 0 ? "마감 경과 " + kpi.overdue_decisions + "건 포함" : "미결정 안건 기준",
        tone: (kpi.overdue_decisions || 0) > 0 ? "danger" : ((kpi.pending_decisions || 0) > 0 ? "warn" : "ok"),
      },
      {
        label: "다가오는 일정 · 마감",
        val: String(kpi.upcoming_schedules || 0) + "건",
        sub: "대면 보고 · 데이터 회의",
        tone: "info",
      },
      {
        label: "감시 중 즐겨찾기 방",
        val: String(kpi.active_rooms || 0) + "개",
        sub: "메시지 " + (payload.total_messages_analyzed || 0) + "건 분석",
        tone: "neutral",
      },
      {
        label: "연결된 노션 · 시트 출처",
        val: String(kpi.linked_sources || 0) + "건",
        sub: "사내 공유 문서 전용",
        tone: "ok",
      },
    ].forEach(function (k) {
      const card = el("div", "mhub-kpi-card mhub-kpi-card--" + k.tone);
      card.appendChild(el("span", "mhub-kpi-card__label", k.label));
      card.appendChild(el("strong", "mhub-kpi-card__val", k.val));
      card.appendChild(el("span", "mhub-kpi-card__sub", k.sub));
      kpiGrid.appendChild(card);
    });
    body.appendChild(kpiGrid);

    // 2. Decision Inbox
    const decSec = el("section", "mhub-brief-section");
    const decHead = el("div", "mhub-brief-section__head");
    decHead.appendChild(el("h3", "mhub-brief-section__title", "대표 결정 필요 · 컨펌 현황"));
    decHead.appendChild(el("span", "mhub-brief-section__meta", "미결정 · 마감 경과 항목을 상단에 정렬"));
    decSec.appendChild(decHead);

    const decisions = payload.decisions || [];
    if (decisions.length === 0) {
      decSec.appendChild(el("div", "mhub-state-box", "현재 즐겨찾기 대화방에서 감지된 미결정 항목이 없습니다."));
    } else {
      const decList = el("div", "mhub-dec-list");
      decisions.forEach(function (d) {
        const card = el("article", "mhub-dec-card mhub-dec-card--" + (d.status || "pending"));
        const top = el("div", "mhub-dec-card__top");
        const badges = el("div", "mhub-dec-card__badges");
        const stLabel =
          d.status === "overdue"
            ? "마감 경과"
            : (d.status === "confirmed"
              ? "컨펌됨"
              : (d.status === "resolved" ? "정리됨" : "결정 필요"));
        badges.appendChild(el("span", "mhub-pill mhub-pill--" + (d.status || "pending"), stLabel));
        badges.appendChild(el("span", "mhub-pill mhub-pill--neutral", d.room_name));
        if ((d.repeat_count || 1) > 1 && (d.status === "overdue" || d.status === "pending")) {
          badges.appendChild(el("span", "mhub-pill mhub-pill--warn", d.repeat_count + "회 반복 보고"));
        }
        top.appendChild(badges);
        top.appendChild(el("span", "mhub-card__sub", (d.sender || "") + " · " + (d.seen_at_kst || "")));
        card.appendChild(top);

        card.appendChild(el("h4", "mhub-dec-card__title", d.title || "결정 요청"));
        if (d.summary) {
          card.appendChild(el("p", "mhub-dec-card__summary", d.summary));
        }

        const factsRow = el("div", "mhub-dec-card__facts");
        if (d.total_amount_label) {
          factsRow.appendChild(el("span", "mhub-fact-tag mhub-fact-tag--money", d.total_amount_label));
        } else if (Array.isArray(d.amounts) && d.amounts.length > 0) {
          factsRow.appendChild(el("span", "mhub-fact-tag mhub-fact-tag--money", d.amounts.slice(0, 2).join(" · ")));
        }
        if (d.deadline_short || d.deadline_text) {
          factsRow.appendChild(el("span", "mhub-fact-tag", "마감: " + (d.deadline_short || d.deadline_text)));
        }
        if (d.recommendation) {
          factsRow.appendChild(el("span", "mhub-fact-tag mhub-fact-tag--ok", "권고: " + d.recommendation));
        } else if (d.options_brief) {
          factsRow.appendChild(el("span", "mhub-fact-tag", "선택: " + d.options_brief));
        }
        if (d.confirmed_note) {
          factsRow.appendChild(el("span", "mhub-fact-tag mhub-fact-tag--ok", d.confirmed_note));
        }
        if (factsRow.childNodes.length > 0) card.appendChild(factsRow);

        if ((d.status === "overdue" || d.status === "pending") && Array.isArray(d.missing_info) && d.missing_info.length > 0) {
          const missRow = el("div", "mhub-miss-row");
          missRow.appendChild(el("span", "mhub-miss-label", "보강 포인트:"));
          d.missing_info.forEach(function (mi) {
            missRow.appendChild(el("span", "mhub-miss-chip", mi));
          });
          card.appendChild(missRow);
        }

        const citeEl = renderCitationChips(d.citations);
        if (citeEl) card.appendChild(citeEl);

        const acts = el("div", "mhub-dec-card__actions");
        const openRoomBtn = el("button", "mhub-btn mhub-btn--quiet mhub-btn--sm", "방 바로 열기");
        openRoomBtn.type = "button";
        openRoomBtn.addEventListener("click", function () { selectRoom(d.room_id, false, false); });
        acts.appendChild(openRoomBtn);

        const selfBtn = el("button", "mhub-btn mhub-btn--quiet mhub-btn--sm", "나와의 채팅으로 받기");
        selfBtn.type = "button";
        selfBtn.addEventListener("click", function () {
          sendToSelfChat({
            title: "[결정 요약] " + d.title,
            body_text: d.ceo_brief_draft,
            draft_kind: "report_supplement",
            target_room_id: d.room_id,
            target_room_name: d.room_name,
            source_msg_id: d.source_msg_id,
            citations: d.citations || [],
          });
        });
        acts.appendChild(selfBtn);

        const saveSuppBtn = el("button", "mhub-btn mhub-btn--quiet mhub-btn--sm", "보완 초안 → 승인함");
        saveSuppBtn.type = "button";
        saveSuppBtn.addEventListener("click", function () {
          saveToDraftQueue({
            title: "[대표 보고 보완] " + d.title,
            body_text: d.ceo_brief_draft,
            draft_kind: "report_supplement",
            target_room_id: d.room_id,
            target_room_name: d.room_name,
            source_msg_id: d.source_msg_id,
            citations: d.citations || [],
            openDrafts: false,
          });
        });
        acts.appendChild(saveSuppBtn);

        const askBtn = el("button", "mhub-btn mhub-btn--quiet mhub-btn--sm", "담당자 확인 질문");
        askBtn.type = "button";
        askBtn.addEventListener("click", function () {
          saveToDraftQueue({
            title: "[담당자 확인] " + d.title,
            body_text: d.staff_followup_draft,
            draft_kind: "staff_followup",
            target_room_id: d.room_id,
            target_room_name: d.room_name,
            source_msg_id: d.source_msg_id,
            citations: d.citations || [],
            openDrafts: true,
          });
        });
        acts.appendChild(askBtn);

        const copyBtn = el("button", "mhub-btn mhub-btn--quiet mhub-btn--sm", "요약 복사");
        copyBtn.type = "button";
        copyBtn.addEventListener("click", function () { copyToClipboard(d.ceo_brief_draft, "결정 요약"); });
        acts.appendChild(copyBtn);

        card.appendChild(acts);
        decList.appendChild(card);
      });
      decSec.appendChild(decList);
    }
    body.appendChild(decSec);

    // 3. Two-column middle row: Schedules + Marketing/Ops Signals
    const twoCol = el("div", "mhub-brief-twocol");

    const schSec = el("section", "mhub-brief-section");
    const schHead = el("div", "mhub-brief-section__head");
    schHead.appendChild(el("h3", "mhub-brief-section__title", "다가오는 대면 일정 · 마감"));
    schSec.appendChild(schHead);
    const schedules = payload.schedules || [];
    if (schedules.length === 0) {
      schSec.appendChild(el("div", "mhub-state-box", "감지된 예정 대면 일정이 없습니다."));
    } else {
      schedules.forEach(function (s) {
        const sc = el("article", "mhub-card");
        const st = el("div", "mhub-dec-card__top");
        st.appendChild(el("span", "mhub-pill mhub-pill--neutral", s.room_name));
        st.appendChild(el("span", "mhub-fact-tag", s.when_text || "일정 확인"));
        sc.appendChild(st);
        sc.appendChild(el("h4", "mhub-card__title", s.title));
        if (s.location) sc.appendChild(el("p", "mhub-card__sub", "장소: " + s.location));
        if (s.attendees) sc.appendChild(el("p", "mhub-card__sub", "참석: " + s.attendees));
        const citeEl = renderCitationChips(s.citations);
        if (citeEl) sc.appendChild(citeEl);
        const sActs = el("div", "mhub-dec-card__actions");
        const goBtn = el("button", "mhub-btn mhub-btn--quiet mhub-btn--sm", "방 열기");
        goBtn.type = "button";
        goBtn.addEventListener("click", function () { selectRoom(s.room_id, false, false); });
        sActs.appendChild(goBtn);
        sc.appendChild(sActs);
        schSec.appendChild(sc);
      });
    }
    twoCol.appendChild(schSec);

    const sigSec = el("section", "mhub-brief-section");
    const sigHead = el("div", "mhub-brief-section__head");
    sigHead.appendChild(el("h3", "mhub-brief-section__title", "마케팅 · 운영 핵심 변동"));
    sigHead.appendChild(el("span", "mhub-brief-section__meta", "시간대별 반복 순위 보고 자동 압축"));
    sigSec.appendChild(sigHead);
    const signals = payload.marketing_signals || [];
    if (signals.length === 0) {
      sigSec.appendChild(el("div", "mhub-state-box", "집계된 지표·대표 지시 사항이 없습니다."));
    } else {
      signals.forEach(function (sig) {
        const sc = el("article", "mhub-card mhub-signal-card mhub-signal-card--" + (sig.status_tone || "info"));
        const st = el("div", "mhub-dec-card__top");
        st.appendChild(el("span", "mhub-pill mhub-pill--neutral", sig.room_name));
        st.appendChild(el("span", "mhub-card__sub", sig.time_kst || ""));
        sc.appendChild(st);
        sc.appendChild(el("h4", "mhub-card__title", sig.title));
        sc.appendChild(el("p", "mhub-card__sub", sig.detail));
        sigSec.appendChild(sc);
      });
    }
    twoCol.appendChild(sigSec);
    body.appendChild(twoCol);

    // 4. Ongoing / Stalled Watch items with Notion/Sheets citations
    const watch = payload.watch_items || [];
    if (watch.length > 0) {
      const wSec = el("section", "mhub-brief-section");
      const wHead = el("div", "mhub-brief-section__head");
      wHead.appendChild(el("h3", "mhub-brief-section__title", "진행 · 정체 확인 항목 (현황 보고 · QA)"));
      wHead.appendChild(el("span", "mhub-brief-section__meta", watch.length + "건 · 노션/시트 자동 연결"));
      wSec.appendChild(wHead);

      const wGrid = el("div", "mhub-watch-grid");
      watch.forEach(function (w) {
        const wc = el("article", "mhub-card");
        const wt = el("div", "mhub-dec-card__top");
        wt.appendChild(el("span", "mhub-pill mhub-pill--neutral", w.room_name));
        wt.appendChild(el("span", "mhub-card__sub", (w.sender || "") + " · " + (w.time_kst || "")));
        wc.appendChild(wt);
        wc.appendChild(el("h4", "mhub-card__title", w.title));
        wc.appendChild(el("p", "mhub-card__sub", w.detail));
        const citeEl = renderCitationChips(w.citations);
        if (citeEl) wc.appendChild(citeEl);
        wGrid.appendChild(wc);
      });
      wSec.appendChild(wGrid);
      body.appendChild(wSec);
    }

    return body;
  }

  function renderBriefingRooms(payload) {
    const body = el("div", "mhub-brief-body");
    const cards = payload.room_summaries || [];
    if (cards.length === 0) {
      body.appendChild(el("div", "mhub-state-box", "즐겨찾기(★)로 지정된 대화방이 없습니다. 대화방 목록에서 ★를 눌러 브리핑 대상 방을 지정하세요."));
      return body;
    }
    const grid = el("div", "mhub-room-brief-grid");
    cards.forEach(function (rc) {
      const card = el("article", "mhub-room-brief-card mhub-room-brief-card--" + (rc.status_level || "calm"));
      const head = el("div", "mhub-dec-card__top");
      const left = el("div", "mhub-dec-card__badges");
      left.appendChild(
        el(
          "span",
          "mhub-plat-tag " + (rc.platform === "telegram" ? "mhub-plat-tag--telegram" : "mhub-plat-tag--kakao"),
          rc.platform === "telegram" ? "TG" : "카톡"
        )
      );
      left.appendChild(el("h3", "mhub-room-brief-card__title", rc.room_name + (rc.member_count > 0 ? " (" + rc.member_count + ")" : "")));
      head.appendChild(left);
      const stCls = rc.status_level === "action" ? "pending" : (rc.status_level === "watch" ? "warn" : "confirmed");
      head.appendChild(el("span", "mhub-pill mhub-pill--" + stCls, rc.status_label || "정상"));
      card.appendChild(head);

      card.appendChild(el("p", "mhub-card__sub", "최근 활동 " + (rc.last_activity_kst || "-") + " · 분석 메시지 " + (rc.message_count || 0) + "건"));
      card.appendChild(el("p", "mhub-room-brief-card__oneliner", rc.one_liner || ""));

      const hls = rc.highlights || [];
      if (hls.length > 0) {
        const ul = el("ul", "mhub-hl-list");
        hls.forEach(function (h) {
          const li = el("li", "mhub-hl-item");
          li.appendChild(el("span", "mhub-hl-tag", h.kind || "현황"));
          li.appendChild(el("span", "mhub-hl-text", h.text || ""));
          li.appendChild(el("span", "mhub-hl-time", h.time_kst || ""));
          ul.appendChild(li);
        });
        card.appendChild(ul);
      }

      const citeEl = renderCitationChips(rc.citations);
      if (citeEl) {
        card.appendChild(el("span", "mhub-section-label", "연결된 노션 · 시트 근거"));
        card.appendChild(citeEl);
      }

      const acts = el("div", "mhub-dec-card__actions");
      const openBtn = el("button", "mhub-btn mhub-btn--quiet mhub-btn--sm mhub-btn--accent-outline", "방 바로 열기");
      openBtn.type = "button";
      openBtn.addEventListener("click", function () { selectRoom(rc.room_id, false, false); });
      acts.appendChild(openBtn);

      const selfBtn = el("button", "mhub-btn mhub-btn--quiet mhub-btn--sm", "나와의 채팅으로 받기");
      selfBtn.type = "button";
      selfBtn.addEventListener("click", function () {
        sendToSelfChat({
          title: "[" + rc.room_name + "] 방별 요약",
          body_text: rc.report_supplement_draft,
          draft_kind: "report_supplement",
          target_room_id: rc.room_id,
          target_room_name: rc.room_name,
          citations: rc.citations || [],
        });
      });
      acts.appendChild(selfBtn);

      const draftBtn = el("button", "mhub-btn mhub-btn--quiet mhub-btn--sm", "보완 초안 → 승인함");
      draftBtn.type = "button";
      draftBtn.addEventListener("click", function () {
        saveToDraftQueue({
          title: "[" + rc.room_name + "] 보강 보고 초안",
          body_text: rc.report_supplement_draft,
          draft_kind: "report_supplement",
          target_room_id: rc.room_id,
          target_room_name: rc.room_name,
          citations: rc.citations || [],
          openDrafts: true,
        });
      });
      acts.appendChild(draftBtn);

      const askBtn = el("button", "mhub-btn mhub-btn--quiet mhub-btn--sm", "담당자 질문 복사");
      askBtn.type = "button";
      askBtn.addEventListener("click", function () {
        copyToClipboard(rc.staff_followup_draft, rc.room_name + " 담당자 질문");
      });
      acts.appendChild(askBtn);

      card.appendChild(acts);
      grid.appendChild(card);
    });
    body.appendChild(grid);
    return body;
  }

  function renderDraftQueueView() {
    const body = el("div", "mhub-brief-body");
    const notice = el("div", "mhub-safety-banner");
    const selfLabel = state.briefingSelfRoom
      ? state.briefingSelfRoom.room_name + " (연결됨)"
      : "나와의 채팅 미감지 (대화방 동기화 필요)";
    notice.appendChild(
      el(
        "strong",
        "",
        "안전 발송 원칙 (사람 승인 필수): 외부·회사·대표 방으로는 절대 자동 발송되지 않습니다."
      )
    );
    notice.appendChild(
      el(
        "p",
        "mhub-card__sub",
        "먼저 '" + selfLabel + "'으로 받아 카톡에서 검토하거나 복사한 뒤, 실제 전송이 필요할 때만 [승인 및 대상 방 전송]을 누르세요."
      )
    );
    body.appendChild(notice);

    if (state.drafts.length === 0) {
      body.appendChild(
        el(
          "div",
          "mhub-state-box",
          "승인 대기 중인 초안이 없습니다. 전체 요약·방별 요약이나 대화방 말풍선의 [해독 · 초안]에서 초안을 저장하세요."
        )
      );
      return body;
    }

    const list = el("div", "mhub-dec-list");
    state.drafts.forEach(function (d) {
      const card = el("article", "mhub-card mhub-draft-card");
      const top = el("div", "mhub-dec-card__top");
      const badges = el("div", "mhub-dec-card__badges");
      const stTxt =
        d.status === "approved_sent"
          ? "승인 전송 완료"
          : (d.status === "sent_self" ? "나와의 채팅 발송됨" : "승인 대기");
      const stTone =
        d.status === "approved_sent" ? "confirmed" : (d.status === "sent_self" ? "warn" : "pending");
      badges.appendChild(el("span", "mhub-pill mhub-pill--" + stTone, stTxt));
      badges.appendChild(el("strong", "mhub-card__title", d.title || "초안"));
      top.appendChild(badges);
      top.appendChild(el("span", "mhub-card__sub", formatShortTime(0, d.updated_at)));
      card.appendChild(top);

      const targetRow = el("div", "mhub-draft-target");
      targetRow.appendChild(el("label", "mhub-card__sub", "전송 대상 대화방:"));
      const sel = el("select", "mhub-input mhub-draft-select");
      const optEmpty = el("option", "", "대상 대화방 선택 (나와의 채팅·복사만 쓸 경우 비워두기)");
      optEmpty.value = "";
      sel.appendChild(optEmpty);
      const favsFirst = state.rooms.slice().sort(function (a, b) {
        return Number(b.is_favorite) - Number(a.is_favorite);
      });
      favsFirst.slice(0, 40).forEach(function (r) {
        const o = el("option", "", (r.is_favorite ? "★ " : "") + r.room_name);
        o.value = r.room_id;
        if (r.room_id === d.target_room_id) o.selected = true;
        sel.appendChild(o);
      });
      if (d.status === "approved_sent") sel.disabled = true;
      targetRow.appendChild(sel);
      card.appendChild(targetRow);

      const ta = el("textarea", "mhub-textarea mhub-draft-textarea");
      ta.rows = 5;
      ta.value = d.body_text || "";
      if (d.status === "approved_sent") ta.readOnly = true;
      card.appendChild(ta);

      const citeEl = renderCitationChips(d.sources_json);
      if (citeEl) card.appendChild(citeEl);

      const acts = el("div", "mhub-dec-card__actions");
      const selfBtn = el("button", "mhub-btn mhub-btn--quiet mhub-btn--sm", "나와의 채팅으로 받기");
      selfBtn.type = "button";
      selfBtn.addEventListener("click", function () { sendDraftSelf(d, ta.value); });
      acts.appendChild(selfBtn);

      const copyBtn = el("button", "mhub-btn mhub-btn--quiet mhub-btn--sm", "복사");
      copyBtn.type = "button";
      copyBtn.addEventListener("click", function () { copyToClipboard(ta.value, "초안 본문"); });
      acts.appendChild(copyBtn);

      if (d.status !== "approved_sent") {
        const saveBtn = el("button", "mhub-btn mhub-btn--quiet mhub-btn--sm", "수정 저장");
        saveBtn.type = "button";
        saveBtn.addEventListener("click", function () { saveDraftEdit(d, sel.value, ta.value); });
        acts.appendChild(saveBtn);

        const approveBtn = el("button", "mhub-btn mhub-btn--sm", "승인 및 대상 방 전송");
        approveBtn.type = "button";
        approveBtn.addEventListener("click", function () { approveSendDraft(d, sel.value, ta.value); });
        acts.appendChild(approveBtn);
      }

      const delBtn = el("button", "mhub-btn mhub-btn--quiet mhub-btn--sm", "삭제");
      delBtn.type = "button";
      delBtn.addEventListener("click", function () { dismissDraft(d); });
      acts.appendChild(delBtn);

      card.appendChild(acts);
      list.appendChild(card);
    });
    body.appendChild(list);
    return body;
  }

  function renderBriefingDashboard() {
    const wrap = el("section", "mhub-brief");
    wrap.setAttribute("aria-label", "실시간 대표 브리핑 대시보드");

    const snap = state.briefingSnapshot;
    const payload = (snap && snap.briefing_json) || null;

    // Header
    const head = el("header", "mhub-brief__head");
    const headLeft = el("div", "mhub-brief__title-col");
    const titleRow = el("div", "mhub-brief__title-row");
    titleRow.appendChild(el("h2", "mhub-brief__title", "실시간 대표 브리핑"));
    const livePill = el(
      "span",
      "mhub-pill " + (state.briefingIsStale ? "mhub-pill--warn" : "mhub-pill--confirmed"),
      state.briefingRefreshing
        ? "갱신 중…"
        : (state.briefingIsStale ? "새 메시지 감지 · 갱신 필요" : "실시간 최신")
    );
    titleRow.appendChild(livePill);
    headLeft.appendChild(titleRow);

    const favNames = (state.briefingFavoriteRooms || []).map(function (r) { return r.room_name; });
    const subTxt = payload
      ? (payload.headline || "") + (payload.generated_at_kst ? " · " + payload.generated_at_kst : "")
      : "즐겨찾기 방(" + favNames.length + "개)의 결정·일정·현황과 사내 노션/시트 근거를 실시간으로 요약합니다.";
    headLeft.appendChild(el("p", "mhub-brief__sub", subTxt));
    head.appendChild(headLeft);

    const actions = el("div", "mhub-brief__actions");
    if (payload && payload.ceo_digest_text) {
      const copyDigestBtn = el("button", "mhub-btn mhub-btn--quiet", "1장 요약 복사");
      copyDigestBtn.type = "button";
      copyDigestBtn.addEventListener("click", function () {
        copyToClipboard(payload.ceo_digest_text, "대표 브리핑 1장 요약");
      });
      actions.appendChild(copyDigestBtn);

      const selfDigestBtn = el("button", "mhub-btn mhub-btn--quiet", "나와의 채팅으로 받기");
      selfDigestBtn.type = "button";
      selfDigestBtn.addEventListener("click", function () {
        sendToSelfChat({
          title: "실시간 대표 브리핑 (" + (payload.generated_at_kst || "") + ")",
          body_text: payload.ceo_digest_text,
          draft_kind: "ceo_digest",
          citations: (payload.all_citations || []).slice(0, 5),
        });
      });
      actions.appendChild(selfDigestBtn);
    }

    if (state.briefingGeminiAvailable) {
      const aiBtn = el("button", "mhub-btn mhub-btn--quiet", "✦ AI 심층 정리");
      aiBtn.type = "button";
      aiBtn.disabled = state.briefingRefreshing;
      aiBtn.addEventListener("click", function () { refreshBriefing(true, true, true, false); });
      actions.appendChild(aiBtn);
    }

    const refBtn = el("button", "mhub-btn", state.briefingRefreshing ? "갱신 중…" : "↻ 실시간 갱신");
    refBtn.type = "button";
    refBtn.disabled = state.briefingRefreshing;
    refBtn.setAttribute("aria-busy", state.briefingRefreshing ? "true" : "false");
    refBtn.addEventListener("click", function () { refreshBriefing(true, false, false, false); });
    actions.appendChild(refBtn);
    head.appendChild(actions);
    wrap.appendChild(head);

    // Sub-tabs + monitored favorite rooms strip
    const navBar = el("div", "mhub-brief__nav");
    const seg = el("div", "mhub-brief__tabs");
    seg.setAttribute("role", "tablist");
    const roomCount = payload && Array.isArray(payload.room_summaries)
      ? payload.room_summaries.length
      : state.briefingFavoriteRooms.length;
    const pendingDraftsCount = state.drafts.filter(function (d) {
      return d.status === "pending" || d.status === "sent_self";
    }).length;
    [
      { id: "overview", label: "전체 요약" },
      { id: "rooms", label: "방별 요약 (" + roomCount + ")" },
      { id: "drafts", label: "승인 대기함 (" + pendingDraftsCount + ")" },
    ].forEach(function (t) {
      const b = el("button", "mhub-chip-btn", t.label);
      b.type = "button";
      b.setAttribute("role", "tab");
      b.setAttribute("aria-pressed", state.briefingTab === t.id ? "true" : "false");
      b.setAttribute("aria-selected", state.briefingTab === t.id ? "true" : "false");
      b.addEventListener("click", function () {
        state.briefingTab = t.id;
        render();
      });
      seg.appendChild(b);
    });
    navBar.appendChild(seg);

    if (favNames.length > 0) {
      const favStrip = el("div", "mhub-fav-strip");
      favStrip.appendChild(el("span", "mhub-card__sub", "대상 즐겨찾기:"));
      state.briefingFavoriteRooms.forEach(function (fr) {
        const fb = el("button", "mhub-tiny-chip", "★ " + fr.room_name);
        fb.type = "button";
        fb.addEventListener("click", function () { selectRoom(fr.room_id, false, false); });
        favStrip.appendChild(fb);
      });
      navBar.appendChild(favStrip);
    }
    wrap.appendChild(navBar);

    // Main content (Loading / Error / Empty / Data)
    const scrollArea = el("div", "mhub-brief__scroll");
    if (state.briefingLoading && !payload) {
      scrollArea.appendChild(el("div", "mhub-state-box", "즐겨찾기 방 대화와 사내 노션·시트 근거를 불러오는 중입니다…"));
    } else if (state.briefingError && !payload) {
      const errBox = el("div", "mhub-state-box");
      errBox.appendChild(el("p", "", "브리핑 불러오기 실패: " + state.briefingError));
      const retry = el("button", "mhub-btn mhub-btn--quiet", "다시 시도");
      retry.type = "button";
      retry.addEventListener("click", function () { loadBriefing(false); });
      errBox.appendChild(retry);
      scrollArea.appendChild(errBox);
    } else if (state.briefingTab === "drafts") {
      scrollArea.appendChild(renderDraftQueueView());
    } else if (!payload) {
      scrollArea.appendChild(el("div", "mhub-state-box", "아직 생성된 브리핑이 없습니다. 상단 [실시간 갱신]을 눌러 주세요."));
    } else if (state.briefingTab === "rooms") {
      scrollArea.appendChild(renderBriefingRooms(payload));
    } else {
      scrollArea.appendChild(renderBriefingOverview(payload));
    }
    wrap.appendChild(scrollArea);
    return wrap;
  }

  function renderRail() {
    const rail = el("nav", "mhub-rail");
    rail.setAttribute("aria-label", "메신저 플랫폼 전환");

    const top = el("div", "mhub-rail__group");

    const briefBtn = el("button", "mhub-rail-btn");
    briefBtn.type = "button";
    briefBtn.setAttribute("aria-pressed", state.mainView === "briefing" ? "true" : "false");
    briefBtn.appendChild(el("span", "mhub-rail-btn__code", "✦"));
    briefBtn.appendChild(el("span", "mhub-rail-btn__label", "브리핑"));
    const pend = Number((state.briefingMeta && state.briefingMeta.pending_decisions) || 0);
    if (pend > 0) {
      briefBtn.appendChild(el("span", "mhub-rail-badge", String(pend)));
    }
    briefBtn.addEventListener("click", function () {
      state.mainView = "briefing";
      state.briefingTab = "overview";
      if (!state.briefingSnapshot) loadBriefing(false);
      else render();
    });
    top.appendChild(briefBtn);

    [
      { id: "all", code: "ALL", label: "전체" },
      { id: "kakao", code: "카톡", label: "Iris" },
      { id: "telegram", code: "TG", label: "텔레그램" },
    ].forEach(function (item) {
      const b = el("button", "mhub-rail-btn");
      b.type = "button";
      b.setAttribute("aria-pressed", state.mainView === "chat" && state.platformFilter === item.id ? "true" : "false");
      b.appendChild(el("span", "mhub-rail-btn__code", item.code));
      b.appendChild(el("span", "mhub-rail-btn__label", item.label));
      const unread = unreadForPlatform(item.id);
      if (unread > 0) {
        b.appendChild(el("span", "mhub-rail-badge", unread > 99 ? "99+" : String(unread)));
      }
      b.addEventListener("click", function () {
        state.mainView = "chat";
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
      const drawerBtn = el("button", "mhub-btn mhub-btn--quiet", state.drawerOpen ? "패널 숨김" : "자료 · AI");
      drawerBtn.type = "button";
      drawerBtn.addEventListener("click", function () {
        state.drawerOpen = !state.drawerOpen;
        render();
      });
      tools.appendChild(drawerBtn);
    }
    head.appendChild(tools);
    pane.appendChild(head);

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
        const pinBtn = el("button", "mhub-tiny-btn", m.is_pinned ? "핀 해제" : "핀");
        pinBtn.type = "button";
        pinBtn.addEventListener("click", function () { togglePin(m); });
        acts.appendChild(pinBtn);

        if (!isSecondary && (m.body || "").trim().length >= 6) {
          const copBtn = el("button", "mhub-tiny-btn mhub-tiny-btn--accent", "✦ 해독 · 초안");
          copBtn.type = "button";
          copBtn.addEventListener("click", function () { runMessageCopilot(m, false); });
          acts.appendChild(copBtn);
        }
        box.appendChild(acts);

        timeline.appendChild(box);
      });
    }
    pane.appendChild(timeline);

    const comp = el("div", "mhub-composer");
    const ta = el("textarea", "mhub-textarea");
    if (!isSecondary) ta.id = "mhub-primary-composer";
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

    const attBtn = el("button", "mhub-btn mhub-btn--quiet", "파일");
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

    setTimeout(function () {
      timeline.scrollTop = timeline.scrollHeight;
    }, 0);

    return pane;
  }

  function renderCopilotDrawerBody(body) {
    if (state.copilotLoading) {
      body.appendChild(el("div", "mhub-state-box", "메시지와 사내 노션·시트 근거를 대조해 해독 중입니다…"));
      return;
    }
    if (state.copilotError) {
      body.appendChild(el("div", "mhub-state-box", "해독 오류: " + state.copilotError));
      return;
    }
    const r = state.copilotResult;
    if (!r) {
      body.appendChild(
        el(
          "div",
          "mhub-state-box",
          "대화 말풍선 아래 [✦ 해독 · 초안]을 누르면 관련 노션·시트 근거를 찾아 대표 보고 보완 초안과 담당자 질문을 만들어 드립니다."
        )
      );
      return;
    }

    const headCard = el("div", "mhub-card");
    const ht = el("div", "mhub-dec-card__top");
    ht.appendChild(el("strong", "mhub-card__title", "대표 관점 쉬운 해독"));
    ht.appendChild(el("span", "mhub-card__sub", (r.sender || "") + " · " + (r.time_kst || "")));
    headCard.appendChild(ht);
    headCard.appendChild(el("p", "mhub-dec-card__summary", r.plain_translation || ""));
    if (state.briefingGeminiAvailable && r.ai_mode !== "gemini_hybrid") {
      const deepBtn = el("button", "mhub-btn mhub-btn--quiet mhub-btn--sm", "✦ AI 심층 해독");
      deepBtn.type = "button";
      deepBtn.addEventListener("click", function () {
        runMessageCopilot({ id: r.msg_id }, true);
      });
      headCard.appendChild(deepBtn);
    }
    body.appendChild(headCard);

    if (Array.isArray(r.detected_facts) && r.detected_facts.length > 0) {
      const fc = el("div", "mhub-card");
      fc.appendChild(el("strong", "mhub-card__title", "교차 확인된 사실 · 금액"));
      r.detected_facts.forEach(function (f) {
        fc.appendChild(el("p", "mhub-card__sub", "• " + f));
      });
      body.appendChild(fc);
    }

    if (Array.isArray(r.missing_info) && r.missing_info.length > 0) {
      const mc = el("div", "mhub-card");
      mc.appendChild(el("strong", "mhub-card__title", "빠진 정보 (보강 필요)"));
      r.missing_info.forEach(function (m) {
        mc.appendChild(el("span", "mhub-miss-chip", m));
      });
      body.appendChild(mc);
    }

    if (Array.isArray(r.expected_ceo_questions) && r.expected_ceo_questions.length > 0) {
      const qc = el("div", "mhub-card");
      qc.appendChild(el("strong", "mhub-card__title", "대표님 예상 질문"));
      r.expected_ceo_questions.forEach(function (q) {
        qc.appendChild(el("p", "mhub-card__sub", "• " + q));
      });
      body.appendChild(qc);
    }

    const citeEl = renderCitationChips(r.citations);
    if (citeEl) {
      const cc = el("div", "mhub-card");
      cc.appendChild(el("strong", "mhub-card__title", "연결된 노션 · 시트 근거 (" + r.citations.length + "건)"));
      cc.appendChild(citeEl);
      body.appendChild(cc);
    }

    function appendDraftCard(title, kind, initialText) {
      const dc = el("div", "mhub-card");
      dc.appendChild(el("strong", "mhub-card__title", title));
      const ta = el("textarea", "mhub-textarea");
      ta.rows = 4;
      ta.value = initialText || "";
      dc.appendChild(ta);
      const row = el("div", "mhub-dec-card__actions");

      const selfB = el("button", "mhub-btn mhub-btn--quiet mhub-btn--sm", "나와의 채팅");
      selfB.type = "button";
      selfB.addEventListener("click", function () {
        sendToSelfChat({
          title: "[" + r.room_name + "] " + title,
          body_text: ta.value,
          draft_kind: kind,
          target_room_id: r.room_id,
          target_room_name: r.room_name,
          source_msg_id: r.msg_id,
          citations: r.citations || [],
        });
      });
      row.appendChild(selfB);

      const copyB = el("button", "mhub-btn mhub-btn--quiet mhub-btn--sm", "복사");
      copyB.type = "button";
      copyB.addEventListener("click", function () { copyToClipboard(ta.value, title); });
      row.appendChild(copyB);

      const fillB = el("button", "mhub-btn mhub-btn--quiet mhub-btn--sm", "입력창 채우기");
      fillB.type = "button";
      fillB.addEventListener("click", function () {
        const comp = document.getElementById("mhub-primary-composer");
        if (comp) {
          comp.value = ta.value;
          comp.focus();
          setStatus("하단 입력창에 초안을 채웠습니다. 확인 후 전송하세요.", false);
        }
      });
      row.appendChild(fillB);

      const qB = el("button", "mhub-btn mhub-btn--quiet mhub-btn--sm", "승인함 저장");
      qB.type = "button";
      qB.addEventListener("click", function () {
        saveToDraftQueue({
          title: "[" + r.room_name + "] " + title,
          body_text: ta.value,
          draft_kind: kind,
          target_room_id: r.room_id,
          target_room_name: r.room_name,
          source_msg_id: r.msg_id,
          citations: r.citations || [],
          openDrafts: false,
        });
      });
      row.appendChild(qB);

      dc.appendChild(row);
      body.appendChild(dc);
    }

    appendDraftCard("대표 보고 보완 초안", "report_supplement", r.report_supplement_draft);
    appendDraftCard("담당자 확인 질문 초안", "staff_followup", r.staff_followup_draft);
  }

  function renderDrawer() {
    const drawer = el("aside", "mhub-drawer");
    drawer.setAttribute("aria-label", "컨텍스트 패널");

    const closeRow = el("div", "mhub-drawer__mobile-head");
    closeRow.appendChild(el("strong", "", "자료 · AI 해독 · 메모"));
    const closeDrwBtn = el("button", "mhub-btn mhub-btn--quiet", "닫기");
    closeDrwBtn.type = "button";
    closeDrwBtn.addEventListener("click", function () {
      state.drawerOpen = false;
      render();
    });
    closeRow.appendChild(closeDrwBtn);
    drawer.appendChild(closeRow);

    const tabs = el("div", "mhub-drawer__tabs mhub-drawer__tabs--4");
    [
      { id: "vault", label: "자료함" },
      { id: "copilot", label: "AI 해독" },
      { id: "pins", label: "핀·메모" },
      { id: "packets", label: "패킷" },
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

    if (state.drawerTab === "copilot") {
      renderCopilotDrawerBody(body);
    } else if (state.drawerTab === "vault") {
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
    document.querySelectorAll("[data-hub-view]").forEach(function (btn) {
      const v = btn.getAttribute("data-hub-view");
      const active =
        state.mainView === "briefing" &&
        ((v === "briefing" && state.briefingTab !== "drafts") ||
          (v === "drafts" && state.briefingTab === "drafts"));
      btn.classList.toggle("is-active", active);
      if (active) btn.setAttribute("aria-current", "page");
      else btn.removeAttribute("aria-current");
    });

    const platBtns = document.querySelectorAll("[data-hub-platform]");
    platBtns.forEach(function (btn) {
      const p = btn.getAttribute("data-hub-platform");
      const active = state.mainView === "chat" && state.roomScope === "all" && state.platformFilter === p;
      btn.classList.toggle("is-active", active);
      if (active) btn.setAttribute("aria-current", "page");
      else btn.removeAttribute("aria-current");
    });

    const scopeBtns = document.querySelectorAll("[data-hub-scope]");
    scopeBtns.forEach(function (btn) {
      const sc = btn.getAttribute("data-hub-scope");
      const active = state.mainView === "chat" && state.roomScope === sc;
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

    const pendDec = Number((state.briefingMeta && state.briefingMeta.pending_decisions) || 0);
    document.querySelectorAll("[data-hub-briefing-badge]").forEach(function (badge) {
      badge.textContent = pendDec > 0 ? String(pendDec) : (state.briefingIsStale ? "NEW" : "");
      badge.hidden = pendDec <= 0 && !state.briefingIsStale;
    });

    const pendDrafts = Number((state.briefingMeta && state.briefingMeta.pending_drafts) || 0);
    document.querySelectorAll("[data-hub-drafts-badge]").forEach(function (badge) {
      badge.textContent = String(pendDrafts);
      badge.hidden = pendDrafts <= 0;
    });

    document.querySelectorAll('[data-hub-action="sync"]').forEach(function (btn) {
      btn.disabled = Boolean(state.syncing);
    });
  }

  function bindSidebarNav() {
    document.querySelectorAll("[data-hub-view]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        const v = btn.getAttribute("data-hub-view") || "briefing";
        state.mainView = "briefing";
        state.briefingTab = v === "drafts" ? "drafts" : "overview";
        closeMobileNavIfOpen();
        if (!state.briefingSnapshot || state.briefingIsStale) {
          loadBriefing(false);
        } else {
          render();
        }
      });
    });
    document.querySelectorAll("[data-hub-platform]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        state.mainView = "chat";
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
        state.mainView = "chat";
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

    if (state.mainView === "briefing") {
      const grid = el("div", "mhub-grid mhub-grid--briefing");
      grid.appendChild(renderRail());
      grid.appendChild(renderBriefingDashboard());
      root.appendChild(grid);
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

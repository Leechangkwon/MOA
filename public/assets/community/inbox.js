// Dedicated Inbox view (/community/inbox) — 4 tabs (activity, bookmarks, mentions, archive)
// Builds DOM safely with createElement only and syncs unread badge.

function clear(node) {
  while (node && node.firstChild) node.removeChild(node.firstChild);
}

function el(tag, cls, text) {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  if (text !== undefined && text !== null) node.textContent = String(text);
  return node;
}

const KIND_LABELS = {
  mention: '@멘션',
  reply: '답글',
  comment: '댓글',
  comment_on_my_page: '내 문서 댓글',
  assigned: '작업 배정',
  approval: '승인 요청/결정',
  collaborator: '협업 알림',
  project_message: '프로젝트 메시지',
  handover: '인계',
  access_request: '권한 요청',
  access_decided: '권한 결정',
  due_tomorrow: '내일 마감',
  recurring_created: '반복 작업',
  review_requested: '검토 요청',
};

function kstDayLabel(isoStr) {
  if (!isoStr) return '날짜 미정';
  try {
    const dt = new Date(isoStr);
    return new Intl.DateTimeFormat('en-CA', { timeZone: 'Asia/Seoul' }).format(dt);
  } catch {
    return String(isoStr).slice(0, 10);
  }
}

export function updateInboxBadge(unread) {
  const badge = document.getElementById('nav-work-inbox-count');
  if (!badge) return;
  const n = Number(unread || 0);
  if (n > 0) {
    badge.textContent = n > 99 ? '99+' : String(n);
    badge.hidden = false;
  } else {
    badge.textContent = '';
    badge.hidden = true;
  }
}

export function initInbox({ api, base, openTask }) {
  const root = document.getElementById('inbox-root');
  const tabsWrap = document.getElementById('inbox-tabs');
  const msgEl = document.getElementById('msg');
  const archiveAllBtn = document.getElementById('inbox-archive-read');
  if (!root || !tabsWrap) return;

  let activeTab = 'activity';
  let cursor = null;

  function setMsg(text) {
    if (msgEl) msgEl.textContent = text || '';
  }

  function renderTabs() {
    tabsWrap.querySelectorAll('[data-inbox-tab]').forEach((btn) => {
      const on = btn.getAttribute('data-inbox-tab') === activeTab;
      btn.classList.toggle('is-active', on);
      btn.setAttribute('aria-selected', on ? 'true' : 'false');
    });
  }

  function drawItems(items, append, nextCursor) {
    if (!append) clear(root);
    const oldMore = root.querySelector('[data-inbox-more]');
    if (oldMore) oldMore.remove();

    if (!append && (!items || items.length === 0)) {
      root.appendChild(el('p', 'muted', '이 보관함에 표시할 알림이 없습니다.'));
      return;
    }

    const byDay = new Map();
    for (const item of items) {
      const day = kstDayLabel(item.created_at);
      if (!byDay.has(day)) byDay.set(day, []);
      byDay.get(day).push(item);
    }

    for (const [day, list] of byDay.entries()) {
      let group = root.querySelector('[data-inbox-day="' + day + '"]');
      if (!group) {
        group = el('section', 'inbox-group');
        group.setAttribute('data-inbox-day', day);
        group.appendChild(el('h2', 'inbox-group__title', day));
        root.appendChild(group);
      }
      for (const item of list) {
        group.appendChild(buildRow(item));
      }
    }

    if (nextCursor) {
      const moreBtn = el('button', 'btn btn--quiet btn--small', '더 불러오기');
      moreBtn.type = 'button';
      moreBtn.setAttribute('data-inbox-more', String(nextCursor));
      moreBtn.addEventListener('click', () => load(nextCursor, true));
      root.appendChild(moreBtn);
    }
  }

  function buildRow(item) {
    const row = el('article', 'inbox-item');
    row.setAttribute('data-inbox-id', String(item.id));
    row.setAttribute('data-unread', item.read_at ? 'false' : 'true');

    const main = el('div', 'inbox-item__main');
    const titleText = item.page && item.page.title
      ? item.page.title
      : (KIND_LABELS[item.kind] || item.kind || '알림');
    const titleBtn = el('button', 'inbox-item__title', titleText);
    titleBtn.type = 'button';
    titleBtn.addEventListener('click', () => {
      if (!item.read_at) {
        patchNotif(item.id, { read: true }, row, item);
      }
      if (item.page && item.page.public_id) {
        if (typeof openTask === 'function') {
          openTask(item.page.public_id, { focus: item.comment_id ? 'comments' : null });
        } else {
          window.location.href = base + '/p/' + encodeURIComponent(item.page.public_id);
        }
      }
    });
    main.appendChild(titleBtn);

    const meta = el('div', 'inbox-item__meta');
    meta.appendChild(el('span', 'badge', KIND_LABELS[item.kind] || item.kind));
    if (item.actor) {
      meta.appendChild(el('span', '', item.actor.display_name || item.actor.username));
    }
    if (item.page && item.page.due) {
      meta.appendChild(el('span', '', '마감 ' + item.page.due));
    }
    if (item.comment_excerpt) {
      meta.appendChild(el('span', '', '“' + item.comment_excerpt + '”'));
    }
    main.appendChild(meta);
    row.appendChild(main);

    const actions = el('div', 'inbox-item__actions');
    const readBtn = el('button', 'btn btn--quiet btn--small', item.read_at ? '안 읽음' : '읽음');
    readBtn.type = 'button';
    readBtn.addEventListener('click', () => {
      patchNotif(item.id, { read: !item.read_at }, row, item, readBtn);
    });
    actions.appendChild(readBtn);

    const bmBtn = el('button', 'btn btn--quiet btn--small', item.bookmarked_at ? '★ 북마크됨' : '☆ 북마크');
    bmBtn.type = 'button';
    bmBtn.setAttribute('aria-pressed', item.bookmarked_at ? 'true' : 'false');
    bmBtn.addEventListener('click', () => {
      patchNotif(item.id, { bookmark: !item.bookmarked_at }, row, item, null, bmBtn);
    });
    actions.appendChild(bmBtn);

    const isArchived = Boolean(item.archived_at);
    const arcBtn = el('button', 'btn btn--quiet btn--small', isArchived ? '꺼내기' : '보관');
    arcBtn.type = 'button';
    arcBtn.addEventListener('click', () => {
      patchNotif(item.id, { archive: !isArchived }, row, item).then((ok) => {
        if (ok && activeTab !== 'bookmarks') row.remove();
      });
    });
    actions.appendChild(arcBtn);

    row.appendChild(actions);
    return row;
  }

  async function patchNotif(id, body, row, item, readBtn, bmBtn) {
    setMsg('');
    try {
      const res = await api('PATCH', '/api/notifications/' + encodeURIComponent(String(id)), body);
      if (res.status !== 200 || !res.data || !res.data.notification) {
        setMsg('알림 상태를 바꾸지 못했습니다.');
        return false;
      }
      const n = res.data.notification;
      item.read_at = n.read_at;
      item.bookmarked_at = n.bookmarked_at;
      item.archived_at = n.archived_at;
      row.setAttribute('data-unread', item.read_at ? 'false' : 'true');
      if (readBtn) readBtn.textContent = item.read_at ? '안 읽음' : '읽음';
      if (bmBtn) {
        bmBtn.textContent = item.bookmarked_at ? '★ 북마크됨' : '☆ 북마크';
        bmBtn.setAttribute('aria-pressed', item.bookmarked_at ? 'true' : 'false');
      }
      loadUnreadBadge(api);
      return true;
    } catch {
      setMsg('알림 상태를 바꾸지 못했습니다.');
      return false;
    }
  }

  async function load(nextCursor, append) {
    setMsg('');
    const qs = new URLSearchParams({ tab: activeTab });
    if (nextCursor) qs.set('cursor', String(nextCursor));
    try {
      const res = await api('GET', '/api/inbox?' + qs.toString());
      if (res.status !== 200 || !res.data) {
        setMsg('수신함을 불러오지 못했습니다.');
        return;
      }
      cursor = res.data.next_cursor || null;
      updateInboxBadge(res.data.unread_count);
      drawItems(res.data.items || [], Boolean(append), cursor);
    } catch {
      setMsg('수신함을 불러오지 못했습니다.');
    }
  }

  tabsWrap.addEventListener('click', (e) => {
    const btn = e.target.closest('[data-inbox-tab]');
    if (!btn) return;
    const next = btn.getAttribute('data-inbox-tab');
    if (!next || next === activeTab) return;
    activeTab = next;
    renderTabs();
    load(null, false);
  });

  if (archiveAllBtn) {
    archiveAllBtn.addEventListener('click', async () => {
      setMsg('');
      const res = await api('POST', '/api/inbox/archive-read', {});
      if (res.status === 200) {
        load(null, false);
      } else {
        setMsg('읽은 알림을 보관하지 못했습니다.');
      }
    });
  }

  renderTabs();
  load(null, false);
}

export async function loadUnreadBadge(api) {
  try {
    const res = await api('GET', '/api/inbox?tab=activity&limit=1');
    if (res.status === 200 && res.data && typeof res.data.unread_count === 'number') {
      updateInboxBadge(res.data.unread_count);
    }
  } catch {
    // ignore background badge refresh errors
  }
}

// Configurable Project Tab Bar (11 tab types), Last-Visited View Prefs,
// Overview / Messages / Knowledge tabs, and Asana-style List Toolbar + UTF-8 BOM CSV export.
// Strictly DOM-safe (DOM API only, no inline styles, no bare relative JS mentions).

function clear(node) {
  while (node && node.firstChild) node.removeChild(node.firstChild);
}

function el(tag, cls, text) {
  const n = document.createElement(tag);
  if (cls) n.className = cls;
  if (text !== undefined && text !== null) n.textContent = String(text);
  return n;
}

export const PROJECT_TAB_CATALOG = [
  { type: 'overview', label: '개요' },
  { type: 'list', label: '목록' },
  { type: 'board', label: '보드' },
  { type: 'timeline', label: '타임라인' },
  { type: 'gantt', label: '간트' },
  { type: 'calendar', label: '캘린더' },
  { type: 'dashboard', label: '대시보드' },
  { type: 'messages', label: '메시지' },
  { type: 'knowledge', label: '지식' },
  { type: 'form', label: '양식' },
  { type: 'rules', label: '규칙' },
];

export function csvCell(raw) {
  const s = raw === null || raw === undefined ? '' : String(raw);
  if (/[",\r\n]/.test(s)) {
    return '"' + s.replace(/"/g, '""') + '"';
  }
  return s;
}

export function exportRowsToCsv(filename, schema, rows, visibleCols) {
  const props = Array.isArray(visibleCols) && visibleCols.length > 0
    ? visibleCols
    : ['title', 'status', 'assignee', 'due', ...(schema || []).map((p) => p.key)];
  const nameByKey = new Map([
    ['title', '제목'],
    ['status', '상태'],
    ['assignee', '담당자'],
    ['due', '마감일'],
    ['start', '시작일'],
    ['work_item_type', '유형'],
    ['approval_state', '승인'],
  ]);
  for (const p of schema || []) nameByKey.set(p.key, p.name);

  const lines = [props.map((k) => csvCell(nameByKey.get(k) || k)).join(',')];
  for (const r of rows || []) {
    const vals = props.map((k) => {
      if (k === 'title') return csvCell(r.title);
      if (k === 'status') return csvCell(r.status || '');
      if (k === 'assignee') return csvCell(r.assignee ? (r.assignee.display_name || r.assignee.username) : '');
      if (k === 'due') return csvCell(r.due || '');
      if (k === 'start') return csvCell(r.start || '');
      if (k === 'work_item_type') return csvCell(r.work_item_type || 'task');
      if (k === 'approval_state') return csvCell(r.approval_state || '');
      const v = r.values ? r.values[k] : '';
      if (Array.isArray(v)) return csvCell(v.join('; '));
      if (v && typeof v === 'object') return csvCell(v.start || v.title || '');
      return csvCell(v);
    });
    lines.push(vals.join(','));
  }

  const bom = '\uFEFF';
  const blob = new Blob([bom + lines.join('\r\n')], { type: 'text/csv;charset=utf-8;' });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename || 'moa-project-tasks.csv';
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

export async function resolveInitialProjectView(api, dbId, views, urlViewId) {
  if (urlViewId && (views || []).some((v) => v.id === urlViewId)) {
    return urlViewId;
  }
  if (dbId && api) {
    try {
      const res = await api('GET', '/api/me/view-prefs?database_id=' + encodeURIComponent(dbId));
      const prefId = res.status === 200 && res.data ? res.data.last_view_id : null;
      if (prefId && (views || []).some((v) => v.id === prefId)) {
        return prefId;
      }
    } catch {
      // fallback to default tab
    }
  }
  const def = (views || []).find((v) => v.is_default === true);
  return def ? def.id : (views && views[0] ? views[0].id : null);
}

export function saveLastVisitedTab(api, dbId, viewId) {
  if (!api || !dbId || !viewId) return;
  api('PUT', '/api/me/view-prefs', { database_id: dbId, last_view_id: viewId }).catch(() => {});
}

export function renderProjectOverviewTab(host, { projectPage, rows = [], onOpenTask, base }) {
  clear(host);
  const panel = el('section', 'panel work-stack');
  panel.appendChild(el('h2', 'panel__title', '프로젝트 개요'));
  if (projectPage) {
    const descP = el('p', 'muted', '상태: ' + (projectPage.status || '진행 중') + (projectPage.due ? ' · 목표 기한 ' + projectPage.due : ''));
    panel.appendChild(descP);
  }
  const milestones = rows.filter((r) => r.work_item_type === 'milestone');
  const mHead = el('h3', 'panel__title', '마일스톤 (' + milestones.length + ')');
  panel.appendChild(mHead);
  if (milestones.length === 0) {
    panel.appendChild(el('p', 'muted', '등록된 마일스톤이 없습니다. 목록 도구 막대에서 ◆ 마일스톤을 추가해 보세요.'));
  } else {
    const ul = el('ul', 'task-list__rows');
    for (const m of milestones) {
      const li = el('li', 'task-row');
      const btn = el('button', 'task-inline-btn', '◆ ' + m.title);
      btn.type = 'button';
      btn.addEventListener('click', () => {
        if (typeof onOpenTask === 'function') onOpenTask(m.id, btn);
      });
      li.appendChild(btn);
      li.appendChild(el('span', 'muted', m.status === 'done' ? '달성' : '예정'));
      li.appendChild(el('span', 'muted', m.due || '기한 없음'));
      ul.appendChild(li);
    }
    panel.appendChild(ul);
  }

  const approvals = rows.filter((r) => r.work_item_type === 'approval' && r.approval_state === 'pending');
  if (approvals.length > 0) {
    panel.appendChild(el('h3', 'panel__title', '승인 대기 (' + approvals.length + ')'));
    const ul = el('ul', 'task-list__rows');
    for (const a of approvals) {
      const li = el('li', 'task-row');
      const btn = el('button', 'task-inline-btn', a.title);
      btn.type = 'button';
      btn.addEventListener('click', () => {
        if (typeof onOpenTask === 'function') onOpenTask(a.id, btn);
      });
      li.appendChild(btn);
      li.appendChild(el('span', 'badge', '승인 대기'));
      li.appendChild(el('span', 'muted', a.due || ''));
      ul.appendChild(li);
    }
    panel.appendChild(ul);
  }
  if (base && projectPage && projectPage.id) {
    const link = el('a', 'btn btn--quiet btn--small', '문서 설명 편집 열기');
    link.href = base + '/p/' + encodeURIComponent(projectPage.id) + '?doc=1';
    panel.appendChild(link);
  }
  host.appendChild(panel);
}

export async function renderProjectMessagesTab(host, { projectId, api }) {
  clear(host);
  const panel = el('section', 'panel work-stack');
  panel.appendChild(el('h2', 'panel__title', '프로젝트 메시지'));
  const msgEl = el('p', 'msg');
  panel.appendChild(msgEl);

  const res = await api('GET', '/api/projects/' + encodeURIComponent(projectId) + '/messages');
  if (res.status !== 200 || !res.data) {
    msgEl.textContent = '메시지를 불러오지 못했습니다.';
    host.appendChild(panel);
    return;
  }

  if (res.data.can_post) {
    const form = el('form', 'work-stack');
    const titleIn = el('input', 'input');
    titleIn.placeholder = '공지/논의 제목 (최대 120자)';
    titleIn.required = true;
    const bodyIn = el('textarea', 'input');
    bodyIn.rows = 3;
    bodyIn.placeholder = '프로젝트 참여자와 나눌 내용을 적으세요.';
    bodyIn.required = true;
    const postBtn = el('button', 'btn btn--small', '메시지 남기기');
    postBtn.type = 'submit';
    form.appendChild(titleIn);
    form.appendChild(bodyIn);
    form.appendChild(postBtn);
    form.addEventListener('submit', async (e) => {
      e.preventDefault();
      msgEl.textContent = '';
      const r = await api('POST', '/api/projects/' + encodeURIComponent(projectId) + '/messages', {
        title: titleIn.value.trim(),
        body: bodyIn.value.trim(),
      });
      if (r.status === 201) {
        renderProjectMessagesTab(host, { projectId, api });
      } else {
        msgEl.textContent = (r.data && r.data.error) || '메시지를 올리지 못했습니다.';
      }
    });
    panel.appendChild(form);
  }

  const list = res.data.messages || [];
  if (list.length === 0) {
    panel.appendChild(el('p', 'muted', '아직 올라온 프로젝트 메시지가 없습니다.'));
  } else {
    for (const m of list) {
      const card = el('article', 'inbox-item');
      const main = el('div', 'inbox-item__main');
      main.appendChild(el('strong', '', (m.pinned ? '📌 ' : '') + m.title));
      main.appendChild(el('p', '', m.body));
      main.appendChild(el('span', 'muted', (m.author ? (m.author.display_name || m.author.username) : '') + ' · ' + String(m.created_at).slice(0, 16).replace('T', ' ')));
      card.appendChild(main);
      if (m.can_delete) {
        const del = el('button', 'btn btn--quiet btn--small', '지우기');
        del.type = 'button';
        del.addEventListener('click', async () => {
          const d = await api('DELETE', '/api/project-messages/' + encodeURIComponent(m.id));
          if (d.status === 200) card.remove();
        });
        card.appendChild(del);
      }
      panel.appendChild(card);
    }
  }
  host.appendChild(panel);
}

export async function renderProjectKnowledgeTab(host, { projectId, api, base, onOpenTask }) {
  clear(host);
  const panel = el('section', 'panel work-stack');
  panel.appendChild(el('h2', 'panel__title', '프로젝트 지식 허브'));

  const res = await api('GET', '/api/projects/' + encodeURIComponent(projectId) + '/knowledge');
  if (res.status !== 200 || !res.data) {
    panel.appendChild(el('p', 'msg', '지식 목록을 불러오지 못했습니다.'));
    host.appendChild(panel);
    return;
  }

  const docs = res.data.documents || [];
  const wbs = res.data.whiteboards || [];
  const atts = res.data.attachments || [];

  panel.appendChild(el('h3', 'panel__title', '하위 문서 (' + docs.length + ')'));
  if (docs.length === 0) {
    panel.appendChild(el('p', 'muted', '하위 문서가 없습니다.'));
  } else {
    const ul = el('ul', 'task-list__rows');
    for (const d of docs) {
      const li = el('li', 'task-row');
      const a = el('a', 'task-row__title', (d.icon ? d.icon + ' ' : '') + d.title);
      a.href = base + '/p/' + encodeURIComponent(d.id);
      li.appendChild(a);
      li.appendChild(el('span', 'muted', d.page_kind || 'page'));
      li.appendChild(el('span', 'muted', String(d.updated_at).slice(0, 10)));
      ul.appendChild(li);
    }
    panel.appendChild(ul);
  }

  panel.appendChild(el('h3', 'panel__title', '화이트보드 (' + wbs.length + ')'));
  if (wbs.length === 0) {
    panel.appendChild(el('p', 'muted', '연결된 화이트보드가 없습니다.'));
  } else {
    const ul = el('ul', 'task-list__rows');
    for (const w of wbs) {
      const li = el('li', 'task-row');
      const btn = el('button', 'task-inline-btn', w.task_title + ' · 보드 v' + w.version_no);
      btn.type = 'button';
      btn.addEventListener('click', () => {
        if (typeof onOpenTask === 'function') onOpenTask(w.task_id, btn);
      });
      li.appendChild(btn);
      li.appendChild(el('span', 'muted', w.kind || 'whiteboard'));
      li.appendChild(el('span', 'muted', String(w.updated_at).slice(0, 10)));
      ul.appendChild(li);
    }
    panel.appendChild(ul);
  }

  panel.appendChild(el('h3', 'panel__title', '첨부 파일 (' + atts.length + ')'));
  if (atts.length === 0) {
    panel.appendChild(el('p', 'muted', '첨부 파일이 없습니다.'));
  } else {
    const ul = el('ul', 'task-list__rows');
    for (const a of atts) {
      const li = el('li', 'task-row');
      const btn = el('button', 'task-inline-btn', a.filename);
      btn.type = 'button';
      btn.addEventListener('click', () => {
        if (typeof onOpenTask === 'function') onOpenTask(a.task_id, btn);
      });
      li.appendChild(btn);
      li.appendChild(el('span', 'muted', a.task_title));
      li.appendChild(el('span', 'muted', Math.max(1, Math.round((a.bytes || 0) / 1024)) + ' KB'));
      ul.appendChild(li);
    }
    panel.appendChild(ul);
  }

  host.appendChild(panel);
}

export function buildProjectToolbar(opts) {
  const {
    schema = [],
    meUsername,
    canAdd,
    rowsProvider,
    onCreateTask,
    onAddSection,
    onApplyFilter,
    onApplySort,
    onGroupChange,
    onSearchChange,
    onSaveView,
    activeFilter,
    activeSort,
    activeGroup,
    searchTerm,
  } = opts || {};

  const bar = el('div', 'list-toolbar');
  const left = el('div', 'list-toolbar__left');
  const right = el('div', 'list-toolbar__right');

  if (canAdd) {
    const addWorkBtn = el('button', 'btn btn--small', '+ 작업 추가');
    addWorkBtn.type = 'button';
    addWorkBtn.addEventListener('click', () => onCreateTask && onCreateTask('task'));
    left.appendChild(addWorkBtn);

    const addMileBtn = el('button', 'btn btn--quiet btn--small', '+ 마일스톤 ◆');
    addMileBtn.type = 'button';
    addMileBtn.addEventListener('click', () => onCreateTask && onCreateTask('milestone'));
    left.appendChild(addMileBtn);

    const addApprBtn = el('button', 'btn btn--quiet btn--small', '+ 승인');
    addApprBtn.type = 'button';
    addApprBtn.addEventListener('click', () => onCreateTask && onCreateTask('approval'));
    left.appendChild(addApprBtn);

    const addSecBtn = el('button', 'btn btn--quiet btn--small', '+ 섹션');
    addSecBtn.type = 'button';
    addSecBtn.addEventListener('click', () => onAddSection && onAddSection());
    left.appendChild(addSecBtn);
  }

  const filterSelect = el('select', 'input input--small');
  filterSelect.setAttribute('aria-label', '빠른 필터');
  for (const [val, label] of [
    ['all', '필터: 전체'],
    ['incomplete', '미완료만'],
    ['completed', '완료만'],
    ['mine', '내 작업만'],
    ['no_due', '기한 없음'],
  ]) {
    const o = el('option', '', label);
    o.value = val;
    filterSelect.appendChild(o);
  }
  if (activeFilter) filterSelect.value = activeFilter;
  filterSelect.addEventListener('change', () => {
    const v = filterSelect.value;
    if (v === 'all') onApplyFilter(null, v);
    else if (v === 'incomplete') onApplyFilter({ and: [{ prop: 'status', op: 'ne', value: 'done' }] }, v);
    else if (v === 'completed') onApplyFilter({ and: [{ prop: 'status', op: 'eq', value: 'done' }] }, v);
    else if (v === 'mine' && meUsername) onApplyFilter({ and: [{ prop: 'assignee', op: 'eq', value: meUsername }] }, v);
    else if (v === 'no_due') onApplyFilter({ and: [{ prop: 'due', op: 'empty' }] }, v);
  });
  right.appendChild(filterSelect);

  const sortSelect = el('select', 'input input--small');
  sortSelect.setAttribute('aria-label', '정렬');
  for (const [val, label] of [
    ['default', '정렬: 기본'],
    ['due:asc', '마감일 빠른 순'],
    ['due:desc', '마감일 늦은 순'],
    ['updated:desc', '최근 수정 순'],
    ['created:desc', '최근 생성 순'],
    ['title:asc', '제목 가나다순'],
  ]) {
    const o = el('option', '', label);
    o.value = val;
    sortSelect.appendChild(o);
  }
  if (activeSort) sortSelect.value = activeSort;
  sortSelect.addEventListener('change', () => {
    if (sortSelect.value === 'default') {
      onApplySort(null, 'default');
    } else {
      const [prop, dir] = sortSelect.value.split(':');
      onApplySort([{ prop, dir }], sortSelect.value);
    }
  });
  right.appendChild(sortSelect);

  if (onGroupChange) {
    const groupSelect = el('select', 'input input--small');
    groupSelect.setAttribute('aria-label', '묶기 기준');
    for (const [val, label] of [
      ['section', '묶기: 섹션'],
      ['status', '묶기: 상태'],
      ['assignee', '묶기: 담당자'],
    ]) {
      const o = el('option', '', label);
      o.value = val;
      groupSelect.appendChild(o);
    }
    if (activeGroup) groupSelect.value = activeGroup;
    groupSelect.addEventListener('change', () => onGroupChange(groupSelect.value));
    right.appendChild(groupSelect);
  }

  const searchIn = el('input', 'input input--small');
  searchIn.type = 'search';
  searchIn.placeholder = '이 보기 검색';
  searchIn.setAttribute('aria-label', '이 보기 검색');
  if (typeof searchTerm === 'string' && searchTerm !== '') searchIn.value = searchTerm;
  searchIn.addEventListener('input', () => onSearchChange && onSearchChange(searchIn.value));
  right.appendChild(searchIn);

  if (onSaveView) {
    const saveBtn = el('button', 'btn btn--quiet btn--small', '보기 저장');
    saveBtn.type = 'button';
    saveBtn.addEventListener('click', () => onSaveView());
    right.appendChild(saveBtn);
  }

  const csvBtn = el('button', 'btn btn--quiet btn--small', 'CSV 내보내기');
  csvBtn.type = 'button';
  csvBtn.addEventListener('click', () => {
    const curRows = typeof rowsProvider === 'function' ? rowsProvider() : [];
    exportRowsToCsv('project-tasks.csv', schema, curRows, null);
  });
  right.appendChild(csvBtn);

  bar.appendChild(left);
  bar.appendChild(right);
  return bar;
}

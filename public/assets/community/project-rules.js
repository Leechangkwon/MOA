/*
 * public/assets/community/project-rules.js — 프로젝트 자동화 규칙 목록 · Asana 스타일 시각적 규칙 빌더([구축 | 활동]) · 실시간 실행 토스트.
 *
 * 창구:
 *   GET    /api/projects/{id}/rules
 *   POST   /api/projects/{id}/rules
 *   PATCH  /api/projects/{id}/rules/{rule_id}
 *   DELETE /api/projects/{id}/rules/{rule_id}
 *   GET    /api/projects/{id}/rules/runs
 *   PATCH  /api/databases/{db_id}/schema (빌더 내 '+ 새 섹션 만들기')
 *
 * 규칙 (DESIGN 0장 · security_lint.sh):
 *   · DOM 생성은 createElement + textContent 만 사용 (HTML 문자열 끼워넣기 0)
 *   · 인라인 style 0 · 리터럴 hex 색 0 (CSS 클래스 + design token 만 사용)
 */

function clear(node) {
  while (node && node.firstChild) node.removeChild(node.firstChild);
}

function el(tag, cls, text) {
  const n = document.createElement(tag);
  if (cls) n.className = cls;
  if (text !== undefined && text !== null) n.textContent = String(text);
  return n;
}

const TRIGGER_OPTIONS = [
  { value: 'completion_changed', label: '작업 완료 상태가 변경되었습니다' },
  { value: 'status_changed', label: '작업 상태가 변경되었습니다' },
  { value: 'section_changed', label: '작업이 특정 섹션으로 이동되었습니다' },
  { value: 'task_added', label: '이 프로젝트에 작업이 추가되었습니다' },
];

const ACTION_OPTIONS = [
  { value: 'move_section', label: '작업을 특정 섹션으로 이동' },
  { value: 'set_status', label: '작업 상태 변경' },
  { value: 'set_assignee', label: '담당자 지정' },
  { value: 'set_due_offset', label: '마감일을 오늘 기준 N일 뒤로 설정' },
  { value: 'add_comment', label: '자동 안내 댓글 남기기' },
];

const STATUS_OPTIONS = [
  { value: 'todo', label: '할 일' },
  { value: 'doing', label: '진행 중' },
  { value: 'review', label: '검토 중' },
  { value: 'done', label: '완료' },
  { value: 'hold', label: '보류' },
];

function statusLabel(st) {
  const found = STATUS_OPTIONS.find((s) => s.value === st);
  return found ? found.label : (st || '미지정');
}

function sectionLabel(sec) {
  return sec && String(sec).trim() !== '' ? String(sec).trim() : '섹션 없음';
}

function summarizeTrigger(tr) {
  if (!tr || typeof tr !== 'object') return '조건 미지정';
  if (tr.type === 'completion_changed') {
    return tr.to === 'incomplete' ? '완료 취소 시' : '작업 완료 시';
  }
  if (tr.type === 'status_changed') {
    return '상태를 \'' + statusLabel(tr.to) + '\'(으)로 변경 시';
  }
  if (tr.type === 'section_changed') {
    return '\'' + sectionLabel(tr.section) + '\' 섹션으로 이동 시';
  }
  if (tr.type === 'task_added') {
    return tr.section === null || tr.section === undefined
      ? '프로젝트에 작업 추가 시'
      : '\'' + sectionLabel(tr.section) + '\' 섹션에 작업 추가 시';
  }
  return '조건 충족 시';
}

function summarizeAction(act) {
  if (!act || typeof act !== 'object') return '동작 실행';
  if (act.type === 'move_section') {
    return '\'' + sectionLabel(act.section) + '\' 섹션으로 이동';
  }
  if (act.type === 'set_status') {
    return '상태를 \'' + statusLabel(act.status) + '\'(으)로 변경';
  }
  if (act.type === 'set_assignee') {
    return act.username ? '담당자를 ' + act.username + ' 님으로 지정' : '담당자 지정 해제';
  }
  if (act.type === 'set_due_offset') {
    const d = Number(act.days || 0);
    return d === 0 ? '마감일을 오늘로 설정' : '마감일을 ' + d + '일 뒤로 설정';
  }
  if (act.type === 'add_comment') {
    return '자동 안내 댓글 남기기';
  }
  return '동작 실행';
}

function buildDefaultTitle(trigger, actions) {
  const first = Array.isArray(actions) && actions.length > 0 ? summarizeAction(actions[0]) : '동작 실행';
  const extra = Array.isArray(actions) && actions.length > 1 ? ' 외 ' + (actions.length - 1) + '건' : '';
  return summarizeTrigger(trigger) + ' ' + first + extra;
}

function formatDateTime(iso) {
  if (!iso) return '';
  return String(iso).slice(0, 16).replace('T', ' ');
}

function pickCompletedSection(sections) {
  if (!Array.isArray(sections) || sections.length === 0) return '';
  const hit = sections.find((s) => /완료|done|마무리|끝/i.test(s));
  return hit || sections[sections.length - 1];
}

function createSwitchButton(checked, ariaLabel, onToggle) {
  const sw = el('button', 'rule-switch');
  sw.type = 'button';
  sw.setAttribute('role', 'switch');
  sw.setAttribute('aria-checked', checked ? 'true' : 'false');
  sw.setAttribute('aria-label', ariaLabel);
  sw.appendChild(el('span', 'rule-switch__thumb'));
  sw.addEventListener('click', () => {
    const next = sw.getAttribute('aria-checked') !== 'true';
    sw.setAttribute('aria-checked', next ? 'true' : 'false');
    if (onToggle) onToggle(next, sw);
  });
  return sw;
}

let activeToastTimer = 0;

/**
 * Asana 좌하단 실시간 자동화 실행 토스트 (`⚡ N개의 자동화를 실행했습니다`).
 */
export function showTriggeredRulesToast(triggeredRules) {
  if (!Array.isArray(triggeredRules)) return;
  const fired = triggeredRules.filter((r) => r && (r.status === 'ok' || r.status === 'partial'));
  if (fired.length === 0) return;

  const prev = document.getElementById('moa-rule-toast');
  if (prev) prev.remove();
  if (activeToastTimer) {
    window.clearTimeout(activeToastTimer);
    activeToastTimer = 0;
  }

  const toast = el('aside', 'rule-toast');
  toast.id = 'moa-rule-toast';
  toast.setAttribute('role', 'status');
  toast.setAttribute('aria-live', 'polite');

  const head = el('div', 'rule-toast__head');
  const iconWrap = el('span', 'rule-toast__icon', '⚡');
  iconWrap.setAttribute('aria-hidden', 'true');
  const title = el('strong', 'rule-toast__title', fired.length + '개의 자동화를 실행했습니다');
  const toggleBtn = el('button', 'rule-toast__toggle', '▾');
  toggleBtn.type = 'button';
  toggleBtn.setAttribute('aria-label', '실행된 규칙 상세 접기/펼치기');
  toggleBtn.setAttribute('aria-expanded', 'true');

  const closeBtn = el('button', 'rule-toast__close', '×');
  closeBtn.type = 'button';
  closeBtn.setAttribute('aria-label', '알림 닫기');
  closeBtn.addEventListener('click', () => {
    if (activeToastTimer) window.clearTimeout(activeToastTimer);
    toast.remove();
  });

  head.append(iconWrap, title, toggleBtn, closeBtn);
  toast.appendChild(head);

  const body = el('ul', 'rule-toast__body');
  for (const r of fired) {
    const li = el('li', 'rule-toast__item');
    li.appendChild(el('span', 'rule-toast__name', r.rule_name || '자동화 규칙'));
    if (r.summary) {
      li.appendChild(el('span', 'rule-toast__summary muted', ' — ' + r.summary));
    }
    body.appendChild(li);
  }
  toast.appendChild(body);

  toggleBtn.addEventListener('click', () => {
    const expanded = toggleBtn.getAttribute('aria-expanded') === 'true';
    toggleBtn.setAttribute('aria-expanded', expanded ? 'false' : 'true');
    toggleBtn.textContent = expanded ? '▸' : '▾';
    body.hidden = expanded;
  });

  const scheduleHide = () => {
    if (activeToastTimer) window.clearTimeout(activeToastTimer);
    activeToastTimer = window.setTimeout(() => {
      if (toast.isConnected) toast.remove();
    }, 5200);
  };
  toast.addEventListener('mouseenter', () => {
    if (activeToastTimer) window.clearTimeout(activeToastTimer);
  });
  toast.addEventListener('mouseleave', scheduleHide);

  document.body.appendChild(toast);
  scheduleHide();
}

/**
 * 프로젝트 상단 `규칙` 탭 전체 렌더러 (목록 + 프리셋 + Asana 시각적 빌더 `[구축 | 활동]`).
 */
export async function renderProjectRulesTab(host, opts) {
  const { projectId, db, api, base, onOpenTask, onSchemaChanged } = opts || {};
  clear(host);

  const root = el('div', 'rule-tab-wrap');
  const msgEl = el('p', 'msg');
  msgEl.setAttribute('role', 'alert');
  msgEl.setAttribute('aria-live', 'polite');
  root.appendChild(msgEl);

  const contentHost = el('div', 'rule-tab-body');
  contentHost.appendChild(el('p', 'muted', '프로젝트 규칙을 불러오는 중입니다…'));
  root.appendChild(contentHost);
  host.appendChild(root);

  let schemaDirty = false;
  let state = {
    project: { id: projectId, database_id: db && db.id, title: '프로젝트', color: null },
    sections: [],
    rules: [],
    can_manage: false,
  };

  async function reloadData() {
    const res = await api('GET', '/api/projects/' + encodeURIComponent(projectId) + '/rules');
    if (res.status !== 200 || !res.data) {
      msgEl.textContent = (res.data && res.data.error) || '규칙 목록을 불러오지 못했습니다.';
      return false;
    }
    state.project = res.data.project || state.project;
    state.sections = Array.isArray(res.data.sections) ? res.data.sections : [];
    state.rules = Array.isArray(res.data.rules) ? res.data.rules : [];
    state.can_manage = res.data.can_manage === true;
    return true;
  }

  function currentSectionOptions() {
    if (db && Array.isArray(db.schema)) {
      const sp = db.schema.find((p) => p.key === 'section');
      if (sp && Array.isArray(sp.options)) {
        return sp.options.slice();
      }
    }
    return state.sections.slice();
  }

  async function ensureNewSection(newName) {
    const trimmed = String(newName || '').trim();
    if (!trimmed) {
      msgEl.textContent = '추가할 섹션 이름을 입력하세요.';
      return null;
    }
    const curOpts = currentSectionOptions();
    if (curOpts.includes(trimmed)) {
      return trimmed;
    }
    const dbId = (state.project && state.project.database_id) || (db && db.id);
    if (!dbId) return null;
    const nextOpts = curOpts.concat([trimmed]);
    const res = await api('PATCH', '/api/databases/' + encodeURIComponent(dbId) + '/schema', {
      options: { key: 'section', options: nextOpts },
      version: db && db.version ? db.version : undefined,
    });
    if (res.status !== 200) {
      msgEl.textContent = (res.data && res.data.error) || '섹션을 추가하지 못했습니다.';
      return null;
    }
    if (db && Array.isArray(db.schema)) {
      const sp = db.schema.find((p) => p.key === 'section');
      if (sp) sp.options = nextOpts.slice();
      if (res.data && res.data.version) db.version = res.data.version;
    }
    state.sections = nextOpts.slice();
    schemaDirty = true;
    return trimmed;
  }

  function renderListView() {
    clear(contentHost);
    msgEl.textContent = '';

    const head = el('div', 'rule-tab-head');
    const titleBox = el('div', 'rule-tab-head__text');
    titleBox.appendChild(el('h2', 'panel__title', '프로젝트 자동화 규칙'));
    titleBox.appendChild(
      el('p', 'muted', '작업 완료, 상태 변경, 섹션 이동, 새 작업 추가에 반응해 후속 작업을 자동으로 실행합니다.')
    );
    head.appendChild(titleBox);

    const headActions = el('div', 'toolbar');
    const legacyLink = el('a', 'btn btn--quiet btn--small', '문서·정기 자동화 ↗');
    legacyLink.href = (base || '') + '/automations';
    headActions.appendChild(legacyLink);

    if (state.can_manage) {
      const createBtn = el('button', 'btn btn--small', '+ 규칙 만들기');
      createBtn.type = 'button';
      createBtn.setAttribute('data-rule-create', '');
      createBtn.addEventListener('click', () => {
        const secs = currentSectionOptions();
        renderBuilderView({
          ruleId: null,
          name: '',
          is_enabled: true,
          trigger: { type: 'completion_changed', to: 'done' },
          actions: [{ type: 'move_section', section: pickCompletedSection(secs) }],
          subTab: 'build',
        });
      });
      headActions.appendChild(createBtn);
    }
    head.appendChild(headActions);
    contentHost.appendChild(head);

    if (state.can_manage) {
      const presetSec = el('section', 'rule-presets-sec');
      presetSec.appendChild(el('h3', 'rule-sec-title', '빠른 시작 템플릿'));
      const grid = el('div', 'rule-preset-grid');
      const secs = currentSectionOptions();
      const presets = [
        {
          badge: '인기',
          title: '작업 완료 시 특정 섹션으로 이동',
          desc: '작업을 완료로 표시하면 완료 후 관리 섹션으로 자동 이동합니다.',
          draft: {
            name: '',
            is_enabled: true,
            trigger: { type: 'completion_changed', to: 'done' },
            actions: [{ type: 'move_section', section: pickCompletedSection(secs) }],
          },
        },
        {
          badge: '흐름',
          title: '특정 섹션 이동 시 작업 완료 처리',
          desc: '작업을 마무리/완료 섹션으로 옮기면 완료 상태로 자동 변경합니다.',
          draft: {
            name: '',
            is_enabled: true,
            trigger: { type: 'section_changed', section: pickCompletedSection(secs) },
            actions: [{ type: 'set_status', status: 'done' }],
          },
        },
        {
          badge: '배정',
          title: '새 작업 추가 시 기한 · 안내 댓글 자동 추가',
          desc: '새 작업이 들어오면 기본 마감일을 설정하고 안내 댓글을 남깁니다.',
          draft: {
            name: '',
            is_enabled: true,
            trigger: { type: 'task_added', section: null },
            actions: [
              { type: 'set_due_offset', days: 3 },
              { type: 'add_comment', body: '새 작업이 등록되었습니다. 담당자와 마감일을 확인해 주세요.' },
            ],
          },
        },
      ];
      for (const p of presets) {
        const card = el('button', 'rule-preset-card');
        card.type = 'button';
        card.appendChild(el('span', 'badge', p.badge));
        card.appendChild(el('strong', 'rule-preset-card__title', p.title));
        card.appendChild(el('span', 'muted rule-preset-card__desc', p.desc));
        card.addEventListener('click', () => {
          renderBuilderView(Object.assign({ ruleId: null, subTab: 'build' }, JSON.parse(JSON.stringify(p.draft))));
        });
        grid.appendChild(card);
      }
      presetSec.appendChild(grid);
      contentHost.appendChild(presetSec);
    }

    const listSec = el('section', 'rule-list-sec');
    const listHead = el('div', 'toolbar');
    listHead.appendChild(el('h3', 'rule-sec-title', '이 프로젝트의 규칙 (' + state.rules.length + ')'));
    if (state.rules.length > 0) {
      const actAllBtn = el('button', 'btn btn--quiet btn--small', '전체 실행 활동 보기');
      actAllBtn.type = 'button';
      actAllBtn.addEventListener('click', () => renderProjectActivityOnlyView());
      listHead.appendChild(actAllBtn);
    }
    listSec.appendChild(listHead);

    if (state.rules.length === 0) {
      const empty = el('div', 'panel rule-empty');
      empty.appendChild(el('p', null, '아직 이 프로젝트에 설정된 자동화 규칙이 없습니다.'));
      empty.appendChild(el('p', 'muted', '위 빠른 시작 템플릿이나 「+ 규칙 만들기」를 눌러 Asana 방식의 규칙 빌더를 열어 보세요.'));
      listSec.appendChild(empty);
    } else {
      const ul = el('div', 'rule-list');
      for (const rule of state.rules) {
        const card = el('article', 'panel rule-card' + (rule.is_enabled ? '' : ' is-disabled'));
        card.setAttribute('data-rule-id', rule.id);

        const main = el('div', 'rule-card__main');
        const topRow = el('div', 'rule-card__top');
        topRow.appendChild(el('strong', 'rule-card__name', rule.name));
        topRow.appendChild(el('span', 'badge', rule.is_enabled ? '사용 중' : '일시 중지'));
        main.appendChild(topRow);

        const metaRow = el('div', 'rule-card__meta');
        const trSummary = summarizeTrigger(rule.trigger);
        const actSummary = (Array.isArray(rule.actions) ? rule.actions : []).map(summarizeAction).join(' · ');
        metaRow.appendChild(el('span', 'rule-chip rule-chip--trigger', '⚡ ' + trSummary));
        metaRow.appendChild(el('span', 'muted', '→'));
        metaRow.appendChild(el('span', 'rule-chip rule-chip--action', actSummary));
        const runStat = '실행 ' + Number(rule.run_count || 0) + '회'
          + (rule.last_run_at ? ' · 최근 ' + formatDateTime(rule.last_run_at) : '');
        metaRow.appendChild(el('span', 'muted', runStat));
        main.appendChild(metaRow);
        card.appendChild(main);

        const controls = el('div', 'rule-card__controls');
        if (state.can_manage) {
          const sw = createSwitchButton(rule.is_enabled, rule.name + ' 사용 여부', async (next, btn) => {
            btn.disabled = true;
            const r = await api('PATCH', '/api/projects/' + encodeURIComponent(projectId) + '/rules/' + encodeURIComponent(rule.id), {
              is_enabled: next,
            });
            btn.disabled = false;
            if (r.status === 200) {
              rule.is_enabled = next;
              renderListView();
            } else {
              msgEl.textContent = (r.data && r.data.error) || '규칙 상태를 바꾸지 못했습니다.';
              btn.setAttribute('aria-checked', rule.is_enabled ? 'true' : 'false');
            }
          });
          controls.appendChild(sw);

          const editBtn = el('button', 'btn btn--quiet btn--small', '편집');
          editBtn.type = 'button';
          editBtn.addEventListener('click', () => {
            renderBuilderView({
              ruleId: rule.id,
              name: rule.name,
              is_enabled: rule.is_enabled,
              trigger: JSON.parse(JSON.stringify(rule.trigger)),
              actions: JSON.parse(JSON.stringify(rule.actions || [])),
              subTab: 'build',
            });
          });
          controls.appendChild(editBtn);
        }
        const actBtn = el('button', 'btn btn--quiet btn--small', '활동');
        actBtn.type = 'button';
        actBtn.addEventListener('click', () => {
          renderBuilderView({
            ruleId: rule.id,
            name: rule.name,
            is_enabled: rule.is_enabled,
            trigger: JSON.parse(JSON.stringify(rule.trigger)),
            actions: JSON.parse(JSON.stringify(rule.actions || [])),
            subTab: 'activity',
          });
        });
        controls.appendChild(actBtn);

        if (state.can_manage) {
          const delBtn = el('button', 'btn btn--quiet btn--small rule-btn--danger', '삭제');
          delBtn.type = 'button';
          delBtn.addEventListener('click', async () => {
            if (!window.confirm('\'' + rule.name + '\' 규칙을 삭제할까요?')) return;
            const r = await api('DELETE', '/api/projects/' + encodeURIComponent(projectId) + '/rules/' + encodeURIComponent(rule.id));
            if (r.status === 200) {
              await reloadData();
              renderListView();
            } else {
              msgEl.textContent = (r.data && r.data.error) || '규칙을 삭제하지 못했습니다.';
            }
          });
          controls.appendChild(delBtn);
        }

        card.appendChild(controls);
        ul.appendChild(card);
      }
      listSec.appendChild(ul);
    }
    contentHost.appendChild(listSec);
  }

  async function renderActivityFeed(targetEl, ruleIdFilter) {
    clear(targetEl);
    targetEl.appendChild(el('p', 'muted', '실행 활동을 불러오는 중입니다…'));
    const q = ruleIdFilter ? '?rule_id=' + encodeURIComponent(ruleIdFilter) : '';
    const r = await api('GET', '/api/projects/' + encodeURIComponent(projectId) + '/rules/runs' + q);
    clear(targetEl);
    if (r.status !== 200 || !r.data) {
      targetEl.appendChild(el('p', 'msg', (r.data && r.data.error) || '실행 활동을 불러오지 못했습니다.'));
      return;
    }
    const runs = Array.isArray(r.data.runs) ? r.data.runs : [];
    if (runs.length === 0) {
      const box = el('div', 'panel rule-empty');
      box.appendChild(el('p', null, '아직 자동화 규칙이 실행된 기록이 없습니다.'));
      box.appendChild(el('p', 'muted', '목록이나 보드에서 작업을 완료하거나 이동하면 이곳에 실행 이력이 실시간으로 남습니다.'));
      targetEl.appendChild(box);
      return;
    }
    const list = el('div', 'rule-activity');
    const stLabels = { ok: '성공', partial: '일부 적용', skipped: '건너뜀', failed: '실패' };
    for (const run of runs) {
      const row = el('div', 'panel rule-run-row');
      const left = el('div', 'rule-run-row__main');
      const head = el('div', 'rule-run-row__head');
      head.appendChild(el('span', 'badge rule-run-badge rule-run-badge--' + (run.status || 'ok'), stLabels[run.status] || run.status));
      head.appendChild(el('strong', null, run.rule_name || '규칙'));
      if (run.task && run.task.id) {
        if (typeof onOpenTask === 'function') {
          const tb = el('button', 'task-inline-btn', '· ' + run.task.title);
          tb.type = 'button';
          tb.addEventListener('click', () => onOpenTask(run.task.id, tb));
          head.appendChild(tb);
        } else {
          const ta = el('a', 'comment-link', run.task.title);
          ta.href = (base || '') + '/p/' + encodeURIComponent(run.task.id);
          head.appendChild(ta);
        }
      }
      left.appendChild(head);
      left.appendChild(el('p', 'rule-run-row__summary', run.summary || ''));
      row.appendChild(left);

      const meta = el('div', 'rule-run-row__meta muted');
      const actorName = run.actor ? (run.actor.display_name || run.actor.username) : '';
      meta.textContent = (actorName ? actorName + ' · ' : '') + formatDateTime(run.created_at);
      row.appendChild(meta);
      list.appendChild(row);
    }
    targetEl.appendChild(list);
  }

  function renderProjectActivityOnlyView() {
    clear(contentHost);
    const bar = el('div', 'rule-builder__bar');
    const left = el('div', 'rule-builder__left');
    const back = el('button', 'btn btn--quiet btn--small', '← 목록');
    back.type = 'button';
    back.addEventListener('click', renderListView);
    left.append(back, el('strong', null, '전체 규칙 실행 활동'));
    bar.appendChild(left);
    contentHost.appendChild(bar);
    const feed = el('div', 'rule-activity-wrap');
    contentHost.appendChild(feed);
    renderActivityFeed(feed, null);
  }

  function renderBuilderView(draft) {
    clear(contentHost);
    msgEl.textContent = '';

    const builder = el('div', 'rule-builder');

    // 1. 상단 바: 제목 입력 · 사용 중 토글 · [구축 | 활동] · 취소/저장
    const bar = el('div', 'rule-builder__bar');
    const left = el('div', 'rule-builder__left');
    const backBtn = el('button', 'btn btn--quiet btn--small', '← 목록');
    backBtn.type = 'button';
    backBtn.addEventListener('click', renderListView);
    left.appendChild(backBtn);

    const titleInput = el('input', 'input rule-builder__title-input');
    titleInput.type = 'text';
    titleInput.maxLength = 120;
    titleInput.value = draft.name || '';
    titleInput.setAttribute('aria-label', '규칙 이름');
    titleInput.placeholder = buildDefaultTitle(draft.trigger, draft.actions);
    titleInput.disabled = !state.can_manage;
    titleInput.addEventListener('input', () => {
      draft.name = titleInput.value;
    });
    left.appendChild(titleInput);

    const switchWrap = el('div', 'rule-builder__switch-wrap');
    const switchBtn = createSwitchButton(draft.is_enabled !== false, '사용 중 전환', (next) => {
      draft.is_enabled = next;
      switchLbl.textContent = next ? '사용 중' : '꺼짐';
      const statusBadge = builder.querySelector('[data-rule-status-badge]');
      if (statusBadge) {
        statusBadge.textContent = draft.ruleId ? (next ? '사용 중' : '꺼짐') : '신규';
      }
    });
    switchBtn.disabled = !state.can_manage;
    const switchLbl = el('span', 'rule-builder__switch-label', draft.is_enabled !== false ? '사용 중' : '꺼짐');
    switchWrap.append(switchBtn, switchLbl);
    left.appendChild(switchWrap);

    const center = el('div', 'rule-seg');
    center.setAttribute('role', 'tablist');
    center.setAttribute('aria-label', '규칙 보기 전환');
    const buildTabBtn = el('button', 'rule-seg__btn' + (draft.subTab !== 'activity' ? ' is-active' : ''), '구축');
    buildTabBtn.type = 'button';
    buildTabBtn.setAttribute('role', 'tab');
    buildTabBtn.setAttribute('aria-selected', draft.subTab !== 'activity' ? 'true' : 'false');
    const actTabBtn = el('button', 'rule-seg__btn' + (draft.subTab === 'activity' ? ' is-active' : ''), '활동');
    actTabBtn.type = 'button';
    actTabBtn.setAttribute('role', 'tab');
    actTabBtn.setAttribute('aria-selected', draft.subTab === 'activity' ? 'true' : 'false');
    center.append(buildTabBtn, actTabBtn);

    const right = el('div', 'rule-builder__right');
    const cancelBtn = el('button', 'btn btn--quiet btn--small', '취소');
    cancelBtn.type = 'button';
    cancelBtn.addEventListener('click', renderListView);
    right.appendChild(cancelBtn);

    if (state.can_manage) {
      const saveBtn = el('button', 'btn btn--small', '저장');
      saveBtn.type = 'button';
      saveBtn.setAttribute('data-rule-save', '');
      saveBtn.addEventListener('click', async () => {
        msgEl.textContent = '';
        saveBtn.disabled = true;
        const payload = {
          name: titleInput.value.trim(),
          is_enabled: draft.is_enabled !== false,
          trigger: draft.trigger,
          actions: draft.actions,
        };
        const method = draft.ruleId ? 'PATCH' : 'POST';
        const url = draft.ruleId
          ? '/api/projects/' + encodeURIComponent(projectId) + '/rules/' + encodeURIComponent(draft.ruleId)
          : '/api/projects/' + encodeURIComponent(projectId) + '/rules';
        const r = await api(method, url, payload);
        saveBtn.disabled = false;
        if (r.status !== 200 && r.status !== 201) {
          msgEl.textContent = (r.data && r.data.error) || '규칙을 저장하지 못했습니다.';
          return;
        }
        await reloadData();
        if (schemaDirty && typeof onSchemaChanged === 'function') {
          schemaDirty = false;
          await onSchemaChanged();
          return;
        }
        renderListView();
      });
      right.appendChild(saveBtn);
    }

    bar.append(left, center, right);
    builder.appendChild(bar);

    const canvasHost = el('div', 'rule-canvas-host');
    builder.appendChild(canvasHost);
    contentHost.appendChild(builder);

    function updateAutoPlaceholder() {
      titleInput.placeholder = buildDefaultTitle(draft.trigger, draft.actions);
    }

    function buildSectionPicker(currentValue, allowAny, onSelect) {
      const box = el('div', 'rule-sec-ctl');
      const sel = el('select', 'input input--small rule-chip-select');
      sel.disabled = !state.can_manage;
      if (allowAny) {
        const anyOpt = el('option', '', '어느 섹션이든');
        anyOpt.value = '__ANY__';
        sel.appendChild(anyOpt);
      }
      const secs = currentSectionOptions();
      for (const s of secs) {
        const o = el('option', '', s);
        o.value = s;
        sel.appendChild(o);
      }
      const noneOpt = el('option', '', '섹션 없음');
      noneOpt.value = '';
      sel.appendChild(noneOpt);

      if (allowAny && (currentValue === null || currentValue === undefined)) {
        sel.value = '__ANY__';
      } else {
        const strVal = currentValue === null || currentValue === undefined ? '' : String(currentValue);
        if (strVal !== '' && !secs.includes(strVal)) {
          const missingOpt = el('option', '', strVal + ' (새로 추가 필요)');
          missingOpt.value = strVal;
          sel.appendChild(missingOpt);
        }
        sel.value = strVal;
      }

      sel.addEventListener('change', () => {
        if (allowAny && sel.value === '__ANY__') onSelect(null);
        else onSelect(sel.value);
        updateAutoPlaceholder();
      });
      box.appendChild(sel);

      if (state.can_manage) {
        const addBtn = el('button', 'btn btn--quiet btn--small', '+ 새 섹션 만들기');
        addBtn.type = 'button';
        addBtn.setAttribute('data-rule-add-section', '');
        const inlineBox = el('div', 'rule-inline-sec');
        inlineBox.hidden = true;
        const secInput = el('input', 'input input--small');
        secInput.type = 'text';
        secInput.maxLength = 60;
        secInput.placeholder = '예: 업무(완료 후)';
        secInput.setAttribute('aria-label', '새 섹션 이름');
        const okBtn = el('button', 'btn btn--small', '추가');
        okBtn.type = 'button';
        const cancelSecBtn = el('button', 'btn btn--quiet btn--small', '취소');
        cancelSecBtn.type = 'button';

        addBtn.addEventListener('click', () => {
          addBtn.hidden = true;
          inlineBox.hidden = false;
          if (!secInput.value) secInput.value = '업무(완료 후)';
          secInput.focus();
          secInput.select();
        });
        cancelSecBtn.addEventListener('click', () => {
          inlineBox.hidden = true;
          addBtn.hidden = false;
        });
        const submitSec = async () => {
          okBtn.disabled = true;
          const createdName = await ensureNewSection(secInput.value);
          okBtn.disabled = false;
          if (createdName) {
            onSelect(createdName);
            updateAutoPlaceholder();
            drawCanvas();
          }
        };
        okBtn.addEventListener('click', submitSec);
        secInput.addEventListener('keydown', (e) => {
          if (e.key === 'Enter') {
            e.preventDefault();
            submitSec();
          } else if (e.key === 'Escape') {
            e.preventDefault();
            cancelSecBtn.click();
          }
        });
        inlineBox.append(secInput, okBtn, cancelSecBtn);
        box.append(addBtn, inlineBox);
      }
      return box;
    }

    function drawCanvas() {
      clear(canvasHost);
      if (draft.subTab === 'activity') {
        const actWrap = el('div', 'rule-activity-wrap');
        canvasHost.appendChild(actWrap);
        if (!draft.ruleId) {
          actWrap.appendChild(el('p', 'muted', '규칙을 저장한 뒤 실행 활동을 확인할 수 있습니다.'));
        } else {
          renderActivityFeed(actWrap, draft.ruleId);
        }
        return;
      }

      const canvas = el('div', 'rule-canvas');
      const flow = el('div', 'rule-flow');

      // ── 노드 1: 트리거 카드 ──
      const trigCard = el('section', 'rule-node rule-node--trigger');
      const trigTop = el('div', 'rule-node__top');
      const ctxInfo = el('div', 'rule-node__ctx');
      ctxInfo.appendChild(el('span', 'muted', '다음에 있는 작업'));
      const projChip = el('span', 'rule-project-chip');
      const colorDot = el('span', 'task-color task-color--sm' + (state.project.color ? ' moa-' + state.project.color : ''));
      projChip.append(colorDot, el('span', null, state.project.title || '이 프로젝트'));
      ctxInfo.appendChild(projChip);
      const statusBadge = el('span', 'rule-node__status', draft.ruleId ? (draft.is_enabled !== false ? '사용 중' : '꺼짐') : '신규');
      statusBadge.setAttribute('data-rule-status-badge', '');
      trigTop.append(ctxInfo, statusBadge);
      trigCard.appendChild(trigTop);

      const trigBody = el('div', 'rule-node__body');
      const trigIcon = el('div', 'rule-node__icon rule-node__icon--trigger', '✓');
      const trigFields = el('div', 'rule-node__fields');
      const trigBadge = el('span', 'rule-node__badge rule-node__badge--trigger', '⚡ 트리거');
      const trigTitle = el('strong', 'rule-node__title', '1. 조건이 발생하면');
      const trigControls = el('div', 'rule-node__controls');

      const trigSelect = el('select', 'input input--small');
      trigSelect.disabled = !state.can_manage;
      trigSelect.setAttribute('aria-label', '트리거 종류');
      for (const opt of TRIGGER_OPTIONS) {
        const o = el('option', '', opt.label);
        o.value = opt.value;
        trigSelect.appendChild(o);
      }
      trigSelect.value = draft.trigger.type || 'completion_changed';
      trigSelect.addEventListener('change', () => {
        const kind = trigSelect.value;
        const secs = currentSectionOptions();
        if (kind === 'completion_changed') draft.trigger = { type: 'completion_changed', to: 'done' };
        else if (kind === 'status_changed') draft.trigger = { type: 'status_changed', to: 'done' };
        else if (kind === 'section_changed') draft.trigger = { type: 'section_changed', section: secs[0] || '' };
        else draft.trigger = { type: 'task_added', section: null };
        updateAutoPlaceholder();
        drawCanvas();
      });
      trigControls.appendChild(trigSelect);

      if (draft.trigger.type === 'completion_changed') {
        const valSel = el('select', 'input input--small rule-chip-select');
        valSel.disabled = !state.can_manage;
        valSel.setAttribute('aria-label', '완료 조건');
        for (const [v, lbl] of [['done', '완료'], ['incomplete', '미완료']]) {
          const o = el('option', '', lbl);
          o.value = v;
          valSel.appendChild(o);
        }
        valSel.value = draft.trigger.to || 'done';
        valSel.addEventListener('change', () => {
          draft.trigger.to = valSel.value;
          updateAutoPlaceholder();
        });
        trigControls.appendChild(valSel);
      } else if (draft.trigger.type === 'status_changed') {
        const valSel = el('select', 'input input--small rule-chip-select');
        valSel.disabled = !state.can_manage;
        for (const s of STATUS_OPTIONS) {
          const o = el('option', '', s.label);
          o.value = s.value;
          valSel.appendChild(o);
        }
        valSel.value = draft.trigger.to || 'done';
        valSel.addEventListener('change', () => {
          draft.trigger.to = valSel.value;
          updateAutoPlaceholder();
        });
        trigControls.appendChild(valSel);
      } else if (draft.trigger.type === 'section_changed') {
        trigControls.appendChild(buildSectionPicker(draft.trigger.section, false, (val) => {
          draft.trigger.section = val;
        }));
      } else if (draft.trigger.type === 'task_added') {
        trigControls.appendChild(buildSectionPicker(draft.trigger.section, true, (val) => {
          draft.trigger.section = val;
        }));
      }

      trigFields.append(trigBadge, trigTitle, trigControls);
      trigBody.append(trigIcon, trigFields);
      trigCard.appendChild(trigBody);
      flow.appendChild(trigCard);

      // ── 노드 2..N: 동작 카드들 ──
      (draft.actions || []).forEach((act, idx) => {
        flow.appendChild(el('div', 'rule-connector'));

        const actCard = el('section', 'rule-node rule-node--action');
        const actTop = el('div', 'rule-node__top');
        actTop.appendChild(el('span', 'rule-node__badge rule-node__badge--action', '✓ 작업'));
        const actRight = el('div', 'rule-node__top-right');
        actRight.appendChild(el('span', 'rule-node__status', draft.ruleId ? '동작 ' + (idx + 1) : '신규'));
        if (state.can_manage && draft.actions.length > 1) {
          const rmBtn = el('button', 'btn btn--quiet btn--small', '×');
          rmBtn.type = 'button';
          rmBtn.setAttribute('aria-label', '동작 제거');
          rmBtn.addEventListener('click', () => {
            draft.actions.splice(idx, 1);
            updateAutoPlaceholder();
            drawCanvas();
          });
          actRight.appendChild(rmBtn);
        }
        actTop.appendChild(actRight);
        actCard.appendChild(actTop);

        const actBody = el('div', 'rule-node__body');
        const actIcon = el('div', 'rule-node__icon rule-node__icon--action', '→');
        const actFields = el('div', 'rule-node__fields');
        actFields.appendChild(el('strong', 'rule-node__title', (idx + 2) + '. 수행할 작업'));

        const actControls = el('div', 'rule-node__controls');
        const actSelect = el('select', 'input input--small');
        actSelect.disabled = !state.can_manage;
        actSelect.setAttribute('aria-label', '작업 동작 종류');
        for (const opt of ACTION_OPTIONS) {
          const o = el('option', '', opt.label);
          o.value = opt.value;
          actSelect.appendChild(o);
        }
        actSelect.value = act.type || 'move_section';
        actSelect.addEventListener('change', () => {
          const kind = actSelect.value;
          const secs = currentSectionOptions();
          if (kind === 'move_section') draft.actions[idx] = { type: 'move_section', section: pickCompletedSection(secs) };
          else if (kind === 'set_status') draft.actions[idx] = { type: 'set_status', status: 'done' };
          else if (kind === 'set_assignee') draft.actions[idx] = { type: 'set_assignee', username: '' };
          else if (kind === 'set_due_offset') draft.actions[idx] = { type: 'set_due_offset', days: 3 };
          else draft.actions[idx] = { type: 'add_comment', body: '자동화 규칙에 의해 처리되었습니다.' };
          updateAutoPlaceholder();
          drawCanvas();
        });
        actControls.appendChild(actSelect);

        if (act.type === 'move_section') {
          actControls.appendChild(buildSectionPicker(act.section, false, (val) => {
            act.section = val;
          }));
        } else if (act.type === 'set_status') {
          const stSel = el('select', 'input input--small rule-chip-select');
          stSel.disabled = !state.can_manage;
          for (const s of STATUS_OPTIONS) {
            const o = el('option', '', s.label);
            o.value = s.value;
            stSel.appendChild(o);
          }
          stSel.value = act.status || 'done';
          stSel.addEventListener('change', () => {
            act.status = stSel.value;
            updateAutoPlaceholder();
          });
          actControls.appendChild(stSel);
        } else if (act.type === 'set_assignee') {
          const uIn = el('input', 'input input--small');
          uIn.type = 'text';
          uIn.maxLength = 64;
          uIn.placeholder = '사용자 아이디 (비우면 배정 해제)';
          uIn.value = act.username || '';
          uIn.disabled = !state.can_manage;
          uIn.addEventListener('input', () => {
            act.username = uIn.value.trim() || null;
            updateAutoPlaceholder();
          });
          actControls.appendChild(uIn);
        } else if (act.type === 'set_due_offset') {
          const dIn = el('input', 'input input--small');
          dIn.type = 'number';
          dIn.min = '0';
          dIn.max = '365';
          dIn.value = String(act.days ?? 3);
          dIn.disabled = !state.can_manage;
          dIn.addEventListener('input', () => {
            const n = parseInt(dIn.value, 10);
            act.days = Number.isFinite(n) ? Math.max(0, Math.min(365, n)) : 0;
            updateAutoPlaceholder();
          });
          actControls.append(dIn, el('span', 'muted', '일 뒤'));
        } else if (act.type === 'add_comment') {
          const cIn = el('input', 'input input--small rule-comment-input');
          cIn.type = 'text';
          cIn.maxLength = 1000;
          cIn.placeholder = '남길 자동 댓글 문구';
          cIn.value = act.body || '';
          cIn.disabled = !state.can_manage;
          cIn.addEventListener('input', () => {
            act.body = cIn.value;
            updateAutoPlaceholder();
          });
          actControls.appendChild(cIn);
        }

        actFields.appendChild(actControls);
        actBody.append(actIcon, actFields);
        actCard.appendChild(actBody);
        flow.appendChild(actCard);
      });

      if (state.can_manage && (draft.actions || []).length < 5) {
        flow.appendChild(el('div', 'rule-connector'));
        const addStepBtn = el('button', 'btn btn--quiet btn--small rule-add-step', '+ 동작 추가');
        addStepBtn.type = 'button';
        addStepBtn.addEventListener('click', () => {
          draft.actions.push({ type: 'add_comment', body: '자동화 규칙이 적용되었습니다.' });
          updateAutoPlaceholder();
          drawCanvas();
        });
        flow.appendChild(addStepBtn);
      }

      canvas.appendChild(flow);
      canvasHost.appendChild(canvas);
    }

    buildTabBtn.addEventListener('click', () => {
      draft.subTab = 'build';
      buildTabBtn.classList.add('is-active');
      buildTabBtn.setAttribute('aria-selected', 'true');
      actTabBtn.classList.remove('is-active');
      actTabBtn.setAttribute('aria-selected', 'false');
      drawCanvas();
    });
    actTabBtn.addEventListener('click', () => {
      draft.subTab = 'activity';
      actTabBtn.classList.add('is-active');
      actTabBtn.setAttribute('aria-selected', 'true');
      buildTabBtn.classList.remove('is-active');
      buildTabBtn.setAttribute('aria-selected', 'false');
      drawCanvas();
    });

    drawCanvas();
  }

  const ok = await reloadData();
  if (!ok) {
    clear(contentHost);
    contentHost.appendChild(el('p', 'muted', '규칙 탭을 열 수 없습니다.'));
    return;
  }
  renderListView();
}

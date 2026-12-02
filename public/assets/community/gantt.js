// Project Gantt / Timeline View with Critical Path, Baselines, 4 Dependency Types (FS/SS/FF/SF),
// Quarter/Month/Week scale switching, Today scroll, and collapsible No-Due list.
// Built strictly with DOM createElement / createElementNS (DOM API only, zero inline style attributes).

import { dayText, shifted } from './calendar.js?v=0df6d1ffba65';

function clear(node) {
  while (node && node.firstChild) node.removeChild(node.firstChild);
}

function el(tag, cls, text) {
  const n = document.createElement(tag);
  if (cls) n.className = cls;
  if (text !== undefined && text !== null) n.textContent = String(text);
  return n;
}

function daysBetween(a, b) {
  const d1 = new Date(a + 'T00:00:00Z');
  const d2 = new Date(b + 'T00:00:00Z');
  return Math.round((d2 - d1) / 86400000);
}

function computeCriticalPath(datedRows) {
  const byId = new Map();
  for (const r of datedRows) byId.set(r.id, r);
  const memo = new Map();
  const stack = new Set();

  function longestEnd(id) {
    if (memo.has(id)) return memo.get(id);
    if (stack.has(id)) return { len: 0, chain: [] };
    stack.add(id);
    const r = byId.get(id);
    const start = r.start || r.due;
    const due = r.due || r.start;
    const dur = start && due ? Math.max(1, daysBetween(start, due) + 1) : 1;
    let best = { len: 0, chain: [] };
    for (const dep of (r.dependencies || [])) {
      if (byId.has(dep.id)) {
        const sub = longestEnd(dep.id);
        if (sub.len > best.len) best = sub;
      }
    }
    stack.delete(id);
    const res = { len: best.len + dur, chain: [...best.chain, id] };
    memo.set(id, res);
    return res;
  }

  let top = { len: 0, chain: [] };
  for (const r of datedRows) {
    const cur = longestEnd(r.id);
    if (cur.len > top.len) top = cur;
  }
  return new Set(top.chain);
}

export function drawGantt(host, opts) {
  const {
    rows = [],
    projectId,
    api,
    canEdit = false,
    initialScale = 'month',
    onOpenTask,
  } = opts || {};
  clear(host);

  const wrap = el('section', 'gantt-wrap');
  wrap.setAttribute('aria-label', '간트 / 타임라인');

  let scale = initialScale === 'week' || initialScale === 'quarter' ? initialScale : 'month';
  let showCritical = true;
  let showBaseline = false;
  let baselineEntries = null;
  let baselineCapturedAt = null;
  let showNoDue = false;

  const toolbar = el('div', 'list-toolbar');
  const left = el('div', 'list-toolbar__left');
  const right = el('div', 'list-toolbar__right');
  const info = el('span', 'muted');

  const todayStr = dayText(new Date());

  const scales = [
    ['week', '주'],
    ['month', '월'],
    ['quarter', '분기'],
  ];
  const scaleBtns = new Map();
  for (const [k, label] of scales) {
    const b = el('button', 'btn btn--quiet btn--small', label);
    b.type = 'button';
    b.setAttribute('aria-pressed', scale === k ? 'true' : 'false');
    b.addEventListener('click', () => {
      scale = k;
      renderBody();
    });
    scaleBtns.set(k, b);
    left.appendChild(b);
  }

  const todayBtn = el('button', 'btn btn--quiet btn--small', '오늘');
  todayBtn.type = 'button';
  left.appendChild(todayBtn);

  const cpBtn = el('button', 'btn btn--quiet btn--small', '크리티컬 패스');
  cpBtn.type = 'button';
  cpBtn.setAttribute('aria-pressed', 'true');
  cpBtn.addEventListener('click', () => {
    showCritical = !showCritical;
    cpBtn.setAttribute('aria-pressed', showCritical ? 'true' : 'false');
    renderBody();
  });
  right.appendChild(cpBtn);

  const baseToggleBtn = el('button', 'btn btn--quiet btn--small', '기준선 비교');
  baseToggleBtn.type = 'button';
  baseToggleBtn.setAttribute('aria-pressed', 'false');
  baseToggleBtn.addEventListener('click', async () => {
    showBaseline = !showBaseline;
    baseToggleBtn.setAttribute('aria-pressed', showBaseline ? 'true' : 'false');
    if (showBaseline && !baselineEntries && projectId && api) {
      const res = await api('GET', '/api/projects/' + encodeURIComponent(projectId) + '/baseline');
      if (res.status === 200 && res.data && res.data.baseline) {
        baselineEntries = new Map((res.data.baseline.entries || []).map((e) => [e.task_id, e]));
        baselineCapturedAt = res.data.baseline.captured_at;
      } else {
        baselineEntries = new Map();
      }
    }
    renderBody();
  });
  right.appendChild(baseToggleBtn);

  if (canEdit && projectId && api) {
    const saveBaseBtn = el('button', 'btn btn--quiet btn--small', '현재 일정 기준선 저장');
    saveBaseBtn.type = 'button';
    saveBaseBtn.addEventListener('click', async () => {
      const res = await api('PUT', '/api/projects/' + encodeURIComponent(projectId) + '/baseline', {});
      if (res.status === 200 && res.data && res.data.baseline) {
        baselineEntries = new Map((res.data.baseline.entries || []).map((e) => [e.task_id, e]));
        baselineCapturedAt = res.data.baseline.captured_at;
        showBaseline = true;
        baseToggleBtn.setAttribute('aria-pressed', 'true');
        renderBody();
      }
    });
    right.appendChild(saveBaseBtn);
  }

  right.appendChild(info);
  toolbar.appendChild(left);
  toolbar.appendChild(right);
  wrap.appendChild(toolbar);

  const bodyHost = el('div');
  wrap.appendChild(bodyHost);
  host.appendChild(wrap);

  function renderBody() {
    clear(bodyHost);
    for (const [k, btn] of scaleBtns.entries()) {
      btn.setAttribute('aria-pressed', scale === k ? 'true' : 'false');
      btn.classList.toggle('is-active', scale === k);
    }

    const dated = [];
    const noDue = [];
    for (const r of rows) {
      const s = r.start || r.due;
      const d = r.due || r.start;
      if (s && d) {
        dated.push({ row: r, s: s <= d ? s : d, d: s <= d ? d : s });
      } else {
        noDue.push(r);
      }
    }

    info.textContent = baselineCapturedAt
      ? '기준선: ' + String(baselineCapturedAt).slice(0, 10)
      : '';

    const pxPerDay = scale === 'week' ? 36 : (scale === 'quarter' ? 8 : 20);
    let minDay = todayStr;
    let maxDay = shifted(todayStr, 21);
    for (const item of dated) {
      if (item.s < minDay) minDay = item.s;
      if (item.d > maxDay) maxDay = item.d;
    }
    minDay = shifted(minDay, -3);
    maxDay = shifted(maxDay, 7);
    const totalDays = Math.max(14, daysBetween(minDay, maxDay) + 1);
    const svgW = Math.max(640, totalDays * pxPerDay);
    const headH = 28;
    const rowH = 37;
    const svgH = headH + Math.max(1, dated.length) * rowH;

    const criticalSet = showCritical ? computeCriticalPath(dated.map((x) => x.row)) : new Set();

    const split = el('div', 'gantt-split');
    const tablePane = el('div', 'gantt-table');
    const headCell = el('div', 'gantt-row-label');
    headCell.appendChild(el('strong', '', '작업 (' + dated.length + ')'));
    headCell.appendChild(el('span', 'muted', '선행'));
    tablePane.appendChild(headCell);

    dated.forEach((item) => {
      const r = item.row;
      const line = el('div', 'gantt-row-label');
      if (criticalSet.has(r.id)) line.setAttribute('data-critical', 'true');
      const titleSpan = el('span', 'task-row__title', (r.work_item_type === 'milestone' ? '◆ ' : '') + r.title);
      const depCount = Array.isArray(r.dependencies) ? r.dependencies.length : 0;
      const metaSpan = el('span', 'muted', depCount ? String(depCount) : '');
      line.appendChild(titleSpan);
      line.appendChild(metaSpan);
      line.addEventListener('click', () => {
        if (typeof onOpenTask === 'function') onOpenTask(r.id, line);
      });
      tablePane.appendChild(line);
    });

    const scrollPane = el('div', 'gantt-scroll');
    const ns = 'http://www.w3.org/2000/svg';
    const svg = document.createElementNS(ns, 'svg');
    svg.classList.add('gantt-svg');
    svg.setAttribute('width', String(svgW));
    svg.setAttribute('height', String(svgH));
    svg.setAttribute('viewBox', '0 0 ' + svgW + ' ' + svgH);
    svg.setAttribute('role', 'img');
    svg.setAttribute('aria-label', '프로젝트 간트 차트');

    const stepDays = scale === 'week' ? 1 : (scale === 'quarter' ? 14 : 7);
    for (let i = 0; i < totalDays; i += stepDays) {
      const x = i * pxPerDay;
      const gline = document.createElementNS(ns, 'line');
      gline.setAttribute('x1', String(x));
      gline.setAttribute('y1', '0');
      gline.setAttribute('x2', String(x));
      gline.setAttribute('y2', String(svgH));
      gline.classList.add('gantt-grid-line');
      svg.appendChild(gline);

      const dLabel = shifted(minDay, i).slice(5);
      const t = document.createElementNS(ns, 'text');
      t.setAttribute('x', String(x + 4));
      t.setAttribute('y', '18');
      t.classList.add('gantt-head-text');
      t.textContent = dLabel;
      svg.appendChild(t);
    }

    const todayOffset = daysBetween(minDay, todayStr);
    if (todayOffset >= 0 && todayOffset <= totalDays) {
      const tx = todayOffset * pxPerDay + Math.round(pxPerDay / 2);
      const tline = document.createElementNS(ns, 'line');
      tline.setAttribute('x1', String(tx));
      tline.setAttribute('y1', '0');
      tline.setAttribute('x2', String(tx));
      tline.setAttribute('y2', String(svgH));
      tline.classList.add('gantt-today-line');
      svg.appendChild(tline);
    }

    const rowPos = new Map();
    dated.forEach((item, idx) => {
      const r = item.row;
      const x1 = daysBetween(minDay, item.s) * pxPerDay;
      const spanDays = Math.max(1, daysBetween(item.s, item.d) + 1);
      const w = Math.max(8, spanDays * pxPerDay - 4);
      const yMid = headH + idx * rowH + Math.round(rowH / 2);
      rowPos.set(r.id, { x1, x2: x1 + w, yMid });

      if (showBaseline && baselineEntries && baselineEntries.has(r.id)) {
        const b = baselineEntries.get(r.id);
        const bs = b.start || b.due;
        const bd = b.due || b.start;
        if (bs && bd) {
          const bx = daysBetween(minDay, bs) * pxPerDay;
          const bw = Math.max(6, (Math.max(1, daysBetween(bs, bd) + 1)) * pxPerDay - 4);
          const brect = document.createElementNS(ns, 'rect');
          brect.setAttribute('x', String(bx));
          brect.setAttribute('y', String(yMid + 4));
          brect.setAttribute('width', String(bw));
          brect.setAttribute('height', '6');
          brect.setAttribute('rx', '2');
          brect.classList.add('gantt-bar--baseline');
          svg.appendChild(brect);
        }
      }

      if (r.work_item_type === 'milestone') {
        const mx = x1 + Math.round(pxPerDay / 2);
        const dia = document.createElementNS(ns, 'polygon');
        const pts = [
          mx + ',' + (yMid - 8),
          (mx + 8) + ',' + yMid,
          mx + ',' + (yMid + 8),
          (mx - 8) + ',' + yMid,
        ].join(' ');
        dia.setAttribute('points', pts);
        dia.classList.add('gantt-milestone');
        dia.addEventListener('click', () => {
          if (typeof onOpenTask === 'function') onOpenTask(r.id);
        });
        svg.appendChild(dia);
      } else {
        const rect = document.createElementNS(ns, 'rect');
        rect.setAttribute('x', String(x1));
        rect.setAttribute('y', String(yMid - 10));
        rect.setAttribute('width', String(w));
        rect.setAttribute('height', '18');
        rect.setAttribute('rx', '4');
        rect.classList.add(criticalSet.has(r.id) ? 'gantt-bar--critical' : 'gantt-bar');
        rect.addEventListener('click', () => {
          if (typeof onOpenTask === 'function') onOpenTask(r.id);
        });
        svg.appendChild(rect);

        const lbl = document.createElementNS(ns, 'text');
        lbl.setAttribute('x', String(x1 + w + 6));
        lbl.setAttribute('y', String(yMid + 3));
        lbl.classList.add('gantt-label-text');
        lbl.textContent = r.title.slice(0, 24);
        svg.appendChild(lbl);
      }
    });

    // 선후행 4종(FS/SS/FF/SF) 연결선 그리기
    for (const item of dated) {
      const succPos = rowPos.get(item.row.id);
      if (!succPos) continue;
      for (const dep of (item.row.dependencies || [])) {
        const predPos = rowPos.get(dep.id);
        if (!predPos) continue;
        const dt = dep.dep_type || 'FS';
        const sx = dt === 'SS' || dt === 'SF' ? predPos.x1 : predPos.x2;
        const ex = dt === 'FF' || dt === 'SF' ? succPos.x2 : succPos.x1;
        const midX = sx <= ex ? Math.round((sx + ex) / 2) : sx + 12;
        const path = document.createElementNS(ns, 'path');
        path.setAttribute(
          'd',
          'M ' + sx + ' ' + predPos.yMid +
          ' L ' + midX + ' ' + predPos.yMid +
          ' L ' + midX + ' ' + succPos.yMid +
          ' L ' + ex + ' ' + succPos.yMid,
        );
        path.classList.add('gantt-edge');
        svg.appendChild(path);
      }
    }

    scrollPane.appendChild(svg);
    split.appendChild(tablePane);
    split.appendChild(scrollPane);
    bodyHost.appendChild(split);

    todayBtn.onclick = () => {
      const targetX = Math.max(0, daysBetween(minDay, todayStr) * pxPerDay - 120);
      scrollPane.scrollTo({ left: targetX, behavior: 'smooth' });
    };

    if (noDue.length > 0) {
      const box = el('section', 'gantt-nodue');
      const tog = el(
        'button',
        'btn btn--quiet btn--small',
        (showNoDue ? '▾ 날짜 없음 숨기기 (' : '▸ 날짜 없음 작업 보기 (') + noDue.length + ')',
      );
      tog.type = 'button';
      tog.setAttribute('aria-expanded', showNoDue ? 'true' : 'false');
      const list = el('ul', 'task-list__rows');
      list.hidden = !showNoDue;
      for (const r of noDue) {
        const li = el('li', 'task-row');
        const btn = el('button', 'task-inline-btn', r.title);
        btn.type = 'button';
        btn.addEventListener('click', () => {
          if (typeof onOpenTask === 'function') onOpenTask(r.id, btn);
        });
        li.appendChild(btn);
        li.appendChild(el('span', 'muted', r.assignee ? (r.assignee.display_name || r.assignee.username) : '미배정'));
        li.appendChild(el('span', 'muted', '날짜 없음'));
        list.appendChild(li);
      }
      tog.addEventListener('click', () => {
        showNoDue = !showNoDue;
        list.hidden = !showNoDue;
        tog.setAttribute('aria-expanded', showNoDue ? 'true' : 'false');
        tog.textContent = (showNoDue ? '▾ 날짜 없음 숨기기 (' : '▸ 날짜 없음 작업 보기 (') + noDue.length + ')';
      });
      box.appendChild(tog);
      box.appendChild(list);
      bodyHost.appendChild(box);
    }
  }

  renderBody();
}

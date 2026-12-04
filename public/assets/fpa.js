/* 경영통계(FP&A) 화면.
 * - /fpa/api/summary 한 번으로 받은 집계를 브라우저에서 보여 준다. 숫자는 서버가 엑셀에서 읽은 값 그대로다.
 * - CSP(script-src 'self')를 지키기 위해 DOM API(createElement·textContent·SVG createElementNS)만 쓴다.
 *   문자열을 HTML 로 해석하는 API 와 inline style 은 쓰지 않는다. */
(function () {
  'use strict';

  var root = document.getElementById('fpa-app');
  if (!root) { return; }

  var API = (root.getAttribute('data-api-base') || '/fpa/api').replace(/\/$/, '');
  var CSRF = root.getAttribute('data-csrf') || '';
  var SVG_NS = 'http://www.w3.org/2000/svg';
  var VIEWS = ['overview', 'pl', 'cash', 'funnel', 'sim', 'health'];
  var VIEW_TITLES = {
    overview: '전사 경영 요약',
    pl: '손익 · 수익성',
    cash: '자금 · 현금흐름',
    funnel: '퍼널 · 마케팅',
    sim: '6개월 추정 시뮬레이션',
    health: '자료 수집 현황'
  };

  var state = {
    data: null,
    brand: '',
    site: '',
    month: '',
    view: 'overview',
    plEntity: 'hospital',
    simSite: '',
    sim: { growth: 0, cogs: 0, marketing: 0, sga: 0 },
    busy: false,
    error: ''
  };

  // ---------------------------------------------------------------- DOM 도우미

  function el(tag, props, kids) {
    var n = document.createElement(tag);
    if (props) {
      Object.keys(props).forEach(function (k) {
        var v = props[k];
        if (v === null || v === undefined || v === false) { return; }
        if (k === 'text') { n.textContent = v; }
        else if (k === 'class') { n.className = v; }
        else if (k.slice(0, 2) === 'on' && typeof v === 'function') { n.addEventListener(k.slice(2), v); }
        else { n.setAttribute(k, v === true ? '' : String(v)); }
      });
    }
    (kids || []).forEach(function (c) {
      if (c === null || c === undefined || c === false) { return; }
      n.appendChild(typeof c === 'string' ? document.createTextNode(c) : c);
    });
    return n;
  }

  function svg(tag, attrs, kids) {
    var n = document.createElementNS(SVG_NS, tag);
    Object.keys(attrs || {}).forEach(function (k) {
      if (k === 'text') { n.textContent = attrs[k]; } else { n.setAttribute(k, String(attrs[k])); }
    });
    (kids || []).forEach(function (c) { if (c) { n.appendChild(c); } });
    return n;
  }

  // ---------------------------------------------------------------- 숫자 서식·집계

  function won(n) {
    if (n === null || n === undefined || !isFinite(n)) { return '–'; }
    var a = Math.abs(n);
    if (a >= 1e8) {
      return (n / 1e8).toLocaleString('ko-KR', { minimumFractionDigits: 1, maximumFractionDigits: 1 }) + '억';
    }
    if (a >= 1e4) { return Math.round(n / 1e4).toLocaleString('ko-KR') + '만'; }
    return Math.round(n).toLocaleString('ko-KR');
  }

  function pct(x, digits) {
    if (x === null || x === undefined || !isFinite(x)) { return '–'; }
    return (x * 100).toFixed(digits === undefined ? 1 : digits) + '%';
  }

  function count(n) {
    if (n === null || n === undefined || !isFinite(n)) { return '–'; }
    return Math.round(n).toLocaleString('ko-KR');
  }

  function ratio(a, b) {
    return (a === null || b === null || !b) ? null : a / b;
  }

  function relChange(cur, prev) {
    return (cur === null || prev === null || !prev) ? null : (cur - prev) / Math.abs(prev);
  }

  function plus(a, b) {
    if (a === null && b === null) { return null; }
    return (a || 0) + (b || 0);
  }

  function monthLabel(m) { return m ? m.slice(2).replace('-', '.') : ''; }

  function addMonths(ym, k) {
    var y = parseInt(ym.slice(0, 4), 10);
    var mo = parseInt(ym.slice(5, 7), 10) - 1 + k;
    return String(y + Math.floor(mo / 12)) + '-' + ('0' + String((mo % 12) + 1)).slice(-2);
  }

  function monthRow(arr, m) {
    for (var i = 0; i < arr.length; i += 1) { if (arr[i].month === m) { return arr[i]; } }
    return null;
  }

  function sumField(sites, key, m, field) {
    var total = 0;
    var any = false;
    sites.forEach(function (s) {
      var r = monthRow(s[key], m);
      if (r) { total += Number(r[field]) || 0; any = true; }
    });
    return any ? total : null;
  }

  function sitesFiltered() {
    return state.data.sites.filter(function (s) {
      return (!state.brand || s.brand === state.brand) && (!state.site || s.id === state.site);
    });
  }

  function prevMonth(m) {
    var ms = state.data.months;
    var i = ms.indexOf(m);
    return i > 0 ? ms[i - 1] : null;
  }

  function series(sites, key, field) {
    return state.data.months.map(function (m) { return sumField(sites, key, m, field); });
  }

  // ---------------------------------------------------------------- 공용 조각

  function selectField(label, options, value, onChange) {
    var s = el('select', { 'aria-label': label });
    options.forEach(function (o) {
      s.appendChild(el('option', { value: o[0], text: o[1], selected: o[0] === value }));
    });
    s.addEventListener('change', function () { onChange(s.value); });
    return el('label', { class: 'fpa-field' }, [el('span', { text: label }), s]);
  }

  function pill(text, cls) {
    return el('span', { class: 'fpa-delta ' + (cls || ''), text: text });
  }

  function deltaPill(change, goodWhenUp) {
    if (change === null || !isFinite(change)) { return pill('전월 –', 'is-flat'); }
    var up = change >= 0;
    var good = goodWhenUp === false ? !up : up;
    var txt = '전월 ' + (up ? '+' : '') + (change * 100).toFixed(1) + '%';
    return pill(txt, change === 0 ? 'is-flat' : (good ? 'is-up' : 'is-down'));
  }

  function pointPill(diff) {
    if (diff === null || !isFinite(diff)) { return pill('전월 –', 'is-flat'); }
    var txt = '전월 ' + (diff >= 0 ? '+' : '') + (diff * 100).toFixed(1) + '%p';
    return pill(txt, diff === 0 ? 'is-flat' : (diff > 0 ? 'is-up' : 'is-down'));
  }

  function kpi(label, value, sub, pillNode) {
    return el('article', { class: 'fpa-kpi' }, [
      el('p', { class: 'fpa-kpi__label', text: label }),
      el('p', { class: 'fpa-kpi__value', text: value }),
      el('p', { class: 'fpa-kpi__sub', text: sub || '' }),
      pillNode || null
    ]);
  }

  function panel(title, kids, note) {
    return el('section', { class: 'fpa-panel' }, [
      title ? el('h2', { class: 'fpa-panel__title', text: title }) : null,
      note ? el('p', { class: 'help', text: note }) : null
    ].concat(kids || []));
  }

  function table(headers, rows, caption) {
    var head = el('tr', null, headers.map(function (h, i) {
      return el('th', { scope: 'col', class: i === 0 ? '' : 'fpa-num', text: h });
    }));
    var body = rows.map(function (r) {
      return el('tr', null, r.map(function (c, i) {
        var cell = (c !== null && typeof c === 'object') ? c : { t: c };
        return el(i === 0 ? 'th' : 'td', {
          scope: i === 0 ? 'row' : null,
          class: (i === 0 ? '' : 'fpa-num ') + (cell.cls || ''),
          text: String(cell.t === null || cell.t === undefined ? '–' : cell.t)
        });
      }));
    });
    return el('div', { class: 'fpa-tablewrap' }, [
      el('table', { class: 'fpa-table' }, [
        caption ? el('caption', { class: 'sr-only', text: caption }) : null,
        el('thead', null, [head]),
        el('tbody', null, body)
      ])
    ]);
  }

  function emptyNote(text) {
    return el('p', { class: 'help fpa-empty', text: text });
  }

  // ---------------------------------------------------------------- SVG 차트 (막대 + 선)

  function chart(opts) {
    var labels = opts.labels;
    var n = labels.length;
    var all = [];
    (opts.bars || []).forEach(function (v) { if (v !== null && isFinite(v)) { all.push(v); } });
    opts.lines.forEach(function (l) {
      l.values.forEach(function (v) { if (v !== null && isFinite(v)) { all.push(v); } });
    });
    if (!n || !all.length) { return emptyNote('표시할 월별 자료가 아직 없습니다.'); }

    var W = 640;
    var H = 260;
    var L = 56;
    var R = 14;
    var T = 14;
    var B = 30;
    var min = Math.min(0, Math.min.apply(null, all));
    var max = Math.max(0, Math.max.apply(null, all));
    if (max === min) { max = min + 1; }
    function y(v) { return T + (H - T - B) * (1 - (v - min) / (max - min)); }
    function x(i) { return L + (W - L - R) * ((i + 0.5) / n); }

    var s = svg('svg', {
      viewBox: '0 0 ' + W + ' ' + H, class: 'fpa-chart', role: 'img', 'aria-label': opts.ariaLabel || '월별 추이'
    });
    for (var t = 0; t <= 4; t += 1) {
      var gv = min + (max - min) * t / 4;
      var gy = y(gv);
      s.appendChild(svg('line', { x1: L, x2: W - R, y1: gy, y2: gy, class: 'fpa-grid' }));
      s.appendChild(svg('text', { x: L - 6, y: gy + 4, class: 'fpa-axis', 'text-anchor': 'end', text: won(gv) }));
    }
    s.appendChild(svg('line', { x1: L, x2: W - R, y1: y(0), y2: y(0), class: 'fpa-zero' }));

    var bw = (W - L - R) / n * 0.55;
    (opts.bars || []).forEach(function (v, i) {
      if (v === null || !isFinite(v)) { return; }
      var top = Math.min(y(v), y(0));
      s.appendChild(svg('rect', {
        x: x(i) - bw / 2, y: top, width: bw, height: Math.max(1, Math.abs(y(v) - y(0))),
        class: 'fpa-bar' + (v < 0 ? ' is-neg' : '')
      }, [svg('title', { text: monthLabel(labels[i]) + ' ' + (opts.barName || '') + ' ' + won(v) })]));
    });

    opts.lines.forEach(function (line) {
      var d = '';
      var pen = false;
      line.values.forEach(function (v, i) {
        if (v === null || !isFinite(v)) { pen = false; return; }
        d += (pen ? 'L' : 'M') + x(i).toFixed(1) + ' ' + y(v).toFixed(1) + ' ';
        pen = true;
      });
      if (d) { s.appendChild(svg('path', { d: d.trim(), class: 'fpa-line ' + line.cls })); }
      line.values.forEach(function (v, i) {
        if (v === null || !isFinite(v)) { return; }
        s.appendChild(svg('circle', { cx: x(i), cy: y(v), r: 3, class: 'fpa-dot ' + line.cls },
          [svg('title', { text: monthLabel(labels[i]) + ' ' + line.name + ' ' + (line.pctFmt ? pct(v) : won(v)) })]));
      });
    });

    labels.forEach(function (m, i) {
      s.appendChild(svg('text', { x: x(i), y: H - 10, class: 'fpa-axis', 'text-anchor': 'middle', text: monthLabel(m) }));
    });

    var legend = [];
    if (opts.bars && opts.barName) {
      legend.push(el('li', null, [el('span', { class: 'fpa-swatch is-bar' }), opts.barName]));
    }
    opts.lines.forEach(function (l) {
      legend.push(el('li', null, [el('span', { class: 'fpa-swatch ' + l.cls }), l.name]));
    });
    return el('div', { class: 'fpa-chartbox' }, [s, el('ul', { class: 'fpa-legend' }, legend)]);
  }

  // ---------------------------------------------------------------- 상단 필터

  function renderToolbar() {
    var d = state.data;
    var brandOpts = [['', '전체 브랜드']].concat(d.brands.map(function (b) { return [b, b]; }));
    var siteOpts = [['', '전체 지점']].concat(d.sites
      .filter(function (s) { return !state.brand || s.brand === state.brand; })
      .map(function (s) { return [s.id, s.brand + ' ' + s.branch]; }));
    var monthOpts = d.months.slice().reverse().map(function (m) { return [m, m]; });
    var generated = d.generated_at ? d.generated_at.slice(0, 16).replace('T', ' ') : '';
    return el('div', { class: 'fpa-toolbar', role: 'group', 'aria-label': '보기 조건' }, [
      selectField('브랜드', brandOpts, state.brand, function (v) { state.brand = v; state.site = ''; render(); }),
      selectField('지점', siteOpts, state.site, function (v) { state.site = v; render(); }),
      selectField('기준월', monthOpts, state.month, function (v) { state.month = v; render(); }),
      el('span', {
        class: 'fpa-badge ' + (d.data_mode === 'live' ? 'is-live' : 'is-demo'),
        text: d.data_mode === 'live' ? '실제 수집' : '합성 데모',
        title: d.data_mode === 'live' ? '서버에 연결된 사업장 자료를 읽은 숫자입니다' : '자료 폴더가 연결되기 전의 예시 숫자입니다'
      }),
      el('button', {
        type: 'button', class: 'btn btn--quiet', 'data-fpa-refresh': '', disabled: state.busy,
        text: state.busy ? '불러오는 중…' : '새로고침', onclick: refresh
      }),
      generated ? el('span', { class: 'help', text: '자료 생성 ' + generated }) : null
    ]);
  }

  // ---------------------------------------------------------------- 보기 1: 전사 경영 요약

  function viewOverview() {
    var sites = sitesFiltered();
    var m = state.month;
    var pm = prevMonth(m);
    var hRev = sumField(sites, 'pl_hospital', m, 'revenue');
    var hOp = sumField(sites, 'pl_hospital', m, 'operating_profit');
    var pRev = pm ? sumField(sites, 'pl_hospital', pm, 'revenue') : null;
    var pOp = pm ? sumField(sites, 'pl_hospital', pm, 'operating_profit') : null;
    var margin = ratio(hOp, hRev);
    var pMargin = ratio(pOp, pRev);
    var mRev = sumField(sites, 'pl_mso', m, 'revenue');
    var mOp = sumField(sites, 'pl_mso', m, 'operating_profit');
    var pmRev = pm ? sumField(sites, 'pl_mso', pm, 'revenue') : null;
    var cash = plus(sumField(sites, 'cash_hospital', m, 'closing'), sumField(sites, 'cash_mso', m, 'closing'));
    var pCash = pm ? plus(sumField(sites, 'cash_hospital', pm, 'closing'), sumField(sites, 'cash_mso', pm, 'closing')) : null;
    var fRev = sumField(sites, 'funnel', m, 'total_revenue');
    var fTgt = sumField(sites, 'funnel', m, 'target_revenue');
    var att = ratio(fRev, fTgt);

    var cards = el('div', { class: 'fpa-kpis' }, [
      kpi('병원 매출', won(hRev), m, deltaPill(relChange(hRev, pRev))),
      kpi('병원 영업이익', won(hOp), '영업이익률 ' + pct(margin),
        pointPill(margin !== null && pMargin !== null ? margin - pMargin : null)),
      kpi('MSO 매출', won(mRev), 'MSO 영업이익 ' + won(mOp), deltaPill(relChange(mRev, pmRev))),
      kpi('기말 자금(병원+MSO)', won(cash), '월말 잔액 합계', deltaPill(relChange(cash, pCash))),
      kpi('목표 달성률', pct(att), '퍼널 기준 매출 ' + won(fRev) + ' / 목표 ' + won(fTgt), null)
    ]);

    var ids = sites.map(function (s) { return s.id; });
    var alerts = state.data.alerts.filter(function (a) { return ids.indexOf(a.site) >= 0; });
    var alertNodes = alerts.slice(0, 8).map(function (a) {
      return el('li', { class: 'fpa-alert is-' + a.severity }, [
        el('strong', { text: a.site + ' · ' + a.rule }),
        el('span', { text: a.message }),
        a.month ? el('span', { class: 'fpa-alert__month', text: a.month }) : null
      ]);
    });
    var alertPanel = panel('주의가 필요한 항목', [
      alertNodes.length ? el('ul', { class: 'fpa-alerts' }, alertNodes) : emptyNote('고정 기준에 걸린 항목이 없습니다.')
    ], '이익률 3%p 이상 하락 · 목표 90% 미만 · 광고비 35% 초과 · 현금 20% 이상 감소 · 자료 수집 누락');

    var trend = panel('월별 병원 매출 · 영업이익 추이', [chart({
      labels: state.data.months,
      bars: series(sites, 'pl_hospital', 'revenue'),
      barName: '병원 매출',
      lines: [
        { name: '병원 영업이익', values: series(sites, 'pl_hospital', 'operating_profit'), cls: 'is-a' },
        { name: 'MSO 영업이익', values: series(sites, 'pl_mso', 'operating_profit'), cls: 'is-b' }
      ],
      ariaLabel: '월별 병원 매출과 영업이익 추이'
    })]);

    var rows = sites.map(function (s) {
      var h = monthRow(s.pl_hospital, m);
      var ms = monthRow(s.pl_mso, m);
      var f = monthRow(s.funnel, m);
      var c = monthRow(s.cash_hospital, m);
      var cm = monthRow(s.cash_mso, m);
      var marginCell = h && h.margin_rate !== null ? pct(h.margin_rate) : '–';
      var attCell = f && f.target_attainment !== null ? f.target_attainment : null;
      return [
        s.brand + ' ' + s.branch,
        won(h ? h.revenue : null),
        won(h ? h.operating_profit : null),
        { t: marginCell, cls: h && h.operating_profit < 0 ? 'is-down' : '' },
        won(ms ? ms.revenue : null),
        { t: pct(attCell), cls: attCell !== null && attCell < 0.9 ? 'is-down' : '' },
        { t: pct(f ? f.ad_ratio : null), cls: f && f.ad_ratio > 0.35 ? 'is-down' : '' },
        won(c || cm ? plus(c ? c.closing : null, cm ? cm.closing : null) : null),
        s.ready_slots + '/' + s.total_slots
      ];
    });
    var cmp = panel('사업장 비교 · ' + m, [
      rows.length ? table(['사업장', '병원 매출', '병원 영업이익', '영업이익률', 'MSO 매출', '목표 달성률', '광고비 비중', '기말 자금', '자료 수집'],
        rows, '사업장별 기준월 비교') : emptyNote('선택한 조건에 맞는 사업장이 없습니다.')
    ]);
    return [cards, alertPanel, trend, cmp];
  }

  // ---------------------------------------------------------------- 보기 2: 손익

  var PL_KEYS = { hospital: 'pl_hospital', mso: 'pl_mso', combined: 'pl_combined' };
  var PL_NAMES = { hospital: '병원 별도', mso: 'MSO 별도', combined: '단순합산(내부거래 제거 전 참고)' };

  function entityToggle(current, names, onPick) {
    return el('div', { class: 'fpa-toggle', role: 'group', 'aria-label': '손익 기준' }, Object.keys(names).map(function (k) {
      return el('button', {
        type: 'button', class: 'btn btn--quiet btn--small', 'aria-pressed': k === current ? 'true' : 'false',
        text: names[k], onclick: function () { onPick(k); }
      });
    }));
  }

  function viewPl() {
    var sites = sitesFiltered();
    var key = PL_KEYS[state.plEntity];
    var fields = ['revenue', 'cogs', 'gross_profit', 'sga', 'operating_profit', 'net_income'];
    var months = state.data.months;
    var agg = months.map(function (m) {
      var o = { month: m };
      fields.forEach(function (f) { o[f] = sumField(sites, key, m, f); });
      o.margin = ratio(o.operating_profit, o.revenue);
      return o;
    });
    var tableRows = agg.filter(function (o) { return o.revenue !== null; }).reverse().map(function (o) {
      return [o.month, won(o.revenue), won(o.cogs), won(o.gross_profit), won(o.sga),
        { t: won(o.operating_profit), cls: o.operating_profit < 0 ? 'is-down' : '' },
        { t: pct(o.margin), cls: o.margin !== null && o.margin < 0 ? 'is-down' : '' }, won(o.net_income)];
    });
    var note = state.plEntity === 'combined'
      ? '병원과 MSO를 단순히 더한 값입니다. 둘 사이의 내부거래(수수료 등)가 제거되지 않아 매출이 부풀어 보일 수 있습니다.'
      : '수집된 사업장 손익 엑셀의 월별 값을 그대로 읽은 것입니다(단위 원, 화면은 억/만 표기).';
    return [
      panel('손익 · 수익성 — ' + PL_NAMES[state.plEntity], [
        entityToggle(state.plEntity, PL_NAMES, function (k) { state.plEntity = k; render(); }),
        chart({
          labels: months, bars: agg.map(function (o) { return o.revenue; }), barName: '매출액',
          lines: [
            { name: '영업이익', values: agg.map(function (o) { return o.operating_profit; }), cls: 'is-a' },
            { name: '영업이익률(참고)', values: agg.map(function (o) { return o.margin === null ? null : o.margin * Math.max.apply(null, agg.map(function (x) { return x.revenue || 0; })); }), cls: 'is-b', pctFmt: false }
          ],
          ariaLabel: '월별 매출액과 영업이익'
        })
      ], note),
      panel('월별 손익표', [
        tableRows.length ? table(['월', '매출액', '매출원가', '매출총이익', '판관비', '영업이익', '영업이익률', '당기순이익'],
          tableRows, '월별 손익표') : emptyNote('이 조건에서 읽은 손익 자료가 없습니다. 자료 수집 현황을 확인해 주세요.')
      ])
    ];
  }

  // ---------------------------------------------------------------- 보기 3: 자금

  function cashTable(sites, key, title) {
    var fields = ['opening', 'inflow', 'outflow', 'net_change', 'closing'];
    var rows = state.data.months.map(function (m) {
      var o = { m: m };
      fields.forEach(function (f) { o[f] = sumField(sites, key, m, f); });
      return o;
    }).filter(function (o) { return o.closing !== null; }).reverse().map(function (o) {
      return [o.m, won(o.opening), won(o.inflow), won(o.outflow),
        { t: won(o.net_change), cls: o.net_change < 0 ? 'is-down' : '' }, won(o.closing)];
    });
    return panel(title, [rows.length
      ? table(['월', '기초잔액', '입금', '출금', '순증감', '기말잔액'], rows, title)
      : emptyNote('이 조건에서 읽은 자금수지 자료가 없습니다.')]);
  }

  function viewCash() {
    var sites = sitesFiltered();
    return [
      panel('월별 기말 자금', [chart({
        labels: state.data.months,
        bars: series(sites, 'cash_hospital', 'net_change'), barName: '병원 순증감',
        lines: [
          { name: '병원 기말잔액', values: series(sites, 'cash_hospital', 'closing'), cls: 'is-a' },
          { name: 'MSO 기말잔액', values: series(sites, 'cash_mso', 'closing'), cls: 'is-b' }
        ],
        ariaLabel: '월별 기말 자금과 병원 순증감'
      })], '자금수지표의 기초·입금·출금·기말잔액을 월별로 읽었습니다.'),
      cashTable(sites, 'cash_hospital', '병원 자금수지'),
      cashTable(sites, 'cash_mso', 'MSO 자금수지')
    ];
  }

  // ---------------------------------------------------------------- 보기 4: 퍼널

  function viewFunnel() {
    var sites = sitesFiltered();
    var months = state.data.months;
    var rows = months.map(function (m) {
      var rev = sumField(sites, 'funnel', m, 'total_revenue');
      var tgt = sumField(sites, 'funnel', m, 'target_revenue');
      var mkt = sumField(sites, 'funnel', m, 'marketing_cost');
      var ad = sumField(sites, 'funnel', m, 'ad_cost');
      var db = sumField(sites, 'funnel', m, 'total_db');
      var vis = sumField(sites, 'funnel', m, 'visits');
      return { m: m, rev: rev, tgt: tgt, att: ratio(rev, tgt), mkt: mkt, ad: ad, adr: ratio(ad, rev), db: db, vis: vis,
        cpa: ratio(ad, db) };
    });
    var tableRows = rows.filter(function (o) { return o.rev !== null; }).reverse().map(function (o) {
      return [o.m, won(o.rev), won(o.tgt), { t: pct(o.att), cls: o.att !== null && o.att < 0.9 ? 'is-down' : '' },
        won(o.mkt), won(o.ad), { t: pct(o.adr), cls: o.adr !== null && o.adr > 0.35 ? 'is-down' : '' },
        count(o.db), count(o.vis), won(o.cpa)];
    });
    return [
      panel('매출 vs 목표', [chart({
        labels: months, bars: rows.map(function (o) { return o.rev; }), barName: '총매출',
        lines: [{ name: '총매출 목표', values: rows.map(function (o) { return o.tgt; }), cls: 'is-b' }],
        ariaLabel: '월별 총매출과 목표'
      })], '퍼널 성과지표 엑셀의 총매출·목표·마케팅비·광고비·DB·내원수를 월별로 읽었습니다.'),
      panel('월별 퍼널 지표', [tableRows.length
        ? table(['월', '총매출', '목표', '달성률', '마케팅비', '광고비', '광고비 비중', 'DB', '내원수', 'DB당 광고비'],
          tableRows, '월별 퍼널 지표')
        : emptyNote('이 조건에서 읽은 퍼널 자료가 없습니다.')])
    ];
  }

  // ---------------------------------------------------------------- 보기 5: 6개월 추정 시뮬레이션

  function simBase() {
    var sites = state.simSite
      ? state.data.sites.filter(function (s) { return s.id === state.simSite; })
      : sitesFiltered();
    var withRev = state.data.months.filter(function (m) {
      var r = sumField(sites, 'pl_hospital', m, 'revenue');
      return r !== null && r > 0;
    });
    var last = withRev.slice(-3);
    if (!last.length) { return null; }
    function avg(key, field) {
      var t = 0;
      last.forEach(function (m) { t += sumField(sites, key, m, field) || 0; });
      return t / last.length;
    }
    return {
      rev: avg('pl_hospital', 'revenue'), cogs: avg('pl_hospital', 'cogs'), sga: avg('pl_hospital', 'sga'),
      mkt: avg('funnel', 'marketing_cost'), lastMonth: last[last.length - 1], months: last.length
    };
  }

  function simRows(base) {
    var g = state.sim.growth / 100;
    var rows = [];
    for (var k = 1; k <= 6; k += 1) {
      var rev = base.rev * Math.pow(1 + g, k);
      var cogsRatio = (base.rev ? base.cogs / base.rev : 0) + state.sim.cogs / 100;
      var cogs = rev * cogsRatio;
      var sga = base.sga * (1 + state.sim.sga / 100);
      var mktExtra = base.mkt * (state.sim.marketing / 100);
      var op = rev - cogs - sga - mktExtra;
      var baseOp = base.rev - base.cogs - base.sga;
      rows.push({ m: addMonths(base.lastMonth, k), rev: rev, cogs: cogs, sga: sga, mkt: mktExtra, op: op, baseOp: baseOp });
    }
    return rows;
  }

  function downloadCsv(rows) {
    var lines = [['월', '매출', '매출원가', '판관비', '마케팅 조정', '영업이익', '기준 영업이익', '차이'].join(',')];
    rows.forEach(function (r) {
      lines.push([r.m, Math.round(r.rev), Math.round(r.cogs), Math.round(r.sga), Math.round(r.mkt),
        Math.round(r.op), Math.round(r.baseOp), Math.round(r.op - r.baseOp)].join(','));
    });
    if (typeof Blob === 'undefined' || !window.URL || !window.URL.createObjectURL) { return; }
    var blob = new Blob(['\uFEFF' + lines.join('\r\n')], { type: 'text/csv;charset=utf-8' });
    var url = window.URL.createObjectURL(blob);
    var a = el('a', { href: url, download: 'fpa-simulation.csv' });
    document.body.appendChild(a);
    a.click();
    document.body.removeChild(a);
    window.setTimeout(function () { window.URL.revokeObjectURL(url); }, 1000);
  }

  function renderSimOutput(box) {
    var base = simBase();
    box.replaceChildren();
    if (!base) { box.appendChild(emptyNote('이 조건에서는 최근 병원 손익 자료가 없어 추정할 수 없습니다.')); return; }
    var rows = simRows(base);
    var total = rows.reduce(function (t, r) { return t + r.op; }, 0);
    var baseTotal = rows.reduce(function (t, r) { return t + r.baseOp; }, 0);
    box.appendChild(el('div', { class: 'fpa-kpis' }, [
      kpi('6개월 누적 영업이익(시나리오)', won(total), '기준 ' + base.lastMonth + ' 이후 6개월', null),
      kpi('기준 누적(현 수준 유지)', won(baseTotal), '최근 ' + base.months + '개월 평균 유지', null),
      kpi('차이', won(total - baseTotal), total - baseTotal >= 0 ? '개선' : '악화',
        pill(total - baseTotal >= 0 ? '+' + won(total - baseTotal) : won(total - baseTotal), total - baseTotal >= 0 ? 'is-up' : 'is-down'))
    ]));
    box.appendChild(chart({
      labels: rows.map(function (r) { return r.m; }), bars: rows.map(function (r) { return r.op; }), barName: '시나리오 영업이익',
      lines: [{ name: '기준 영업이익', values: rows.map(function (r) { return r.baseOp; }), cls: 'is-b' }],
      ariaLabel: '6개월 추정 영업이익'
    }));
    box.appendChild(table(['월', '매출', '매출원가', '판관비', '마케팅 조정', '영업이익', '기준 영업이익', '차이'],
      rows.map(function (r) {
        return [r.m, won(r.rev), won(r.cogs), won(r.sga), won(r.mkt),
          { t: won(r.op), cls: r.op < 0 ? 'is-down' : '' }, won(r.baseOp), won(r.op - r.baseOp)];
      }), '6개월 추정 표'));
    box.appendChild(el('p', null, [el('button', {
      type: 'button', class: 'btn btn--quiet', 'data-fpa-csv': '', text: 'CSV로 내려받기', onclick: function () { downloadCsv(rows); }
    })]));
  }

  function slider(label, key, min, max, step, unit) {
    var out = el('output', { class: 'fpa-slider__out', text: state.sim[key] + unit });
    var input = el('input', { type: 'range', min: min, max: max, step: step, value: state.sim[key], 'aria-label': label });
    input.addEventListener('input', function () {
      state.sim[key] = parseFloat(input.value);
      out.textContent = state.sim[key] + unit;
      var box = document.getElementById('fpa-sim-out');
      if (box) { renderSimOutput(box); }
    });
    return el('label', { class: 'fpa-slider' }, [el('span', { class: 'fpa-slider__label', text: label }), input, out]);
  }

  function viewSim() {
    var siteOpts = [['', '현재 필터의 합계']].concat(state.data.sites.map(function (s) { return [s.id, s.brand + ' ' + s.branch]; }));
    var box = el('div', { id: 'fpa-sim-out', class: 'fpa-simout' });
    var controls = el('div', { class: 'fpa-simcontrols' }, [
      selectField('추정 대상', siteOpts, state.simSite, function (v) {
        state.simSite = v;
        renderSimOutput(box);
      }),
      slider('매출 성장률(월)', 'growth', -10, 10, 0.5, '%'),
      slider('원가율 변화', 'cogs', -5, 5, 0.5, '%p'),
      slider('마케팅비 증감', 'marketing', -50, 50, 5, '%'),
      slider('판관비 증감', 'sga', -20, 20, 1, '%'),
      el('button', {
        type: 'button', class: 'btn btn--quiet', text: '값 초기화', onclick: function () {
          state.sim = { growth: 0, cogs: 0, marketing: 0, sga: 0 };
          render();
        }
      })
    ]);
    renderSimOutput(box);
    return [panel('6개월 추정 시뮬레이션', [controls, box],
      '최근 3개월 병원 손익 평균을 출발점으로 가늠해 보는 참고용 계산입니다. 보고용 확정 숫자가 아니며 저장되지 않습니다. 마케팅비는 판관비에 이미 포함되어 있다고 보고 변화분만 더합니다.')];
  }

  // ---------------------------------------------------------------- 보기 6: 자료 수집 현황

  function viewHealth() {
    var sites = sitesFiltered();
    if (!sites.length) { return [emptyNote('선택한 조건에 맞는 사업장이 없습니다.')]; }
    return sites.map(function (s) {
      var slotRows = s.slots.map(function (sl) {
        return [sl.label || sl.id, sl.dept || '–', { t: sl.status === 'ok' ? '수집됨' : '누락', cls: sl.status === 'ok' ? '' : 'is-down' },
          String(sl.file_count)];
      });
      var pay = s.payroll_summary;
      var depts = pay.dept_counts.map(function (d) { return el('li', { text: d.dept + ' ' + d.count + '명' }); });
      return panel(s.brand + ' ' + s.branch, [
        el('p', { class: 'fpa-ready' }, [
          el('progress', { max: Math.max(1, s.total_slots), value: s.ready_slots, 'aria-label': '자료 수집 진행' }),
          el('span', { text: ' ' + s.ready_slots + '/' + s.total_slots + '칸 수집 (' + s.readiness_pct.toFixed(0) + '%)' })
        ]),
        slotRows.length ? table(['자료', '담당 부서', '상태', '파일 수'], slotRows, s.name + ' 자료 수집 현황') : emptyNote('수집 칸 정보가 없습니다.'),
        el('div', { class: 'fpa-payroll' }, [
          el('h3', { text: '인원 요약' }),
          el('p', { text: '급여대장 기준 ' + pay.headcount + '명' }),
          depts.length ? el('ul', { class: 'fpa-chips' }, depts) : null,
          el('p', { class: 'help', text: pay.note })
        ])
      ], s.generated_at ? '자료 생성 ' + s.generated_at.slice(0, 16).replace('T', ' ') : '');
    });
  }

  // ---------------------------------------------------------------- 그리기

  var RENDERERS = {
    overview: viewOverview, pl: viewPl, cash: viewCash, funnel: viewFunnel, sim: viewSim, health: viewHealth
  };

  function syncNav() {
    var links = document.querySelectorAll('[data-fpa-nav]');
    for (var i = 0; i < links.length; i += 1) {
      var on = links[i].getAttribute('data-fpa-nav') === state.view;
      links[i].classList.toggle('is-active', on);
      if (on) { links[i].setAttribute('aria-current', 'page'); } else { links[i].removeAttribute('aria-current'); }
    }
  }

  function render() {
    root.replaceChildren();
    syncNav();
    if (state.error) {
      root.appendChild(el('p', { class: 'notice', role: 'alert', text: state.error }));
    }
    if (!state.data) { return; }
    root.appendChild(renderToolbar());
    root.appendChild(el('h2', { class: 'fpa-viewtitle', text: VIEW_TITLES[state.view] }));
    RENDERERS[state.view]().forEach(function (n) { root.appendChild(n); });
  }

  function applyHash() {
    var h = (window.location.hash || '').replace(/^#/, '');
    state.view = VIEWS.indexOf(h) >= 0 ? h : 'overview';
    render();
  }

  function adopt(data) {
    state.data = data;
    state.error = '';
    if (!data.months || data.months.indexOf(state.month) < 0) {
      state.month = data.latest_month || (data.months.length ? data.months[data.months.length - 1] : '');
    }
    if (state.brand && data.brands.indexOf(state.brand) < 0) { state.brand = ''; }
    if (state.site && !data.sites.some(function (s) { return s.id === state.site; })) { state.site = ''; }
  }

  function failure(res) {
    if (res.status === 401) { return '로그인이 필요합니다. 다시 로그인해 주세요.'; }
    if (res.status === 403) { return '경영통계를 볼 수 있는 권한이 없습니다(관리자·팀장 전용).'; }
    return '경영통계를 불러오지 못했습니다(' + res.status + '). 잠시 뒤 다시 시도해 주세요.';
  }

  function load(url, init) {
    return window.fetch(url, init).then(function (res) {
      if (!res.ok) { throw new Error(failure(res)); }
      return res.json();
    });
  }

  function refresh() {
    if (state.busy) { return; }
    state.busy = true;
    render();
    load(API + '/refresh', {
      method: 'POST', credentials: 'same-origin', headers: { 'X-CSRF-Token': CSRF, 'Accept': 'application/json' }
    }).then(adopt).catch(function (e) { state.error = e.message; }).then(function () {
      state.busy = false;
      render();
    });
  }

  window.addEventListener('hashchange', applyHash);
  load(API + '/summary', { credentials: 'same-origin', headers: { 'Accept': 'application/json' } })
    .then(adopt)
    .catch(function (e) { state.error = e.message || '경영통계를 불러오지 못했습니다.'; })
    .then(applyHash);
})();

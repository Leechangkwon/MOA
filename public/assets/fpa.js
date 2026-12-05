/* 경영통계(FP&A) 화면.
 * - /fpa/api/summary 한 번으로 받은 집계를 브라우저에서 보여 준다. 숫자는 서버가 엑셀에서 읽은 값 그대로다.
 *   6개월 추정손익 화면은 fpa-sim.js · fpa-calc.js 가 맡는다.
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
    sim: '6개월 추정손익',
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
    return [cards, launchStrip(), alertPanel, trend, cmp];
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

  // ---------------------------------------------------------------- 보기 5: 6개월 추정손익 (fpa-sim.js)

  function siteChoices() {
    return state.data.sites.map(function (s) { return { id: s.id, label: s.brand + ' ' + s.branch, ready: s.ready_slots }; });
  }

  function viewSim() {
    if (!window.FPASim || !window.FPACalc) {
      return [emptyNote('6개월 추정손익 화면을 불러오지 못했습니다. 페이지를 새로 고쳐 주세요.')];
    }
    return window.FPASim.view({
      api: API,
      sites: siteChoices(),
      site: state.simSite,
      setSite: function (id) { state.simSite = id; },
      rerender: render,
      refresh: refresh,
      current: function () { return state.view; }
    });
  }

  /* 전사 요약 위에 지점별 6개월 추정손익 바로가기 */
  function launchStrip() {
    var cards = state.data.sites.map(function (s) {
      var full = s.total_slots > 0 && s.ready_slots === s.total_slots;
      return el('button', {
        type: 'button', class: 'fpa-s-launch__card', 'data-launch': s.id,
        onclick: function () { state.simSite = s.id; window.location.hash = '#sim'; }
      }, [
        el('strong', { text: s.brand + ' ' + s.branch }),
        el('span', { class: 'help', text: '자료 ' + s.ready_slots + '/' + s.total_slots + '칸' + (full ? ' · 계산 가능' : ' · 일부 자료 없음') }),
        el('span', { class: 'fpa-s-launch__go', text: '6개월 추정손익 열기 →' })
      ]);
    });
    return panel('지점별 6개월 추정손익 바로 열기', [el('div', { class: 'fpa-s-launch' }, cards)],
      '박종신 팀장 시안 4 · v16.1 화면과 같은 구성(KPI · 돈의 흐름 · 8개월 표 · Index 가정)을 지점별로 엽니다.');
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
    if (state.view !== 'sim') { root.appendChild(renderToolbar()); }
    root.appendChild(el('h2', { class: 'fpa-viewtitle', text: VIEW_TITLES[state.view] }));
    RENDERERS[state.view]().forEach(function (n) { root.appendChild(n); });
  }

  function applyHash() {
    var h = (window.location.hash || '').replace(/^#/, '');
    state.view = VIEWS.indexOf(h) >= 0 ? h : 'overview';
    render();
  }

  function adopt(data) {
    if (window.FPASim) { window.FPASim.reset(); }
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

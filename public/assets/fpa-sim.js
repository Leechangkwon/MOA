/* 경영통계(FP&A) · 6개월 추정손익 화면.
 * 박종신 팀장 시안 4 · v16.1 화면의 구성(KPI 8칸 · 그림 · 표 · Index 가정 · 계산 근거 · RAW)을 모아 안에서 그대로 보여 준다.
 * 계산은 fpa-calc.js(FPACalc)가 브라우저에서 하고, 자료는 서버가 개인정보를 뺀 /fpa/api/bundle/{사업장} 만 쓴다.
 * CSP(script-src 'self' · style-src 'self')를 지키기 위해 DOM API(createElement · textContent · SVG createElementNS)만 쓰고
 * inline style 은 쓰지 않는다. 막대·선 위치는 모두 SVG 좌표로 그린다. */
(function () {
  'use strict';

  var SVG_NS = 'http://www.w3.org/2000/svg';
  var EI = [2, 3, 4, 5, 6, 7];
  var CTX = null;
  var uid = 0;

  var S = {
    bundles: {},
    memo: {},
    opts: {},
    off: {},
    tab: 'rep',
    mode: {},
    rowsMode: 'all',
    notes: false,
    valMode: 'amt',
    cell: null,
    sideBox: null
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

  function sv(tag, attrs, kids) {
    var n = document.createElementNS(SVG_NS, tag);
    Object.keys(attrs || {}).forEach(function (k) {
      var v = attrs[k];
      if (v === null || v === undefined) { return; }
      if (k === 'text') { n.textContent = v; } else { n.setAttribute(k, String(v)); }
    });
    (kids || []).forEach(function (c) { if (c) { n.appendChild(c); } });
    return n;
  }

  function num(v) { return (typeof v === 'number' && isFinite(v)) ? v : null; }
  function sum(a) { return a.reduce(function (s, v) { return s + (num(v) || 0); }, 0); }

  function fm(v, d) {
    v = num(v);
    if (v === null) { return '–'; }
    d = d === undefined ? 1 : d;
    var neg = v < -0.5 * Math.pow(10, -d);
    return (neg ? '−' : '') + Math.abs(v).toLocaleString('ko-KR', { minimumFractionDigits: d, maximumFractionDigits: d });
  }
  function f0(v) { return fm(v, 0); }
  function fp(v) { v = num(v); return v === null ? '–' : (v < -0.0005 ? '−' : '') + Math.abs(v * 100).toFixed(1) + '%'; }
  function sgn(v, d) {
    v = num(v);
    if (v === null) { return '–'; }
    d = d || 0;
    return (v > 0.05 ? '+' : v < -0.05 ? '−' : '') + Math.abs(v).toLocaleString('ko-KR', { minimumFractionDigits: d, maximumFractionDigits: d });
  }
  function niceNum(x) {
    if (!(x > 0)) { return 1; }
    var p = Math.pow(10, Math.floor(Math.log(x) / Math.LN10));
    var f = x / p;
    return (f <= 1 ? 1 : f <= 2 ? 2 : f <= 2.5 ? 2.5 : f <= 5 ? 5 : 10) * p;
  }
  function tickList(lo, hi, n) {
    var st = niceNum((hi - lo) / n);
    var a = [];
    for (var t = Math.ceil(lo / st) * st; t <= hi + 1e-9; t += st) { a.push(Math.round(t * 1000) / 1000); }
    return a;
  }
  function tot(M, k) { return sum(EI.map(function (i) { return M.S[k][i]; })); }
  function arr(M, k) { return M.S[k].map(function (v) { return num(v); }); }

  function note(text, cls) { return el('p', { class: 'help fpa-s-note ' + (cls || ''), text: text }); }
  function box(title, kids, cls) {
    return el('section', { class: 'fpa-panel fpa-s-box ' + (cls || '') }, [
      title ? el('h3', { class: 'fpa-panel__title', text: title }) : null
    ].concat(kids || []));
  }
  function sec(no, title, extra, kids) {
    return el('section', { class: 'fpa-panel fpa-s-sec' }, [
      el('header', { class: 'fpa-s-sec__head' }, [
        el('span', { class: 'fpa-s-no', text: String(no) }),
        el('h3', { class: 'fpa-s-sec__title', text: title }),
        extra ? el('span', { class: 'fpa-s-ex', text: extra }) : null
      ])
    ].concat(kids || []));
  }
  function seg(items, current, onPick, label) {
    return el('span', { class: 'fpa-s-seg', role: 'group', 'aria-label': label }, items.map(function (it) {
      return el('button', {
        type: 'button', class: 'btn btn--small', 'aria-pressed': it[0] === current ? 'true' : 'false',
        text: it[1], onclick: function () { onPick(it[0]); }
      });
    }));
  }
  function legend(items) {
    return el('ul', { class: 'fpa-legend' }, items.map(function (it) {
      return el('li', null, [el('span', { class: 'fpa-swatch ' + it[0] }), it[1]]);
    }));
  }

  // ---------------------------------------------------------------- 상태 · 계산

  function currentOpt(site) {
    if (!S.opts[site]) { S.opts[site] = {}; }
    return S.opts[site];
  }

  /* 화면에 입력한 값(문자열 · 숫자 · 빈칸)을 FPACalc.calc 가 읽는 옵션으로 바꾼다. 빈칸은 자동값. */
  function buildOpt(site) {
    var u = currentOpt(site);
    var o = { mode: S.mode[site] || 'A', site: site };
    ['floorH', 'floorM', 'feeAdj', 'minMsoProfit', 'headDelta', 'perHeadCost', 'welfarePer', 'kLabor', 'kAd', 'kOther', 'feeDiscount', 'msoLaborAdd'].forEach(function (k) {
      if (num(u[k]) !== null) { o[k] = u[k]; }
    });
    if (num(u.feeAdjFrom) !== null) { o.feeAdjFrom = u.feeAdjFrom; }
    if (num(u.heads) !== null) { o.heads = u.heads; }
    if (num(u.seasonWeight) !== null) { o.seasonWeight = u.seasonWeight / 100; }
    if (u.loanFrom) { o.newLoan = { from: u.loanFrom, amount: num(u.loanAmount) || 0, monthly: num(u.loanMonthly) || 0 }; }
    if (u.targets && u.targets.some(function (v) { return num(v) !== null; })) { o.targets = u.targets.slice(0, 6); }
    return o;
  }

  function computeFor(site) {
    var c = S.bundles[site];
    if (!c || c.status !== 'ok') { return null; }
    var off = S.off[site] || [];
    var key = JSON.stringify([buildOpt(site), off, c.data.generated_at || '']);
    var m = S.memo[site];
    if (m && m.key === key) { return m; }
    m = { key: key, M: null, base: null, error: '', fb: null };
    try {
      m.fb = window.FPACalc.withoutSlots(c.data, off);
      m.M = window.FPACalc.calc(m.fb, buildOpt(site));
      m.base = window.FPACalc.calc(m.fb, { mode: S.mode[site] || 'A', site: site });
    } catch (e) {
      m.error = (e && e.message) ? e.message : '계산할 수 없습니다';
    }
    S.memo[site] = m;
    return m;
  }

  function ensureBundle(site) {
    var c = S.bundles[site];
    if (c) { return c; }
    c = S.bundles[site] = { status: 'loading', data: null, error: '' };
    window.fetch(CTX.api + '/bundle/' + encodeURIComponent(site), { credentials: 'same-origin', headers: { Accept: 'application/json' } })
      .then(function (res) {
        if (!res.ok) { throw new Error(res.status === 404 ? '이 사업장의 자료를 찾지 못했습니다.' : '자료를 불러오지 못했습니다(' + res.status + ').'); }
        return res.json();
      })
      .then(function (d) { c.status = 'ok'; c.data = d; })
      .catch(function (e) { c.status = 'error'; c.error = e.message || '자료를 불러오지 못했습니다.'; })
      .then(function () { if (CTX && CTX.current() === 'sim') { CTX.rerender(); } });
    return c;
  }

  function again() {
    var y = window.pageYOffset || 0;
    CTX.rerender();
    if (!/jsdom/i.test(window.navigator.userAgent || '') && y) { window.scrollTo(0, y); }
  }

  // ---------------------------------------------------------------- 작은 그림 (SVG)

  function sparkline(values, asLine) {
    var w = 200;
    var h = 34;
    var a = values.map(function (v) { return num(v) || 0; });
    var s = sv('svg', { viewBox: '0 0 ' + w + ' ' + h, class: 'fpa-s-spark', 'aria-hidden': 'true', preserveAspectRatio: 'none' });
    var n = a.length;
    var cw = w / n;
    if (asLine) {
      var lo = Math.min.apply(null, a);
      var hi = Math.max.apply(null, a);
      if (hi === lo) { hi = lo + 1; }
      var pts = a.map(function (v, i) { return (cw * i + cw / 2).toFixed(1) + ',' + (h - 4 - (v - lo) / (hi - lo) * (h - 10)).toFixed(1); });
      s.appendChild(sv('polyline', { points: pts.join(' '), class: 'fpa-s-spark__line' }));
      var lp = pts[pts.length - 1].split(',');
      s.appendChild(sv('circle', { cx: lp[0], cy: lp[1], r: 2.8, class: 'fpa-s-spark__dot' }));
      return s;
    }
    var mx = Math.max.apply(null, a.map(Math.abs)) || 1;
    var hasNeg = a.some(function (v) { return v < 0; });
    var base = hasNeg ? h / 2 : h - 2;
    var scale = (hasNeg ? h / 2 - 3 : h - 6) / mx;
    a.forEach(function (v, i) {
      var bh = Math.max(1, Math.abs(v) * scale);
      var y = v >= 0 ? base - bh : base;
      s.appendChild(sv('rect', { x: (cw * i + cw * 0.18).toFixed(1), y: y.toFixed(1), width: (cw * 0.64).toFixed(1), height: bh.toFixed(1), class: 'fpa-s-spark__bar' + (v < 0 ? ' is-neg' : '') }));
    });
    s.appendChild(sv('line', { x1: 0, x2: w, y1: base, y2: base, class: 'fpa-s-spark__zero' }));
    return s;
  }

  /* 막대 묶음 + 선 + 가로선. 추정 구간(estFrom 이후)은 배경을 깐다. */
  function barsChart(o) {
    var W = o.W || 520;
    var H = o.H || 230;
    var top = 18;
    var bot = 30;
    var left = 46;
    var right = 8;
    var all = [];
    o.series.forEach(function (s) { s.v.forEach(function (x) { if (num(x) !== null) { all.push(x); } }); });
    (o.lines || []).forEach(function (s) { s.v.forEach(function (x) { if (num(x) !== null) { all.push(x); } }); });
    if (o.hline) { all.push(o.hline.v); }
    var lo = Math.min.apply(null, all.concat([0]));
    var hi = Math.max.apply(null, all.concat([0]));
    if (hi === lo) { hi = lo + 1; }
    var st = niceNum((hi - lo) / 4);
    var min = Math.floor(lo / st) * st;
    var max = Math.ceil(hi / st) * st;
    var y = function (v) { return top + (max - v) / (max - min) * (H - top - bot); };
    var n = o.cats.length;
    var cw = (W - left - right) / n;
    var ns = o.series.length;
    var bw = Math.min(22, cw * 0.7 / ns);
    var s = sv('svg', { viewBox: '0 0 ' + W + ' ' + H, class: 'fpa-s-svg', role: 'img', 'aria-label': o.aria || '' });
    if (o.estFrom !== undefined) {
      s.appendChild(sv('rect', { x: left + cw * o.estFrom, y: top - 10, width: cw * (n - o.estFrom), height: H - top - bot + 10, class: 'fpa-s-estbg' }));
    }
    tickList(min, max, 4).forEach(function (t) {
      s.appendChild(sv('line', { x1: left - 6, x2: W - right, y1: y(t), y2: y(t), class: t === 0 ? 'fpa-s-zero' : 'fpa-s-grid' }));
      s.appendChild(sv('text', { x: left - 10, y: y(t) + 4, 'text-anchor': 'end', class: 'fpa-s-t', text: t.toLocaleString('ko-KR') }));
    });
    o.cats.forEach(function (c, i) {
      var cx = left + i * cw + cw / 2;
      o.series.forEach(function (se, j) {
        var v = num(se.v[i]);
        if (v === null) { return; }
        var x = cx - ns * bw / 2 + j * bw;
        var y0 = y(0);
        var y1 = y(v);
        s.appendChild(sv('rect', {
          x: x + 1, y: Math.min(y0, y1), width: Math.max(1, bw - 2), height: Math.max(1, Math.abs(y1 - y0)),
          class: (typeof se.cls === 'function' ? se.cls(i) : se.cls) + (v < 0 && se.negcls ? ' ' + se.negcls : '')
        }, [sv('title', { text: c + ' ' + fm(v) })]));
      });
      s.appendChild(sv('text', { x: cx, y: H - 12, 'text-anchor': 'middle', class: 'fpa-s-t' + (o.estFrom !== undefined && i >= o.estFrom ? ' is-est' : ''), text: c }));
    });
    (o.lines || []).forEach(function (ln) {
      var pts = [];
      ln.v.forEach(function (v, i) { if (num(v) !== null) { pts.push((left + i * cw + cw / 2).toFixed(1) + ',' + y(v).toFixed(1)); } });
      if (pts.length) { s.appendChild(sv('polyline', { points: pts.join(' '), class: ln.cls })); }
    });
    if (o.hline) {
      s.appendChild(sv('line', { x1: left, x2: W - right, y1: y(o.hline.v), y2: y(o.hline.v), class: o.hline.cls }));
      s.appendChild(sv('text', { x: W - right - 2, y: y(o.hline.v) - 4, 'text-anchor': 'end', class: 'fpa-s-t is-strong', text: o.hline.label }));
    }
    return s;
  }

  /* 작은 흐름 그림: 선(기말 현금 · 채권 잔액) 또는 발생 대비 지급 이중 막대 */
  function miniChart(o) {
    var W = 420;
    var H = o.h || 86;
    var top = 14;
    var bot = 18;
    var left = 4;
    var right = 58;
    var n = o.cats.length;
    var cw = (W - left - right) / n;
    var span = (o.max - o.min) || 1;
    var y = function (v) { return top + (o.max - v) / span * (H - top - bot); };
    var s = sv('svg', { viewBox: '0 0 ' + W + ' ' + H, class: 'fpa-s-svg fpa-s-svg--mini', role: 'img', 'aria-label': o.aria || '' });
    s.appendChild(sv('rect', { x: left + cw * 2, y: top - 8, width: cw * (n - 2), height: H - top - bot + 8, class: 'fpa-s-estbg' }));
    if (o.floor !== undefined && o.floor !== null) {
      s.appendChild(sv('line', { x1: left, x2: W - right, y1: y(o.floor), y2: y(o.floor), class: 'fpa-s-floor' }));
      s.appendChild(sv('text', { x: W - right + 4, y: y(o.floor) + 4, class: 'fpa-s-t is-neg', text: '하한 ' + f0(o.floor) }));
    }
    if (o.pair) {
      o.pair[0].forEach(function (a, i) {
        var b = o.pair[1][i];
        a = num(a) || 0;
        b = num(b) || 0;
        var x = left + i * cw + cw * 0.2;
        var bw = cw * 0.6;
        s.appendChild(sv('rect', { x: x, y: y(a), width: bw, height: Math.max(0, y(0) - y(a)), class: 'fpa-s-pair-out' }));
        s.appendChild(sv('rect', { x: x + 3, y: y(Math.max(b, 0)), width: bw - 6, height: Math.max(0, y(0) - y(Math.max(b, 0))), class: i < 2 ? 'fpa-s-act' : 'fpa-s-est' }));
        if (a - b > 1) { s.appendChild(sv('text', { x: x + bw / 2, y: y(a) - 3, 'text-anchor': 'middle', class: 'fpa-s-t is-neg', text: '−' + f0(a - b) })); }
      });
    } else {
      var pts = o.line.map(function (v, i) { return (left + i * cw + cw / 2).toFixed(1) + ',' + y(num(v) || 0).toFixed(1); });
      s.appendChild(sv('polyline', { points: pts.join(' '), class: o.cls || 'fpa-s-line' }));
      o.line.forEach(function (v, i) {
        var p = pts[i].split(',');
        s.appendChild(sv('circle', { cx: p[0], cy: p[1], r: 2.4, class: i >= 2 ? 'fpa-s-dot is-est' : 'fpa-s-dot' }));
        if (i === 0 || i === n - 1) { s.appendChild(sv('text', { x: p[0], y: Number(p[1]) - 6, 'text-anchor': 'middle', class: 'fpa-s-t is-strong', text: f0(v) })); }
      });
    }
    o.cats.forEach(function (c, i) {
      s.appendChild(sv('text', { x: left + i * cw + cw / 2, y: H - 4, 'text-anchor': 'middle', class: 'fpa-s-t', text: c }));
    });
    return s;
  }

  function fstep(label, value, hot, svgNode, hint) {
    return el('div', { class: 'fpa-s-fstep' }, [
      el('div', { class: 'fpa-s-fstep__l' }, [label, el('b', { class: hot ? 'is-est' : '', text: value })]),
      svgNode,
      hint ? el('p', { class: 'help', text: hint }) : null
    ]);
  }

  function rangeOf(a, pad, floor) {
    var v = a.filter(function (x) { return num(x) !== null; });
    var lo = Math.min.apply(null, v.concat(floor !== undefined && floor !== null ? [floor] : []));
    var hi = Math.max.apply(null, v.concat(floor !== undefined && floor !== null ? [floor] : []));
    var p = (hi - lo) * pad || 20;
    return [Math.max(0, lo - p), hi + p];
  }

  // ---------------------------------------------------------------- 보고 탭의 구간

  function kpiList(M) {
    var Sx = M.S;
    var mon = function (i) { return M.MON[i].replace('월', ''); };
    var negs = function (k) { return EI.filter(function (i) { return (num(Sx[k][i]) || 0) < -0.05; }); };
    var vals = function (k) { return EI.map(function (i) { return Sx[k][i]; }); };
    return [
      { l: '병원 매출', t: '6개월', v: tot(M, 'rev'), s: vals('rev'), key: 'rev' },
      { l: '병원 영업이익', t: '6개월', v: tot(M, 'op'), s: vals('op'), key: 'op', d: negs('op').length ? '적자 ' + negs('op').length + '개월' : '적자 없음' },
      { l: 'EBITDA − 인출금 − 이자', t: '6개월', v: tot(M, 'kx'), s: vals('kx'), key: 'kx', add: 1, d: negs('kx').length ? '마이너스 ' + negs('kx').length + '개월 (' + negs('kx').map(mon).join(' · ') + '월)' : '' },
      { l: 'MSO 영업이익', t: '6개월', v: tot(M, 'mOp'), s: vals('mOp'), key: 'mOp' },
      { l: 'MSO채권', t: M.MON[7] + '말 잔액', v: Sx.ar[7], s: vals('ar'), key: 'ar', line: 1, add: 1 },
      { l: '테크채무', t: M.MON[7] + '말 잔액', v: Sx.tech[7], s: vals('tech'), key: 'tech', line: 1, add: 1 },
      { l: '최소 필요 매출 대비', t: '6개월', v: tot(M, 'medGap'), s: vals('medGap'), key: 'medGap', add: 1, sign: 1 },
      { l: '인출 과부족 (자금)', t: '6개월', v: tot(M, 'drawGap'), s: vals('drawGap'), key: 'drawGap', add: 1, sign: 1 }
    ];
  }

  function jumpToRow(key) {
    var tr = document.querySelector('tr[data-key="' + key + '"]');
    if (!tr) { return; }
    if (tr.scrollIntoView) { tr.scrollIntoView({ behavior: 'smooth', block: 'center' }); }
    tr.classList.add('is-hit');
    window.setTimeout(function () { tr.classList.remove('is-hit'); }, 1800);
  }

  function kpiCards(M) {
    return el('div', { class: 'fpa-s-kpis' }, kpiList(M).map(function (k) {
      var neg = num(k.v) !== null && k.v < -0.05;
      return el('button', {
        type: 'button', class: 'fpa-s-kpi' + (k.add ? ' is-add' : ''), title: k.d || '', 'data-kpi': k.key,
        onclick: function () { jumpToRow(k.key); }
      }, [
        el('span', { class: 'fpa-s-kpi__l' }, [k.l, el('i', { text: k.t })]),
        el('span', { class: 'fpa-s-kpi__v' + (neg ? ' is-neg' : ''), text: k.sign ? sgn(k.v) : f0(k.v) }),
        el('span', { class: 'fpa-s-kpi__d', text: k.d || ' ' }),
        sparkline(k.s, !!k.line)
      ]);
    }));
  }

  function trendChart(M) {
    var D = M.trend;
    var n = D.length;
    var W = 1180;
    var H = 250;
    var top = 24;
    var base = 200;
    var x0 = 50;
    var mx = Math.max.apply(null, D.map(function (d) { return Math.max(num(d.v) || 0, num(d.t) || 0, num(d.min) || 0); })) || 1;
    var sc = niceNum(mx * 1.1 / 4) * 4;
    var k = (base - top) / sc;
    var gap = (W - x0 - 10) / n;
    var w = Math.min(36, gap * 0.6);
    var id = 'fpa-hat-' + (uid += 1);
    var s = sv('svg', { viewBox: '0 0 ' + W + ' ' + H, class: 'fpa-s-svg fpa-s-svg--wide', role: 'img', 'aria-label': '18개월 매출 추이' });
    s.appendChild(sv('defs', {}, [sv('pattern', { id: id, width: 6, height: 6, patternUnits: 'userSpaceOnUse', patternTransform: 'rotate(45)' }, [
      sv('rect', { width: 6, height: 6, class: 'fpa-s-sheet' }), sv('line', { x1: 0, y1: 0, x2: 0, y2: 6, class: 'fpa-s-hatchline', 'stroke-width': 2.4 })
    ])]));
    var ei = D.findIndex(function (d) { return d.kind === 'e'; });
    var sx = x0 + ei * gap - 8;
    s.appendChild(sv('rect', { x: sx, y: top - 14, width: W - 10 - sx, height: base - top + 14, class: 'fpa-s-estbg' }));
    s.appendChild(sv('text', { x: sx + 8, y: top - 2, class: 'fpa-s-t is-est', text: '추정 6개월' }));
    tickList(0, sc, 4).forEach(function (t) {
      s.appendChild(sv('line', { x1: x0 - 8, x2: W - 10, y1: base - t * k, y2: base - t * k, class: 'fpa-s-grid' }));
      s.appendChild(sv('text', { x: x0 - 12, y: base - t * k + 4, 'text-anchor': 'end', class: 'fpa-s-t', text: t.toLocaleString('ko-KR') }));
    });
    D.forEach(function (d, i) {
      var x = x0 + i * gap;
      var lab = (i === 0 || d.ym.slice(5) === '01') ? d.ym.slice(2, 4) + '.' + Number(d.ym.slice(5)) : String(Number(d.ym.slice(5)));
      if (num(d.v) !== null) {
        var hh = d.v * k;
        var cls = d.kind === 'a' ? 'fpa-s-act' : d.kind === 'h' ? 'fpa-s-hat' : 'fpa-s-est';
        var r = sv('rect', { x: x, y: base - hh, width: w, height: Math.max(0, hh), class: cls }, [sv('title', { text: d.ym + ' ' + fm(d.v) })]);
        if (d.kind === 'h') { r.setAttribute('fill', 'url(#' + id + ')'); }
        s.appendChild(r);
        s.appendChild(sv('text', {
          x: x + w / 2, y: d.kind === 'e' ? base - hh + 15 : base - hh - 5, 'text-anchor': 'middle',
          class: d.kind === 'e' ? 'fpa-s-t is-onbar' : 'fpa-s-t is-strong', text: Math.round(d.v).toLocaleString('ko-KR')
        }));
      }
      if (num(d.t)) {
        var ty = base - d.t * k;
        s.appendChild(sv('line', { x1: x - 7, x2: x + w + 7, y1: ty, y2: ty, class: 'fpa-s-target' }));
        if (num(d.v) !== null) {
          var a = d.v / d.t;
          s.appendChild(sv('text', { x: x + w / 2, y: base + 32, 'text-anchor': 'middle', class: 'fpa-s-t' + (a < 0.9 ? ' is-neg' : ''), text: Math.round(a * 100) + '%' }));
        }
      }
      s.appendChild(sv('text', { x: x + w / 2, y: base + 16, 'text-anchor': 'middle', class: 'fpa-s-t', text: lab }));
    });
    var bp = [];
    D.forEach(function (d, i) { if (num(d.min)) { bp.push((x0 + i * gap - 6) + ',' + (base - d.min * k) + ' ' + (x0 + i * gap + w + 6) + ',' + (base - d.min * k)); } });
    if (bp.length) { s.appendChild(sv('polyline', { points: bp.join(' '), class: 'fpa-s-minline' })); }
    s.appendChild(sv('text', { x: x0 - 12, y: base + 32, 'text-anchor': 'end', class: 'fpa-s-t', text: '달성도' }));
    return el('div', null, [
      legend([['is-act', '실적'], ['is-hat', '가마감'], ['is-est', '추정'], ['is-target', '목표'], ['is-min', '최소 필요 의료매출']]),
      s
    ]);
  }

  function waterfall(M) {
    var t = function (k) { return tot(M, k); };
    var rev = t('rev') || 1;
    var steps = [
      ['t', '매출', rev], ['c', '매출원가', -t('cogs')], ['c', '인건비', -t('labor')], ['c', '복리후생성 비용', -t('welfare')], ['c', '건물관리비 등', -t('bldg')],
      ['c', 'MSO수수료', -t('msoFee')], ['c', '카드수수료', -t('card')], ['c', '지급수수료 등', -t('fees')], ['c', '감가상각비', -t('dep')],
      ['t', '영업이익', t('op')], ['p', '감가상각비 더하기', t('dep')], ['t', 'EBITDA', t('ebitda')], ['c', '인출금', -t('draw')], ['c', '이자비용', -t('int')],
      ['x', 'EBITDA − 인출금 − 이자', t('kx')]
    ];
    var max = niceNum(rev * 1.03 / 5) * 5;
    var rowH = 22;
    var W = 720;
    var bx = 170;
    var bw = 330;
    var H = steps.length * rowH + 30;
    var s = sv('svg', { viewBox: '0 0 ' + W + ' ' + H, class: 'fpa-s-svg', role: 'img', 'aria-label': '6개월 손익 워터폴' });
    [['항목', 0, 'start'], ['6개월 합계', bx + bw + 78, 'end'], ['매출 대비', W - 6, 'end']].forEach(function (h) {
      s.appendChild(sv('text', { x: h[1] + (h[2] === 'start' ? 0 : 0), y: 14, 'text-anchor': h[2], class: 'fpa-s-t is-strong', text: h[0] }));
    });
    var acc = 0;
    steps.forEach(function (st, i) {
      var k = st[0];
      var v = st[2];
      var a;
      var w;
      if (k === 't' || k === 'x') { a = 0; w = Math.abs(v); acc = v; }
      else { a = v < 0 ? acc + v : acc; w = Math.abs(v); acc += v; }
      a = Math.max(a, 0);
      var y = 24 + i * rowH;
      var isTot = k === 't' || k === 'x';
      s.appendChild(sv('text', { x: isTot ? 0 : 12, y: y + 14, class: 'fpa-s-t' + (isTot ? ' is-strong' : ''), text: st[1] }));
      s.appendChild(sv('rect', {
        x: bx + a / max * bw, y: y + 3, width: Math.max(w / max * bw, 1.5), height: rowH - 8,
        class: k === 'x' ? 'fpa-s-est' : k === 't' ? (v < 0 ? 'fpa-s-neg' : 'fpa-s-act') : k === 'p' ? 'fpa-s-add' : 'fpa-s-cost'
      }));
      s.appendChild(sv('text', { x: bx + bw + 78, y: y + 14, 'text-anchor': 'end', class: 'fpa-s-t' + (isTot ? ' is-strong' : '') + (v < 0 && isTot ? ' is-neg' : ''), text: (isTot ? (v < 0 ? '−' : '') : (v < 0 ? '−' : '+')) + fm(Math.abs(v)) }));
      s.appendChild(sv('text', { x: W - 6, y: y + 14, 'text-anchor': 'end', class: 'fpa-s-t', text: fp(Math.abs(v) / rev) }));
    });
    return s;
  }

  function flowBlocks(M) {
    var Sx = M.S;
    var mo = M.MON;
    var r1 = rangeOf(Sx.hE, 0.4, M.opt.floorH);
    var pm = Math.max.apply(null, arr(M, 'arAcc').concat(arr(M, 'arPay')).map(function (v) { return v || 0; })) * 1.15;
    var r2 = rangeOf(Sx.ar, 0.25);
    var left = el('div', { class: 'fpa-s-flow' }, [
      el('h4', { class: 'fpa-s-h4', text: '병원 → MSO · MSO수수료' }),
      fstep('병원 기말 현금', f0(Sx.hE[7]), false, miniChart({ cats: mo, min: Math.min(0, r1[0]), max: r1[1], floor: M.opt.floorH, line: Sx.hE, aria: '병원 기말 현금' }), '하한에 닿으면 모자란 만큼 MSO수수료를 덜 냅니다.'),
      fstep('MSO수수료 발생 → 실제 지급', f0(tot(M, 'arAcc')) + ' → ' + f0(tot(M, 'arPay')), false,
        miniChart({ cats: mo, h: 100, min: Math.min.apply(null, [0].concat(arr(M, 'arPay').map(function (v) { return v || 0; }))), max: pm, pair: [Sx.arAcc, Sx.arPay], aria: 'MSO수수료 발생과 지급' }), '빈 칸(발생) − 채운 칸(지급) = 이달 미지급'),
      fstep('MSO채권 잔액', f0(Sx.ar[0]) + ' → ' + f0(Sx.ar[7]), true, miniChart({ cats: mo, min: r2[0], max: r2[1], line: Sx.ar, aria: 'MSO채권 잔액' }))
    ]);
    var r3 = rangeOf(Sx.mE, 0.4, M.opt.floorM);
    var pm2 = Math.max.apply(null, arr(M, 'techAcc').concat(arr(M, 'techPay')).map(function (v) { return v || 0; })) * 1.15;
    var r4 = rangeOf(Sx.tech, 0.25);
    var right = el('div', { class: 'fpa-s-flow' }, [
      el('h4', { class: 'fpa-s-h4', text: 'MSO → 테크랩스 · 광고선전비' }),
      fstep('MSO 기말 현금', f0(Sx.mE[7]), false, miniChart({ cats: mo, min: Math.min(0, r3[0]), max: r3[1], floor: M.opt.floorM, line: Sx.mE, aria: 'MSO 기말 현금' }), 'MSO도 하한에 닿으면 광고비를 덜 냅니다.'),
      fstep('광고비 발생 → 실제 지급', f0(tot(M, 'techAcc')) + ' → ' + f0(tot(M, 'techPay')), false,
        miniChart({ cats: mo, h: 100, min: Math.min.apply(null, [0].concat(arr(M, 'techPay').map(function (v) { return v || 0; }))), max: pm2, pair: [Sx.techAcc, Sx.techPay], aria: '광고비 발생과 지급' })),
      fstep('테크채무 잔액', f0(Sx.tech[0]) + ' → ' + f0(Sx.tech[7]), true, miniChart({ cats: mo, min: r4[0], max: r4[1], line: Sx.tech, aria: '테크채무 잔액' }))
    ]);
    return el('div', { class: 'fpa-s-grid2' }, [left, right]);
  }

  function loanChart(M) {
    var bal = arr(M, 'loan').map(function (v) { return v || 0; });
    var rep = arr(M, 'loanRep').map(function (v) { return v || 0; });
    var W = 520;
    var H = 170;
    var top = 18;
    var bot = 30;
    var left = 40;
    var n = 8;
    var cw = (W - left - 40) / n;
    var lo = Math.min.apply(null, bal);
    var hi = Math.max.apply(null, bal);
    var pad = Math.max((hi - lo) * 0.15, 10);
    var y = function (v) { return top + (hi + pad - v) / ((hi - lo) + 2 * pad) * (H - top - bot - 40); };
    var rs = 40 / Math.max.apply(null, rep.concat([1]));
    var s = sv('svg', { viewBox: '0 0 ' + W + ' ' + H, class: 'fpa-s-svg', role: 'img', 'aria-label': '차입금 잔액과 상환' });
    var pts = bal.map(function (v, i) { return [left + i * cw + cw / 2, y(v)]; });
    s.appendChild(sv('polyline', { points: pts.map(function (p) { return p.join(','); }).join(' '), class: 'fpa-s-line is-est' }));
    var bi = rep.indexOf(Math.max.apply(null, rep.slice(2)));
    pts.forEach(function (p, i) {
      s.appendChild(sv('circle', { cx: p[0], cy: p[1], r: 2.6, class: 'fpa-s-dot is-est' }));
      if (i === 0 || i === bi || i === 7) { s.appendChild(sv('text', { x: p[0], y: p[1] - 7, 'text-anchor': 'middle', class: 'fpa-s-t is-strong', text: fm(bal[i]) })); }
      s.appendChild(sv('rect', { x: p[0] - 9, y: H - bot - rep[i] * rs, width: 18, height: rep[i] * rs, class: 'fpa-s-act' }));
      s.appendChild(sv('text', { x: p[0], y: H - bot - rep[i] * rs - 3, 'text-anchor': 'middle', class: 'fpa-s-t', text: fm(rep[i]) }));
      s.appendChild(sv('text', { x: p[0], y: H - 12, 'text-anchor': 'middle', class: 'fpa-s-t', text: M.MON[i] }));
    });
    s.appendChild(sv('line', { x1: left, x2: W - 30, y1: H - bot, y2: H - bot, class: 'fpa-s-zero' }));
    s.appendChild(sv('text', { x: left - 6, y: H - bot - 4, 'text-anchor': 'end', class: 'fpa-s-t', text: '상환' }));
    return el('div', null, [legend([['is-est', '차입금 잔액(선)'], ['is-act', '월 상환(막대)']]), s]);
  }

  function taxGrid(M) {
    var Sx = M.S;
    var items = [['병원 세금(부가세)', 'hTax'], ['MSO 부가세', 'mVat'], ['MSO 법인세', 'mCit']];
    var head = el('tr', null, [el('th', { scope: 'col', text: '백만원' })].concat(M.MON.map(function (m, i) {
      return el('th', { scope: 'col', class: 'fpa-num' + (i >= 2 ? ' is-est' : ''), text: m });
    })));
    var body = items.map(function (it) {
      return el('tr', null, [el('th', { scope: 'row', text: it[0] })].concat(Sx[it[1]].map(function (v, i) {
        var big = num(v) !== null && v > 0.05;
        return el('td', { class: 'fpa-num' + (big ? ' is-strong' : ' is-muted') + (i >= 2 ? ' is-est' : ''), text: big ? fm(v) : '–' });
      })));
    });
    return el('div', { class: 'fpa-tablewrap' }, [el('table', { class: 'fpa-table fpa-s-small' }, [
      el('caption', { class: 'sr-only', text: '세금 납부 달력' }), el('thead', null, [head]), el('tbody', null, body)
    ])]);
  }

  function bepCharts(M) {
    var Sx = M.S;
    var a = barsChart({
      cats: M.MON, estFrom: 2, aria: '추정 의료매출과 최소 필요 의료매출',
      series: [{ v: arr(M, 'med'), cls: function (i) { return i >= 2 ? 'fpa-s-est' : 'fpa-s-act'; } }],
      lines: [{ v: M.MON.map(function (m, i) { return i >= 2 ? Sx.minMed[i] : null; }), cls: 'fpa-s-minline' }]
    });
    var b = barsChart({
      cats: M.MON, estFrom: 2, aria: '인출 가능액과 가정 인출금',
      series: [{ v: M.MON.map(function (m, i) { return i >= 2 ? Sx.drawCap[i] : null; }), cls: 'fpa-s-est', negcls: 'is-neg' }],
      hline: { v: num(Sx.hDraw[7]) || 0, cls: 'fpa-s-target', label: '가정 인출금 ' + fm(Sx.hDraw[7]) }
    });
    var gapTxt = EI.filter(function (i) { return (Sx.medGap[i] || 0) < 0; }).map(function (i) { return M.MON[i].replace('월', ''); });
    return el('div', { class: 'fpa-s-grid2' }, [
      el('div', null, [
        el('h4', { class: 'fpa-s-h4' }, ['추정 의료매출 vs 최소 필요 의료매출 ', el('span', { class: 'fpa-s-ex', text: '6개월 ' + sgn(tot(M, 'medGap')) })]),
        legend([['is-est', '의료매출(추정)'], ['is-min', '최소 필요 의료매출']]),
        note(gapTxt.length ? gapTxt.join('·') + '월 미달' : '6개월 모두 충족'), a
      ]),
      el('div', null, [
        el('h4', { class: 'fpa-s-h4', text: '인출 가능액(자금) vs 가정 인출금' }),
        legend([['is-est', '인출 가능액 (기초 + 입금 − 인출 외 지출 − 하한)'], ['is-target', '가정 인출금']]), b
      ])
    ]);
  }

  function laborBlocks(M, rerender) {
    var L = M.labor;
    var Sx = M.S;
    var eq = function (items) {
      var kids = [];
      items.forEach(function (it, i) {
        if (it.op) { kids.push(el('span', { class: 'fpa-s-eq__op', text: it.op })); return; }
        kids.push(el('span', { class: 'fpa-s-eq__it' + (it.res ? ' is-res' : '') }, [el('span', { class: 'fpa-s-eq__l', text: it.l }), el('b', { text: it.v })]));
      });
      return el('div', { class: 'fpa-s-eq' }, kids);
    };
    var var3 = [
      { v: M.MON.map(function (m, i) { return i >= 1 ? Sx.lCounsel[i] : null; }), cls: 'fpa-s-est' },
      { v: M.MON.map(function (m, i) { return i >= 1 ? Sx.lDoctor[i] : null; }), cls: 'fpa-s-estmid' },
      { v: M.MON.map(function (m, i) { return i >= 1 ? Sx.lBonus[i] : null; }), cls: 'fpa-s-act' }
    ];
    var laborChart = barsChart({ cats: M.MON, estFrom: 2, aria: '변동급여', series: var3 });
    var recRows = M.rec.map(function (r) {
      return el('tr', { class: r.pick ? 'is-pick' : '' }, [
        el('th', { scope: 'row', text: r.cut ? r.cut + '%p 인하' : '현재' + (r.pick ? '' : '') }),
        el('td', { class: 'fpa-num', text: f0(r.tax) }),
        el('td', { class: 'fpa-num' + (r.minMonthly < 0 ? ' is-neg' : ''), text: fm(r.minMonthly) }),
        el('td', { class: 'fpa-num', text: f0(r.mso6) }),
        el('td', { class: 'fpa-num', text: f0(r.hosp6) }),
        el('td', { class: 'fpa-num' }, [
          r.pick ? el('span', { class: 'fpa-badge is-live', text: '추천' }) : null,
          r.cut ? el('button', { type: 'button', class: 'btn btn--small btn--quiet', text: '적용', onclick: function () { rerender(r.cut); } }) : null
        ])
      ]);
    });
    return el('div', { class: 'fpa-s-grid2' }, [
      el('div', null, [
        eq([{ l: '고정급', v: fm(L.fixed) }, { op: '+' }, { l: '비급여', v: fm(L.nonPay) }, { op: '+' }, { l: '연장·포상', v: fm(L.ot) }, { op: '+' }, { l: '변동급여', v: '아래' }]),
        el('h4', { class: 'fpa-s-h4', text: '변동급여' }),
        legend([['is-est', '상담실장 인센'], ['is-estmid', '의료진 인센'], ['is-act', '명절 상여']]), laborChart
      ]),
      el('div', null, [
        el('h4', { class: 'fpa-s-h4' }, ['복리후생성 비용 ', el('span', { class: 'fpa-s-ex', text: '월 ' + fm(L.welfareTot) })]),
        eq([{ l: '1인당 복리후생비', v: fm(L.welfarePer, 2) }, { op: '×' }, { l: '재직 인원', v: f0(L.heads) + '명' }, { op: '+' }, { l: '그 외 항목', v: fm(L.welfareOther) }, { op: '=' }, { l: '월', v: fm(L.welfareTot), res: true }]),
        el('h4', { class: 'fpa-s-h4' }, ['MSO 법인세 기준 보수율 추천 ', el('span', { class: 'fpa-s-ex', text: '보수율 인하폭별로 다시 계산' })]),
        el('div', { class: 'fpa-tablewrap' }, [el('table', { class: 'fpa-table fpa-s-small' }, [
          el('caption', { class: 'sr-only', text: '보수율 인하 추천' }),
          el('thead', null, [el('tr', null, ['인하폭', '법인세', '최소 월 MSO이익', 'MSO 6M', '병원 6M', ''].map(function (h, i) { return el('th', { scope: 'col', class: i ? 'fpa-num' : '', text: h }); }))]),
          el('tbody', null, recRows)
        ])])
      ])
    ]);
  }

  // ---------------------------------------------------------------- 손익과 자금 표

  function rowKeyAt(M, ri) { var r = M.ROWS[ri]; return r && r[5] ? r[5] : ''; }

  function plTable(M, traceBox) {
    var rows = M.ROWS;
    var secName = '';
    var revRow = null;
    rows.forEach(function (r) { if (r[0] === 'g') { secName = r[1]; } else if (secName === '병원 손익' && r[5] === 'rev' && !revRow) { revRow = r[2]; } });
    var kinds = ['실적', '가마감', '추정', '추정', '추정', '추정', '추정', '추정'];
    var head = el('tr', null, [el('th', { scope: 'col', text: '백만원' })].concat(M.MON.map(function (m, i) {
      return el('th', { scope: 'col', class: 'fpa-num' + (i === 1 ? ' is-gm' : '') + (i >= 2 ? ' is-est' : ''), text: m }, [el('small', { text: kinds[i] })]);
    })).concat([
      el('th', { scope: 'col', class: 'fpa-num is-tot' }, ['6개월', el('small', { text: M.MON[2] + ' ~ ' + M.MON[7] })]),
      el('th', { scope: 'col', class: 'fpa-num', text: '매출 대비' }),
      S.notes ? el('th', { scope: 'col', text: '비고' }) : null
    ]));
    var body = [];
    var cur = '';
    rows.forEach(function (r, ri) {
      if (r[0] === 'g') { cur = r[1]; body.push(el('tr', { class: 'is-group' }, [el('td', { colspan: S.notes ? 12 : 11, text: r[1] })])); return; }
      var ty = r[0];
      if (S.rowsMode === 'sum' && !(ty === 'k' || ty === 'kx' || ty === 'k1' || ty === 't' || ty === 'r')) { return; }
      var vals = r[2];
      var isR = ty === 'r';
      var hosp = cur === '병원 손익';
      var tds = vals.map(function (v, i) {
        var txt;
        var neg = false;
        if (isR) { txt = fp(v); }
        else if (S.valMode === 'pct' && hosp && num(v) !== null && ty !== 't' && revRow && revRow[i]) { txt = fp(v / revRow[i]); neg = v < -0.05; }
        else if (S.valMode === 'mom' && !isR) {
          var pv = i ? vals[i - 1] : null;
          if (num(v) === null || num(pv) === null) { txt = ''; } else { var d = v - pv; txt = (d > 0.05 ? '+' : '') + fm(d); neg = d < -0.05; }
        } else { txt = fm(v); neg = num(v) !== null && v < -0.05; }
        return el('td', {
          class: 'fpa-num fpa-s-cell' + (i === 1 ? ' is-gm' : '') + (i >= 2 ? ' is-est' : '') + (neg ? ' is-neg' : ''),
          'data-row': ri, 'data-col': i, tabindex: ty === 'fl' ? null : '0', text: txt,
          onclick: function () { openTrace(M, ri, i, traceBox); }, onkeydown: function (ev) { if (ev.key === 'Enter') { openTrace(M, ri, i, traceBox); } }
        });
      });
      var totTxt = isR ? '' : fm(r[3]);
      var pctTxt = '';
      if (hosp && !isR && ty !== 't' && num(r[3]) !== null && revRow) { var rs = sum(revRow.slice(2)); pctTxt = rs ? fp(r[3] / rs) : ''; }
      body.push(el('tr', { class: 'is-' + ty, 'data-key': r[5] || null }, [
        el('th', { scope: 'row', text: r[1] })
      ].concat(tds).concat([
        el('td', { class: 'fpa-num is-tot fpa-s-cell', 'data-row': ri, 'data-col': 8, tabindex: '0', text: totTxt, onclick: function () { openTrace(M, ri, 8, traceBox); } }),
        el('td', { class: 'fpa-num is-muted', text: pctTxt }),
        S.notes ? el('td', { class: 'fpa-s-notecell', text: r[4] || '' }) : null
      ])));
    });
    return el('div', { class: 'fpa-tablewrap fpa-s-plwrap' }, [el('table', { id: 'fpa-s-pl', class: 'fpa-table fpa-s-pl' }, [
      el('caption', { class: 'sr-only', text: '손익과 자금 8개월 표' }), el('thead', null, [head]), el('tbody', null, body)
    ])]);
  }

  function openTrace(M, ri, ci, boxNode) {
    var e = window.FPACalc.explainCell(M, ri, ci);
    boxNode.replaceChildren();
    if (!e) { return; }
    boxNode.appendChild(el('div', { class: 'fpa-s-trace' }, [
      el('div', { class: 'fpa-s-trace__head' }, [
        el('strong', { text: e.section + ' › ' + e.label }),
        el('span', { class: 'fpa-s-ex', text: e.monthLabel + ' · ' + e.stage }),
        el('button', { type: 'button', class: 'btn btn--small btn--quiet', text: '닫기', onclick: function () { boxNode.replaceChildren(); } })
      ]),
      el('p', { class: 'fpa-s-trace__v', text: (e.key && /^(r|ach)/.test(e.key) ? fp(e.value) : fm(e.value)) + ' 백만원' }),
      el('p', { class: 'fpa-s-trace__f', text: e.formula }),
      e.note ? el('p', { class: 'help', text: '비고: ' + e.note }) : null,
      e.parts.length ? el('ul', { class: 'fpa-chips' }, e.parts.map(function (p) { return el('li', { text: p.name + ' ' + fm(p.value) }); })) : null
    ]));
  }

  function tableSection(M) {
    var traceBox = el('div', { class: 'fpa-s-tracebox', 'aria-live': 'polite' });
    var wrap = el('div', { class: 'fpa-s-tablehost' });
    var paint = function () { wrap.replaceChildren(plTable(M, traceBox)); };
    paint();
    var bar = el('div', { class: 'fpa-s-tools' }, [
      seg([['all', '전체 행'], ['sum', '합계만']], S.rowsMode, function (v) { S.rowsMode = v; again(); }, '행 보기'),
      el('button', { type: 'button', class: 'btn btn--small', 'aria-pressed': S.notes ? 'true' : 'false', text: S.notes ? '비고 접기 ◂' : '비고 펼치기 ▸', onclick: function () { S.notes = !S.notes; again(); } }),
      seg([['amt', '금액'], ['pct', '매출 대비 %'], ['mom', '전월 대비']], S.valMode, function (v) { S.valMode = v; again(); }, '값 보기')
    ]);
    return sec(6, '손익과 자금', '숫자를 누르면 계산 근거가 열립니다 · 빗금 열 = ' + M.MON[1] + ' 가마감', [bar, traceBox, wrap]);
  }

  // ---------------------------------------------------------------- 탭: 보고

  function repTab(M, site, recApply) {
    var out = [];
    if (M.warn && M.warn.length) { out.push(el('ul', { class: 'fpa-s-warn' }, M.warn.map(function (w) { return el('li', { text: w }); }))); }
    if (M.alt) { out.push(note('다이트 지점은 리팅 v16.1 공통 추정 엔진에 다이트 계정 매핑을 적용한 참고 추정치입니다(MSO 명세·채권·채무는 법인 계정 기준).', 'is-info')); }
    out.push(kpiCards(M));
    out.push(sec(1, '매출 — 목표 · 실적 · 추정', null, [trendChart(M)]));
    out.push(sec(2, '병원 손익', '6개월 합계', [el('div', { class: 'fpa-s-grid2' }, [
      el('div', null, [el('h4', { class: 'fpa-s-h4', text: '6개월 손익 워터폴' }), waterfall(M)]),
      el('div', null, [
        el('h4', { class: 'fpa-s-h4', text: '월별 영업이익 vs EBITDA − 인출금 − 이자' }),
        legend([['is-act', '영업이익'], ['is-est', 'EBITDA − 인출금 − 이자']]),
        barsChart({ cats: M.MON, estFrom: 2, aria: '월별 영업이익과 현금 창출', series: [{ v: arr(M, 'op'), cls: 'fpa-s-act', negcls: 'is-neg' }, { v: arr(M, 'kx'), cls: 'fpa-s-est', negcls: 'is-neg' }] })
      ])
    ])]));
    out.push(sec(3, '돈의 흐름 — 현금 하한 → 지급 감액 → 채권 적체', null, [
      flowBlocks(M),
      el('div', { class: 'fpa-s-grid2' }, [
        el('div', null, [el('h4', { class: 'fpa-s-h4', text: '병원 차입금 잔액 · 상환' }), loanChart(M)]),
        el('div', null, [el('h4', { class: 'fpa-s-h4', text: '세금 납부 달력' }), taxGrid(M)])
      ])
    ]));
    out.push(sec(4, '최소 필요 매출과 인출 가능액', null, [bepCharts(M)]));
    out.push(sec(5, '인건비 · 복리후생비', '급여대장 ' + (M.labor.payMonth || '–') + ' 기준 · 재직 ' + f0(M.labor.heads) + '명', [laborBlocks(M, recApply)]));
    out.push(tableSection(M));
    return out;
  }

  // ---------------------------------------------------------------- 탭: Index 가정

  function numField(site, key, label, unit, o, onChange) {
    o = o || {};
    var u = currentOpt(site);
    var input = el('input', {
      type: 'number', step: o.step || 'any', inputmode: 'decimal', 'aria-label': label, 'data-idx': key,
      placeholder: o.auto !== undefined && o.auto !== null ? String(o.auto) : (o.ph || ''), disabled: o.disabled ? true : null,
      value: num(u[key]) !== null ? String(u[key]) : null, class: 'fpa-s-in' + (o.wide ? ' is-wide' : '')
    });
    input.addEventListener('change', function () {
      var v = input.value === '' ? null : Number(input.value);
      if (v === null || !isFinite(v)) { delete u[key]; } else { u[key] = v; }
      onChange();
    });
    return el('label', { class: 'fpa-s-drv' }, [
      el('span', { class: 'fpa-s-drv__nm', text: label }),
      el('span', { class: 'fpa-s-drv__in' }, [input, unit ? el('span', { class: 'fpa-s-unit', text: unit }) : null, o.autoText ? el('span', { class: 'fpa-s-auto', text: o.autoText }) : null])
    ]);
  }

  function grp(no, title, kids) {
    return el('div', { class: 'fpa-s-grp' }, [
      el('div', { class: 'fpa-s-grp__h' }, [el('span', { class: 'fpa-s-no', text: String(no) }), el('h4', { class: 'fpa-s-h4', text: title })])
    ].concat(kids));
  }

  function sideSummary(site, M, base) {
    var kb = kpiList(base);
    var items = kpiList(M).map(function (k, i) {
      var b = kb[i];
      var d = num(k.v) !== null && num(b.v) !== null ? k.v - b.v : null;
      return el('li', { class: 'fpa-s-side__it' }, [
        el('span', { class: 'fpa-s-side__l', text: k.l }),
        el('b', { class: num(k.v) !== null && k.v < -0.05 ? 'is-neg' : '', text: k.sign ? sgn(k.v) : f0(k.v) }),
        el('span', { class: 'fpa-delta ' + (d === null || Math.abs(d) < 0.5 ? 'is-flat' : d > 0 ? 'is-up' : 'is-down'), text: d === null || Math.abs(d) < 0.5 ? '변화 없음' : '조정 전 ' + sgn(d) })
      ]);
    });
    return el('ul', { class: 'fpa-s-side__list' }, items);
  }

  function indexTab(site, M, base) {
    var u = currentOpt(site);
    var sideHost = el('aside', { class: 'fpa-s-side' });
    var paintSide = function () {
      var m = computeFor(site);
      sideHost.replaceChildren(
        el('div', { class: 'fpa-s-side__h' }, [el('strong', { text: '지금 가정으로 본 결과' }), el('span', { class: 'fpa-s-ex', text: '조정 전 대비' })]),
        m && m.M ? sideSummary(site, m.M, m.base) : note(m ? m.error : ''),
        el('div', { class: 'fpa-s-side__act' }, [
          el('button', { type: 'button', class: 'btn btn--small', text: '보고서 보기 →', onclick: function () { S.tab = 'rep'; again(); } }),
          el('button', { type: 'button', class: 'btn btn--small btn--quiet', text: '전부 자동값으로', onclick: function () { S.opts[site] = {}; again(); } })
        ])
      );
    };
    var chg = function () { paintSide(); };
    var months = M.YM.slice(2);
    var pickRec = M.rec.filter(function (r) { return r.pick; })[0];
    var fromSel = el('select', { 'aria-label': '보수율 적용 시작월', class: 'fpa-s-in' }, months.map(function (m, i) {
      return el('option', { value: String(i), text: (i === 0 ? '보고월부터 (' : '') + M.MON[2 + i] + (i === 0 ? ')' : '부터'), selected: (num(u.feeAdjFrom) || 0) === i ? true : null });
    }));
    fromSel.addEventListener('change', function () { u.feeAdjFrom = Number(fromSel.value); chg(); });
    var loanSel = el('select', { 'aria-label': '신규 차입 월', class: 'fpa-s-in' }, [el('option', { value: '', text: '없음' })].concat(months.map(function (m, i) {
      return el('option', { value: m, text: m.replace('-', '.'), selected: u.loanFrom === m ? true : null });
    })));
    loanSel.addEventListener('change', function () { if (loanSel.value) { u.loanFrom = loanSel.value; } else { delete u.loanFrom; } chg(); });
    var isB = (S.mode[site] || 'A') === 'B';
    if (!u.targets) { u.targets = []; }
    var tInputs = months.map(function (m, i) {
      var inp = el('input', {
        type: 'number', step: 'any', class: 'fpa-s-in is-narrow', 'aria-label': M.MON[2 + i] + ' 목표 의료매출', 'data-target': i,
        placeholder: String(Math.round(M.S.medB[2 + i] || 0)), disabled: isB ? null : true, value: num(u.targets[i]) !== null ? String(u.targets[i]) : null
      });
      inp.addEventListener('change', function () { u.targets[i] = inp.value === '' ? null : Number(inp.value); chg(); });
      return el('label', { class: 'fpa-s-tg' }, [el('span', { text: M.MON[2 + i] }), inp]);
    });
    var form = el('div', { class: 'fpa-s-idx' }, [
      grp(1, '현금 하한', [
        numField(site, 'floorH', '병원 현금 하한', '백만원', { auto: 350 }, chg),
        numField(site, 'floorM', 'MSO 현금 하한', '백만원', { auto: 50 }, chg)
      ]),
      grp(2, '보수율', [
        numField(site, 'feeAdj', '보수율 조정', '%p', { auto: 0, step: '0.5' }, chg),
        el('label', { class: 'fpa-s-drv' }, [el('span', { class: 'fpa-s-drv__nm', text: '적용 시작월' }), el('span', { class: 'fpa-s-drv__in' }, [fromSel])]),
        el('div', { class: 'fpa-s-rec' }, [
          el('span', { text: pickRec ? '법인세 기준 추천 ' + pickRec.cut + '%p 인하 · MSO 6M ' + f0(M.rec[0].mso6) + ' → ' + f0(pickRec.mso6) + ' · 병원 ' + f0(M.rec[0].hosp6) + ' → ' + f0(pickRec.hosp6) : '추천할 인하폭이 없습니다(MSO 최소 월 세전이익 조건을 만족하는 안이 없음).' }),
          pickRec ? el('button', { type: 'button', class: 'btn btn--small', text: '추천값 넣기', onclick: function () { u.feeAdj = -pickRec.cut; u.feeAdjFrom = 0; again(); } }) : null
        ]),
        numField(site, 'minMsoProfit', '추천 조건: MSO 최소 월 세전이익', '백만원', { auto: 0 }, chg)
      ]),
      grp(3, '인력 · 인건비 · 복리후생', [
        numField(site, 'heads', '재직 인원', '명', { auto: M.labor.heads, autoText: '자동 ' + f0(M.labor.heads), step: '1' }, chg),
        numField(site, 'headDelta', '직원 증감', '명', { auto: 0, step: '1' }, chg),
        numField(site, 'perHeadCost', '증감 1인 인건비', '백만원/월', { auto: 4.5 }, chg),
        numField(site, 'welfarePer', '1인당 복리후생비', '백만원', { auto: fm(M.labor.welfarePer, 2), autoText: '자동 ' + fm(M.labor.welfarePer, 2) }, chg)
      ]),
      grp(4, '신규 차입 (병원)', [
        el('label', { class: 'fpa-s-drv' }, [el('span', { class: 'fpa-s-drv__nm', text: '차입 월' }), el('span', { class: 'fpa-s-drv__in' }, [loanSel])]),
        numField(site, 'loanAmount', '차입 금액', '백만원', { ph: '금액' }, chg),
        numField(site, 'loanMonthly', '월 상환액', '백만원', { ph: '월 상환' }, chg)
      ]),
      grp(5, '월별 목표 매출 (B 목표 기반)', [
        el('div', { class: 'fpa-s-drv' }, [
          el('span', { class: 'fpa-s-drv__nm', text: M.MON[2] + ' ~ ' + M.MON[7] + ' 의료매출 목표' }),
          el('span', { class: 'fpa-s-targets' }, tInputs)
        ]),
        isB ? null : note('「B 목표 기반」으로 바꾸면 입력할 수 있습니다. 비워 두면 퍼널 목표 × 최근 달성률을 씁니다.')
      ]),
      el('details', { class: 'fpa-s-hold' }, [
        el('summary', { text: '세부 조정 · 조정계수 · 수수료 인하율 · MSO 인건비 · 계절성' }),
        numField(site, 'kLabor', '조정계수 · 인건비', '배', { auto: 1, step: '0.01' }, chg),
        numField(site, 'kAd', '조정계수 · 광고비', '배', { auto: 1, step: '0.01' }, chg),
        numField(site, 'kOther', '조정계수 · 기타', '배', { auto: 1, step: '0.01' }, chg),
        numField(site, 'feeDiscount', '수수료 인하율', '%', { auto: 0 }, chg),
        numField(site, 'msoLaborAdd', 'MSO 인건비 증가액', '백만원/월', { auto: 0 }, chg),
        numField(site, 'seasonWeight', '계절성 반영률', '%', { auto: 50, step: '5' }, chg)
      ])
    ]);
    paintSide();
    return [el('div', { class: 'fpa-s-idxwrap' }, [form, sideHost])];
  }

  // ---------------------------------------------------------------- 탭: 계산 근거

  function basisTab(M) {
    var out = [];
    var s = M.seas;
    var R0 = Number(M.R.slice(5));
    var flow = function (items) {
      var kids = [];
      items.forEach(function (it) {
        if (it.op) { kids.push(el('span', { class: 'fpa-s-eq__op', text: it.op })); return; }
        kids.push(el('span', { class: 'fpa-s-eq__it' + (it.res ? ' is-res' : '') }, [el('span', { class: 'fpa-s-eq__l', text: it.l }), el('b', { text: it.v }), el('small', { text: it.s || '' })]));
      });
      return el('div', { class: 'fpa-s-eq' }, kids);
    };
    out.push(sec('A', '의료매출 산식', '출발점 ÷ 기준월 계절 × 해당월 계절 × 추세', [flow([
      { l: '최근 3개월 실적', v: f0(s.start), s: '의료매출 평균' }, { op: '÷' },
      { l: '기준월 계절', v: s.baseSeas.toFixed(3), s: s.baseSeas < 1 ? '최근 3개월이 비수기였던 만큼 보정' : '최근 3개월이 성수기였던 만큼 보정' }, { op: '×' },
      { l: R0 + '월 계절', v: (s.sap[R0] || 1).toFixed(3), s: '2개년 ' + (s.raw[R0] || 1).toFixed(3) + ' · 반영률 ' + Math.round((M.opt.seasonWeight === undefined ? 0.5 : M.opt.seasonWeight) * 100) + '%' }, { op: '×' },
      { l: '추세', v: (1 + s.trendM).toFixed(3), s: '계절을 뺀 최근 흐름 월 ' + sgn(s.trendM * 100, 1) + '%' }, { op: '=' },
      { l: R0 + '월 의료매출', v: f0(s.medA[0]), s: 'B 목표 기반이면 ' + f0(s.medB[0]), res: true }
    ])]));
    if (M.fOK && M.ladder) {
      var F = M.F;
      var Lr = M.ladder;
      var mk = M.tgtMk;
      var Z = null;
      if (mk) { var g = mk / F.adRatio - F.other; var db = g * 1e6 / F.cpa; var ov = db * F.outRate; var vi = ov / F.ob; var co = vi * F.conv; Z = { med: co * F.price / 1e6, consult: co, visit: vi, out: ov, db: db, gather: g }; }
      var lad = [
        [Lr.med, '매출 (백만원)', Z && Z.med, '상담단가 ' + Math.round(F.price).toLocaleString('ko-KR') + '원 ÷'],
        [Lr.consult, '상담고객수', Z && Z.consult, '전환배수 ' + F.conv.toFixed(3) + ' ÷'],
        [Lr.visit, '내원고객수', Z && Z.visit, 'OB 비중 ' + F.ob.toFixed(3) + ' ×'],
        [Lr.out, '아웃내원수', Z && Z.out, '아웃 내원율 ' + F.outRate.toFixed(3) + ' ÷'],
        [Lr.db, '게더링 DB수', Z && Z.db, 'CPA ' + Math.round(F.cpa).toLocaleString('ko-KR') + '원 ×'],
        [Lr.gather, 'DB 게더링비', Z && Z.gather, '게더링비 외 ' + f0(F.other) + ' +']
      ];
      var rows = lad.map(function (r) { return el('tr', null, [el('td', { class: 'fpa-num', text: f0(r[0]) }), el('th', { scope: 'row', text: r[1] }, [el('small', { text: ' ' + r[3] })]), el('td', { class: 'fpa-num', text: r[2] === null || r[2] === undefined ? '–' : f0(r[2]) })]); });
      rows.push(el('tr', { class: 'is-k' }, [el('td', { class: 'fpa-num is-est', text: f0(M.S.mAd[2]) }), el('th', { scope: 'row', text: '총 마케팅비 × 광고선전비 환산 ' + F.adRatio.toFixed(3) + ' = MSO 광고선전비' }), el('td', { class: 'fpa-num', text: mk ? f0(mk) : '–' })]));
      out.push(sec('B', '마케팅비 역산 사다리', R0 + '월 의료매출 ' + f0(Lr.med) + ' → 필요 마케팅비 ' + f0(M.S.mAd[2]), [el('div', { class: 'fpa-tablewrap' }, [el('table', { class: 'fpa-table fpa-s-small' }, [
        el('caption', { class: 'sr-only', text: '마케팅비 역산' }),
        el('thead', null, [el('tr', null, [el('th', { scope: 'col', class: 'fpa-num', text: '역산 ↓ 추정 매출에 필요한' }), el('th', { scope: 'col', text: '단계' }), el('th', { scope: 'col', class: 'fpa-num', text: '정산 ↑ 목표 마케팅비로 가능한' })])]),
        el('tbody', null, rows)
      ])])]));
    } else {
      out.push(sec('B', '마케팅비 역산 사다리', null, [note('퍼널 자료를 읽지 못해 광고선전비를 의료매출 비율로 잡았습니다.')]));
    }
    out.push(sec('C', '보수표', '막대 = 구간별 보수료 · 선 = 보고월 의료매출', [tierChart(M)]));
    var sched = M.sched || [];
    var srows = sched.map(function (x) {
      return el('tr', null, [el('th', { scope: 'row', text: x.name || '–' }), el('td', { text: x.kind || '' }), el('td', { class: 'fpa-num', text: fm(x.bal) }), el('td', { text: x.due || '–' }), el('td', { class: 'fpa-num', text: fm(x.monthly) }), el('td', { text: x.how || '' })]);
    });
    out.push(sec('D', '차입금 상환 스케줄', '월 평균 상환 ' + fm(M.repAvg), [srows.length ? el('div', { class: 'fpa-tablewrap' }, [el('table', { class: 'fpa-table fpa-s-small' }, [
      el('caption', { class: 'sr-only', text: '차입금 상환 스케줄' }),
      el('thead', null, [el('tr', null, ['거래처', '구분', '잔액', '만기', '월 상환', '규칙'].map(function (h, i) { return el('th', { scope: 'col', class: (i === 2 || i === 4) ? 'fpa-num' : '', text: h }); }))]),
      el('tbody', null, srows)
    ])]) : note('차입금 명세를 읽지 못했습니다.')]));
    out.push(sec('E', '자동 검증', '손익 · 자금수지표와 맞는지 확인합니다', [el('ul', { class: 'fpa-s-chk' }, M.chk.map(function (c) {
      return el('li', { class: c[0] ? 'is-ok' : 'is-ng' }, [el('span', { class: 'fpa-s-chk__m', text: c[0] ? '확인' : '확인 필요' }), c[1]]);
    }))]));
    return out;
  }

  function tierChart(M) {
    var T2 = M.tierTable;
    var med = M.S.med[2];
    if (!T2 || !T2.length) { return note('보수표를 읽지 못했습니다.'); }
    var meds = EI.map(function (i) { return M.S.med[i]; });
    var lo = Math.floor((Math.min.apply(null, meds) - 60) / 50) * 50;
    var hi = Math.ceil((Math.max.apply(null, meds) + 60) / 50) * 50;
    var B = T2.filter(function (t) { return t[0] >= lo && t[1] <= hi + 0.5; });
    if (!B.length) { return note('보수표 구간을 찾지 못했습니다.'); }
    var fmn = Math.min.apply(null, B.map(function (b) { return b[2]; })) * 0.9;
    var fmx = Math.max.apply(null, B.map(function (b) { return b[2]; })) * 1.08;
    var W = 560;
    var H = 190;
    var left = 40;
    var bot = 34;
    var top = 16;
    var x = function (v) { return left + (v - lo) / (hi - lo) * (W - left - 20); };
    var y = function (v) { return H - bot - (v - fmn) / (fmx - fmn) * (H - top - bot); };
    var s = sv('svg', { viewBox: '0 0 ' + W + ' ' + H, class: 'fpa-s-svg', role: 'img', 'aria-label': '보수표 구간' });
    tickList(fmn, fmx, 3).forEach(function (t) {
      s.appendChild(sv('line', { x1: left, x2: W - 20, y1: y(t), y2: y(t), class: 'fpa-s-grid' }));
      s.appendChild(sv('text', { x: left - 6, y: y(t) + 4, 'text-anchor': 'end', class: 'fpa-s-t', text: String(Math.round(t)) }));
    });
    var cur = M.tierOf(med);
    B.forEach(function (b) {
      var on = cur && cur[0] === b[0];
      s.appendChild(sv('rect', { x: x(b[0]) + 1, y: y(b[2]), width: Math.max(1, x(b[1]) - x(b[0]) - 2), height: Math.max(0, H - bot - y(b[2])), class: on ? 'fpa-s-est' : 'fpa-s-hatchbar' }));
      s.appendChild(sv('text', { x: (x(b[0]) + x(b[1])) / 2, y: y(b[2]) - 4, 'text-anchor': 'middle', class: 'fpa-s-t' + (on ? ' is-est' : ''), text: String(Math.round(b[2])) }));
      s.appendChild(sv('text', { x: x(b[0]), y: H - bot + 14, 'text-anchor': 'middle', class: 'fpa-s-t', text: String(Math.round(b[0])) }));
    });
    s.appendChild(sv('line', { x1: x(med), x2: x(med), y1: top, y2: H - bot, class: 'fpa-s-target' }));
    s.appendChild(sv('text', { x: x(med) + 5, y: top + 8, class: 'fpa-s-t is-strong', text: M.R.slice(5) + '월 ' + f0(med) }));
    s.appendChild(sv('text', { x: W - 20, y: H - 6, 'text-anchor': 'end', class: 'fpa-s-t', text: '월 의료매출 →' }));
    return s;
  }

  // ---------------------------------------------------------------- 탭: RAW 현황

  function rawTab(site, bundle, M) {
    var out = [];
    var slots = bundle.slots || [];
    var off = S.off[site] || [];
    var ok = slots.filter(function (s) { return s.status === 'ok' && off.indexOf(s.id) < 0; }).length;
    out.push(el('p', { class: 'fpa-ready' }, [
      el('progress', { max: Math.max(1, slots.length), value: ok, 'aria-label': '자료 준비' }),
      el('span', { text: ' ' + ok + ' / ' + slots.length + ' 준비됨' + (bundle.generated_at ? ' · 수집 ' + bundle.generated_at.slice(0, 16).replace('T', ' ') : '') })
    ]));
    if (off.length) { out.push(note('근거 파일 ' + off.length + '개를 적용하지 않고 계산한 결과입니다. 숫자가 어떻게 달라지는지 확인용입니다.', 'is-info')); }
    var by = {};
    slots.forEach(function (sl) { (by[sl.dept || '기타'] = by[sl.dept || '기타'] || []).push(sl); });
    Object.keys(by).forEach(function (d) {
      var rows = by[d].map(function (sl) {
        var isOff = off.indexOf(sl.id) >= 0;
        var chk = el('input', { type: 'checkbox', 'aria-label': sl.label + ' 적용', checked: isOff ? null : true, disabled: sl.status === 'ok' ? null : true });
        chk.addEventListener('change', function () {
          var list = (S.off[site] || []).filter(function (x) { return x !== sl.id; });
          if (!chk.checked) { list.push(sl.id); }
          S.off[site] = list;
          again();
        });
        var files = (sl.files || []).map(function (f) { return (f.source_name || ('없음 · 찾는 이름 ' + (f.pattern || ''))) + (f.sheets && f.sheets.length ? ' [' + f.sheets.join(' · ') + ']' : ''); });
        return el('tr', null, [
          el('td', { class: 'fpa-s-chkcol' }, [chk]),
          el('th', { scope: 'row', text: sl.label || sl.id }),
          el('td', { class: sl.status === 'ok' ? '' : 'is-down', text: isOff ? '미적용' : sl.status === 'ok' ? '준비됨' : sl.status === 'missing' ? '파일 없음' : '시트 없음 · 오류' }),
          el('td', { text: sl.period || '' }),
          el('td', { class: 'fpa-s-files', text: files.join(' / ') })
        ]);
      });
      out.push(box(d + ' · ' + by[d].length + '개', [el('div', { class: 'fpa-tablewrap' }, [el('table', { class: 'fpa-table fpa-s-small' }, [
        el('caption', { class: 'sr-only', text: d + ' 자료' }),
        el('thead', null, [el('tr', null, ['적용', '자료', '상태', '귀속', '파일 · 시트'].map(function (h) { return el('th', { scope: 'col', text: h }); }))]),
        el('tbody', null, rows)
      ])])]));
    });
    out.push(monthsCompare(bundle));
    return out;
  }

  function monthsCompare(bundle) {
    var parts = [['병원', 'RAW_병원PL'], ['MSO', 'RAW_MSOPL']].map(function (p) {
      var pl = window.FPACalc.bestPL(bundle, p[1]);
      var ms = pl.months.slice(-6);
      if (!ms.length) { return el('div', null, [el('h4', { class: 'fpa-s-h4', text: p[0] + ' 월별 실적' }), note('명세서에서 월 실적을 찾지 못했습니다.')]); }
      var acc = function (k, m) { var a = pl.acc[k] || pl.acc[k.replace(/\s/g, '')]; return a ? a[m] : null; };
      var line = function (label, key) {
        return el('tr', null, [el('th', { scope: 'row', text: label })].concat(ms.map(function (m) { return el('td', { class: 'fpa-num', text: fm(acc(key, m)) }); })));
      };
      return el('div', null, [el('h4', { class: 'fpa-s-h4', text: p[0] + ' 월별 실적 · 백만원' }), el('div', { class: 'fpa-tablewrap' }, [el('table', { class: 'fpa-table fpa-s-small' }, [
        el('caption', { class: 'sr-only', text: p[0] + ' 월별 실적' }),
        el('thead', null, [el('tr', null, [el('th', { scope: 'col', text: '항목' })].concat(ms.map(function (m) { return el('th', { scope: 'col', class: 'fpa-num', text: m.slice(2).replace('-', '.') }); })))]),
        el('tbody', null, [line('매출액', '매출액'), line('영업이익', '영업이익')])
      ])])]);
    });
    return box('명세서 월별 실적 비교', [el('div', { class: 'fpa-s-grid2' }, parts)]);
  }

  // ---------------------------------------------------------------- 저장 · 불러오기

  var OPT_KEYS = ['floorH', 'floorM', 'feeAdj', 'feeAdjFrom', 'minMsoProfit', 'heads', 'headDelta', 'perHeadCost', 'welfarePer', 'loanFrom', 'loanAmount', 'loanMonthly',
    'kLabor', 'kAd', 'kOther', 'feeDiscount', 'msoLaborAdd', 'seasonWeight'];

  function saveWork(site) {
    var u = currentOpt(site);
    var payload = { kind: 'moa-fpa-sim', site: site, mode: S.mode[site] || 'A', opt: {}, targets: (u.targets || []).slice(0, 6), off: (S.off[site] || []).slice(), savedAt: new Date().toISOString() };
    OPT_KEYS.forEach(function (k) { if (u[k] !== undefined && u[k] !== null) { payload.opt[k] = u[k]; } });
    var blob = new window.Blob([JSON.stringify(payload, null, 2)], { type: 'application/json' });
    var url = window.URL.createObjectURL(blob);
    var a = el('a', { href: url, download: 'fpa-' + site + '-가정.json' });
    document.body.appendChild(a);
    a.click();
    document.body.removeChild(a);
    window.setTimeout(function () { window.URL.revokeObjectURL(url); }, 1000);
  }

  function loadWork(site, file) {
    var rd = new window.FileReader();
    rd.onload = function () {
      try {
        var d = JSON.parse(String(rd.result));
        if (!d || d.kind !== 'moa-fpa-sim' || typeof d.opt !== 'object') { throw new Error('형식이 다릅니다'); }
        var u = {};
        OPT_KEYS.forEach(function (k) {
          var v = d.opt[k];
          if (k === 'loanFrom') { if (typeof v === 'string' && /^\d{4}-\d{2}$/.test(v)) { u[k] = v; } }
          else if (num(v) !== null) { u[k] = v; }
        });
        u.targets = Array.isArray(d.targets) ? d.targets.slice(0, 6).map(function (v) { return num(v); }) : [];
        S.opts[site] = u;
        S.mode[site] = d.mode === 'B' ? 'B' : 'A';
        S.off[site] = Array.isArray(d.off) ? d.off.filter(function (x) { return typeof x === 'string' && /^RAW_[A-Za-z0-9가-힣_]+$/.test(x); }) : [];
        again();
      } catch (e) {
        window.alert('불러오지 못했습니다: ' + (e && e.message ? e.message : '파일을 읽을 수 없습니다'));
      }
    };
    rd.readAsText(file);
  }

  // ---------------------------------------------------------------- 진입점

  function pickDefault(sites, wanted) {
    if (wanted && sites.some(function (s) { return s.id === wanted; })) { return wanted; }
    var pref = sites.filter(function (s) { return s.id === '대구'; })[0];
    if (pref) { return pref.id; }
    var ready = sites.slice().sort(function (a, b) { return b.ready - a.ready; })[0];
    return ready.id;
  }

  function partialCard(site, text, sites, bundle) {
    var others = sites.filter(function (s) { return s.id !== site; });
    return [
      box('이 사업장은 아직 6개월 추정을 계산할 수 없습니다', [
        el('p', { text: text }),
        el('p', { class: 'help', text: '필요한 자료(병원 손익 명세서 · 자금수지표 · 채권채무 · 퍼널 · 급여대장 · 보수표)가 모두 모이면 자동으로 계산됩니다. 아래 「RAW 현황」에서 어떤 자료가 비었는지 확인하세요.' }),
        el('div', { class: 'fpa-s-tools' }, others.map(function (s) {
          return el('button', { type: 'button', class: 'btn btn--small btn--quiet', text: s.label + ' 보기', onclick: function () { CTX.setSite(s.id); CTX.rerender(); } });
        }))
      ]),
      el('h3', { class: 'fpa-s-h3', text: 'RAW 현황' })
    ].concat(rawTab(site, bundle, null));
  }

  function view(ctx) {
    CTX = ctx;
    var sites = ctx.sites;
    if (!sites.length) { return [note('표시할 사업장이 없습니다.')]; }
    var site = pickDefault(sites, ctx.site);
    if (site !== ctx.site) { ctx.setSite(site); }
    var cur = sites.filter(function (s) { return s.id === site; })[0];
    var c = ensureBundle(site);
    var m = computeFor(site);
    var M = m && m.M ? m.M : null;
    var mode = S.mode[site] || 'A';

    var picker = el('label', { class: 'fpa-field' }, [el('span', { text: '지점' }), (function () {
      var s = el('select', { 'aria-label': '지점' }, sites.map(function (x) { return el('option', { value: x.id, text: x.label, selected: x.id === site ? true : null }); }));
      s.addEventListener('change', function () { S.cell = null; ctx.setSite(s.value); ctx.rerender(); });
      return s;
    })()]);
    var fileIn = el('input', { type: 'file', accept: 'application/json,.json', class: 'sr-only', 'aria-label': '저장한 가정 불러오기', tabindex: '-1' });
    fileIn.addEventListener('change', function () { if (fileIn.files && fileIn.files[0]) { loadWork(site, fileIn.files[0]); } });
    var kindText = M ? ('보고월 ' + M.R.replace('-', '.') + ' (' + M.MON[0] + ' 실적 · ' + M.MON[1] + ' 가마감 · ' + M.MON[2] + '~' + M.MON[7] + ' 추정)') : '';
    var head = el('div', { class: 'fpa-toolbar fpa-s-head', role: 'group', 'aria-label': '6개월 추정손익 조건' }, [
      picker,
      el('span', { class: 'fpa-badge ' + (c.data && c.data.data_mode === 'live' ? 'is-live' : 'is-demo'), text: c.data && c.data.data_mode === 'live' ? '실제 수집' : '합성 데모' }),
      kindText ? el('span', { class: 'help', text: kindText }) : null,
      seg([['A', 'A 실적 기반'], ['B', 'B 목표 기반']], mode, function (v) { S.mode[site] = v; again(); }, '의료매출 가정'),
      el('span', { class: 'fpa-s-tools' }, [
        el('button', { type: 'button', class: 'btn btn--small btn--quiet', text: '내 작업 저장', disabled: M ? null : true, onclick: function () { saveWork(site); } }),
        el('button', { type: 'button', class: 'btn btn--small btn--quiet', text: '불러오기', onclick: function () { fileIn.click(); } }),
        el('button', { type: 'button', class: 'btn btn--small btn--quiet', text: '인쇄', onclick: function () { window.print(); } }),
        el('button', { type: 'button', class: 'btn btn--small btn--quiet', text: '자료 새로 읽기', onclick: function () { ctx.refresh(); } })
      ]),
      fileIn
    ]);
    var effTab = M ? S.tab : 'raw';
    var tabs = [['rep', '보고'], ['idx', 'Index 가정'], ['basis', '계산 근거'], ['raw', 'RAW 현황']];
    var tabBar = el('div', { class: 'fpa-s-tabs', role: 'tablist', 'aria-label': '6개월 추정손익 구성' }, tabs.map(function (t) {
      return el('button', {
        type: 'button', role: 'tab', id: 'fpa-tab-' + t[0], class: 'fpa-s-tab', 'aria-selected': effTab === t[0] ? 'true' : 'false', 'data-tab': t[0], text: t[1],
        disabled: (!M && t[0] !== 'raw') ? true : null, onclick: function () { S.tab = t[0]; again(); }
      });
    }));

    var body;
    if (c.status === 'loading') { body = [note('자료를 불러오는 중입니다…')]; }
    else if (c.status === 'error') { body = [box('자료를 불러오지 못했습니다', [el('p', { text: c.error })])]; }
    else if (!M) { body = partialCard(site, m ? m.error : '계산할 수 없습니다', sites, c.data); }
    else {
      var tab = S.tab;
      if (tab === 'rep') {
        body = repTab(M, site, function (cut) { var u = currentOpt(site); u.feeAdj = -cut; u.feeAdjFrom = 0; again(); });
      } else if (tab === 'idx') { body = indexTab(site, M, m.base); }
      else if (tab === 'basis') { body = basisTab(M); }
      else { body = rawTab(site, c.data, M); }
    }
    var help = note('시안 4 · v16.1 화면을 모아 안에서 그대로 보여 줍니다. 숫자는 서버가 읽은 엑셀 값과 아래 Index 가정으로 계산하며, 보고용 확정 숫자가 아니라 가늠용입니다. 급여는 합계와 인원만 쓰고 개인 정보는 화면으로 오지 않습니다. 저장은 내 브라우저의 파일로만 합니다.');
    return [head, help, tabBar, el('div', { class: 'fpa-s-body fpa-sim', role: 'tabpanel', 'aria-labelledby': 'fpa-tab-' + effTab }, body)];
  }

  function reset() { S.bundles = {}; S.memo = {}; }

  window.FPASim = { view: view, reset: reset };
}());

(function (root) {
  'use strict';

  // 100% 합성(가상) 단일 치과병원 경영·일일 마감 데이터셋 생성기 — 실제 환자·병원 정보 0건.
  // 향후 치과병원 GCP(BigQuery / Google Sheets) 연결 전, 월간 4슬라이드 + 일일 마감 2슬라이드 보고서 표준을 수립하기 위한 기준 팩이다.
  function mulberry32(seed) {
    let a = seed >>> 0;
    return function () {
      a |= 0;
      a = (a + 0x6d2b79f5) | 0;
      let t = Math.imul(a ^ (a >>> 15), 1 | a);
      t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
      return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
    };
  }

  function buildSyntheticDentalClinicDatasets() {
    const rnd = mulberry32(20261215);
    const categories = [
      { name: '임플란트', doc: '김대표 원장', counselor: '최실장', payer: '비급여', dayRevBase: 4100000, consultDayBase: 4, agreeRate: 0.76, avgTicket: 2400000 },
      { name: '보철/크라운', doc: '이보철 원장', counselor: '최실장', payer: '비급여', dayRevBase: 2600000, consultDayBase: 5, agreeRate: 0.72, avgTicket: 780000 },
      { name: '교정', doc: '박교정 원장', counselor: '정실장', payer: '비급여', dayRevBase: 1950000, consultDayBase: 3, agreeRate: 0.62, avgTicket: 3900000 },
      { name: '심미/라미네이트', doc: '이보철 원장', counselor: '정실장', payer: '비급여', dayRevBase: 1150000, consultDayBase: 2, agreeRate: 0.60, avgTicket: 1650000 },
      { name: '일반/보험', doc: '박교정 원장', counselor: '최실장', payer: '급여(보험)', dayRevBase: 1450000, consultDayBase: 8, agreeRate: 0.88, avgTicket: 110000 },
    ];
    const channels = [
      { name: '네이버플레이스', weight: 0.36, visitType: '초진(신환)' },
      { name: '지인소개', weight: 0.24, visitType: '초진(신환)' },
      { name: '검색/메타광고', weight: 0.22, visitType: '초진(신환)' },
      { name: '구환리콜', weight: 0.18, visitType: '정기리콜' },
    ];

    const billingRows = [];
    const consultRows = [];
    const apptRows = [];
    const costRows = [];
    const targetRows = [];

    const startDt = new Date(Date.UTC(2025, 10, 1)); // 2025-11-01
    const endDt = new Date(Date.UTC(2026, 3, 30)); // 2026-04-30

    const monthlyRevAcc = {};
    const monthlyOpenDays = {};

    for (let d = new Date(startDt); d <= endDt; d.setUTCDate(d.getUTCDate() + 1)) {
      const dow = d.getUTCDay(); // 0=Sun
      if (dow === 0) continue; // 일요일 휴진

      const y = d.getUTCFullYear();
      const m = d.getUTCMonth() + 1;
      const day = d.getUTCDate();
      const ym = `${y}-${String(m).padStart(2, '0')}`;
      const isoDate = `${ym}-${String(day).padStart(2, '0')}`;
      const satFactor = dow === 6 ? 1.18 : 0.96;
      const monthTrend = ym >= '2026-03' ? 1.07 : ym >= '2026-01' ? 1.03 : 0.98;

      monthlyOpenDays[ym] = (monthlyOpenDays[ym] || 0) + 1;
      if (!monthlyRevAcc[ym]) monthlyRevAcc[ym] = 0;

      for (const cat of categories) {
        const noise = 0.86 + rnd() * 0.28;
        const recog = Math.round(cat.dayRevBase * satFactor * monthTrend * noise);
        const prepayDelta =
          cat.name === '임플란트' || cat.name === '교정'
            ? Math.round((rnd() - 0.32) * recog * 0.28)
            : 0;
        let refund = rnd() < 0.12 ? Math.round(recog * (0.04 + rnd() * 0.05)) : 0;
        // Deterministic daily exception on 2026-04-30 for Daily Flash alert demo
        if (isoDate === '2026-04-30' && cat.name === '보철/크라운') {
          refund = 1250000;
        }
        const unpaid = rnd() < 0.15 ? Math.round(recog * 0.04) : 0;
        const collected = Math.max(0, recog + prepayDelta - refund - unpaid);
        monthlyRevAcc[ym] += collected;

        billingRows.push({
          tx_date: isoDate,
          report_month: ym,
          treatment_category: cat.name,
          doctor_name: cat.doc,
          payer_type: cat.payer,
          recognized_rev_krw: recog,
          collected_cash_krw: collected,
          prepayment_delta_krw: prepayDelta,
          refund_krw: refund,
          unpaid_ar_krw: unpaid,
        });

        // Consultation & treatment plan pipeline
        const cCnt = Math.max(1, Math.round(cat.consultDayBase * satFactor * (0.8 + rnd() * 0.4)));
        let effAgreeRate = cat.agreeRate;
        if (ym === '2026-04' && cat.counselor === '정실장') {
          effAgreeRate = isoDate === '2026-04-30' ? 0.33 : 0.54;
        }
        const aCnt = Math.min(cCnt, Math.max(0, Math.round(cCnt * (effAgreeRate + (rnd() - 0.5) * 0.12))));
        const proposedAmt = cCnt * cat.avgTicket;
        const agreedAmt = aCnt * cat.avgTicket;
        const remPipeline = Math.round(agreedAmt * 0.38);

        consultRows.push({
          consult_date: isoDate,
          report_month: ym,
          doctor_name: cat.doc,
          counselor_name: cat.counselor,
          treatment_category: cat.name,
          patient_type: cat.name === '일반/보험' && rnd() < 0.5 ? '구환' : '신환',
          consult_count: cCnt,
          agreed_count: aCnt,
          proposed_amt_krw: proposedAmt,
          agreed_amt_krw: agreedAmt,
          remaining_pipeline_krw: remPipeline,
        });
      }

      // Daily appointments by channel
      for (const ch of channels) {
        const dayTotalBooked = Math.round(42 * satFactor * (0.9 + rnd() * 0.2));
        const booked = Math.max(2, Math.round(dayTotalBooked * ch.weight));
        const noshowRatio =
          isoDate === '2026-04-30' && ch.name === '검색/메타광고'
            ? 0.24
            : ch.name === '검색/메타광고'
              ? 0.13 + rnd() * 0.04
              : 0.05 + rnd() * 0.04;
        const noShow = Math.min(booked - 1, Math.round(booked * noshowRatio));
        const canceled = Math.min(booked - noShow - 1, Math.round(booked * 0.05));
        const visited = Math.max(1, booked - noShow - canceled);
        const recallDue = ch.name === '구환리콜' ? booked + Math.round(3 + rnd() * 3) : 0;
        const recallVisited = ch.name === '구환리콜' ? visited : 0;
        const slotsTotal = Math.round(48 * ch.weight);
        const slotsUsed = Math.min(slotsTotal, Math.round(visited * (0.85 + rnd() * 0.25)));

        apptRows.push({
          appt_date: isoDate,
          report_month: ym,
          acq_channel: ch.name,
          visit_type: ch.visitType,
          booked_count: booked,
          visited_count: visited,
          no_show_count: noShow,
          canceled_count: canceled,
          recall_due_count: recallDue,
          recall_visited_count: recallVisited,
          next_day_booked_count: Math.max(2, Math.round(booked * (isoDate === '2026-04-30' ? 1.08 : 0.98))),
          next_7d_booked_count: Math.max(12, Math.round(booked * 5.6)),
          chair_slots_total: slotsTotal,
          chair_slots_used: slotsUsed,
        });
      }
    }

    const histMonths = ['2025-11', '2025-12', '2026-01', '2026-02', '2026-03', '2026-04'];
    for (const ym of histMonths) {
      const rev = monthlyRevAcc[ym] || 240000000;
      const labFee = ym === '2026-04' ? Math.round(rev * 0.114) : Math.round(rev * (0.082 + rnd() * 0.008));
      const matCost = Math.round(rev * (0.105 + rnd() * 0.01));
      const laborCost = Math.round(rev * 0.34);
      const mktCost = Math.round(rev * (ym === '2026-04' ? 0.125 : 0.108));
      const otherOpex = Math.round(rev * 0.14);
      const cashBal = Math.round(rev * 1.85);
      const prepayLiab = Math.round(rev * 0.62);
      const arBal = Math.round(rev * 0.18);
      const arOver30 = ym === '2026-04' ? Math.round(arBal * 0.22) : Math.round(arBal * 0.09);

      costRows.push({
        report_month: ym,
        lab_fee_krw: labFee,
        material_cost_krw: matCost,
        labor_cost_krw: laborCost,
        marketing_cost_krw: mktCost,
        other_opex_krw: otherOpex,
        active_chairs: 8,
        cash_balance_krw: cashBal,
        prepayment_liability_krw: prepayLiab,
        ar_balance_krw: arBal,
        ar_overdue_30d_krw: arOver30,
      });

      targetRows.push({
        report_month: ym,
        target_revenue_krw: Math.round(rev * (ym === '2026-04' ? 1.06 : 1.02)),
        target_consent_pct: 72.0,
        target_new_patients: 210,
        working_days: monthlyOpenDays[ym] || 26,
        target_noshow_max_pct: 8.0,
      });
    }

    // +3 future BP months (2026-05..2026-07) for Rolling 3M Forecast
    const baseLastRev = monthlyRevAcc['2026-04'] || 255000000;
    for (let fi = 0; fi < 3; fi += 1) {
      const fym = ['2026-05', '2026-06', '2026-07'][fi];
      targetRows.push({
        report_month: fym,
        target_revenue_krw: Math.round(baseLastRev * (1.07 + fi * 0.025)),
        target_consent_pct: 73.0,
        target_new_patients: 225 + fi * 5,
        working_days: 26,
        target_noshow_max_pct: 7.5,
      });
    }

    return [
      {
        tableName: 'raw_dental_billing',
        sourceName: '치과EMR_수납매출내역.csv',
        headers: Object.keys(billingRows[0]),
        rows: billingRows,
      },
      {
        tableName: 'raw_dental_consult',
        sourceName: '치과CRM_상담치료계획.csv',
        headers: Object.keys(consultRows[0]),
        rows: consultRows,
      },
      {
        tableName: 'raw_dental_appointments',
        sourceName: '치과예약_신환노쇼리콜.csv',
        headers: Object.keys(apptRows[0]),
        rows: apptRows,
      },
      {
        tableName: 'raw_dental_costs',
        sourceName: '치과재무_원가현금미수.csv',
        headers: Object.keys(costRows[0]),
        rows: costRows,
      },
      {
        tableName: 'raw_dental_targets',
        sourceName: '치과사업계획_월간목표.csv',
        headers: Object.keys(targetRows[0]),
        rows: targetRows,
      },
    ];
  }

  const DENTAL_STARTER_PIPELINES = [
    {
      key: 'pipe_dental_daily_flash',
      title: '🦷 단일 치과병원 일일 마감 보고서 (2슬라이드 Daily Flash · 당일+MTD+D+1)',
      description: '매일 진료 마감 직후 당일 수납·MTD 월 목표 진척률·잔여 일평균 필요매출·원장/상담실장 동의율·고액환불/노쇼 경보·익일(D+1) 예약을 2슬라이드로 자동 생성합니다.',
      reportKind: 'daily_flash',
      dag: {
        params: [
          { name: 'report_date', label: '일일 보고 기준일 (YYYY-MM-DD)', default: '2026-04-30' },
        ],
        nodes: [
          { id: 'src_d_bill', label: 'L0. 수납·매출(raw_dental_billing)', layer: 'source', tableName: 'raw_dental_billing', sql: '', dq: { not_empty: true } },
          { id: 'src_d_con', label: 'L0. 상담·동의(raw_dental_consult)', layer: 'source', tableName: 'raw_dental_consult', sql: '', dq: { not_empty: true } },
          { id: 'src_d_app', label: 'L0. 예약·체어(raw_dental_appointments)', layer: 'source', tableName: 'raw_dental_appointments', sql: '', dq: { not_empty: true } },
          { id: 'src_d_tgt', label: 'L0. 월목표·영업일(raw_dental_targets)', layer: 'source', tableName: 'raw_dental_targets', sql: '', dq: { not_empty: true } },
          {
            id: 'stg_dental_daily_clean',
            label: 'L1. 일일 수납·상담 정제(stg_dental_daily_clean)',
            layer: 'staging',
            tableName: 'stg_dental_daily_clean',
            sql: `SELECT
  b.tx_date,
  b.report_month,
  b.treatment_category,
  b.doctor_name,
  b.payer_type,
  b.recognized_rev_krw,
  b.collected_cash_krw,
  b.prepayment_delta_krw,
  b.refund_krw,
  b.unpaid_ar_krw
FROM raw_dental_billing b
WHERE b.report_month = SUBSTR('{{report_date}}', 1, 7)
  AND b.tx_date <= '{{report_date}}'`,
            dq: {
              not_empty: true,
              not_null: ['tx_date', 'treatment_category'],
              min_value: { col: 'collected_cash_krw', min: 0 },
            },
          },
          {
            id: 'rep_daily_kpi_mtd',
            label: 'L3. 당일 · MTD 진척률 KPI(rep_daily_kpi_mtd)',
            layer: 'report',
            tableName: 'rep_daily_kpi_mtd',
            sql: `WITH d_bill AS (
  SELECT
    ROUND(SUM(CASE WHEN tx_date = '{{report_date}}' THEN collected_cash_krw ELSE 0 END) / 10000.0, 1) AS today_rev_manwon,
    ROUND(SUM(CASE WHEN tx_date = '{{report_date}}' AND payer_type = '비급여' THEN collected_cash_krw ELSE 0 END) / 10000.0, 1) AS today_nonpay_manwon,
    ROUND(SUM(CASE WHEN tx_date = '{{report_date}}' AND payer_type != '비급여' THEN collected_cash_krw ELSE 0 END) / 10000.0, 1) AS today_ins_manwon,
    ROUND(SUM(CASE WHEN tx_date = '{{report_date}}' THEN refund_krw ELSE 0 END) / 10000.0, 1) AS today_refund_manwon,
    ROUND(SUM(CASE WHEN tx_date = '{{report_date}}' THEN prepayment_delta_krw ELSE 0 END) / 10000.0, 1) AS today_prepay_delta_manwon,
    ROUND(SUM(collected_cash_krw) / 10000.0, 1) AS mtd_rev_manwon,
    COUNT(DISTINCT tx_date) AS elapsed_days
  FROM stg_dental_daily_clean
),
d_con AS (
  SELECT
    ROUND(SUM(CASE WHEN consult_date = '{{report_date}}' THEN consult_count ELSE 0 END), 0) AS today_consults,
    ROUND(SUM(CASE WHEN consult_date = '{{report_date}}' THEN agreed_count ELSE 0 END), 0) AS today_agreed,
    ROUND(SUM(CASE WHEN consult_date = '{{report_date}}' THEN agreed_amt_krw ELSE 0 END) / 10000.0, 1) AS today_agreed_manwon,
    ROUND(SUM(consult_count - agreed_count), 0) AS mtd_unagreed_fu
  FROM raw_dental_consult
  WHERE report_month = SUBSTR('{{report_date}}', 1, 7) AND consult_date <= '{{report_date}}'
),
d_app AS (
  SELECT
    ROUND(SUM(CASE WHEN appt_date = '{{report_date}}' THEN booked_count ELSE 0 END), 0) AS today_booked,
    ROUND(SUM(CASE WHEN appt_date = '{{report_date}}' THEN visited_count ELSE 0 END), 0) AS today_visited,
    ROUND(SUM(CASE WHEN appt_date = '{{report_date}}' THEN no_show_count ELSE 0 END), 0) AS today_noshow,
    ROUND(SUM(CASE WHEN appt_date = '{{report_date}}' AND visit_type = '초진(신환)' THEN visited_count ELSE 0 END), 0) AS today_new_patients,
    ROUND(SUM(CASE WHEN appt_date = '{{report_date}}' THEN chair_slots_used ELSE 0 END), 0) AS today_slots_used,
    ROUND(SUM(CASE WHEN appt_date = '{{report_date}}' THEN chair_slots_total ELSE 0 END), 0) AS today_slots_total,
    ROUND(SUM(CASE WHEN appt_date = '{{report_date}}' THEN next_day_booked_count ELSE 0 END), 0) AS next_day_bookings,
    ROUND(SUM(CASE WHEN appt_date = '{{report_date}}' THEN next_7d_booked_count ELSE 0 END), 0) AS next_7d_bookings
  FROM raw_dental_appointments
  WHERE report_month = SUBSTR('{{report_date}}', 1, 7) AND appt_date <= '{{report_date}}'
),
d_tgt AS (
  SELECT
    ROUND(target_revenue_krw / 10000.0, 1) AS month_target_manwon,
    target_consent_pct,
    working_days
  FROM raw_dental_targets
  WHERE report_month = SUBSTR('{{report_date}}', 1, 7)
)
SELECT
  '{{report_date}}' AS report_date,
  b.today_rev_manwon,
  b.today_nonpay_manwon,
  b.today_ins_manwon,
  b.today_refund_manwon,
  b.today_prepay_delta_manwon,
  b.mtd_rev_manwon,
  t.month_target_manwon,
  ROUND(SAFE_DIVIDE(b.mtd_rev_manwon, t.month_target_manwon) * 100, 1) AS mtd_attain_pct,
  ROUND(b.elapsed_days, 0) AS elapsed_days,
  ROUND(t.working_days, 0) AS total_working_days,
  ROUND(GREATEST(0, t.working_days - b.elapsed_days), 0) AS remain_days,
  ROUND(
    CASE
      WHEN GREATEST(0, t.working_days - b.elapsed_days) > 0
      THEN SAFE_DIVIDE(GREATEST(0, t.month_target_manwon - b.mtd_rev_manwon), GREATEST(0, t.working_days - b.elapsed_days))
      ELSE 0
    END,
    1
  ) AS required_daily_runrate_manwon,
  c.today_consults,
  c.today_agreed,
  ROUND(SAFE_DIVIDE(c.today_agreed, c.today_consults) * 100, 1) AS today_consent_pct,
  c.today_agreed_manwon,
  c.mtd_unagreed_fu,
  a.today_booked,
  a.today_visited,
  a.today_noshow,
  ROUND(SAFE_DIVIDE(a.today_noshow, a.today_booked) * 100, 1) AS today_noshow_pct,
  a.today_new_patients,
  ROUND(SAFE_DIVIDE(a.today_slots_used, a.today_slots_total) * 100, 1) AS chair_util_pct,
  a.next_day_bookings,
  a.next_7d_bookings,
  t.target_consent_pct
FROM d_bill b
CROSS JOIN d_con c
CROSS JOIN d_app a
CROSS JOIN d_tgt t`,
            dq: { not_empty: true },
          },
          {
            id: 'rep_daily_category_mix',
            label: 'L3. 진료항목별 당일·MTD 수납(rep_daily_category_mix)',
            layer: 'report',
            tableName: 'rep_daily_category_mix',
            sql: `WITH cat_agg AS (
  SELECT
    treatment_category,
    MAX(payer_type) AS payer_type,
    ROUND(SUM(CASE WHEN tx_date = '{{report_date}}' THEN collected_cash_krw ELSE 0 END) / 10000.0, 1) AS today_rev_manwon,
    ROUND(SUM(CASE WHEN tx_date = '{{report_date}}' THEN refund_krw ELSE 0 END) / 10000.0, 1) AS today_refund_manwon,
    ROUND(SUM(collected_cash_krw) / 10000.0, 1) AS mtd_rev_manwon
  FROM stg_dental_daily_clean
  GROUP BY 1
),
tot AS (
  SELECT SUM(today_rev_manwon) AS sum_today FROM cat_agg
)
SELECT
  c.treatment_category,
  c.payer_type,
  c.today_rev_manwon,
  c.today_refund_manwon,
  c.mtd_rev_manwon,
  ROUND(SAFE_DIVIDE(c.today_rev_manwon, t.sum_today) * 100, 1) AS today_share_pct
FROM cat_agg c
CROSS JOIN tot t
ORDER BY c.today_rev_manwon DESC`,
            dq: { not_empty: true },
          },
          {
            id: 'rep_daily_staff_perf',
            label: 'L3. 원장·상담실장 일일 성과(rep_daily_staff_perf)',
            layer: 'report',
            tableName: 'rep_daily_staff_perf',
            sql: `SELECT
  doctor_name,
  counselor_name,
  ROUND(SUM(consult_count), 0) AS consults,
  ROUND(SUM(agreed_count), 0) AS agreed,
  ROUND(SAFE_DIVIDE(SUM(agreed_count), SUM(consult_count)) * 100, 1) AS consent_pct,
  ROUND(SUM(proposed_amt_krw) / 10000.0, 1) AS proposed_manwon,
  ROUND(SUM(agreed_amt_krw) / 10000.0, 1) AS agreed_manwon
FROM raw_dental_consult
WHERE consult_date = '{{report_date}}'
GROUP BY 1, 2
ORDER BY agreed_manwon DESC`,
            dq: { not_empty: true },
          },
          {
            id: 'rep_daily_exceptions_next',
            label: 'L3. 당일 이상 경보 & 익일 점검(rep_daily_exceptions_next)',
            layer: 'report',
            tableName: 'rep_daily_exceptions_next',
            sql: `WITH exc_raw AS (
  SELECT
    '환불/차액 점검' AS scope,
    treatment_category AS target_name,
    ROUND(refund_krw / 10000.0, 1) AS metric_val,
    '만원' AS unit,
    CASE WHEN refund_krw >= 1000000 THEN 'CRITICAL' WHEN refund_krw >= 400000 THEN 'WARN' ELSE 'OK' END AS alert_level,
    CASE WHEN refund_krw >= 1000000 THEN '당일 고액 환불 100만원+ 발생 — 사유·재시술 여부 확인' WHEN refund_krw >= 400000 THEN '환불 40만원+ 주의' ELSE '정상 범위' END AS alert_reason
  FROM stg_dental_daily_clean
  WHERE tx_date = '{{report_date}}'
  UNION ALL
  SELECT
    '채널 노쇼율' AS scope,
    acq_channel AS target_name,
    ROUND(SAFE_DIVIDE(SUM(no_show_count), SUM(booked_count)) * 100, 1) AS metric_val,
    '%' AS unit,
    CASE WHEN SAFE_DIVIDE(SUM(no_show_count), SUM(booked_count)) * 100 >= 20 THEN 'CRITICAL' WHEN SAFE_DIVIDE(SUM(no_show_count), SUM(booked_count)) * 100 >= 12 THEN 'WARN' ELSE 'OK' END AS alert_level,
    CASE WHEN SAFE_DIVIDE(SUM(no_show_count), SUM(booked_count)) * 100 >= 20 THEN '노쇼율 20%+ 급등 — D-1 리마인드·예약금 정책 점검' WHEN SAFE_DIVIDE(SUM(no_show_count), SUM(booked_count)) * 100 >= 12 THEN '노쇼율 12%+ 주의' ELSE '정상 범위' END AS alert_reason
  FROM raw_dental_appointments
  WHERE appt_date = '{{report_date}}'
  GROUP BY acq_channel
  UNION ALL
  SELECT
    '상담 동의율' AS scope,
    counselor_name || ' (' || doctor_name || ')' AS target_name,
    ROUND(SAFE_DIVIDE(SUM(agreed_count), SUM(consult_count)) * 100, 1) AS metric_val,
    '%' AS unit,
    CASE WHEN SAFE_DIVIDE(SUM(agreed_count), SUM(consult_count)) * 100 < 50 THEN 'CRITICAL' WHEN SAFE_DIVIDE(SUM(agreed_count), SUM(consult_count)) * 100 < 65 THEN 'WARN' ELSE 'OK' END AS alert_level,
    CASE WHEN SAFE_DIVIDE(SUM(agreed_count), SUM(consult_count)) * 100 < 50 THEN '당일 상담 동의율 50% 미만 — 미동의 사유 해피콜 대상' WHEN SAFE_DIVIDE(SUM(agreed_count), SUM(consult_count)) * 100 < 65 THEN '동의율 목표(72%) 미달 주의' ELSE '목표 부합' END AS alert_reason
  FROM raw_dental_consult
  WHERE consult_date = '{{report_date}}'
  GROUP BY doctor_name, counselor_name
)
SELECT *
FROM exc_raw
ORDER BY CASE WHEN alert_level = 'CRITICAL' THEN 1 WHEN alert_level = 'WARN' THEN 2 ELSE 3 END, metric_val DESC`,
            dq: { not_empty: true },
          },
        ],
        edges: [
          { from: 'src_d_bill', to: 'stg_dental_daily_clean' },
          { from: 'stg_dental_daily_clean', to: 'rep_daily_kpi_mtd' },
          { from: 'src_d_con', to: 'rep_daily_kpi_mtd' },
          { from: 'src_d_app', to: 'rep_daily_kpi_mtd' },
          { from: 'src_d_tgt', to: 'rep_daily_kpi_mtd' },
          { from: 'stg_dental_daily_clean', to: 'rep_daily_category_mix' },
          { from: 'src_d_con', to: 'rep_daily_staff_perf' },
          { from: 'stg_dental_daily_clean', to: 'rep_daily_exceptions_next' },
          { from: 'src_d_app', to: 'rep_daily_exceptions_next' },
          { from: 'src_d_con', to: 'rep_daily_exceptions_next' },
        ],
      },
    },
    {
      key: 'pipe_dental_monthly_exec',
      title: '🦷 단일 치과병원 월간 대표 보고서 (4슬라이드 · GCP 표준 계약 호환)',
      description: '단일 치과병원의 진료항목 믹스(비급여/급여), 선수금 vs 수납, 원장·상담실장 동의율, 기공료·재료비율·리콜률 경보, 치료계획 파이프라인 3개월 예측까지 4슬라이드로 생성합니다.',
      reportKind: 'dental_monthly',
      dag: {
        params: [
          { name: 'report_month', label: '월간 보고 기준월 (YYYY-MM)', default: '2026-04' },
        ],
        nodes: [
          { id: 'src_dm_bill', label: 'L0. 수납·매출(raw_dental_billing)', layer: 'source', tableName: 'raw_dental_billing', sql: '', dq: { not_empty: true } },
          { id: 'src_dm_con', label: 'L0. 상담·치료계획(raw_dental_consult)', layer: 'source', tableName: 'raw_dental_consult', sql: '', dq: { not_empty: true } },
          { id: 'src_dm_app', label: 'L0. 예약·리콜·노쇼(raw_dental_appointments)', layer: 'source', tableName: 'raw_dental_appointments', sql: '', dq: { not_empty: true } },
          { id: 'src_dm_cost', label: 'L0. 원가·현금·미수(raw_dental_costs)', layer: 'source', tableName: 'raw_dental_costs', sql: '', dq: { not_empty: true } },
          { id: 'src_dm_tgt', label: 'L0. 월간 목표 BP(raw_dental_targets)', layer: 'source', tableName: 'raw_dental_targets', sql: '', dq: { not_empty: true } },
          {
            id: 'stg_dental_monthly_kpi',
            label: 'L1. 월간 수납·항목 정제(stg_dental_monthly_kpi)',
            layer: 'staging',
            tableName: 'stg_dental_monthly_kpi',
            sql: `SELECT
  report_month,
  treatment_category,
  doctor_name,
  payer_type,
  ROUND(SUM(recognized_rev_krw) / 1000000.0, 2) AS recognized_m,
  ROUND(SUM(collected_cash_krw) / 1000000.0, 2) AS collected_m,
  ROUND(SUM(prepayment_delta_krw) / 1000000.0, 2) AS prepay_delta_m,
  ROUND(SUM(refund_krw) / 1000000.0, 2) AS refund_m
FROM raw_dental_billing
GROUP BY 1, 2, 3, 4`,
            dq: {
              not_empty: true,
              not_null: ['report_month', 'treatment_category'],
              min_value: { col: 'collected_m', min: 0 },
            },
          },
          {
            id: 'mart_dental_monthly_totals',
            label: 'L2. 월간 경영 KPI 마트(mart_dental_monthly_totals)',
            layer: 'mart',
            tableName: 'mart_dental_monthly_totals',
            sql: `WITH b_agg AS (
  SELECT
    report_month,
    SUM(collected_m) AS total_rev_m,
    SUM(CASE WHEN payer_type = '비급여' THEN collected_m ELSE 0 END) AS nonpay_rev_m,
    SUM(CASE WHEN payer_type != '비급여' THEN collected_m ELSE 0 END) AS ins_rev_m,
    SUM(prepay_delta_m) AS prepay_delta_m,
    SUM(refund_m) AS refund_m
  FROM stg_dental_monthly_kpi
  GROUP BY 1
),
c_agg AS (
  SELECT
    report_month,
    ROUND(SUM(consult_count), 0) AS consults,
    ROUND(SUM(agreed_count), 0) AS agreed,
    ROUND(SUM(remaining_pipeline_krw) / 1000000.0, 1) AS pipeline_m
  FROM raw_dental_consult
  GROUP BY 1
),
a_agg AS (
  SELECT
    report_month,
    ROUND(SUM(visited_count), 0) AS visits,
    ROUND(SUM(CASE WHEN visit_type = '초진(신환)' THEN visited_count ELSE 0 END), 0) AS new_patients,
    ROUND(SUM(no_show_count), 0) AS noshows,
    ROUND(SUM(booked_count), 0) AS booked,
    ROUND(SUM(recall_visited_count), 0) AS recall_visited,
    ROUND(SUM(recall_due_count), 0) AS recall_due
  FROM raw_dental_appointments
  GROUP BY 1
)
SELECT
  b.report_month,
  b.total_rev_m,
  b.nonpay_rev_m,
  b.ins_rev_m,
  b.prepay_delta_m,
  b.refund_m,
  c.consults,
  c.agreed,
  ROUND(SAFE_DIVIDE(c.agreed, c.consults) * 100, 1) AS consent_pct,
  c.pipeline_m,
  a.visits,
  a.new_patients,
  a.noshows,
  a.recall_visited,
  ROUND(SAFE_DIVIDE(a.noshows, a.booked) * 100, 1) AS noshow_pct,
  ROUND(SAFE_DIVIDE(a.recall_visited, a.recall_due) * 100, 1) AS recall_pct,
  ROUND(co.lab_fee_krw / 1000000.0, 1) AS lab_fee_m,
  ROUND(co.material_cost_krw / 1000000.0, 1) AS material_m,
  ROUND(co.marketing_cost_krw / 1000000.0, 1) AS marketing_m,
  ROUND(co.labor_cost_krw / 1000000.0, 1) AS labor_m,
  ROUND(co.other_opex_krw / 1000000.0, 1) AS other_opex_m,
  co.active_chairs,
  ROUND(t.target_revenue_krw / 1000000.0, 1) AS target_rev_m
FROM b_agg b
LEFT JOIN c_agg c ON c.report_month = b.report_month
LEFT JOIN a_agg a ON a.report_month = b.report_month
LEFT JOIN raw_dental_costs co ON co.report_month = b.report_month
LEFT JOIN raw_dental_targets t ON t.report_month = b.report_month`,
            dq: {
              not_empty: true,
              formula_sanity: {
                lhs: 'total_rev_m',
                rhs: 'nonpay_rev_m + ins_rev_m',
                tolerance: 0.2,
                label: '총수납매출 = 비급여 + 급여 항등식',
              },
            },
          },
          {
            id: 'rep_dental_summary_table',
            label: 'L3. 치과병원 월간 총괄 요약(rep_dental_summary_table)',
            layer: 'report',
            tableName: 'rep_dental_summary_table',
            sql: `WITH params AS (
  SELECT
    '{{report_month}}' AS cur_ym,
    (CAST(SUBSTR('{{report_month}}', 1, 4) AS INTEGER) * 12 + CAST(SUBSTR('{{report_month}}', 6, 2) AS INTEGER) - 2) AS pm_idx,
    SUBSTR('{{report_month}}', 1, 4) || '-01' AS ytd_start
),
ym_calc AS (
  SELECT
    cur_ym,
    ytd_start,
    CAST(CAST((pm_idx - (pm_idx % 12)) / 12 AS INTEGER) AS VARCHAR) || '-' ||
      CASE WHEN (pm_idx % 12) + 1 < 10 THEN '0' || CAST((pm_idx % 12) + 1 AS VARCHAR) ELSE CAST((pm_idx % 12) + 1 AS VARCHAR) END AS prev_m_ym,
    CAST(SUBSTR(cur_ym, 6, 2) AS INTEGER) AS month_num
  FROM params
),
agg AS (
  SELECT
    MAX(CASE WHEN m.report_month = y.cur_ym THEN m.total_rev_m ELSE 0 END) AS cur_rev,
    MAX(CASE WHEN m.report_month = y.prev_m_ym THEN m.total_rev_m ELSE 0 END) AS pm_rev,
    SUM(CASE WHEN m.report_month BETWEEN y.ytd_start AND y.cur_ym THEN m.total_rev_m ELSE 0 END) AS ytd_rev,
    MAX(CASE WHEN m.report_month = y.cur_ym THEN m.target_rev_m ELSE 0 END) AS cur_tgt,
    MAX(CASE WHEN m.report_month = y.cur_ym THEN m.nonpay_rev_m ELSE 0 END) AS cur_nonpay,
    MAX(CASE WHEN m.report_month = y.prev_m_ym THEN m.nonpay_rev_m ELSE 0 END) AS pm_nonpay,
    SUM(CASE WHEN m.report_month BETWEEN y.ytd_start AND y.cur_ym THEN m.nonpay_rev_m ELSE 0 END) AS ytd_nonpay,
    MAX(CASE WHEN m.report_month = y.cur_ym THEN m.ins_rev_m ELSE 0 END) AS cur_ins,
    MAX(CASE WHEN m.report_month = y.prev_m_ym THEN m.ins_rev_m ELSE 0 END) AS pm_ins,
    SUM(CASE WHEN m.report_month BETWEEN y.ytd_start AND y.cur_ym THEN m.ins_rev_m ELSE 0 END) AS ytd_ins,
    MAX(CASE WHEN m.report_month = y.cur_ym THEN m.visits ELSE 0 END) AS cur_visits,
    MAX(CASE WHEN m.report_month = y.prev_m_ym THEN m.visits ELSE 0 END) AS pm_visits,
    SUM(CASE WHEN m.report_month BETWEEN y.ytd_start AND y.cur_ym THEN m.visits ELSE 0 END) AS ytd_visits,
    MAX(CASE WHEN m.report_month = y.cur_ym THEN m.new_patients ELSE 0 END) AS cur_new,
    MAX(CASE WHEN m.report_month = y.prev_m_ym THEN m.new_patients ELSE 0 END) AS pm_new,
    SUM(CASE WHEN m.report_month BETWEEN y.ytd_start AND y.cur_ym THEN m.new_patients ELSE 0 END) AS ytd_new,
    MAX(CASE WHEN m.report_month = y.cur_ym THEN m.consent_pct ELSE 0 END) AS cur_consent,
    MAX(CASE WHEN m.report_month = y.prev_m_ym THEN m.consent_pct ELSE 0 END) AS pm_consent,
    MAX(CASE WHEN m.report_month = y.cur_ym THEN m.marketing_m ELSE 0 END) AS cur_mkt,
    MAX(CASE WHEN m.report_month = y.prev_m_ym THEN m.marketing_m ELSE 0 END) AS pm_mkt,
    SUM(CASE WHEN m.report_month BETWEEN y.ytd_start AND y.cur_ym THEN m.marketing_m ELSE 0 END) AS ytd_mkt,
    MAX(CASE WHEN m.report_month = y.cur_ym THEN m.lab_fee_m + m.material_m ELSE 0 END) AS cur_matlab,
    MAX(CASE WHEN m.report_month = y.prev_m_ym THEN m.lab_fee_m + m.material_m ELSE 0 END) AS pm_matlab,
    SUM(CASE WHEN m.report_month BETWEEN y.ytd_start AND y.cur_ym THEN m.lab_fee_m + m.material_m ELSE 0 END) AS ytd_matlab,
    MAX(y.month_num) AS m_cnt
  FROM mart_dental_monthly_totals m
  CROSS JOIN ym_calc y
)
SELECT 1 AS ord, '총 수납매출 (병원실적)' AS metric, ROUND(cur_rev, 1) AS cur_month, ROUND(pm_rev, 1) AS prev_year_month, ROUND(SAFE_DIVIDE(cur_rev - pm_rev, pm_rev) * 100, 1) AS yoy_pct, ROUND(ytd_rev, 1) AS ytd_cur, ROUND(pm_rev * m_cnt, 1) AS ytd_prev, ROUND(SAFE_DIVIDE(ytd_rev - (pm_rev * m_cnt), pm_rev * m_cnt) * 100, 1) AS ytd_yoy_pct, ROUND(ytd_rev * (12.0 / GREATEST(1, m_cnt)), 1) AS annual_proj, ROUND(cur_tgt * 12, 1) AS bp_target, ROUND(SAFE_DIVIDE(cur_rev, cur_tgt) * 100, 1) AS bp_attain_pct, 1 AS highlight, 1 AS decimals FROM agg
UNION ALL
SELECT 2, '  비급여 매출 (임플란트·보철·교정)', ROUND(cur_nonpay, 1), ROUND(pm_nonpay, 1), ROUND(SAFE_DIVIDE(cur_nonpay - pm_nonpay, pm_nonpay) * 100, 1), ROUND(ytd_nonpay, 1), ROUND(pm_nonpay * m_cnt, 1), 0.0, ROUND(ytd_nonpay * (12.0 / GREATEST(1, m_cnt)), 1), 0.0, 0.0, 0, 1 FROM agg
UNION ALL
SELECT 3, '  급여(보험) 매출', ROUND(cur_ins, 1), ROUND(pm_ins, 1), ROUND(SAFE_DIVIDE(cur_ins - pm_ins, pm_ins) * 100, 1), ROUND(ytd_ins, 1), ROUND(pm_ins * m_cnt, 1), 0.0, ROUND(ytd_ins * (12.0 / GREATEST(1, m_cnt)), 1), 0.0, 0.0, 0, 1 FROM agg
UNION ALL
SELECT 4, '총 내원 환자 수 (명)', ROUND(cur_visits, 0), ROUND(pm_visits, 0), ROUND(SAFE_DIVIDE(cur_visits - pm_visits, pm_visits) * 100, 1), ROUND(ytd_visits, 0), ROUND(pm_visits * m_cnt, 0), 0.0, ROUND(ytd_visits * (12.0 / GREATEST(1, m_cnt)), 0), 0, 0.0, 0, 0 FROM agg
UNION ALL
SELECT 5, '  신환 초진 수 (명)', ROUND(cur_new, 0), ROUND(pm_new, 0), ROUND(SAFE_DIVIDE(cur_new - pm_new, pm_new) * 100, 1), ROUND(ytd_new, 0), ROUND(pm_new * m_cnt, 0), 0.0, ROUND(ytd_new * (12.0 / GREATEST(1, m_cnt)), 0), 2520, ROUND(SAFE_DIVIDE(cur_new, 210) * 100, 1), 0, 0 FROM agg
UNION ALL
SELECT 6, '(-) 마케팅비', ROUND(cur_mkt, 1), ROUND(pm_mkt, 1), ROUND(SAFE_DIVIDE(cur_mkt - pm_mkt, pm_mkt) * 100, 1), ROUND(ytd_mkt, 1), ROUND(pm_mkt * m_cnt, 1), 0.0, ROUND(ytd_mkt * (12.0 / GREATEST(1, m_cnt)), 1), 0.0, 0.0, 0, 1 FROM agg
UNION ALL
SELECT 7, '(-) 변동원가 (기공료+재료비)', ROUND(cur_matlab, 1), ROUND(pm_matlab, 1), ROUND(SAFE_DIVIDE(cur_matlab - pm_matlab, pm_matlab) * 100, 1), ROUND(ytd_matlab, 1), ROUND(pm_matlab * m_cnt, 1), 0.0, ROUND(ytd_matlab * (12.0 / GREATEST(1, m_cnt)), 1), 0.0, 0.0, 0, 1 FROM agg
UNION ALL
SELECT 8, '치료계획 상담 동의율 (%)', ROUND(cur_consent, 1), ROUND(pm_consent, 1), ROUND(cur_consent - pm_consent, 1), ROUND(cur_consent, 1), ROUND(pm_consent, 1), 0.0, ROUND(cur_consent, 1), 72.0, ROUND(SAFE_DIVIDE(cur_consent, 72.0) * 100, 1), 0, 1 FROM agg
ORDER BY ord`,
            dq: { not_empty: true },
          },
          {
            id: 'rep_dental_category_trend',
            label: 'L3. 진료항목·급여별 6개월 추이(rep_dental_category_trend)',
            layer: 'report',
            tableName: 'rep_dental_category_trend',
            sql: `SELECT
  report_month AS period,
  treatment_category AS brand,
  CASE WHEN payer_type = '비급여' THEN '서울' ELSE '서울 외' END AS region,
  payer_type,
  ROUND(SUM(collected_m), 1) AS revenue
FROM stg_dental_monthly_kpi
WHERE report_month <= '{{report_month}}'
GROUP BY 1, 2, 3, 4
ORDER BY 1, 2`,
            dq: { not_empty: true },
          },
          {
            id: 'rep_dental_staff_pl',
            label: 'L3. 원장·상담실장별 성과 대사(rep_dental_staff_pl)',
            layer: 'report',
            tableName: 'rep_dental_staff_pl',
            sql: `WITH doc_rev AS (
  SELECT
    doctor_name,
    SUM(collected_m) AS doc_rev_m,
    SUM(refund_m) AS doc_refund_m
  FROM stg_dental_monthly_kpi
  WHERE report_month = '{{report_month}}'
  GROUP BY 1
),
staff_con AS (
  SELECT
    doctor_name,
    counselor_name,
    ROUND(SUM(consult_count), 0) AS consults,
    ROUND(SUM(agreed_count), 0) AS agreed,
    ROUND(SUM(agreed_amt_krw) / 1000000.0, 1) AS agreed_m
  FROM raw_dental_consult
  WHERE report_month = '{{report_month}}'
  GROUP BY 1, 2
)
SELECT
  s.counselor_name AS entity_scope,
  s.doctor_name AS brand,
  ROUND(d.doc_rev_m, 1) AS hospital_revenue,
  ROUND(s.agreed_m, 1) AS mso_revenue,
  ROUND(d.doc_refund_m, 1) AS mso_cost,
  ROUND(s.agreed_m - d.doc_refund_m, 1) AS mso_op,
  ROUND(SAFE_DIVIDE(s.agreed, s.consults) * 100, 1) AS mso_op_margin_pct,
  ROUND(SAFE_DIVIDE(d.doc_refund_m, d.doc_rev_m) * 100, 1) AS fee_rate_pct,
  0 AS highlight
FROM staff_con s
LEFT JOIN doc_rev d ON d.doctor_name = s.doctor_name
ORDER BY s.agreed_m DESC`,
            dq: { not_empty: true },
          },
          {
            id: 'rep_dental_funnel_bridge',
            label: 'L3. 진료항목별 성장 Bridge · 동의 퍼널(rep_dental_funnel_bridge)',
            layer: 'report',
            tableName: 'rep_dental_funnel_bridge',
            sql: `WITH params AS (
  SELECT
    '{{report_month}}' AS cur_ym,
    (CAST(SUBSTR('{{report_month}}', 1, 4) AS INTEGER) * 12 + CAST(SUBSTR('{{report_month}}', 6, 2) AS INTEGER) - 2) AS pm_idx
),
ym_calc AS (
  SELECT
    cur_ym,
    CAST(CAST((pm_idx - (pm_idx % 12)) / 12 AS INTEGER) AS VARCHAR) || '-' ||
      CASE WHEN (pm_idx % 12) + 1 < 10 THEN '0' || CAST((pm_idx % 12) + 1 AS VARCHAR) ELSE CAST((pm_idx % 12) + 1 AS VARCHAR) END AS prev_m_ym
  FROM params
),
b_pair AS (
  SELECT
    k.treatment_category AS cat,
    SUM(CASE WHEN k.report_month = y.cur_ym THEN k.collected_m ELSE 0 END) AS cur_m,
    SUM(CASE WHEN k.report_month = y.prev_m_ym THEN k.collected_m ELSE 0 END) AS prev_m
  FROM stg_dental_monthly_kpi k
  CROSS JOIN ym_calc y
  WHERE k.report_month IN (y.cur_ym, y.prev_m_ym)
  GROUP BY 1
),
c_cur AS (
  SELECT
    treatment_category AS cat,
    ROUND(SUM(consult_count), 0) AS consults,
    ROUND(SUM(agreed_count), 0) AS agreed,
    ROUND(SUM(agreed_amt_krw) / 10000.0, 1) AS agreed_manwon
  FROM raw_dental_consult
  WHERE report_month = '{{report_month}}'
  GROUP BY 1
)
SELECT
  1 AS ord,
  b.cat AS brand,
  ROUND(b.prev_m, 1) AS prev_rev_eok,
  ROUND(b.cur_m - b.prev_m, 1) AS same_store_delta_eok,
  0.0 AS new_store_rev_eok,
  0.0 AS closed_store_delta_eok,
  ROUND(b.cur_m, 1) AS cur_rev_eok,
  ROUND(SAFE_DIVIDE(b.cur_m - b.prev_m, b.prev_m) * 100, 1) AS yoy_pct,
  ROUND(c.consults, 0) AS db_count,
  ROUND(SAFE_DIVIDE(c.agreed_manwon, c.agreed), 1) AS db_cpl_krw,
  ROUND(SAFE_DIVIDE(c.agreed, c.consults) * 100, 1) AS db_to_consult_pct,
  ROUND(SAFE_DIVIDE(b.cur_m * 100.0, c.agreed), 1) AS arpu_manwon,
  0.0 AS mkt_ratio_pct,
  0 AS highlight
FROM b_pair b
LEFT JOIN c_cur c ON c.cat = b.cat
UNION ALL
SELECT
  99,
  '전 진료항목 합계',
  ROUND(SUM(b.prev_m), 1),
  ROUND(SUM(b.cur_m - b.prev_m), 1),
  0.0,
  0.0,
  ROUND(SUM(b.cur_m), 1),
  ROUND(SAFE_DIVIDE(SUM(b.cur_m) - SUM(b.prev_m), SUM(b.prev_m)) * 100, 1),
  ROUND(SUM(c.consults), 0),
  ROUND(SAFE_DIVIDE(SUM(c.agreed_manwon), SUM(c.agreed)), 1),
  ROUND(SAFE_DIVIDE(SUM(c.agreed), SUM(c.consults)) * 100, 1),
  ROUND(SAFE_DIVIDE(SUM(b.cur_m) * 100.0, SUM(c.agreed)), 1),
  0.0,
  1
FROM b_pair b
LEFT JOIN c_cur c ON c.cat = b.cat
ORDER BY ord, cur_rev_eok DESC`,
            dq: { not_empty: true },
          },
          {
            id: 'rep_dental_alerts',
            label: 'L3. 원가·노쇼·리콜·동의율 이상 경보(rep_dental_alerts)',
            layer: 'report',
            tableName: 'rep_dental_alerts',
            sql: `WITH raw_alerts AS (
  SELECT
    '원가관리' AS brand,
    '기공료 비율' AS branch,
    '변동원가' AS store_type,
    ROUND(lab_fee_m, 1) AS cur_rev_eok,
    ROUND(SAFE_DIVIDE(lab_fee_m, total_rev_m) * 100, 1) AS yoy_pct,
    0.0 AS mom_pct,
    ROUND(SAFE_DIVIDE(lab_fee_m + material_m, total_rev_m) * 100, 1) AS mkt_ratio_pct,
    ROUND(SAFE_DIVIDE(total_rev_m, active_chairs), 1) AS arpu_manwon,
    CASE WHEN SAFE_DIVIDE(lab_fee_m, total_rev_m) * 100 >= 10.5 THEN 'CRITICAL' WHEN SAFE_DIVIDE(lab_fee_m, total_rev_m) * 100 >= 9.0 THEN 'WARN' ELSE 'OK' END AS alert_level,
    CASE WHEN SAFE_DIVIDE(lab_fee_m, total_rev_m) * 100 >= 10.5 THEN '기공료율 10.5%+ 급등 — 기공소 단가·재제작률 점검' ELSE '정상 범위' END AS alert_reason
  FROM mart_dental_monthly_totals WHERE report_month = '{{report_month}}'
  UNION ALL
  SELECT
    '예약운영',
    '신환/구환 노쇼율',
    '체어효율',
    ROUND(noshows, 0),
    ROUND(noshow_pct, 1),
    0.0,
    ROUND(recall_pct, 1),
    ROUND(consent_pct, 1),
    CASE WHEN noshow_pct >= 12.0 THEN 'CRITICAL' WHEN noshow_pct >= 8.0 THEN 'WARN' ELSE 'OK' END,
    CASE WHEN noshow_pct >= 8.0 THEN '월 목표 상한(8%) 초과 — 리마인드·해피콜 강화 필요' ELSE '정상 범위' END
  FROM mart_dental_monthly_totals WHERE report_month = '{{report_month}}'
  UNION ALL
  SELECT
    '구환리텐션',
    '6개월 정기 리콜률',
    '구환유지',
    ROUND(recall_visited, 0),
    ROUND(recall_pct, 1),
    0.0,
    ROUND(noshow_pct, 1),
    ROUND(consent_pct, 1),
    CASE WHEN recall_pct < 60.0 THEN 'CRITICAL' WHEN recall_pct < 72.0 THEN 'WARN' ELSE 'OK' END,
    CASE WHEN recall_pct < 72.0 THEN '정기 리콜 내원율 72% 미만 — 스케일링·임플란트 사후관리 SMS 필요' ELSE '양호' END
  FROM mart_dental_monthly_totals WHERE report_month = '{{report_month}}'
  UNION ALL
  SELECT
    '상담성과',
    counselor_name || ' 동의율',
    doctor_name,
    ROUND(SUM(agreed_amt_krw) / 1000000.0, 1),
    ROUND(SAFE_DIVIDE(SUM(agreed_count), SUM(consult_count)) * 100, 1),
    0.0,
    ROUND(SAFE_DIVIDE(SUM(agreed_count), SUM(consult_count)) * 100, 1),
    ROUND(SAFE_DIVIDE(SUM(agreed_amt_krw) / 10000.0, SUM(agreed_count)), 1),
    CASE WHEN SAFE_DIVIDE(SUM(agreed_count), SUM(consult_count)) * 100 < 60.0 THEN 'CRITICAL' WHEN SAFE_DIVIDE(SUM(agreed_count), SUM(consult_count)) * 100 < 72.0 THEN 'WARN' ELSE 'OK' END,
    CASE WHEN SAFE_DIVIDE(SUM(agreed_count), SUM(consult_count)) * 100 < 60.0 THEN '상담 동의율 60% 미만 — 상담 스크립트·분납 옵션 점검' WHEN SAFE_DIVIDE(SUM(agreed_count), SUM(consult_count)) * 100 < 72.0 THEN '목표 동의율(72%) 소폭 하회' ELSE '목표 달성' END
  FROM raw_dental_consult
  WHERE report_month = '{{report_month}}'
  GROUP BY doctor_name, counselor_name
)
SELECT *
FROM raw_alerts
ORDER BY CASE WHEN alert_level = 'CRITICAL' THEN 1 WHEN alert_level = 'WARN' THEN 2 ELSE 3 END`,
            dq: {
              not_empty: true,
              threshold_alert: {
                col: 'mkt_ratio_pct',
                max_val: 95,
                label: '기공료+재료비 비율 이상 점검',
                warn_only: true,
              },
            },
          },
          {
            id: 'rep_dental_pipeline_cash',
            label: 'L3. 현금·선수금·치료계획 파이프라인(rep_dental_pipeline_cash)',
            layer: 'report',
            tableName: 'rep_dental_pipeline_cash',
            sql: `WITH cur_cost AS (
  SELECT
    ROUND(cash_balance_krw / 1000000.0, 1) AS cash_m,
    ROUND(prepayment_liability_krw / 1000000.0, 1) AS prepay_m,
    ROUND(ar_balance_krw / 1000000.0, 1) AS ar_m,
    ROUND(ar_overdue_30d_krw / 1000000.0, 1) AS over30_m,
    ROUND((labor_cost_krw + other_opex_krw) / 1000000.0, 1) AS fixed_burn_m
  FROM raw_dental_costs
  WHERE report_month = '{{report_month}}'
),
cur_pipe AS (
  SELECT
    ROUND(SUM(remaining_pipeline_krw) / 1000000.0, 1) AS pipe_m
  FROM raw_dental_consult
  WHERE report_month = '{{report_month}}'
),
cur_book AS (
  SELECT
    ROUND(SUM(next_7d_booked_count) * 4.0, 0) AS est_next_month_bookings
  FROM raw_dental_appointments
  WHERE appt_date = (SELECT MAX(appt_date) FROM raw_dental_appointments WHERE report_month = '{{report_month}}')
)
SELECT
  1 AS ord,
  '단일 치과병원 합계' AS brand,
  c.cash_m AS hospital_cash_eok,
  c.prepay_m AS mso_cash_eok,
  c.cash_m AS total_cash_eok,
  c.ar_m AS mso_ar_eok,
  c.over30_m AS overdue_30d_eok,
  ROUND(SAFE_DIVIDE(c.over30_m, c.ar_m) * 100, 1) AS overdue_ratio_pct,
  ROUND(SAFE_DIVIDE(c.cash_m, c.fixed_burn_m), 1) AS runway_months,
  b.est_next_month_bookings AS next_month_bookings,
  p.pipe_m AS pipeline_m,
  0.0 AS booking_mom_pct,
  '치료계획 파이프라인 ' || CAST(p.pipe_m AS VARCHAR) || '백만원' AS data_status,
  1 AS highlight
FROM cur_cost c
CROSS JOIN cur_pipe p
CROSS JOIN cur_book b`,
            dq: { not_empty: true },
          },
          {
            id: 'rep_dental_rolling_forecast',
            label: 'L3. 3개월 Rolling 예측 vs BP(rep_dental_rolling_forecast)',
            layer: 'report',
            tableName: 'rep_dental_rolling_forecast',
            sql: `WITH base_idx AS (
  SELECT (CAST(SUBSTR('{{report_month}}', 1, 4) AS INTEGER) * 12 + CAST(SUBSTR('{{report_month}}', 6, 2) AS INTEGER) - 1) AS cur_idx
),
offsets AS (
  SELECT -2 AS off UNION ALL SELECT -1 UNION ALL SELECT 0 UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3
),
win AS (
  SELECT
    o.off,
    (b.cur_idx + o.off) AS idx,
    CAST(CAST(((b.cur_idx + o.off) - ((b.cur_idx + o.off) % 12)) / 12 AS INTEGER) AS VARCHAR) || '-' ||
      CASE WHEN ((b.cur_idx + o.off) % 12) + 1 < 10 THEN '0' || CAST(((b.cur_idx + o.off) % 12) + 1 AS VARCHAR) ELSE CAST(((b.cur_idx + o.off) % 12) + 1 AS VARCHAR) END AS period
  FROM offsets o CROSS JOIN base_idx b
),
act_m AS (
  SELECT report_month, total_rev_m AS act_rev, (total_rev_m - lab_fee_m - material_m - labor_m - marketing_m - other_opex_m) AS act_op FROM mart_dental_monthly_totals
),
recent3 AS (
  SELECT AVG(act_rev) AS avg_rev, AVG(act_op) AS avg_op FROM act_m WHERE report_month <= '{{report_month}}'
),
tgt AS (
  SELECT report_month, ROUND(target_revenue_krw / 1000000.0, 1) AS bp_rev FROM raw_dental_targets
)
SELECT
  w.period,
  CASE WHEN w.off <= 0 THEN 'Actual' ELSE 'Forecast' END AS row_type,
  ROUND(CASE WHEN w.off <= 0 THEN COALESCE(a.act_rev, 0) ELSE r.avg_rev * (1.0 + w.off * 0.025) END, 1) AS base_rev_eok,
  ROUND(CASE WHEN w.off <= 0 THEN COALESCE(a.act_rev, 0) ELSE r.avg_rev * (1.0 + w.off * 0.025) * 1.08 END, 1) AS bull_rev_eok,
  ROUND(CASE WHEN w.off <= 0 THEN COALESCE(a.act_rev, 0) ELSE r.avg_rev * (1.0 + w.off * 0.025) * 0.92 END, 1) AS bear_rev_eok,
  COALESCE(t.bp_rev, 0) AS bp_rev_eok,
  ROUND((CASE WHEN w.off <= 0 THEN COALESCE(a.act_rev, 0) ELSE r.avg_rev * (1.0 + w.off * 0.025) END) - COALESCE(t.bp_rev, 0), 1) AS var_vs_bp_eok,
  ROUND(CASE WHEN w.off <= 0 THEN COALESCE(a.act_op, 0) ELSE r.avg_op * (1.0 + w.off * 0.03) END, 1) AS mso_op_base_eok
FROM win w
LEFT JOIN act_m a ON a.report_month = w.period
LEFT JOIN tgt t ON t.report_month = w.period
CROSS JOIN recent3 r
ORDER BY w.period`,
            dq: { not_empty: true },
          },
        ],
        edges: [
          { from: 'src_dm_bill', to: 'stg_dental_monthly_kpi' },
          { from: 'stg_dental_monthly_kpi', to: 'mart_dental_monthly_totals' },
          { from: 'src_dm_con', to: 'mart_dental_monthly_totals' },
          { from: 'src_dm_app', to: 'mart_dental_monthly_totals' },
          { from: 'src_dm_cost', to: 'mart_dental_monthly_totals' },
          { from: 'src_dm_tgt', to: 'mart_dental_monthly_totals' },
          { from: 'mart_dental_monthly_totals', to: 'rep_dental_summary_table' },
          { from: 'stg_dental_monthly_kpi', to: 'rep_dental_category_trend' },
          { from: 'stg_dental_monthly_kpi', to: 'rep_dental_staff_pl' },
          { from: 'src_dm_con', to: 'rep_dental_staff_pl' },
          { from: 'stg_dental_monthly_kpi', to: 'rep_dental_funnel_bridge' },
          { from: 'src_dm_con', to: 'rep_dental_funnel_bridge' },
          { from: 'mart_dental_monthly_totals', to: 'rep_dental_alerts' },
          { from: 'src_dm_con', to: 'rep_dental_alerts' },
          { from: 'src_dm_cost', to: 'rep_dental_pipeline_cash' },
          { from: 'src_dm_con', to: 'rep_dental_pipeline_cash' },
          { from: 'src_dm_app', to: 'rep_dental_pipeline_cash' },
          { from: 'mart_dental_monthly_totals', to: 'rep_dental_rolling_forecast' },
          { from: 'src_dm_tgt', to: 'rep_dental_rolling_forecast' },
        ],
      },
    },
  ];

  const DENTAL_STARTER_GLOSSARY = [
    { term: '치료계획 상담 동의율 (Dental Consent Rate)', code: 'kpi_dental_consent_rate', domain: 'emr', definition: '제시된 치료계획(견적) 중 환자가 당월/당일 진행에 동의한 비율(%). 치과 매출의 핵심 선행 드라이버.', formula_sql: 'ROUND(SAFE_DIVIDE(SUM(agreed_count), SUM(consult_count)) * 100, 1)' },
    { term: '수납 기준 vs 발생 기준 매출 (Collected vs Recognized)', code: 'kpi_dental_collected_vs_recognized', domain: 'revenue', definition: '실제 현금 유입(실수납액 = 발생매출 + 선수금 순증감 - 환불 - 미수금). 치과 선수금 착시를 배제하는 재무 대사 지표.', formula_sql: 'SUM(collected_cash_krw)' },
    { term: '체어당 매출 · 체어 가동률 (Chair Productivity)', code: 'kpi_dental_chair_productivity', domain: 'hospital', definition: '가동 유니트 체어 1대당 월/일 수납매출 및 예약 가용 슬롯 대비 실제 사용 슬롯 비중(%).', formula_sql: 'ROUND(SAFE_DIVIDE(SUM(chair_slots_used), SUM(chair_slots_total)) * 100, 1)' },
    { term: '비급여 매출 비중 (Non-Insurance Mix %)', code: 'kpi_dental_nonpay_share', domain: 'revenue', definition: '전체 수납 매출 중 임플란트·보철·교정·심미 등 비급여 진료 매출이 차지하는 비중(%).', formula_sql: "ROUND(SAFE_DIVIDE(SUM(CASE WHEN payer_type='비급여' THEN collected_cash_krw ELSE 0 END), SUM(collected_cash_krw)) * 100, 1)" },
    { term: '기공료율 (Lab Fee % Revenue)', code: 'kpi_dental_lab_fee_pct', domain: 'hospital', definition: '수납매출 대비 기공료 지출 비율(%). 보철·임플란트 재제작 증가 시 10.5%를 초과하며 마진을 잠식한다.', formula_sql: 'ROUND(SAFE_DIVIDE(SUM(lab_fee_krw), SUM(collected_cash_krw)) * 100, 1)' },
    { term: '재료비율 (Material Cost % Revenue)', code: 'kpi_dental_material_pct', domain: 'hospital', definition: '수납매출 대비 치과 임플란트 픽스처·소모품 매입 비율(%).', formula_sql: 'ROUND(SAFE_DIVIDE(SUM(material_cost_krw), SUM(collected_cash_krw)) * 100, 1)' },
    { term: '구환 6개월 정기 리콜률 (6M Recall Rate)', code: 'kpi_dental_recall_rate', domain: 'cohort', definition: '정기 검진/스케일링 도래 환자 중 실제 예약 후 내원한 비율(%). 72% 미만 시 구환 이탈 신호.', formula_sql: 'ROUND(SAFE_DIVIDE(SUM(recall_visited_count), SUM(recall_due_count)) * 100, 1)' },
    { term: '치료계획 잔여 파이프라인 (Booked Backlog)', code: 'kpi_dental_remaining_pipeline', domain: 'revenue', definition: '상담 동의 완료 후 아직 시술·최종 수납이 완료되지 않은 향후 1~3개월 확정 매출 대기 잔액.', formula_sql: 'SUM(remaining_pipeline_krw)' },
    { term: '당일 MTD 목표 진척률 & 잔여 필요 일매출 (Daily Run-rate)', code: 'kpi_dental_daily_runrate', domain: 'looker', definition: '월 목표 대비 누적 수납 진척률(%)과 잔여 영업일 동안 매일 달성해야 할 필요 일매출.', formula_sql: 'SAFE_DIVIDE(month_target - mtd_revenue, remain_working_days)' },
    { term: '환불률 (Refund % Collected)', code: 'kpi_dental_refund_rate', domain: 'emr', definition: '총 수납 대비 환불·재시술 차감 비중(%). 원장·시술별 품질/클레임 조기 경보 지표.', formula_sql: 'ROUND(SAFE_DIVIDE(SUM(refund_krw), SUM(collected_cash_krw)) * 100, 1)' },
  ];

  const DENTAL_STARTER_SQL_TEMPLATES = [
    {
      key: 'tpl_dental_daily_close',
      title: '🦷 치과병원 일일 마감 수납 · 환불 · 비급여 대사 (BigQuery)',
      dialect: 'bigquery',
      category: 'revenue',
      description: '일일 진료 마감 시 진료항목·결제유형별 실수납, 선수금 순증감, 환불액을 집계합니다.',
      body: `SELECT
  tx_date,
  treatment_category,
  payer_type,
  ROUND(SUM(recognized_rev_krw) / 10000.0, 1) AS recognized_manwon,
  ROUND(SUM(prepayment_delta_krw) / 10000.0, 1) AS prepay_delta_manwon,
  ROUND(SUM(refund_krw) / 10000.0, 1) AS refund_manwon,
  ROUND(SUM(collected_cash_krw) / 10000.0, 1) AS collected_manwon
FROM raw_dental_billing
WHERE tx_date = '{{report_date}}'
GROUP BY 1, 2, 3
ORDER BY collected_manwon DESC;`,
    },
    {
      key: 'tpl_dental_consent_staff',
      title: '🦷 원장·상담실장별 치료계획 동의율 & 미동의 잔액 (BigQuery)',
      dialect: 'bigquery',
      category: 'emr',
      description: '상담 제시액 대비 동의액과 동의율, 향후 시술 대기 파이프라인 잔액을 원장·상담실장별로 점검합니다.',
      body: `SELECT
  doctor_name,
  counselor_name,
  SUM(consult_count) AS consults,
  SUM(agreed_count) AS agreed,
  ROUND(SAFE_DIVIDE(SUM(agreed_count), SUM(consult_count)) * 100, 1) AS consent_pct,
  ROUND(SUM(proposed_amt_krw) / 1000000.0, 1) AS proposed_m,
  ROUND(SUM(agreed_amt_krw) / 1000000.0, 1) AS agreed_m,
  ROUND(SUM(remaining_pipeline_krw) / 1000000.0, 1) AS backlog_m
FROM raw_dental_consult
WHERE report_month = '{{report_month}}'
GROUP BY 1, 2
ORDER BY agreed_m DESC;`,
    },
    {
      key: 'tpl_dental_prepayment_reconcile',
      title: '🦷 치과 선수금 변동 vs 발생매출 재무 대사 (BigQuery)',
      dialect: 'bigquery',
      category: 'dq',
      description: '매월 치과병원 수납액, 선수금 증감, 환불, 미수금 차이를 검증하는 재무 대사 쿼리입니다.',
      body: `SELECT
  report_month,
  ROUND(SUM(recognized_rev_krw) / 1000000.0, 2) AS recognized_m,
  ROUND(SUM(prepayment_delta_krw) / 1000000.0, 2) AS prepay_delta_m,
  ROUND(SUM(refund_krw) / 1000000.0, 2) AS refund_m,
  ROUND(SUM(unpaid_ar_krw) / 1000000.0, 2) AS unpaid_m,
  ROUND(SUM(collected_cash_krw) / 1000000.0, 2) AS collected_m
FROM raw_dental_billing
GROUP BY 1
ORDER BY 1 DESC;`,
    },
  ];

  const exported = {
    buildSyntheticDentalClinicDatasets,
    DENTAL_STARTER_PIPELINES,
    DENTAL_STARTER_GLOSSARY,
    DENTAL_STARTER_SQL_TEMPLATES,
  };

  if (typeof module !== 'undefined' && module.exports) {
    module.exports = exported;
  } else {
    root.MoaSqlDentalPack = exported;
  }
})(typeof window !== 'undefined' ? window : globalThis);

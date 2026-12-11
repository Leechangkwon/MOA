(function (root) {
  'use strict';

  // 100% 합성(가상) 병원 데이터셋 생성기 — 실제 환자 정보 0건.
  // 의도적으로 가짜 주민번호·연락처 패턴, Google Sheets 스타일 한글/지저분한 날짜, 부분 환불·노쇼를 포함해
  // PHI 마스킹 게이트 · BigQuery 방언 변환 · 4계층 DAG 합계 대사(DQ)를 즉시 체험할 수 있게 구성한다.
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

  function buildSyntheticHospitalDatasets() {
    const rnd = mulberry32(20261212);
    const pick = (arr) => arr[Math.floor(rnd() * arr.length)];
    const branches = ['강남본점', '서초점', '분당점'];
    const depts = ['피부과', '성형외과', '치과', '검진센터'];
    const doctors = {
      피부과: ['김서연 원장', '박민준 원장'],
      성형외과: ['이도현 원장', '최유진 원장'],
      치과: ['정하늘 원장'],
      검진센터: ['한지우 원장'],
    };
    const channels = ['네이버검색', '메타광고', '구글검색', '지인소개'];
    const lastNames = ['김', '이', '박', '최', '정', '강', '조', '윤', '장', '임'];
    const firstNames = ['민서', '서준', '지우', '하준', '서연', '도윤', '하은', '예준', '수아', '시우'];

    // 1) raw_patients (120 synthetic patients with fake PHI patterns for testing PHI gate)
    const patients = [];
    for (let i = 1; i <= 120; i += 1) {
      const yy = String(65 + Math.floor(rnd() * 36)).slice(-2);
      const mm = String(1 + Math.floor(rnd() * 12)).padStart(2, '0');
      const dd = String(1 + Math.floor(rnd() * 28)).padStart(2, '0');
      const genderCode = rnd() > 0.45 ? '2' : '1';
      const tail = String(100000 + Math.floor(rnd() * 899999));
      const midPhone = String(1000 + Math.floor(rnd() * 8999));
      const endPhone = String(1000 + Math.floor(rnd() * 8999));
      const regMonth = String(1 + Math.floor(rnd() * 3)).padStart(2, '0');
      const regDay = String(1 + Math.floor(rnd() * 28)).padStart(2, '0');
      patients.push({
        patient_id: `PT-${String(10000 + i)}`,
        환자명: `${pick(lastNames)}${pick(firstNames)}`,
        주민번호: `${yy}${mm}${dd}-${genderCode}${tail}`,
        연락처: `010-${midPhone}-${endPhone}`,
        branch: pick(branches),
        acq_channel: pick(channels),
        registered_date: `2026-${regMonth}-${regDay}`,
      });
    }

    // 2) raw_appointments (300 appointments — Sheets export style)
    const appointments = [];
    const visits = [];
    const billing = [];
    let visitSeq = 1;
    let billSeq = 1;

    for (let i = 1; i <= 300; i += 1) {
      const p = pick(patients);
      const dept = pick(depts);
      const doc = pick(doctors[dept]);
      const month = 1 + Math.floor(rnd() * 3); // 2026-01 ~ 2026-03
      const day = 1 + Math.floor(rnd() * 28);
      const isoDate = `2026-${String(month).padStart(2, '0')}-${String(day).padStart(2, '0')}`;
      const r = rnd();
      const status = r < 0.74 ? 'visited' : r < 0.88 ? 'no_show' : 'canceled';
      const apptId = `AP-${String(20000 + i)}`;
      appointments.push({
        appointment_id: apptId,
        patient_id: p.patient_id,
        branch: p.branch,
        dept,
        doctor_name: doc,
        acq_channel: p.acq_channel,
        appointment_date: isoDate,
        status,
        consult_agreed: status === 'visited' && rnd() < 0.72 ? 'Y' : 'N',
      });

      if (status === 'visited') {
        const visitId = `VS-${String(30000 + visitSeq++)}`;
        const isFirst = rnd() < 0.42 ? '초진' : '재진';
        const procMap = {
          피부과: ['레이저토닝', '스킨보톡스', '울쎄라'],
          성형외과: ['눈매교정', '코성형상담', '리프팅'],
          치과: ['임플란트', '인비절라인', '스케일링'],
          검진센터: ['종합검진', 'MRI정밀', '내시경'],
        };
        visits.push({
          visit_id: visitId,
          appointment_id: apptId,
          patient_id: p.patient_id,
          branch: p.branch,
          dept,
          doctor_name: doc,
          visit_date: isoDate,
          visit_type: isFirst,
          procedure_name: pick(procMap[dept]),
        });

        const baseGross =
          dept === '성형외과'
            ? 1200000 + Math.floor(rnd() * 24) * 100000
            : dept === '치과'
              ? 450000 + Math.floor(rnd() * 18) * 100000
              : dept === '검진센터'
                ? 350000 + Math.floor(rnd() * 10) * 50000
                : 180000 + Math.floor(rnd() * 14) * 50000;
        const discount = rnd() < 0.35 ? Math.round(baseGross * 0.1) : 0;
        const refund = rnd() < 0.08 ? Math.round((baseGross - discount) * 0.5) : 0;
        const unpaid = rnd() < 0.06 ? Math.round((baseGross - discount - refund) * 0.3) : 0;
        const netPaid = baseGross - discount - refund - unpaid;
        billing.push({
          bill_id: `BL-${String(40000 + billSeq++)}`,
          visit_id: visitId,
          patient_id: p.patient_id,
          branch: p.branch,
          dept,
          bill_date: isoDate,
          insurance_type: dept === '검진센터' || dept === '치과' ? (rnd() < 0.4 ? '급여' : '비급여') : '비급여',
          gross_amount: baseGross,
          discount_amount: discount,
          refund_amount: refund,
          unpaid_amount: unpaid,
          net_paid_amount: netPaid,
          pay_method: pick(['카드', '현금', '계좌이체']),
        });
      }
    }

    // 3) raw_marketing_spend (90 daily rows across channels — Google Sheets style)
    const marketing = [];
    for (let m = 1; m <= 3; m += 1) {
      for (let d = 1; d <= 28; d += 1) {
        const dt = `2026-${String(m).padStart(2, '0')}-${String(d).padStart(2, '0')}`;
        for (const ch of ['네이버검색', '메타광고', '구글검색']) {
          const spend =
            ch === '네이버검색'
              ? 420000 + Math.floor(rnd() * 18) * 20000
              : ch === '메타광고'
                ? 310000 + Math.floor(rnd() * 15) * 20000
                : 220000 + Math.floor(rnd() * 10) * 15000;
          const clicks = Math.round(spend / (900 + Math.floor(rnd() * 400)));
          const leads = Math.max(1, Math.round(clicks * (0.04 + rnd() * 0.04)));
          marketing.push({
            spend_date: dt,
            acq_channel: ch,
            ad_spend_krw: spend,
            clicks,
            inquiries: leads,
          });
        }
      }
    }

    return [
      {
        tableName: 'raw_patients',
        sourceName: '가상EMR_환자마스터.csv',
        headers: Object.keys(patients[0]),
        rows: patients,
      },
      {
        tableName: 'raw_appointments',
        sourceName: '가상CRM_예약현황_Sheets.tsv',
        headers: Object.keys(appointments[0]),
        rows: appointments,
      },
      {
        tableName: 'raw_visits_emr',
        sourceName: '가상EMR_외래진료기록.csv',
        headers: Object.keys(visits[0]),
        rows: visits,
      },
      {
        tableName: 'raw_billing',
        sourceName: '가상EMR_수납정산내역.csv',
        headers: Object.keys(billing[0]),
        rows: billing,
      },
      {
        tableName: 'raw_marketing_spend',
        sourceName: '가상마케팅_매체별광고비_Sheets.tsv',
        headers: Object.keys(marketing[0]),
        rows: marketing,
      },
    ];
  }

  const STARTER_SQL_TEMPLATES = [
    {
      key: 'tpl_monthly_rev',
      title: '월별 · 지점별 병원 매출 · 환불 · 순수납 정산 (BigQuery)',
      dialect: 'bigquery',
      category: 'revenue',
      description: 'BigQuery Standard SQL 문법(SAFE_DIVIDE · FORMAT_DATE · 백틱 테이블)으로 작성되어 로컬 DuckDB에서 자동 변환 실행됩니다.',
      tags: ['병원매출', 'BigQuery', '수납대사'],
      params: [
        { name: 'start_date', label: '시작일', default: '2026-01-01' },
        { name: 'end_date', label: '종료일', default: '2026-03-31' },
      ],
      body: `SELECT
  FORMAT_DATE('%Y-%m', bill_date) AS bill_month,
  branch,
  COUNT(DISTINCT bill_id) AS bill_cnt,
  COUNT(DISTINCT patient_id) AS unique_patients,
  SUM(gross_amount) AS gross_revenue,
  SUM(discount_amount) AS discount_total,
  SUM(refund_amount) AS refund_total,
  SUM(unpaid_amount) AS unpaid_total,
  SUM(net_paid_amount) AS net_revenue,
  ROUND(SAFE_DIVIDE(SUM(net_paid_amount), COUNT(DISTINCT patient_id)), 0) AS arpu_krw,
  ROUND(SAFE_DIVIDE(SUM(refund_amount), SUM(gross_amount)) * 100, 2) AS refund_rate_pct
FROM \`hospital-prod.emr_raw.raw_billing\`
WHERE CAST(bill_date AS DATE) BETWEEN DATE '{{start_date}}' AND DATE '{{end_date}}'
GROUP BY 1, 2
ORDER BY 1, 9 DESC;`,
    },
    {
      key: 'tpl_funnel_roas',
      title: '마케팅 유입 → 예약 → 내원 → 결제 퍼널 & ROAS 분석',
      dialect: 'bigquery',
      category: 'marketing',
      description: 'Google Sheets 광고비와 CRM 예약·EMR 수납 데이터를 채널 단위로 통합 조인해 ROAS와 내원 전환율을 계산합니다.',
      tags: ['퍼널', 'ROAS', 'Sheets조인'],
      params: [
        { name: 'start_date', label: '시작일', default: '2026-01-01' },
        { name: 'end_date', label: '종료일', default: '2026-03-31' },
      ],
      body: `WITH spend AS (
  SELECT
    acq_channel,
    SUM(ad_spend_krw) AS ad_spend,
    SUM(inquiries) AS inquiries
  FROM \`hospital-prod.sheets_raw.raw_marketing_spend\`
  WHERE CAST(spend_date AS DATE) BETWEEN DATE '{{start_date}}' AND DATE '{{end_date}}'
  GROUP BY 1
),
funnel AS (
  SELECT
    a.acq_channel,
    COUNT(DISTINCT a.appointment_id) AS booked_cnt,
    COUNT(DISTINCT CASE WHEN a.status = 'visited' THEN a.appointment_id END) AS visited_cnt,
    COUNT(DISTINCT CASE WHEN a.consult_agreed = 'Y' THEN a.appointment_id END) AS agreed_cnt,
    COALESCE(SUM(b.net_paid_amount), 0) AS net_revenue
  FROM \`hospital-prod.crm_raw.raw_appointments\` a
  LEFT JOIN \`hospital-prod.emr_raw.raw_visits_emr\` v ON v.appointment_id = a.appointment_id
  LEFT JOIN \`hospital-prod.emr_raw.raw_billing\` b ON b.visit_id = v.visit_id
  WHERE CAST(a.appointment_date AS DATE) BETWEEN DATE '{{start_date}}' AND DATE '{{end_date}}'
  GROUP BY 1
)
SELECT
  f.acq_channel,
  COALESCE(s.ad_spend, 0) AS ad_spend_krw,
  COALESCE(s.inquiries, 0) AS inquiries,
  f.booked_cnt,
  f.visited_cnt,
  f.agreed_cnt,
  ROUND(SAFE_DIVIDE(f.visited_cnt, f.booked_cnt) * 100, 1) AS visit_rate_pct,
  ROUND(SAFE_DIVIDE(f.agreed_cnt, f.visited_cnt) * 100, 1) AS consult_agree_pct,
  f.net_revenue,
  ROUND(SAFE_DIVIDE(f.net_revenue, s.ad_spend) * 100, 1) AS roas_pct
FROM funnel f
LEFT JOIN spend s ON s.acq_channel = f.acq_channel
ORDER BY f.net_revenue DESC;`,
    },
    {
      key: 'tpl_doctor_noshow',
      title: '진료과 · 담당 원장별 내원 · 노쇼(No-Show)율 및 객단가',
      dialect: 'bigquery',
      category: 'appointment',
      description: '예약 부도율(No-Show)과 진료과·원장별 순매출 기여도를 산출합니다.',
      tags: ['노쇼', '의료진성과', '예약관리'],
      params: [
        { name: 'branch', label: '지점 (전체=ALL)', default: 'ALL' },
      ],
      body: `SELECT
  a.dept,
  a.doctor_name,
  COUNT(*) AS total_appts,
  SUM(CASE WHEN a.status = 'visited' THEN 1 ELSE 0 END) AS visited_cnt,
  SUM(CASE WHEN a.status = 'no_show' THEN 1 ELSE 0 END) AS noshow_cnt,
  ROUND(SAFE_DIVIDE(SUM(CASE WHEN a.status = 'no_show' THEN 1 ELSE 0 END), COUNT(*)) * 100, 1) AS noshow_rate_pct,
  COALESCE(SUM(b.net_paid_amount), 0) AS net_revenue,
  ROUND(SAFE_DIVIDE(COALESCE(SUM(b.net_paid_amount), 0), NULLIF(SUM(CASE WHEN a.status = 'visited' THEN 1 ELSE 0 END), 0)), 0) AS avg_visit_rev
FROM raw_appointments a
LEFT JOIN raw_visits_emr v ON v.appointment_id = a.appointment_id
LEFT JOIN raw_billing b ON b.visit_id = v.visit_id
WHERE ('{{branch}}' = 'ALL' OR a.branch = '{{branch}}')
GROUP BY 1, 2
ORDER BY net_revenue DESC;`,
    },
    {
      key: 'tpl_cohort_retention',
      title: '초진 환자 월별 재방문 코호트(Retention) & 누적 LTV',
      dialect: 'bigquery',
      category: 'cohort',
      description: '환자별 최초 내원월 기준으로 M+0, M+1, M+2 재방문 환자 수와 누적 결제액을 집계합니다.',
      tags: ['코호트', '재방문율', 'LTV'],
      params: [],
      body: `WITH first_visit AS (
  SELECT
    patient_id,
    MIN(DATE_TRUNC(visit_date, MONTH)) AS cohort_month
  FROM raw_visits_emr
  GROUP BY 1
),
activity AS (
  SELECT
    f.cohort_month,
    DATE_DIFF(DATE_TRUNC(v.visit_date, MONTH), f.cohort_month, MONTH) AS month_offset,
    v.patient_id,
    COALESCE(b.net_paid_amount, 0) AS net_paid
  FROM first_visit f
  JOIN raw_visits_emr v ON v.patient_id = f.patient_id
  LEFT JOIN raw_billing b ON b.visit_id = v.visit_id
)
SELECT
  FORMAT_DATE('%Y-%m', cohort_month) AS cohort_ym,
  month_offset,
  COUNT(DISTINCT patient_id) AS active_patients,
  SUM(net_paid) AS cohort_revenue_krw
FROM activity
GROUP BY 1, 2
ORDER BY 1, 2;`,
    },
    {
      key: 'tpl_lookml_mart',
      title: 'Looker용 병원 통합 실적 마트 View 정의 (LookML)',
      dialect: 'lookml',
      category: 'looker',
      description: 'BigQuery 마트 테이블을 Looker Explore에 연결하기 위한 표준 LookML 템플릿입니다.',
      tags: ['Looker', 'LookML', 'BI'],
      params: [],
      body: `view: mart_hospital_daily_kpi {
  sql_table_name: \`hospital-prod.hospital_mart.mart_hospital_daily_kpi\` ;;

  dimension: pk_key {
    primary_key: yes
    hidden: yes
    sql: CONCAT(CAST(\${TABLE}.bill_date AS STRING), '|', \${TABLE}.branch, '|', \${TABLE}.dept) ;;
  }

  dimension_group: bill {
    type: time
    timeframes: [raw, date, week, month, quarter, year]
    convert_tz: no
    datatype: date
    sql: \${TABLE}.bill_date ;;
  }

  dimension: branch { type: string; sql: \${TABLE}.branch ;; }
  dimension: dept { type: string; sql: \${TABLE}.dept ;; }

  measure: net_revenue {
    type: sum
    label: "순수납 매출(원)"
    sql: \${TABLE}.net_revenue ;;
    value_format_name: decimal_0
  }

  measure: refund_rate {
    type: number
    label: "환불률"
    sql: SAFE_DIVIDE(SUM(\${TABLE}.refund_total), SUM(\${TABLE}.gross_revenue)) ;;
    value_format_name: percent_2
  }
}`,
    },
  ];

  const STARTER_PIPELINES = [
    {
      key: 'pipe_hospital_rev_orchestration',
      title: '병원 일/월간 매출 · 수납 대사 4계층 오케스트레이션',
      description: 'EMR 수납·진료 원천 → Staging 정제 → 일별 지점·진료과 마트 → 경영 보고서까지 순차 실행하며 원천 vs 마트 총매출 합계 대사(DQ 오차 0원)를 검증합니다.',
      dag: {
        params: [
          { name: 'start_date', label: '시작일', default: '2026-01-01' },
          { name: 'end_date', label: '종료일', default: '2026-03-31' },
        ],
        nodes: [
          {
            id: 'src_billing',
            label: 'L0. 원천 수납(raw_billing)',
            layer: 'source',
            tableName: 'raw_billing',
            sql: '',
            dq: { not_empty: true },
          },
          {
            id: 'src_visits',
            label: 'L0. 원천 진료(raw_visits_emr)',
            layer: 'source',
            tableName: 'raw_visits_emr',
            sql: '',
            dq: { not_empty: true },
          },
          {
            id: 'stg_billing_clean',
            label: 'L1. 수납 정제(stg_billing_clean)',
            layer: 'staging',
            tableName: 'stg_billing_clean',
            sql: `SELECT
  bill_id,
  visit_id,
  patient_id,
  TRIM(branch) AS branch,
  TRIM(dept) AS dept,
  CAST(bill_date AS DATE) AS bill_date,
  insurance_type,
  CAST(gross_amount AS BIGINT) AS gross_amount,
  CAST(discount_amount AS BIGINT) AS discount_amount,
  CAST(refund_amount AS BIGINT) AS refund_amount,
  CAST(unpaid_amount AS BIGINT) AS unpaid_amount,
  CAST(net_paid_amount AS BIGINT) AS net_paid_amount
FROM raw_billing
WHERE CAST(bill_date AS DATE) BETWEEN DATE '{{start_date}}' AND DATE '{{end_date}}'`,
            dq: {
              not_empty: true,
              unique_key: 'bill_id',
              reconcile_source: 'raw_billing',
              reconcile_source_col: 'net_paid_amount',
              reconcile_target_col: 'net_paid_amount',
            },
          },
          {
            id: 'mart_hospital_daily_kpi',
            label: 'L2. 일별 병원 매출 마트(mart_hospital_daily_kpi)',
            layer: 'mart',
            tableName: 'mart_hospital_daily_kpi',
            sql: `SELECT
  b.bill_date,
  b.branch,
  b.dept,
  COUNT(DISTINCT b.bill_id) AS bill_cnt,
  COUNT(DISTINCT b.patient_id) AS unique_patients,
  SUM(CASE WHEN v.visit_type = '초진' THEN 1 ELSE 0 END) AS first_visit_cnt,
  SUM(b.gross_amount) AS gross_revenue,
  SUM(b.refund_amount) AS refund_total,
  SUM(b.unpaid_amount) AS unpaid_total,
  SUM(b.net_paid_amount) AS net_revenue
FROM stg_billing_clean b
LEFT JOIN raw_visits_emr v ON v.visit_id = b.visit_id
GROUP BY 1, 2, 3`,
            dq: {
              not_empty: true,
              reconcile_source: 'stg_billing_clean',
              reconcile_source_col: 'net_paid_amount',
              reconcile_target_col: 'net_revenue',
            },
          },
          {
            id: 'rep_executive_monthly',
            label: 'L3. 월간 경영 요약 보고서(rep_executive_monthly)',
            layer: 'report',
            tableName: 'rep_executive_monthly',
            sql: `SELECT
  FORMAT_DATE('%Y-%m', bill_date) AS report_month,
  branch,
  SUM(bill_cnt) AS total_bills,
  SUM(first_visit_cnt) AS first_visits,
  SUM(gross_revenue) AS gross_revenue,
  SUM(refund_total) AS refund_total,
  SUM(unpaid_total) AS unpaid_total,
  SUM(net_revenue) AS net_revenue,
  ROUND(SAFE_DIVIDE(SUM(refund_total), SUM(gross_revenue)) * 100, 2) AS refund_rate_pct
FROM mart_hospital_daily_kpi
GROUP BY 1, 2
ORDER BY 1, 8 DESC`,
            dq: {
              not_empty: true,
              reconcile_source: 'mart_hospital_daily_kpi',
              reconcile_source_col: 'net_revenue',
              reconcile_target_col: 'net_revenue',
            },
          },
        ],
        edges: [
          { from: 'src_billing', to: 'stg_billing_clean' },
          { from: 'stg_billing_clean', to: 'mart_hospital_daily_kpi' },
          { from: 'src_visits', to: 'mart_hospital_daily_kpi' },
          { from: 'mart_hospital_daily_kpi', to: 'rep_executive_monthly' },
        ],
      },
    },
    {
      key: 'pipe_hospital_funnel_roas',
      title: '마케팅 · CRM · EMR 퍼널 & ROAS 오케스트레이션',
      description: 'Sheets 매체 광고비 + CRM 예약 + EMR 수납을 결합해 채널별 ROAS 및 노쇼 리포트를 자동 생성합니다.',
      dag: {
        params: [
          { name: 'start_date', label: '시작일', default: '2026-01-01' },
          { name: 'end_date', label: '종료일', default: '2026-03-31' },
        ],
        nodes: [
          { id: 'src_mkt', label: 'L0. 광고비(raw_marketing_spend)', layer: 'source', tableName: 'raw_marketing_spend', sql: '', dq: { not_empty: true } },
          { id: 'src_appt', label: 'L0. 예약(raw_appointments)', layer: 'source', tableName: 'raw_appointments', sql: '', dq: { not_empty: true } },
          { id: 'src_bill2', label: 'L0. 수납(raw_billing)', layer: 'source', tableName: 'raw_billing', sql: '', dq: { not_empty: true } },
          {
            id: 'stg_channel_funnel',
            label: 'L1. 채널별 퍼널 정제(stg_channel_funnel)',
            layer: 'staging',
            tableName: 'stg_channel_funnel',
            sql: `SELECT
  a.acq_channel,
  COUNT(DISTINCT a.appointment_id) AS booked_cnt,
  COUNT(DISTINCT CASE WHEN a.status = 'visited' THEN a.appointment_id END) AS visited_cnt,
  COUNT(DISTINCT CASE WHEN a.status = 'no_show' THEN a.appointment_id END) AS noshow_cnt,
  COUNT(DISTINCT CASE WHEN a.consult_agreed = 'Y' THEN a.appointment_id END) AS agreed_cnt,
  COALESCE(SUM(b.net_paid_amount), 0) AS net_revenue
FROM raw_appointments a
LEFT JOIN raw_visits_emr v ON v.appointment_id = a.appointment_id
LEFT JOIN raw_billing b ON b.visit_id = v.visit_id
WHERE CAST(a.appointment_date AS DATE) BETWEEN DATE '{{start_date}}' AND DATE '{{end_date}}'
GROUP BY 1`,
            dq: { not_empty: true, unique_key: 'acq_channel' },
          },
          {
            id: 'rep_channel_roas',
            label: 'L3. 채널별 ROAS 보고서(rep_channel_roas)',
            layer: 'report',
            tableName: 'rep_channel_roas',
            sql: `SELECT
  f.acq_channel,
  COALESCE(s.ad_spend, 0) AS ad_spend_krw,
  f.booked_cnt,
  f.visited_cnt,
  f.noshow_cnt,
  ROUND(SAFE_DIVIDE(f.noshow_cnt, f.booked_cnt) * 100, 1) AS noshow_rate_pct,
  f.net_revenue,
  ROUND(SAFE_DIVIDE(f.net_revenue, s.ad_spend) * 100, 1) AS roas_pct
FROM stg_channel_funnel f
LEFT JOIN (
  SELECT acq_channel, SUM(ad_spend_krw) AS ad_spend
  FROM raw_marketing_spend
  WHERE CAST(spend_date AS DATE) BETWEEN DATE '{{start_date}}' AND DATE '{{end_date}}'
  GROUP BY 1
) s ON s.acq_channel = f.acq_channel
ORDER BY f.net_revenue DESC`,
            dq: { not_empty: true, unique_key: 'acq_channel' },
          },
        ],
        edges: [
          { from: 'src_appt', to: 'stg_channel_funnel' },
          { from: 'src_bill2', to: 'stg_channel_funnel' },
          { from: 'stg_channel_funnel', to: 'rep_channel_roas' },
          { from: 'src_mkt', to: 'rep_channel_roas' },
        ],
      },
    },
  ];

  const STARTER_GLOSSARY = [
    {
      term: '순수납 매출 (Net Revenue)',
      code: 'kpi_net_revenue',
      domain: 'revenue',
      definition: '총진료비(Gross)에서 할인·환불·미수금을 차감해 실제 수납 완료된 금액. 원천 수납 합계와 마트 합계가 0원 오차로 일치해야 함.',
      formula_sql: 'SUM(gross_amount - discount_amount - refund_amount - unpaid_amount)',
    },
    {
      term: '예약 부도율 (No-Show Rate)',
      code: 'kpi_noshow_rate',
      domain: 'hospital',
      definition: '전체 확정 예약 건수 대비 사전 취소 없이 미내원한(no_show) 비율.',
      formula_sql: "ROUND(SAFE_DIVIDE(SUM(CASE WHEN status = 'no_show' THEN 1 ELSE 0 END), COUNT(*)) * 100, 2)",
    },
    {
      term: '실환자 객단가 (ARPU)',
      code: 'kpi_arpu_krw',
      domain: 'revenue',
      definition: '기간 내 중복 제거된 실환자(Unique Patient) 1인당 평균 순수납 매출.',
      formula_sql: 'ROUND(SAFE_DIVIDE(SUM(net_paid_amount), COUNT(DISTINCT patient_id)), 0)',
    },
    {
      term: '상담 동의율 (Consult Conversion)',
      code: 'kpi_consult_agree_rate',
      domain: 'marketing',
      definition: '실제 내원 환자 중 시술/진료 상담에 동의(결제 진행)한 비율.',
      formula_sql: "ROUND(SAFE_DIVIDE(COUNT(DISTINCT CASE WHEN consult_agreed = 'Y' THEN appointment_id END), COUNT(DISTINCT CASE WHEN status = 'visited' THEN appointment_id END)) * 100, 1)",
    },
    {
      term: '매체별 ROAS',
      code: 'kpi_channel_roas',
      domain: 'marketing',
      definition: '광고 집행비 대비 해당 유입 채널에서 발생한 순수납 매출 비율(%).',
      formula_sql: 'ROUND(SAFE_DIVIDE(SUM(net_revenue), SUM(ad_spend_krw)) * 100, 1)',
    },
    {
      term: '초진 재방문 리텐션 (M+N Cohort)',
      code: 'kpi_cohort_retention',
      domain: 'cohort',
      definition: '최초 내원월(M+0) 환자군 중 N개월 뒤 재내원한 고유 환자 비율.',
      formula_sql: 'SAFE_DIVIDE(COUNT(DISTINCT active_patient_id), MAX(cohort_size))',
    },
  ];

  const exported = {
    buildSyntheticHospitalDatasets,
    STARTER_SQL_TEMPLATES,
    STARTER_PIPELINES,
    STARTER_GLOSSARY,
  };

  if (typeof module !== 'undefined' && module.exports) {
    module.exports = exported;
  } else {
    root.MoaSqlHospitalPack = exported;
  }
})(typeof window !== 'undefined' ? window : globalThis);

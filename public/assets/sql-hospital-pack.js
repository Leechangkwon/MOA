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

  // 100% 합성(가상) 병원·MSO Maestro 경영실적 데이터셋 생성기 — 실제 회사/환자 수치 0건.
  // 리팅&셀팅·플란·다이트·모모 4개 브랜드 × 서울/서울 외 16개 지점 × 28개월(2024-01~2026-04) + BP 목표 + MSO 손익/수수료.
  function buildSyntheticMaestroMsoDatasets() {
    const rnd = mulberry32(20261213);
    const entities = [
      { brand: '리팅&셀팅', branch: '강남본점', region: '서울', open_month: '2022-01', closed_month: '', baseRev: 1850 },
      { brand: '리팅&셀팅', branch: '청담점', region: '서울', open_month: '2024-06', closed_month: '', baseRev: 620 },
      { brand: '리팅&셀팅', branch: '부산점', region: '서울 외', open_month: '2023-03', closed_month: '', baseRev: 1180 },
      { brand: '리팅&셀팅', branch: '대구점', region: '서울 외', open_month: '2024-02', closed_month: '', baseRev: 940 },
      { brand: '리팅&셀팅', branch: '수원점', region: '서울 외', open_month: '2024-04', closed_month: '', baseRev: 780 },
      { brand: '플란', branch: '서울본점', region: '서울', open_month: '2022-01', closed_month: '', baseRev: 1420 },
      { brand: '플란', branch: '부평점', region: '서울 외', open_month: '2023-01', closed_month: '', baseRev: 1960 },
      { brand: '플란', branch: '수원점', region: '서울 외', open_month: '2023-09', closed_month: '', baseRev: 1310 },
      { brand: '플란', branch: '부산점', region: '서울 외', open_month: '2023-05', closed_month: '2026-03', baseRev: 980 },
      { brand: '다이트', branch: '서울강남', region: '서울', open_month: '2022-01', closed_month: '', baseRev: 1150 },
      { brand: '다이트', branch: '부산점', region: '서울 외', open_month: '2023-11', closed_month: '', baseRev: 860 },
      { brand: '다이트', branch: '창원점', region: '서울 외', open_month: '2025-01', closed_month: '', baseRev: 690 },
      { brand: '다이트', branch: '대전점', region: '서울 외', open_month: '2025-07', closed_month: '', baseRev: 540 },
      { brand: '모모', branch: '강남점', region: '서울', open_month: '2022-01', closed_month: '', baseRev: 1290 },
      { brand: '모모', branch: '부산점', region: '서울 외', open_month: '2023-04', closed_month: '', baseRev: 740 },
      { brand: '모모', branch: '대구점', region: '서울 외', open_month: '2024-08', closed_month: '', baseRev: 610 },
    ];

    const months = [];
    for (let y = 2024; y <= 2026; y += 1) {
      const maxM = y === 2026 ? 4 : 12;
      for (let m = 1; m <= maxM; m += 1) {
        months.push(`${y}-${String(m).padStart(2, '0')}`);
      }
    }

    const monthlyRows = [];
    const bpRows = [];
    const msoPlRows = [];
    const cashArRows = [];

    const futureMonths = ['2026-05', '2026-06', '2026-07'];
    let lastBrandAgg = {};

    for (let mi = 0; mi < months.length; mi += 1) {
      const ym = months[mi];
      const monthNum = Number(ym.slice(5, 7));
      const season = monthNum === 1 || monthNum === 12 ? 1.09 : monthNum === 4 || monthNum === 5 ? 1.06 : 0.98;
      const growthFactor = 1 + mi * 0.011;

      const brandAgg = {};
      for (const ent of entities) {
        if (ym < ent.open_month) continue;
        if (ent.closed_month && ym >= ent.closed_month) continue;

        let noise = 0.94 + rnd() * 0.12;
        let anomalyMktBump = 0;
        // Deterministic anomaly examples in 2026-04 for executive exception management
        if (ym === '2026-04' && ent.brand === '리팅&셀팅' && ent.branch === '강남본점') {
          noise = 0.72;
          anomalyMktBump = 0.11;
        } else if (ym === '2026-04' && ent.brand === '다이트' && ent.branch === '대전점') {
          noise = 1.25;
        }
        const totalRev = Math.round(ent.baseRev * growthFactor * season * noise); // 백만원
        const outRatio = ent.brand === '플란' ? 0.72 : ent.brand === '모모' ? 0.68 : 0.58;
        const othersRev = Math.round((rnd() - 0.5) * 18);
        const outRev = Math.round((totalRev - othersRev) * outRatio);
        const inRev = totalRev - outRev - othersRev;
        const prodRev = ent.brand === '다이트' ? Math.round(totalRev * 0.34) : Math.round(totalRev * 0.06);

        const arpu = ent.brand === '모모' ? 2.4 : ent.brand === '플란' ? 1.65 : 0.72; // 백만원
        const totalCust = Math.max(40, Math.round(totalRev / arpu));
        const outCust = Math.round(totalCust * outRatio);
        const inCust = totalCust - outCust;

        const mktRatio = (ent.brand === '플란' ? 0.31 : ent.brand === '다이트' ? 0.29 : 0.27) + (rnd() * 0.05) + anomalyMktBump;
        const mktTotal = Math.round(totalRev * mktRatio);
        const cpaCost = Math.round(mktTotal * 0.52);
        const cpcCost = Math.round(mktTotal * 0.16);
        const brandCost = Math.round(mktTotal * 0.18);
        const tmCost = mktTotal - cpaCost - cpcCost - brandCost;
        const dbCnt = Math.max(50, Math.round((cpaCost * 1000) / (38 + rnd() * 14)));
        const consultCnt = Math.round(dbCnt * (0.42 + rnd() * 0.12));

        monthlyRows.push({
          report_month: ym,
          brand: ent.brand,
          branch: ent.branch,
          region: ent.region,
          total_revenue: totalRev,
          inbound_revenue: inRev,
          outbound_revenue: outRev,
          others_revenue: othersRev,
          product_revenue: prodRev,
          total_customers: totalCust,
          inbound_customers: inCust,
          outbound_customers: outCust,
          marketing_total: mktTotal,
          cpa_cost: cpaCost,
          cpc_cost: cpcCost,
          brand_cost: brandCost,
          tm_cost: tmCost,
          db_count: dbCnt,
          consult_count: consultCnt,
        });

        if (!brandAgg[ent.brand]) {
          brandAgg[ent.brand] = { rev: 0, cust: 0, mkt: 0 };
        }
        brandAgg[ent.brand].rev += totalRev;
        brandAgg[ent.brand].cust += totalCust;
        brandAgg[ent.brand].mkt += mktTotal;
      }

      for (const [brand, agg] of Object.entries(brandAgg)) {
        const bpMul = 1.04 + (rnd() * 0.04);
        bpRows.push({
          report_month: ym,
          brand,
          bp_revenue: Math.round(agg.rev * bpMul),
          bp_customers: Math.round(agg.cust * bpMul),
          bp_marketing: Math.round(agg.mkt * 1.02),
        });

        const feeRate = brand === '리팅&셀팅' ? 0.145 : brand === '플란' ? 0.125 : brand === '다이트' ? 0.135 : 0.115;
        const netMsoFee = Math.round(agg.rev * feeRate);
        const metaPharmaRev = Math.round(agg.rev * (brand === '다이트' ? 0.14 : 0.08));
        const msoOperatingRev = netMsoFee + Math.round(agg.mkt * 0.92) + Math.round(metaPharmaRev * 0.25);
        const msoLabor = Math.round(msoOperatingRev * 0.22);
        const msoSga = Math.round(msoOperatingRev * 0.12);
        const msoOperatingCost = Math.round(agg.mkt * 0.92) + msoLabor + msoSga;
        const msoOp = msoOperatingRev - msoOperatingCost;

        msoPlRows.push({
          report_month: ym,
          brand,
          net_mso_fee: netMsoFee,
          meta_pharma_rev: metaPharmaRev,
          mso_operating_revenue: msoOperatingRev,
          mso_labor_cost: msoLabor,
          mso_sga_cost: msoSga,
          mso_operating_cost: msoOperatingCost,
          mso_operating_profit: msoOp,
        });

        const hospCash = Math.round(agg.rev * (0.42 + rnd() * 0.16));
        const msoCash = Math.round(msoOperatingRev * (0.55 + rnd() * 0.2));
        const msoAr = Math.round(msoOperatingRev * (0.34 + rnd() * 0.14));
        const overdue30 =
          ym === '2026-04' && (brand === '플란' || brand === '리팅&셀팅')
            ? Math.round(msoAr * (brand === '플란' ? 0.28 : 0.19))
            : Math.round(msoAr * (rnd() < 0.25 ? 0.08 : 0.0));
        const fixedBurn = Math.round(agg.rev * 0.28 + msoLabor + msoSga);
        const nextBookings = Math.round(agg.cust * (1.03 + (rnd() - 0.3) * 0.08));

        cashArRows.push({
          report_month: ym,
          brand,
          hospital_cash_balance: hospCash,
          mso_cash_balance: msoCash,
          mso_ar_balance: msoAr,
          mso_ar_overdue_30d: overdue30,
          monthly_fixed_burn: fixedBurn,
          next_month_bookings: nextBookings,
        });
      }
      lastBrandAgg = brandAgg;
    }

    // +3 future BP months (2026-05..2026-07) for Rolling 3M Forecast vs BP
    for (let fi = 0; fi < futureMonths.length; fi += 1) {
      const fym = futureMonths[fi];
      const fScale = 1.07 + fi * 0.025;
      for (const [brand, agg] of Object.entries(lastBrandAgg)) {
        bpRows.push({
          report_month: fym,
          brand,
          bp_revenue: Math.round(agg.rev * fScale),
          bp_customers: Math.round(agg.cust * fScale),
          bp_marketing: Math.round(agg.mkt * 1.03),
        });
      }
    }

    return [
      {
        tableName: 'raw_maestro_hospital_monthly',
        sourceName: '합성_전병원_관리지표_Maestro.xlsx',
        headers: Object.keys(monthlyRows[0]),
        rows: monthlyRows,
      },
      {
        tableName: 'raw_maestro_bp_targets',
        sourceName: '합성_Maestro_사업계획BP.xlsx',
        headers: Object.keys(bpRows[0]),
        rows: bpRows,
      },
      {
        tableName: 'raw_maestro_mso_pl',
        sourceName: '합성_MSO_정산및손익.xlsx',
        headers: Object.keys(msoPlRows[0]),
        rows: msoPlRows,
      },
      {
        tableName: 'raw_maestro_entity_map',
        sourceName: '합성_병원지점_IndexTable.csv',
        headers: Object.keys(entities[0]),
        rows: entities,
      },
      {
        tableName: 'raw_maestro_cash_ar',
        sourceName: '합성_현금흐름_미수정산.csv',
        headers: Object.keys(cashArRows[0]),
        rows: cashArRows,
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
    {
      key: 'tpl_maestro_exec_summary',
      title: '대표 보고용 병원 · MSO 월별 / YTD / BP 대비 실적 요약',
      dialect: 'duckdb',
      category: 'report',
      description: 'Maestro 표준 기준월({{report_month}}) 병원 매출, 고객수, 마케팅비, MSO 수수료를 전년동월(YoY)·YTD·연환산·BP와 한 번에 비교합니다.',
      tags: ['Maestro', '대표보고', 'YoY', 'BP달성률'],
      params: [
        { name: 'report_month', label: '보고 기준월 (YYYY-MM)', default: '2026-04' },
      ],
      body: `WITH cur AS (
  SELECT
    SUM(total_revenue) / 100.0 AS rev,
    SUM(inbound_customers) / 1000.0 AS ib_cust,
    SUM(outbound_customers) / 1000.0 AS ob_cust,
    SUM(marketing_total) / 100.0 AS mkt
  FROM raw_maestro_hospital_monthly
  WHERE report_month = '{{report_month}}'
),
prev_yr AS (
  SELECT SUM(total_revenue) / 100.0 AS rev
  FROM raw_maestro_hospital_monthly
  WHERE report_month = (CAST(CAST(SUBSTR('{{report_month}}', 1, 4) AS INTEGER) - 1 AS VARCHAR) || '-' || SUBSTR('{{report_month}}', 6, 2))
)
SELECT
  '{{report_month}}' AS report_month,
  ROUND(c.rev, 1) AS cur_hospital_rev_eok,
  ROUND(p.rev, 1) AS prev_yr_rev_eok,
  ROUND((c.rev - p.rev) * 100.0 / NULLIF(p.rev, 0), 1) AS yoy_pct,
  ROUND(c.ib_cust + c.ob_cust, 2) AS total_customers_k,
  ROUND(c.mkt, 1) AS marketing_eok,
  ROUND(c.mkt * 100.0 / NULLIF(c.rev, 0), 1) AS mkt_ratio_pct
FROM cur c, prev_yr p;`,
    },
    {
      key: 'tpl_maestro_mso_separation',
      title: '병원 별도 vs MSO 별도 손익 · 순수수료율 분리 집계',
      dialect: 'duckdb',
      category: 'revenue',
      description: '내부거래 중복 오해를 막기 위해 병원 매출과 MSO 영업매출/영업이익/수수료율을 브랜드별로 분리 집계합니다.',
      tags: ['MSO손익', '내부거래구분', '수수료율'],
      params: [
        { name: 'report_month', label: '보고 기준월 (YYYY-MM)', default: '2026-04' },
      ],
      body: `SELECT
  h.brand,
  ROUND(SUM(h.total_revenue) / 100.0, 2) AS hospital_rev_eok,
  ROUND(MAX(m.net_mso_fee) / 100.0, 2) AS net_mso_fee_eok,
  ROUND(MAX(m.mso_operating_revenue) / 100.0, 2) AS mso_op_rev_eok,
  ROUND(MAX(m.mso_operating_profit) / 100.0, 2) AS mso_op_eok,
  ROUND(MAX(m.mso_operating_profit) * 100.0 / NULLIF(MAX(m.mso_operating_revenue), 0), 1) AS mso_op_margin_pct,
  ROUND(MAX(m.net_mso_fee) * 100.0 / NULLIF(SUM(h.total_revenue), 0), 1) AS net_fee_rate_pct
FROM raw_maestro_hospital_monthly h
LEFT JOIN raw_maestro_mso_pl m ON m.report_month = h.report_month AND m.brand = h.brand
WHERE h.report_month = '{{report_month}}'
GROUP BY 1
ORDER BY 2 DESC;`,
    },
  ];

  const STARTER_PIPELINES = [
    {
      key: 'pipe_maestro_hospital_mso_exec',
      title: '병원 · MSO 월간 경영실적 대표 보고 오케스트레이션 (Maestro 4슬라이드 표준)',
      description: '현황 요약 · MSO 분리손익/DQ · 기존점/신규점 성장분해·퍼널·이상지점 경보 · 현금/미수·IBCS 3개월 예측·의사결정 안건 4슬라이드를 자동 생성합니다.',
      isMaestroExecutive: true,
      dag: {
        params: [
          { name: 'report_month', label: '보고 기준월 (YYYY-MM)', default: '2026-04' },
        ],
        nodes: [
          { id: 'src_maestro_hosp', label: 'L0. 전병원 월간 KPI(raw_maestro_hospital_monthly)', layer: 'source', tableName: 'raw_maestro_hospital_monthly', sql: '', dq: { not_empty: true } },
          { id: 'src_maestro_bp', label: 'L0. 사업계획 BP(raw_maestro_bp_targets)', layer: 'source', tableName: 'raw_maestro_bp_targets', sql: '', dq: { not_empty: true } },
          { id: 'src_maestro_mso', label: 'L0. MSO 손익·수수료(raw_maestro_mso_pl)', layer: 'source', tableName: 'raw_maestro_mso_pl', sql: '', dq: { not_empty: true } },
          { id: 'src_maestro_map', label: 'L0. 지점 마스터(raw_maestro_entity_map)', layer: 'source', tableName: 'raw_maestro_entity_map', sql: '', dq: { not_empty: true } },
          { id: 'src_maestro_cash', label: 'L0. 현금·미수·예약 선행지표(raw_maestro_cash_ar)', layer: 'source', tableName: 'raw_maestro_cash_ar', sql: '', dq: { not_empty: true } },
          {
            id: 'stg_maestro_kpi_clean',
            label: 'L1. 병원 KPI 정제 · Sanity Check(stg_maestro_kpi_clean)',
            layer: 'staging',
            tableName: 'stg_maestro_kpi_clean',
            sql: `SELECT
  h.report_month,
  h.brand,
  h.branch,
  COALESCE(e.region, h.region) AS region,
  COALESCE(e.open_month, '2022-01') AS open_month,
  COALESCE(e.closed_month, '') AS closed_month,
  h.total_revenue,
  h.inbound_revenue,
  h.outbound_revenue,
  h.others_revenue,
  h.product_revenue,
  h.total_customers,
  h.inbound_customers,
  h.outbound_customers,
  h.marketing_total,
  h.cpa_cost,
  h.cpc_cost,
  h.brand_cost,
  h.tm_cost,
  h.db_count,
  h.consult_count
FROM raw_maestro_hospital_monthly h
LEFT JOIN raw_maestro_entity_map e
  ON e.brand = h.brand AND e.branch = h.branch`,
            dq: {
              not_empty: true,
              reconcile_source: 'raw_maestro_hospital_monthly',
              reconcile_source_col: 'total_revenue',
              reconcile_target_col: 'total_revenue',
              formula_sanity: [
                {
                  label: 'Total Revenue = Inbound + Outbound + Others',
                  expr_sql: 'total_revenue - (inbound_revenue + outbound_revenue + others_revenue)',
                  tolerance: 1.0,
                },
                {
                  label: 'Total Customers = Inbound + Outbound',
                  expr_sql: 'total_customers - (inbound_customers + outbound_customers)',
                  tolerance: 1.0,
                },
              ],
            },
          },
          {
            id: 'mart_maestro_brand_monthly',
            label: 'L2. 병원 · BP · MSO 통합 마트(mart_maestro_brand_monthly)',
            layer: 'mart',
            tableName: 'mart_maestro_brand_monthly',
            sql: `SELECT
  s.report_month,
  s.brand,
  COUNT(DISTINCT s.branch) AS active_branches,
  SUM(s.total_revenue) AS total_revenue,
  SUM(s.inbound_customers) AS inbound_customers,
  SUM(s.outbound_customers) AS outbound_customers,
  SUM(s.total_customers) AS total_customers,
  SUM(s.marketing_total) AS marketing_total,
  ROUND(SAFE_DIVIDE(SUM(s.marketing_total), SUM(s.total_revenue)) * 100, 1) AS mkt_ratio_pct,
  COALESCE(MAX(b.bp_revenue), 0) AS bp_revenue,
  COALESCE(MAX(b.bp_marketing), 0) AS bp_marketing,
  COALESCE(MAX(m.net_mso_fee), 0) AS net_mso_fee,
  COALESCE(MAX(m.meta_pharma_rev), 0) AS meta_pharma_rev,
  COALESCE(MAX(m.mso_operating_revenue), 0) AS mso_operating_revenue,
  COALESCE(MAX(m.mso_operating_cost), 0) AS mso_operating_cost,
  COALESCE(MAX(m.mso_operating_profit), 0) AS mso_operating_profit
FROM stg_maestro_kpi_clean s
LEFT JOIN raw_maestro_bp_targets b ON b.report_month = s.report_month AND b.brand = s.brand
LEFT JOIN raw_maestro_mso_pl m ON m.report_month = s.report_month AND m.brand = s.brand
GROUP BY 1, 2`,
            dq: {
              not_empty: true,
              reconcile_source: 'stg_maestro_kpi_clean',
              reconcile_source_col: 'total_revenue',
              reconcile_target_col: 'total_revenue',
              threshold_alert: {
                col: 'mkt_ratio_pct',
                max_val: 45,
                label: '브랜드 월간 마케팅비율 45% 초과 점검',
                warn_only: true,
              },
            },
          },
          {
            id: 'rep_ceo_summary_table',
            label: 'L3. 대표 보고 요약표(rep_ceo_summary_table)',
            layer: 'report',
            tableName: 'rep_ceo_summary_table',
            sql: `WITH params AS (
  SELECT
    '{{report_month}}' AS cur_ym,
    (CAST(CAST(SUBSTR('{{report_month}}', 1, 4) AS INTEGER) - 1 AS VARCHAR) || '-' || SUBSTR('{{report_month}}', 6, 2)) AS prev_ym,
    (SUBSTR('{{report_month}}', 1, 4) || '-01') AS ytd_start,
    (CAST(CAST(SUBSTR('{{report_month}}', 1, 4) AS INTEGER) - 1 AS VARCHAR) || '-01') AS prev_ytd_start,
    CAST(SUBSTR('{{report_month}}', 6, 2) AS INTEGER) AS m_num
),
agg AS (
  SELECT
    SUM(CASE WHEN m.report_month = p.cur_ym THEN m.total_revenue ELSE 0 END) / 100.0 AS cur_rev,
    SUM(CASE WHEN m.report_month = p.prev_ym THEN m.total_revenue ELSE 0 END) / 100.0 AS prev_rev,
    SUM(CASE WHEN m.report_month BETWEEN p.ytd_start AND p.cur_ym THEN m.total_revenue ELSE 0 END) / 100.0 AS ytd_rev,
    SUM(CASE WHEN m.report_month BETWEEN p.prev_ytd_start AND p.prev_ym THEN m.total_revenue ELSE 0 END) / 100.0 AS prev_ytd_rev,
    SUM(CASE WHEN m.report_month BETWEEN p.ytd_start AND p.cur_ym THEN m.bp_revenue ELSE 0 END) / 100.0 AS ytd_bp_rev,
    SUM(CASE WHEN m.report_month = p.cur_ym THEN m.active_branches ELSE 0 END) AS cur_br,
    SUM(CASE WHEN m.report_month = p.prev_ym THEN m.active_branches ELSE 0 END) AS prev_br,
    SUM(CASE WHEN m.report_month = p.cur_ym THEN m.total_customers ELSE 0 END) / 1000.0 AS cur_cust,
    SUM(CASE WHEN m.report_month = p.prev_ym THEN m.total_customers ELSE 0 END) / 1000.0 AS prev_cust,
    SUM(CASE WHEN m.report_month BETWEEN p.ytd_start AND p.cur_ym THEN m.total_customers ELSE 0 END) / 1000.0 AS ytd_cust,
    SUM(CASE WHEN m.report_month BETWEEN p.prev_ytd_start AND p.prev_ym THEN m.total_customers ELSE 0 END) / 1000.0 AS prev_ytd_cust,
    SUM(CASE WHEN m.report_month = p.cur_ym THEN m.inbound_customers ELSE 0 END) / 1000.0 AS cur_ib,
    SUM(CASE WHEN m.report_month = p.prev_ym THEN m.inbound_customers ELSE 0 END) / 1000.0 AS prev_ib,
    SUM(CASE WHEN m.report_month BETWEEN p.ytd_start AND p.cur_ym THEN m.inbound_customers ELSE 0 END) / 1000.0 AS ytd_ib,
    SUM(CASE WHEN m.report_month BETWEEN p.prev_ytd_start AND p.prev_ym THEN m.inbound_customers ELSE 0 END) / 1000.0 AS prev_ytd_ib,
    SUM(CASE WHEN m.report_month = p.cur_ym THEN m.outbound_customers ELSE 0 END) / 1000.0 AS cur_ob,
    SUM(CASE WHEN m.report_month = p.prev_ym THEN m.outbound_customers ELSE 0 END) / 1000.0 AS prev_ob,
    SUM(CASE WHEN m.report_month BETWEEN p.ytd_start AND p.cur_ym THEN m.outbound_customers ELSE 0 END) / 1000.0 AS ytd_ob,
    SUM(CASE WHEN m.report_month BETWEEN p.prev_ytd_start AND p.prev_ym THEN m.outbound_customers ELSE 0 END) / 1000.0 AS prev_ytd_ob,
    SUM(CASE WHEN m.report_month = p.cur_ym THEN m.marketing_total ELSE 0 END) / 100.0 AS cur_mkt,
    SUM(CASE WHEN m.report_month = p.prev_ym THEN m.marketing_total ELSE 0 END) / 100.0 AS prev_mkt,
    SUM(CASE WHEN m.report_month BETWEEN p.ytd_start AND p.cur_ym THEN m.marketing_total ELSE 0 END) / 100.0 AS ytd_mkt,
    SUM(CASE WHEN m.report_month BETWEEN p.prev_ytd_start AND p.prev_ym THEN m.marketing_total ELSE 0 END) / 100.0 AS prev_ytd_mkt,
    SUM(CASE WHEN m.report_month BETWEEN p.ytd_start AND p.cur_ym THEN m.bp_marketing ELSE 0 END) / 100.0 AS ytd_bp_mkt,
    SUM(CASE WHEN m.report_month = p.cur_ym THEN m.meta_pharma_rev ELSE 0 END) / 100.0 AS cur_meta,
    SUM(CASE WHEN m.report_month = p.prev_ym THEN m.meta_pharma_rev ELSE 0 END) / 100.0 AS prev_meta,
    SUM(CASE WHEN m.report_month BETWEEN p.ytd_start AND p.cur_ym THEN m.meta_pharma_rev ELSE 0 END) / 100.0 AS ytd_meta,
    SUM(CASE WHEN m.report_month BETWEEN p.prev_ytd_start AND p.prev_ym THEN m.meta_pharma_rev ELSE 0 END) / 100.0 AS prev_ytd_meta,
    SUM(CASE WHEN m.report_month = p.cur_ym THEN m.net_mso_fee ELSE 0 END) / 100.0 AS cur_fee,
    SUM(CASE WHEN m.report_month = p.prev_ym THEN m.net_mso_fee ELSE 0 END) / 100.0 AS prev_fee,
    SUM(CASE WHEN m.report_month BETWEEN p.ytd_start AND p.cur_ym THEN m.net_mso_fee ELSE 0 END) / 100.0 AS ytd_fee,
    SUM(CASE WHEN m.report_month BETWEEN p.prev_ytd_start AND p.prev_ym THEN m.net_mso_fee ELSE 0 END) / 100.0 AS prev_ytd_fee,
    MAX(p.m_num) AS m_num
  FROM mart_maestro_brand_monthly m
  CROSS JOIN params p
)
SELECT 1 AS ord, '병원매출(계열사 합산)' AS metric, ROUND(cur_rev, 1) AS cur_month, ROUND(prev_rev, 1) AS prev_year_month, ROUND(SAFE_DIVIDE(cur_rev - prev_rev, prev_rev) * 100, 1) AS yoy_pct, ROUND(ytd_rev, 1) AS ytd_cur, ROUND(prev_ytd_rev, 1) AS ytd_prev, ROUND(SAFE_DIVIDE(ytd_rev - prev_ytd_rev, prev_ytd_rev) * 100, 1) AS ytd_yoy_pct, ROUND(ytd_rev * 12.0 / NULLIF(m_num, 0), 1) AS annual_proj, ROUND(ytd_bp_rev * 12.0 / NULLIF(m_num, 0), 1) AS bp_target, ROUND(SAFE_DIVIDE(ytd_rev, ytd_bp_rev) * 100, 1) AS bp_attain_pct, 1 AS highlight, 1 AS decimals FROM agg
UNION ALL
SELECT 2, '운영중인 지점 수(개)', cur_br, prev_br, ROUND(SAFE_DIVIDE(cur_br - prev_br, prev_br) * 100, 1), cur_br, prev_br, ROUND(SAFE_DIVIDE(cur_br - prev_br, prev_br) * 100, 1), cur_br, cur_br, 100.0, 0, 0 FROM agg
UNION ALL
SELECT 3, '내원 고객 수(천 명)', ROUND(cur_cust, 1), ROUND(prev_cust, 1), ROUND(SAFE_DIVIDE(cur_cust - prev_cust, prev_cust) * 100, 1), ROUND(ytd_cust, 1), ROUND(prev_ytd_cust, 1), ROUND(SAFE_DIVIDE(ytd_cust - prev_ytd_cust, prev_ytd_cust) * 100, 1), ROUND(ytd_cust * 12.0 / NULLIF(m_num, 0), 1), 0, 0, 0, 1 FROM agg
UNION ALL
SELECT 4, '  Inbound 고객수(천 명)', ROUND(cur_ib, 1), ROUND(prev_ib, 1), ROUND(SAFE_DIVIDE(cur_ib - prev_ib, prev_ib) * 100, 1), ROUND(ytd_ib, 1), ROUND(prev_ytd_ib, 1), ROUND(SAFE_DIVIDE(ytd_ib - prev_ytd_ib, prev_ytd_ib) * 100, 1), ROUND(ytd_ib * 12.0 / NULLIF(m_num, 0), 1), 0, 0, 0, 1 FROM agg
UNION ALL
SELECT 5, '  Outbound 고객수(천 명)', ROUND(cur_ob, 1), ROUND(prev_ob, 1), ROUND(SAFE_DIVIDE(cur_ob - prev_ob, prev_ob) * 100, 1), ROUND(ytd_ob, 1), ROUND(prev_ytd_ob, 1), ROUND(SAFE_DIVIDE(ytd_ob - prev_ytd_ob, prev_ytd_ob) * 100, 1), ROUND(ytd_ob * 12.0 / NULLIF(m_num, 0), 1), 0, 0, 0, 1 FROM agg
UNION ALL
SELECT 6, '(-) 마케팅비(테크랩스)', ROUND(cur_mkt, 1), ROUND(prev_mkt, 1), ROUND(SAFE_DIVIDE(cur_mkt - prev_mkt, prev_mkt) * 100, 1), ROUND(ytd_mkt, 1), ROUND(prev_ytd_mkt, 1), ROUND(SAFE_DIVIDE(ytd_mkt - prev_ytd_mkt, prev_ytd_mkt) * 100, 1), ROUND(ytd_mkt * 12.0 / NULLIF(m_num, 0), 1), ROUND(ytd_bp_mkt * 12.0 / NULLIF(m_num, 0), 1), ROUND(SAFE_DIVIDE(ytd_mkt, ytd_bp_mkt) * 100, 1), 0, 1 FROM agg
UNION ALL
SELECT 7, '(-) 메타약품', ROUND(cur_meta, 1), ROUND(prev_meta, 1), ROUND(SAFE_DIVIDE(cur_meta - prev_meta, prev_meta) * 100, 1), ROUND(ytd_meta, 1), ROUND(prev_ytd_meta, 1), ROUND(SAFE_DIVIDE(ytd_meta - prev_ytd_meta, prev_ytd_meta) * 100, 1), ROUND(ytd_meta * 12.0 / NULLIF(m_num, 0), 1), 0, 0, 0, 1 FROM agg
UNION ALL
SELECT 8, '(-) 순 MSO 수수료', ROUND(cur_fee, 1), ROUND(prev_fee, 1), ROUND(SAFE_DIVIDE(cur_fee - prev_fee, prev_fee) * 100, 1), ROUND(ytd_fee, 1), ROUND(prev_ytd_fee, 1), ROUND(SAFE_DIVIDE(ytd_fee - prev_ytd_fee, prev_ytd_fee) * 100, 1), ROUND(ytd_fee * 12.0 / NULLIF(m_num, 0), 1), 0, 0, 0, 1 FROM agg
ORDER BY ord`,
            dq: { not_empty: true },
          },
          {
            id: 'rep_ceo_brand_region_trend',
            label: 'L3. 브랜드 · 지역별 최근 6개월 추이(rep_ceo_brand_region_trend)',
            layer: 'report',
            tableName: 'rep_ceo_brand_region_trend',
            sql: `WITH recent_months AS (
  SELECT DISTINCT report_month
  FROM stg_maestro_kpi_clean
  WHERE report_month <= '{{report_month}}'
  ORDER BY report_month DESC
  LIMIT 6
)
SELECT
  s.report_month AS period,
  s.brand,
  s.region,
  ROUND(SUM(s.total_revenue) / 100.0, 1) AS revenue
FROM stg_maestro_kpi_clean s
JOIN recent_months r ON r.report_month = s.report_month
GROUP BY 1, 2, 3
ORDER BY 1, 2, 3`,
            dq: { not_empty: true },
          },
          {
            id: 'rep_ceo_mso_pl_summary',
            label: 'L3. 병원·MSO 분리 손익(rep_ceo_mso_pl_summary)',
            layer: 'report',
            tableName: 'rep_ceo_mso_pl_summary',
            sql: `SELECT
  '병원 별도 (기준월)' AS entity_scope,
  brand,
  ROUND(total_revenue / 100.0, 1) AS hospital_revenue,
  0.0 AS mso_revenue,
  0.0 AS mso_cost,
  0.0 AS mso_op,
  0.0 AS mso_op_margin_pct,
  ROUND(SAFE_DIVIDE(net_mso_fee, total_revenue) * 100, 1) AS fee_rate_pct,
  0 AS highlight
FROM mart_maestro_brand_monthly
WHERE report_month = '{{report_month}}'
UNION ALL
SELECT
  'MSO 별도 (기준월)',
  brand,
  0.0,
  ROUND(mso_operating_revenue / 100.0, 1),
  ROUND(mso_operating_cost / 100.0, 1),
  ROUND(mso_operating_profit / 100.0, 1),
  ROUND(SAFE_DIVIDE(mso_operating_profit, mso_operating_revenue) * 100, 1),
  ROUND(SAFE_DIVIDE(net_mso_fee, total_revenue) * 100, 1),
  0
FROM mart_maestro_brand_monthly
WHERE report_month = '{{report_month}}'
UNION ALL
SELECT
  '단순합산(내부거래 제거 전 참고)',
  '전 브랜드 합계',
  ROUND(SUM(total_revenue) / 100.0, 1),
  ROUND(SUM(mso_operating_revenue) / 100.0, 1),
  ROUND(SUM(mso_operating_cost) / 100.0, 1),
  ROUND(SUM(mso_operating_profit) / 100.0, 1),
  ROUND(SAFE_DIVIDE(SUM(mso_operating_profit), SUM(mso_operating_revenue)) * 100, 1),
  ROUND(SAFE_DIVIDE(SUM(net_mso_fee), SUM(total_revenue)) * 100, 1),
  1
FROM mart_maestro_brand_monthly
WHERE report_month = '{{report_month}}'`,
            dq: { not_empty: true },
          },
          {
            id: 'rep_ceo_growth_bridge',
            label: 'L3. 기존점·신규점 성장 분해 & 퍼널(rep_ceo_growth_bridge)',
            layer: 'report',
            tableName: 'rep_ceo_growth_bridge',
            sql: `WITH params AS (
  SELECT
    '{{report_month}}' AS cur_ym,
    (CAST(CAST(SUBSTR('{{report_month}}', 1, 4) AS INTEGER) - 1 AS VARCHAR) || '-' || SUBSTR('{{report_month}}', 6, 2)) AS prev_ym
),
branch_pairs AS (
  SELECT
    s.brand,
    s.branch,
    SUM(CASE WHEN s.report_month = p.cur_ym THEN s.total_revenue ELSE 0 END) AS cur_rev,
    SUM(CASE WHEN s.report_month = p.prev_ym THEN s.total_revenue ELSE 0 END) AS prev_rev,
    SUM(CASE WHEN s.report_month = p.cur_ym THEN s.total_customers ELSE 0 END) AS cur_cust,
    SUM(CASE WHEN s.report_month = p.cur_ym THEN s.marketing_total ELSE 0 END) AS cur_mkt,
    SUM(CASE WHEN s.report_month = p.cur_ym THEN s.cpa_cost ELSE 0 END) AS cur_cpa,
    SUM(CASE WHEN s.report_month = p.cur_ym THEN s.db_count ELSE 0 END) AS cur_db,
    SUM(CASE WHEN s.report_month = p.cur_ym THEN s.consult_count ELSE 0 END) AS cur_consult
  FROM stg_maestro_kpi_clean s
  CROSS JOIN params p
  WHERE s.report_month IN (p.cur_ym, p.prev_ym)
  GROUP BY 1, 2
),
brand_agg AS (
  SELECT
    brand,
    SUM(prev_rev) / 100.0 AS prev_rev_eok,
    SUM(CASE WHEN prev_rev > 0 AND cur_rev > 0 THEN cur_rev - prev_rev ELSE 0 END) / 100.0 AS same_store_delta_eok,
    SUM(CASE WHEN prev_rev = 0 AND cur_rev > 0 THEN cur_rev ELSE 0 END) / 100.0 AS new_store_rev_eok,
    SUM(CASE WHEN prev_rev > 0 AND cur_rev = 0 THEN -prev_rev ELSE 0 END) / 100.0 AS closed_store_delta_eok,
    SUM(cur_rev) / 100.0 AS cur_rev_eok,
    SUM(cur_db) AS db_count,
    SUM(cur_cpa) AS cpa_cost,
    SUM(cur_consult) AS consult_count,
    SUM(cur_cust) AS total_customers,
    SUM(cur_mkt) AS mkt_total,
    SUM(cur_rev) AS cur_rev_m
  FROM branch_pairs
  GROUP BY 1
)
SELECT
  1 AS ord,
  brand,
  ROUND(prev_rev_eok, 1) AS prev_rev_eok,
  ROUND(same_store_delta_eok, 1) AS same_store_delta_eok,
  ROUND(new_store_rev_eok, 1) AS new_store_rev_eok,
  ROUND(closed_store_delta_eok, 1) AS closed_store_delta_eok,
  ROUND(cur_rev_eok, 1) AS cur_rev_eok,
  ROUND(SAFE_DIVIDE(cur_rev_eok - prev_rev_eok, prev_rev_eok) * 100, 1) AS yoy_pct,
  ROUND(db_count, 0) AS db_count,
  ROUND(SAFE_DIVIDE(cpa_cost * 1000000.0, db_count), 0) AS db_cpl_krw,
  ROUND(SAFE_DIVIDE(consult_count, db_count) * 100, 1) AS db_to_consult_pct,
  ROUND(SAFE_DIVIDE(total_customers, consult_count) * 100, 1) AS consult_to_visit_pct,
  ROUND(SAFE_DIVIDE(cur_rev_m * 100.0, total_customers), 1) AS arpu_manwon,
  ROUND(SAFE_DIVIDE(mkt_total, cur_rev_m) * 100, 1) AS mkt_ratio_pct,
  0 AS highlight
FROM brand_agg
UNION ALL
SELECT
  99,
  '전 브랜드 합계',
  ROUND(SUM(prev_rev_eok), 1),
  ROUND(SUM(same_store_delta_eok), 1),
  ROUND(SUM(new_store_rev_eok), 1),
  ROUND(SUM(closed_store_delta_eok), 1),
  ROUND(SUM(cur_rev_eok), 1),
  ROUND(SAFE_DIVIDE(SUM(cur_rev_eok) - SUM(prev_rev_eok), SUM(prev_rev_eok)) * 100, 1),
  ROUND(SUM(db_count), 0),
  ROUND(SAFE_DIVIDE(SUM(cpa_cost) * 1000000.0, SUM(db_count)), 0),
  ROUND(SAFE_DIVIDE(SUM(consult_count), SUM(db_count)) * 100, 1),
  ROUND(SAFE_DIVIDE(SUM(total_customers), SUM(consult_count)) * 100, 1),
  ROUND(SAFE_DIVIDE(SUM(cur_rev_m) * 100.0, SUM(total_customers)), 1),
  ROUND(SAFE_DIVIDE(SUM(mkt_total), SUM(cur_rev_m)) * 100, 1),
  1
FROM brand_agg
ORDER BY ord, cur_rev_eok DESC`,
            dq: { not_empty: true },
          },
          {
            id: 'rep_ceo_branch_alerts',
            label: 'L3. 지점별 이상 징후 경보(rep_ceo_branch_alerts)',
            layer: 'report',
            tableName: 'rep_ceo_branch_alerts',
            sql: `WITH params AS (
  SELECT
    '{{report_month}}' AS cur_ym,
    (CAST(CAST(SUBSTR('{{report_month}}', 1, 4) AS INTEGER) - 1 AS VARCHAR) || '-' || SUBSTR('{{report_month}}', 6, 2)) AS prev_ym,
    (CAST(SUBSTR('{{report_month}}', 1, 4) AS INTEGER) * 12 + CAST(SUBSTR('{{report_month}}', 6, 2) AS INTEGER) - 2) AS pm_idx
),
ym_calc AS (
  SELECT
    cur_ym,
    prev_ym,
    CAST(CAST((pm_idx - (pm_idx % 12)) / 12 AS INTEGER) AS VARCHAR) || '-' || CASE WHEN (pm_idx % 12) + 1 < 10 THEN '0' || CAST((pm_idx % 12) + 1 AS VARCHAR) ELSE CAST((pm_idx % 12) + 1 AS VARCHAR) END AS prev_m_ym
  FROM params
),
agg AS (
  SELECT
    s.brand,
    s.branch,
    MAX(s.region) AS region,
    MAX(s.open_month) AS open_month,
    SUM(CASE WHEN s.report_month = y.cur_ym THEN s.total_revenue ELSE 0 END) AS cur_rev,
    SUM(CASE WHEN s.report_month = y.prev_ym THEN s.total_revenue ELSE 0 END) AS prev_yr_rev,
    SUM(CASE WHEN s.report_month = y.prev_m_ym THEN s.total_revenue ELSE 0 END) AS prev_m_rev,
    SUM(CASE WHEN s.report_month = y.cur_ym THEN s.marketing_total ELSE 0 END) AS cur_mkt,
    SUM(CASE WHEN s.report_month = y.cur_ym THEN s.cpa_cost ELSE 0 END) AS cur_cpa,
    SUM(CASE WHEN s.report_month = y.cur_ym THEN s.db_count ELSE 0 END) AS cur_db,
    SUM(CASE WHEN s.report_month = y.cur_ym THEN s.total_customers ELSE 0 END) AS cur_cust,
    MAX(y.prev_ym) AS prev_ym
  FROM stg_maestro_kpi_clean s
  CROSS JOIN ym_calc y
  WHERE s.report_month IN (y.cur_ym, y.prev_ym, y.prev_m_ym)
  GROUP BY 1, 2
  HAVING SUM(CASE WHEN s.report_month = y.cur_ym THEN s.total_revenue ELSE 0 END) > 0
),
scored AS (
  SELECT
    brand,
    branch,
    region,
    CASE WHEN open_month > prev_ym THEN '신규점' ELSE '기존점' END AS store_type,
    ROUND(cur_rev / 100.0, 1) AS cur_rev_eok,
    ROUND(prev_yr_rev / 100.0, 1) AS prev_yr_rev_eok,
    ROUND(SAFE_DIVIDE(cur_rev - prev_yr_rev, prev_yr_rev) * 100, 1) AS yoy_pct,
    ROUND(SAFE_DIVIDE(cur_rev - prev_m_rev, prev_m_rev) * 100, 1) AS mom_pct,
    ROUND(SAFE_DIVIDE(cur_mkt, cur_rev) * 100, 1) AS mkt_ratio_pct,
    ROUND(SAFE_DIVIDE(cur_rev * 100.0, cur_cust), 1) AS arpu_manwon,
    ROUND(SAFE_DIVIDE(cur_cpa * 1000000.0, cur_db), 0) AS db_cpl_krw,
    CASE
      WHEN (prev_yr_rev > 0 AND SAFE_DIVIDE(cur_rev - prev_yr_rev, prev_yr_rev) * 100 <= -10) OR SAFE_DIVIDE(cur_mkt, cur_rev) * 100 >= 38 THEN 'CRITICAL'
      WHEN (prev_yr_rev > 0 AND cur_rev < prev_yr_rev) OR SAFE_DIVIDE(cur_mkt, cur_rev) * 100 >= 34 THEN 'WARN'
      ELSE 'OK'
    END AS alert_level,
    CASE
      WHEN prev_yr_rev > 0 AND SAFE_DIVIDE(cur_rev - prev_yr_rev, prev_yr_rev) * 100 <= -10 AND SAFE_DIVIDE(cur_mkt, cur_rev) * 100 >= 38 THEN '매출 급감(-10%+) 및 마케팅비 과다(38%+)'
      WHEN prev_yr_rev > 0 AND SAFE_DIVIDE(cur_rev - prev_yr_rev, prev_yr_rev) * 100 <= -10 THEN '전년비 매출 급감(-10%+)'
      WHEN SAFE_DIVIDE(cur_mkt, cur_rev) * 100 >= 38 THEN '마케팅비율 과다(38%+)'
      WHEN prev_yr_rev > 0 AND cur_rev < prev_yr_rev THEN '전년비 역성장'
      WHEN SAFE_DIVIDE(cur_mkt, cur_rev) * 100 >= 34 THEN '마케팅비율 상승 주의(34%+)'
      WHEN open_month > prev_ym THEN '신규점 램프업 순항'
      ELSE '정상 범위'
    END AS alert_reason
  FROM agg
)
SELECT
  brand,
  branch,
  region,
  store_type,
  cur_rev_eok,
  prev_yr_rev_eok,
  yoy_pct,
  mom_pct,
  mkt_ratio_pct,
  arpu_manwon,
  db_cpl_krw,
  alert_level,
  alert_reason
FROM scored
ORDER BY CASE WHEN alert_level = 'CRITICAL' THEN 1 WHEN alert_level = 'WARN' THEN 2 ELSE 3 END, yoy_pct ASC, cur_rev_eok DESC`,
            dq: {
              not_empty: true,
              threshold_alert: {
                col: 'mkt_ratio_pct',
                max_val: 42,
                label: '개별 지점 마케팅비율 42% 초과 점검',
                warn_only: true,
              },
            },
          },
          {
            id: 'rep_ceo_cash_ar',
            label: 'L3. 현금·미수·예약 선행지표(rep_ceo_cash_ar)',
            layer: 'report',
            tableName: 'rep_ceo_cash_ar',
            sql: `WITH params AS (
  SELECT
    '{{report_month}}' AS cur_ym,
    (CAST(SUBSTR('{{report_month}}', 1, 4) AS INTEGER) * 12 + CAST(SUBSTR('{{report_month}}', 6, 2) AS INTEGER) - 2) AS pm_idx
),
ym_calc AS (
  SELECT
    cur_ym,
    CAST(CAST((pm_idx - (pm_idx % 12)) / 12 AS INTEGER) AS VARCHAR) || '-' || CASE WHEN (pm_idx % 12) + 1 < 10 THEN '0' || CAST((pm_idx % 12) + 1 AS VARCHAR) ELSE CAST((pm_idx % 12) + 1 AS VARCHAR) END AS prev_m_ym
  FROM params
),
cur_ar AS (
  SELECT
    c.brand,
    SUM(CASE WHEN c.report_month = y.cur_ym THEN c.hospital_cash_balance ELSE 0 END) AS hosp_cash,
    SUM(CASE WHEN c.report_month = y.cur_ym THEN c.mso_cash_balance ELSE 0 END) AS mso_cash,
    SUM(CASE WHEN c.report_month = y.cur_ym THEN c.mso_ar_balance ELSE 0 END) AS mso_ar,
    SUM(CASE WHEN c.report_month = y.cur_ym THEN c.mso_ar_overdue_30d ELSE 0 END) AS overdue_30,
    SUM(CASE WHEN c.report_month = y.cur_ym THEN c.monthly_fixed_burn ELSE 0 END) AS fixed_burn,
    SUM(CASE WHEN c.report_month = y.cur_ym THEN c.next_month_bookings ELSE 0 END) AS cur_book,
    SUM(CASE WHEN c.report_month = y.prev_m_ym THEN c.next_month_bookings ELSE 0 END) AS prev_book
  FROM raw_maestro_cash_ar c
  CROSS JOIN ym_calc y
  WHERE c.report_month IN (y.cur_ym, y.prev_m_ym)
  GROUP BY 1
)
SELECT
  1 AS ord,
  brand,
  ROUND(hosp_cash / 100.0, 1) AS hospital_cash_eok,
  ROUND(mso_cash / 100.0, 1) AS mso_cash_eok,
  ROUND((hosp_cash + mso_cash) / 100.0, 1) AS total_cash_eok,
  ROUND(mso_ar / 100.0, 1) AS mso_ar_eok,
  ROUND(overdue_30 / 100.0, 1) AS overdue_30d_eok,
  ROUND(SAFE_DIVIDE(overdue_30, mso_ar) * 100, 1) AS overdue_ratio_pct,
  ROUND(SAFE_DIVIDE(hosp_cash + mso_cash, fixed_burn), 1) AS runway_months,
  ROUND(cur_book, 0) AS next_month_bookings,
  ROUND(SAFE_DIVIDE(cur_book - prev_book, prev_book) * 100, 1) AS booking_mom_pct,
  '합성 실측' AS data_status,
  0 AS highlight
FROM cur_ar
UNION ALL
SELECT
  99,
  '전 브랜드 합계',
  ROUND(SUM(hosp_cash) / 100.0, 1),
  ROUND(SUM(mso_cash) / 100.0, 1),
  ROUND(SUM(hosp_cash + mso_cash) / 100.0, 1),
  ROUND(SUM(mso_ar) / 100.0, 1),
  ROUND(SUM(overdue_30) / 100.0, 1),
  ROUND(SAFE_DIVIDE(SUM(overdue_30), SUM(mso_ar)) * 100, 1),
  ROUND(SAFE_DIVIDE(SUM(hosp_cash + mso_cash), SUM(fixed_burn)), 1),
  ROUND(SUM(cur_book), 0),
  ROUND(SAFE_DIVIDE(SUM(cur_book) - SUM(prev_book), SUM(prev_book)) * 100, 1),
  '합성 실측',
  1
FROM cur_ar
ORDER BY ord, total_cash_eok DESC`,
            dq: { not_empty: true },
          },
          {
            id: 'rep_ceo_rolling_forecast',
            label: 'L3. 3개월 Rolling 예측 & BP 편차(rep_ceo_rolling_forecast)',
            layer: 'report',
            tableName: 'rep_ceo_rolling_forecast',
            sql: `WITH base_idx AS (
  SELECT
    (CAST(SUBSTR('{{report_month}}', 1, 4) AS INTEGER) * 12 + CAST(SUBSTR('{{report_month}}', 6, 2) AS INTEGER) - 1) AS cur_idx
),
offsets AS (
  SELECT -2 AS off UNION ALL SELECT -1 UNION ALL SELECT 0
  UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3
),
win AS (
  SELECT
    o.off,
    (b.cur_idx + o.off) AS idx,
    CAST(CAST(((b.cur_idx + o.off) - ((b.cur_idx + o.off) % 12)) / 12 AS INTEGER) AS VARCHAR) || '-' ||
      CASE WHEN ((b.cur_idx + o.off) % 12) + 1 < 10
        THEN '0' || CAST(((b.cur_idx + o.off) % 12) + 1 AS VARCHAR)
        ELSE CAST(((b.cur_idx + o.off) % 12) + 1 AS VARCHAR) END AS period
  FROM offsets o
  CROSS JOIN base_idx b
),
actual_m AS (
  SELECT
    report_month,
    SUM(total_revenue) / 100.0 AS act_rev_eok,
    SUM(mso_operating_profit) / 100.0 AS act_mso_op_eok
  FROM mart_maestro_brand_monthly
  GROUP BY 1
),
bp_m AS (
  SELECT
    report_month,
    SUM(bp_revenue) / 100.0 AS bp_rev_eok
  FROM raw_maestro_bp_targets
  GROUP BY 1
),
trail AS (
  SELECT
    AVG(a.act_rev_eok) AS avg_rev_eok,
    SAFE_DIVIDE(SUM(a.act_mso_op_eok), SUM(a.act_rev_eok)) AS op_ratio
  FROM win w
  JOIN actual_m a ON a.report_month = w.period
  WHERE w.off <= 0
),
assembled AS (
  SELECT
    w.off,
    w.period,
    CASE WHEN w.off <= 0 THEN 'Actual' ELSE 'Forecast' END AS row_type,
    CASE WHEN w.off <= 0 THEN COALESCE(a.act_rev_eok, 0) ELSE t.avg_rev_eok * (1.0 + w.off * 0.015) END AS base_rev,
    CASE WHEN w.off <= 0 THEN COALESCE(a.act_rev_eok, 0) ELSE t.avg_rev_eok * (1.0 + w.off * 0.015) * 1.08 END AS bull_rev,
    CASE WHEN w.off <= 0 THEN COALESCE(a.act_rev_eok, 0) ELSE t.avg_rev_eok * (1.0 + w.off * 0.015) * 0.92 END AS bear_rev,
    COALESCE(bp.bp_rev_eok, 0) AS bp_rev,
    CASE WHEN w.off <= 0 THEN COALESCE(a.act_mso_op_eok, 0) ELSE t.avg_rev_eok * (1.0 + w.off * 0.015) * COALESCE(t.op_ratio, 0.08) END AS mso_op_base
  FROM win w
  CROSS JOIN trail t
  LEFT JOIN actual_m a ON a.report_month = w.period
  LEFT JOIN bp_m bp ON bp.report_month = w.period
)
SELECT
  period,
  row_type,
  ROUND(base_rev, 1) AS base_rev_eok,
  ROUND(bull_rev, 1) AS bull_rev_eok,
  ROUND(bear_rev, 1) AS bear_rev_eok,
  ROUND(bp_rev, 1) AS bp_rev_eok,
  ROUND(base_rev - bp_rev, 1) AS var_vs_bp_eok,
  ROUND(SAFE_DIVIDE(base_rev - bp_rev, bp_rev) * 100, 1) AS var_vs_bp_pct,
  ROUND(mso_op_base, 1) AS mso_op_base_eok
FROM assembled
ORDER BY off`,
            dq: { not_empty: true },
          },
        ],
        edges: [
          { from: 'src_maestro_hosp', to: 'stg_maestro_kpi_clean' },
          { from: 'src_maestro_map', to: 'stg_maestro_kpi_clean' },
          { from: 'stg_maestro_kpi_clean', to: 'mart_maestro_brand_monthly' },
          { from: 'src_maestro_bp', to: 'mart_maestro_brand_monthly' },
          { from: 'src_maestro_mso', to: 'mart_maestro_brand_monthly' },
          { from: 'mart_maestro_brand_monthly', to: 'rep_ceo_summary_table' },
          { from: 'stg_maestro_kpi_clean', to: 'rep_ceo_brand_region_trend' },
          { from: 'mart_maestro_brand_monthly', to: 'rep_ceo_mso_pl_summary' },
          { from: 'stg_maestro_kpi_clean', to: 'rep_ceo_growth_bridge' },
          { from: 'stg_maestro_kpi_clean', to: 'rep_ceo_branch_alerts' },
          { from: 'src_maestro_cash', to: 'rep_ceo_cash_ar' },
          { from: 'mart_maestro_brand_monthly', to: 'rep_ceo_rolling_forecast' },
          { from: 'src_maestro_bp', to: 'rep_ceo_rolling_forecast' },
        ],
      },
    },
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
    {
      term: '총 매출 (재무기준 · Maestro)',
      code: 'kpi_maestro_total_revenue',
      domain: 'revenue',
      definition: 'Outbound + Inbound + Others(마감 후 환불/차액) 합계. Sanity Check 오차 허용범위(±1) 내 일치 필수.',
      formula_sql: 'SUM(inbound_revenue + outbound_revenue + others_revenue)',
    },
    {
      term: '마케팅비율 (Marketing % Revenue)',
      code: 'kpi_marketing_pct_rev',
      domain: 'marketing',
      definition: '총 매출 대비 마케팅 총비용(CPA+CPC+Brand+TM) 비중(%). 45% 초과 시 경고.',
      formula_sql: 'ROUND(SAFE_DIVIDE(SUM(marketing_total), SUM(total_revenue)) * 100, 1)',
    },
    {
      term: 'DB 단가 (per DB / CPA)',
      code: 'kpi_per_db_cost',
      domain: 'marketing',
      definition: '수집된 인정 DB 1건당 소모된 CPA 광고 정산 금액.',
      formula_sql: 'ROUND(SAFE_DIVIDE(SUM(cpa_cost), SUM(db_count)), 0)',
    },
    {
      term: '내원율 (DB to Counseling %)',
      code: 'kpi_db_to_counsel_rate',
      domain: 'marketing',
      definition: '수집된 인정 DB 중 실제 내원하여 상담을 받은 고객 비율(%).',
      formula_sql: 'ROUND(SAFE_DIVIDE(SUM(consult_count), SUM(db_count)) * 100, 1)',
    },
    {
      term: '순 MSO 수수료율 (Net MSO Fee %)',
      code: 'kpi_net_mso_fee_rate',
      domain: 'revenue',
      definition: '병원 매출 대비 MSO 순수수료 비중(%). 병원 별도와 MSO 별도 손익 구분 기준.',
      formula_sql: 'ROUND(SAFE_DIVIDE(SUM(net_mso_fee), SUM(total_revenue)) * 100, 1)',
    },
    {
      term: 'BP 달성률 (Actual vs BP %)',
      code: 'kpi_bp_attainment',
      domain: 'hospital',
      definition: '연간/누적 사업계획(BP) 목표 대비 실제 매출 달성 비율(%). 98% 미만 시 만회 시나리오 검토.',
      formula_sql: 'ROUND(SAFE_DIVIDE(SUM(total_revenue), SUM(bp_revenue)) * 100, 1)',
    },
    {
      term: '기존점 성장률 (Same-Store Sales Growth, SSSG)',
      code: 'kpi_maestro_sssg',
      domain: 'revenue',
      definition: '전년 동월 기준 12개월 이상 운영한 동일 기존점만의 매출 증감액·증감률(%). 신규 출점 효과를 분리해 본원 경쟁력을 판정한다.',
      formula_sql: 'ROUND(SAFE_DIVIDE(SUM(CASE WHEN prev_rev > 0 AND cur_rev > 0 THEN cur_rev - prev_rev ELSE 0 END), SUM(CASE WHEN prev_rev > 0 THEN prev_rev ELSE 0 END)) * 100, 1)',
    },
    {
      term: '현금 Runway (가용현금 / 월고정비)',
      code: 'kpi_maestro_cash_runway',
      domain: 'hospital',
      definition: '병원·MSO 합산 가용 현금이 월 고정 지출(Burn) 기준 몇 개월 버틸 수 있는지 나타내는 유동성 지표. 3.0개월 미만 시 긴급 점검.',
      formula_sql: 'ROUND(SAFE_DIVIDE(SUM(hospital_cash_balance + mso_cash_balance), SUM(monthly_fixed_burn)), 1)',
    },
    {
      term: 'MSO 30일 초과 연체율 (AR Aging 30d+)',
      code: 'kpi_maestro_ar_overdue_30d',
      domain: 'revenue',
      definition: '전체 MSO 미수금 중 정산 기일 30일 이상 경과한 장기 연체 잔액 비중(%).',
      formula_sql: 'ROUND(SAFE_DIVIDE(SUM(mso_ar_overdue_30d), SUM(mso_ar_balance)) * 100, 1)',
    },
    {
      term: '3개월 Rolling Forecast vs BP 편차',
      code: 'kpi_maestro_forecast_bp_gap',
      domain: 'looker',
      definition: '직전 3개월 이동추세·선행예약 기반 향후 3개월 Base 예측 매출과 사업계획(BP) 목표 간 차이(억원·%).',
      formula_sql: 'ROUND(SUM(base_rev_eok - bp_rev_eok), 1)',
    },
  ];

  const exported = {
    buildSyntheticHospitalDatasets,
    buildSyntheticMaestroMsoDatasets,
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

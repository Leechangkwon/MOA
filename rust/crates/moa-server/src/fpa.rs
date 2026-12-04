//! 경영통계(FP&A) 집계 엔진.
//!
//! 사업장별 수집 배포본(`배포본.json`: 엑셀 RAW 칸을 시트 행 배열로 담은 JSON)을 읽어
//! 손익·자금수지·퍼널 월별 숫자와 부서별 인원 합계를 뽑는다.
//!
//! 원칙
//! - 숫자는 엑셀 값을 그대로 읽는 결정적 파싱이다. 계산식도 단순 합·비율뿐이며 AI가 만들지 않는다.
//! - 급여대장은 **인원 합계와 부서별 인원 수만** 센다. 성명·사번·주민등록번호·입퇴사일·개인 급여는
//!   읽는 즉시 버리며 어떤 구조체에도 담지 않는다.
//! - 실제 자료 폴더(`FPA_DATA_DIR`)가 없거나 비어 있으면 합성 데이터로 동작한다(`data_mode = "synthetic"`).
//! - 폴더 밖으로 나가는 경로(심볼릭 링크 등)와 16 MiB 초과 파일은 읽지 않는다.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{Datelike, NaiveDate};
use serde::Serialize;
use serde_json::{json, Value};

const MAX_BUNDLE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_MONTHS: usize = 12;
const SITE_ORDER: [&str; 4] = ["대구", "부산", "다이트강남", "다이트창원"];
static NULL: Value = Value::Null;

// ------------------------------------------------------------------ 출력 구조

#[derive(Debug, Clone, Serialize)]
pub struct PlMonth {
    pub month: String,
    pub revenue: f64,
    pub cogs: f64,
    pub gross_profit: f64,
    pub sga: f64,
    pub operating_profit: f64,
    pub net_income: f64,
    pub margin_rate: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CashMonth {
    pub month: String,
    pub opening: f64,
    pub inflow: f64,
    pub outflow: f64,
    pub closing: f64,
    pub net_change: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct FunnelMonth {
    pub month: String,
    pub total_revenue: f64,
    pub target_revenue: f64,
    pub target_attainment: Option<f64>,
    pub marketing_cost: f64,
    pub ad_cost: f64,
    pub ad_ratio: Option<f64>,
    pub total_db: f64,
    pub visits: f64,
    pub cpa: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeptCount {
    pub dept: String,
    pub count: usize,
}

/// 급여대장 집계. 개인을 식별하거나 금액을 담는 필드는 일부러 없다.
#[derive(Debug, Clone, Serialize, Default)]
pub struct PayrollAggregate {
    pub headcount: usize,
    pub dept_counts: Vec<DeptCount>,
    pub note: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SlotStatus {
    pub id: String,
    pub label: String,
    pub dept: String,
    pub status: String,
    pub file_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct SiteExecutiveReport {
    pub id: String,
    pub name: String,
    pub brand: String,
    pub branch: String,
    pub generated_at: String,
    pub ready_slots: usize,
    pub total_slots: usize,
    pub readiness_pct: f64,
    pub pl_hospital: Vec<PlMonth>,
    pub pl_mso: Vec<PlMonth>,
    pub pl_combined: Vec<PlMonth>,
    pub cash_hospital: Vec<CashMonth>,
    pub cash_mso: Vec<CashMonth>,
    pub funnel: Vec<FunnelMonth>,
    pub payroll_summary: PayrollAggregate,
    pub slots: Vec<SlotStatus>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CompanyMonthSummary {
    pub month: String,
    pub hospital_revenue: f64,
    pub mso_revenue: f64,
    pub hospital_operating_profit: f64,
    pub mso_operating_profit: f64,
    pub combined_revenue: f64,
    pub combined_operating_profit: f64,
    pub cash_closing: f64,
    pub funnel_revenue: f64,
    pub funnel_target: f64,
    pub marketing_cost: f64,
    pub sites_reporting: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct FpaAlert {
    pub severity: String,
    pub site: String,
    pub month: String,
    pub rule: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct FpaSnapshot {
    pub data_mode: String,
    pub generated_at: String,
    pub months: Vec<String>,
    pub latest_month: String,
    pub brands: Vec<String>,
    pub sites: Vec<SiteExecutiveReport>,
    pub company_monthly: Vec<CompanyMonthSummary>,
    pub alerts: Vec<FpaAlert>,
}

// ------------------------------------------------------------------ 셀 읽기 도우미

fn cell(rows: &[Value], r: usize, c: usize) -> &Value {
    rows.get(r)
        .and_then(|row| row.as_array())
        .and_then(|a| a.get(c))
        .unwrap_or(&NULL)
}

fn row_len(rows: &[Value], r: usize) -> usize {
    rows.get(r)
        .and_then(|row| row.as_array())
        .map_or(0, |a| a.len())
}

fn as_num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64().filter(|x| x.is_finite()),
        Value::String(s) => {
            let t = s.trim().replace(',', "");
            if t.is_empty() || t.starts_with('#') {
                None
            } else {
                t.parse::<f64>().ok().filter(|x| x.is_finite())
            }
        }
        _ => None,
    }
}

fn norm(v: &Value) -> String {
    match v {
        Value::String(s) => s.chars().filter(|c| !c.is_whitespace()).collect(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// 앞쪽 로마 숫자(Ⅰ~Ⅻ)와 구분 기호를 떼어 `Ⅰ.매출액` → `매출액` 으로 만든다.
fn strip_label(s: &str) -> String {
    let t = s.trim_start_matches(|c: char| ('\u{2160}'..='\u{216B}').contains(&c));
    t.trim_start_matches(['.', ')', '·']).to_string()
}

fn serial_to_ym(serial: f64) -> Option<String> {
    let base = NaiveDate::from_ymd_opt(1899, 12, 30)?;
    let date = base.checked_add_days(chrono::Days::new(serial.floor() as u64))?;
    Some(format!("{:04}-{:02}", date.year(), date.month()))
}

fn parse_ym_str(s: &str) -> Option<String> {
    let chars: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
    if chars.len() < 6 {
        return None;
    }
    let year_s: String = chars[..4].iter().collect();
    if !year_s.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let rest = &chars[4..];
    let digits: &[char] = match rest[0] {
        '년' => {
            if *rest.last()? != '월' || rest.len() < 3 {
                return None;
            }
            &rest[1..rest.len() - 1]
        }
        '-' | '_' | '.' | '/' => &rest[1..],
        _ => return None,
    };
    if digits.is_empty() || digits.len() > 2 || !digits.iter().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let month: u32 = digits.iter().collect::<String>().parse().ok()?;
    let year: i32 = year_s.parse().ok()?;
    if !(1..=12).contains(&month) || !(1990..=2100).contains(&year) {
        return None;
    }
    Some(format!("{year:04}-{month:02}"))
}

/// `2026년 9월` · `2026_10` · `2026-10` · `2026.10` · 엑셀 날짜 일련번호(40000~60000) → `YYYY-MM`.
pub fn parse_ym(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => parse_ym_str(s),
        Value::Number(n) => {
            let f = n.as_f64()?;
            if (40000.0..=60000.0).contains(&f) {
                serial_to_ym(f)
            } else {
                None
            }
        }
        _ => None,
    }
}

struct Header {
    row: usize,
    label_col: usize,
    months: Vec<(usize, String)>,
}

/// 위쪽 `scan_rows` 행 안에서 `labels` 중 하나가 적힌 칸 + 월 머리글이 2개 이상인 행을 찾는다.
fn find_header(rows: &[Value], labels: &[&str], scan_rows: usize) -> Option<Header> {
    for r in 0..scan_rows.min(rows.len()) {
        let len = row_len(rows, r);
        let Some(label_col) = (0..len).find(|&c| labels.contains(&norm(cell(rows, r, c)).as_str()))
        else {
            continue;
        };
        let mut months: Vec<(usize, String)> = Vec::new();
        for c in 0..len {
            if c == label_col {
                continue;
            }
            if let Some(ym) = parse_ym(cell(rows, r, c)) {
                if !months.iter().any(|(_, m)| *m == ym) {
                    months.push((c, ym));
                }
            }
        }
        if months.len() >= 2 {
            return Some(Header {
                row: r,
                label_col,
                months,
            });
        }
    }
    None
}

fn first_rows(
    rows: &[Value],
    h: &Header,
    keys: &[&'static str],
    strip: bool,
) -> HashMap<&'static str, usize> {
    let mut found: HashMap<&'static str, usize> = HashMap::new();
    for r in h.row + 1..rows.len() {
        let raw = norm(cell(rows, r, h.label_col));
        let lab = if strip { strip_label(&raw) } else { raw };
        if let Some(k) = keys.iter().find(|k| **k == lab.as_str()) {
            found.entry(*k).or_insert(r);
        }
    }
    found
}

fn tail_months<T>(mut v: Vec<T>) -> Vec<T> {
    if v.len() > MAX_MONTHS {
        v.drain(..v.len() - MAX_MONTHS);
    }
    v
}

// ------------------------------------------------------------------ 시트 파서

const PL_KEYS: [&str; 6] = [
    "매출액",
    "매출원가",
    "매출총이익",
    "판매비와관리비",
    "영업이익",
    "당기순이익",
];

fn parse_pl(rows: &[Value]) -> Option<Vec<PlMonth>> {
    let h = find_header(rows, &["과목", "계정"], 10)?;
    let found = first_rows(rows, &h, &PL_KEYS, true);
    found.get("매출액")?;
    let val = |key: &str, col: usize| -> Option<f64> {
        found.get(key).and_then(|r| as_num(cell(rows, *r, col)))
    };
    let mut out: Vec<PlMonth> = Vec::new();
    for (col, ym) in &h.months {
        let revenue = val("매출액", *col).unwrap_or(0.0);
        let cogs = val("매출원가", *col).unwrap_or(0.0);
        let sga = val("판매비와관리비", *col).unwrap_or(0.0);
        let gross_profit = val("매출총이익", *col).unwrap_or(revenue - cogs);
        let operating_profit = val("영업이익", *col).unwrap_or(gross_profit - sga);
        let net_income = val("당기순이익", *col).unwrap_or(0.0);
        if revenue == 0.0 && operating_profit == 0.0 && net_income == 0.0 {
            continue;
        }
        out.push(PlMonth {
            month: ym.clone(),
            revenue,
            cogs,
            gross_profit,
            sga,
            operating_profit,
            net_income,
            margin_rate: (revenue > 0.0).then(|| operating_profit / revenue),
        });
    }
    out.sort_by(|a, b| a.month.cmp(&b.month));
    Some(tail_months(out))
}

const CASH_KEYS: [&str; 4] = ["기초잔액", "입금", "출금", "기말잔액"];

fn parse_cash(rows: &[Value]) -> Option<Vec<CashMonth>> {
    let h = find_header(rows, &["구분"], 8)?;
    let found = first_rows(rows, &h, &CASH_KEYS, false);
    if !found.contains_key("기말잔액") && !found.contains_key("입금") {
        return None;
    }
    let val = |key: &str, col: usize| -> f64 {
        found
            .get(key)
            .and_then(|r| as_num(cell(rows, *r, col)))
            .unwrap_or(0.0)
    };
    let mut out: Vec<CashMonth> = Vec::new();
    for (col, ym) in &h.months {
        let opening = val("기초잔액", *col);
        let inflow = val("입금", *col);
        let outflow = val("출금", *col);
        let closing = val("기말잔액", *col);
        if inflow == 0.0 && outflow == 0.0 {
            continue;
        }
        out.push(CashMonth {
            month: ym.clone(),
            opening,
            inflow,
            outflow,
            closing,
            net_change: closing - opening,
        });
    }
    out.sort_by(|a, b| a.month.cmp(&b.month));
    Some(tail_months(out))
}

const FUNNEL_KEYS: [&str; 10] = [
    "총매출",
    "총매출목표",
    "총마케팅비",
    "총광고비합계",
    "총DB",
    "인DB",
    "총아웃DB",
    "콜_인_내원수",
    "콜_아웃_내원수",
    "내원수",
];

fn parse_funnel(rows: &[Value]) -> Option<Vec<FunnelMonth>> {
    let h = find_header(rows, &["지표"], 10)?;
    let found = first_rows(rows, &h, &FUNNEL_KEYS, false);
    found.get("총매출")?;
    let get = |key: &str, col: usize| -> Option<f64> {
        found.get(key).and_then(|r| as_num(cell(rows, *r, col)))
    };
    let mut out: Vec<FunnelMonth> = Vec::new();
    for (col, ym) in &h.months {
        let total_revenue = get("총매출", *col).unwrap_or(0.0);
        let target_revenue = get("총매출목표", *col).unwrap_or(0.0);
        let marketing_cost = get("총마케팅비", *col).unwrap_or(0.0);
        let ad_cost = get("총광고비합계", *col).unwrap_or(0.0);
        let total_db = get("총DB", *col)
            .unwrap_or_else(|| get("인DB", *col).unwrap_or(0.0) + get("총아웃DB", *col).unwrap_or(0.0));
        let call_in = get("콜_인_내원수", *col);
        let call_out = get("콜_아웃_내원수", *col);
        let visits = if call_in.is_some() || call_out.is_some() {
            call_in.unwrap_or(0.0) + call_out.unwrap_or(0.0)
        } else {
            get("내원수", *col).unwrap_or(0.0)
        };
        if total_revenue == 0.0 && marketing_cost == 0.0 {
            continue;
        }
        out.push(FunnelMonth {
            month: ym.clone(),
            total_revenue,
            target_revenue,
            target_attainment: (target_revenue > 0.0).then(|| total_revenue / target_revenue),
            marketing_cost,
            ad_cost,
            ad_ratio: (total_revenue > 0.0).then(|| ad_cost / total_revenue),
            total_db,
            visits,
            cpa: (total_db > 0.0).then(|| ad_cost / total_db),
        });
    }
    out.sort_by(|a, b| a.month.cmp(&b.month));
    Some(tail_months(out))
}

const DEPT_HEADERS: [&str; 6] = ["실", "부문", "부서", "부서명", "소속", "팀"];

/// 급여대장에서 인원 수와 부서별 인원 수만 센다. 성명·사번·주민등록번호·급여 칸은 읽어도 버린다.
fn parse_payroll(rows: &[Value]) -> Option<PayrollAggregate> {
    let scan = rows.len().min(20);
    let mut header_row = None;
    for r in 0..scan {
        let len = row_len(rows, r);
        let norms: Vec<String> = (0..len).map(|c| norm(cell(rows, r, c))).collect();
        if norms.iter().any(|n| n == "성명") {
            header_row = Some((r, norms));
            break;
        }
    }
    let (hr, norms) = header_row?;
    let name_col = norms.iter().position(|n| n == "성명")?;
    let no_col = norms.iter().position(|n| n == "NO").unwrap_or(0);
    let dept_col = DEPT_HEADERS
        .iter()
        .find_map(|d| norms.iter().position(|n| n == *d));

    let mut headcount = 0usize;
    let mut depts: BTreeMap<String, usize> = BTreeMap::new();
    for r in hr + 1..rows.len() {
        let is_numbered = as_num(cell(rows, r, no_col)).is_some_and(|n| n > 0.0 && n.fract() == 0.0);
        let has_name = matches!(cell(rows, r, name_col), Value::String(s) if !s.trim().is_empty());
        if !is_numbered || !has_name {
            continue;
        }
        headcount += 1;
        if let Some(dc) = dept_col {
            if let Value::String(s) = cell(rows, r, dc) {
                let d = s.trim();
                if !d.is_empty() && d.chars().count() <= 20 {
                    *depts.entry(d.to_string()).or_insert(0) += 1;
                }
            }
        }
    }
    let mut dept_counts: Vec<DeptCount> = depts
        .into_iter()
        .map(|(dept, count)| DeptCount { dept, count })
        .collect();
    dept_counts.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.dept.cmp(&b.dept)));
    dept_counts.truncate(20);
    Some(PayrollAggregate {
        headcount,
        dept_counts,
        note: "개인 급여·성명 정보 비노출(부서 합계만 집계)".to_string(),
    })
}

// ------------------------------------------------------------------ 배포본 → 사업장 보고

fn slot_sheets<'a>(bundle: &'a Value, slot_id: &str) -> Vec<(&'a str, &'a [Value])> {
    let mut out = Vec::new();
    let Some(slots) = bundle.get("slots").and_then(|s| s.as_array()) else {
        return out;
    };
    let files = bundle.get("files");
    for slot in slots
        .iter()
        .filter(|s| s.get("id").and_then(|v| v.as_str()) == Some(slot_id))
    {
        let Some(list) = slot.get("files").and_then(|f| f.as_array()) else {
            continue;
        };
        for f in list {
            let Some(name) = f.get("output_name").and_then(|v| v.as_str()) else {
                continue;
            };
            let Some(sheets) = files
                .and_then(|m| m.get(name))
                .and_then(|file| file.get("sheets"))
                .and_then(|s| s.as_object())
            else {
                continue;
            };
            for (sheet_name, sheet) in sheets {
                if let Some(rows) = sheet.get("rows").and_then(|r| r.as_array()) {
                    out.push((sheet_name.as_str(), rows.as_slice()));
                }
            }
        }
    }
    out
}

/// 슬롯의 시트들 중 파싱에 성공한 것 마지막 달이 가장 최신인 시트를 고른다.
/// (JSON 객체의 시트 순서는 보장되지 않아 `자금수지표(2025)` 같은 이전 연도 시트가 앞에 올 수 있다.)
fn best_sheet<T>(
    bundle: &Value,
    slot_id: &str,
    parse: impl Fn(&[Value]) -> Option<Vec<T>>,
    month: fn(&T) -> &str,
) -> Vec<T> {
    let mut best: Vec<T> = Vec::new();
    for (_, rows) in slot_sheets(bundle, slot_id) {
        if let Some(v) = parse(rows) {
            let newer = match (v.last(), best.last()) {
                (Some(a), Some(b)) => month(a) > month(b),
                (Some(_), None) => true,
                _ => false,
            };
            if newer {
                best = v;
            }
        }
    }
    best
}

fn pl_month(m: &PlMonth) -> &str {
    &m.month
}

fn cash_month(m: &CashMonth) -> &str {
    &m.month
}

fn funnel_month(m: &FunnelMonth) -> &str {
    &m.month
}

fn payroll_of(bundle: &Value) -> PayrollAggregate {
    let sheets = slot_sheets(bundle, "RAW_급여대장");
    // 첫 파일(가장 최근 달)의 '급여대장' 시트를 우선한다.
    let ordered = sheets
        .iter()
        .filter(|(n, _)| *n == "급여대장")
        .chain(sheets.iter().filter(|(n, _)| *n != "급여대장"));
    for (_, rows) in ordered {
        if let Some(p) = parse_payroll(rows) {
            return p;
        }
    }
    PayrollAggregate {
        headcount: 0,
        dept_counts: Vec::new(),
        note: "급여대장 자료 없음".to_string(),
    }
}

fn split_brand_branch(name: &str) -> (String, String) {
    for brand in ["다이트", "리팅"] {
        if let Some(rest) = name.strip_prefix(brand) {
            if !rest.is_empty() {
                return (brand.to_string(), rest.to_string());
            }
        }
    }
    if matches!(name, "대구" | "부산") {
        return ("리팅".to_string(), name.to_string());
    }
    ("기타".to_string(), name.to_string())
}

fn combine_pl(a: &[PlMonth], b: &[PlMonth]) -> Vec<PlMonth> {
    let mut map: BTreeMap<String, PlMonth> = BTreeMap::new();
    for m in a.iter().chain(b.iter()) {
        map.entry(m.month.clone())
            .and_modify(|x| {
                x.revenue += m.revenue;
                x.cogs += m.cogs;
                x.gross_profit += m.gross_profit;
                x.sga += m.sga;
                x.operating_profit += m.operating_profit;
                x.net_income += m.net_income;
            })
            .or_insert_with(|| m.clone());
    }
    let out: Vec<PlMonth> = map
        .into_values()
        .map(|mut m| {
            m.margin_rate = (m.revenue > 0.0).then(|| m.operating_profit / m.revenue);
            m
        })
        .collect();
    tail_months(out)
}

fn slot_statuses(bundle: &Value) -> Vec<SlotStatus> {
    bundle
        .get("slots")
        .and_then(|s| s.as_array())
        .map(|slots| {
            slots
                .iter()
                .map(|s| {
                    let text = |k: &str| {
                        s.get(k)
                            .and_then(|v| v.as_str())
                            .unwrap_or_default()
                            .to_string()
                    };
                    SlotStatus {
                        id: text("id"),
                        label: text("label"),
                        dept: text("dept"),
                        status: text("status"),
                        file_count: s
                            .get("files")
                            .and_then(|f| f.as_array())
                            .map_or(0, |f| f.len()),
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn build_site_report(name: &str, bundle: &Value) -> SiteExecutiveReport {
    let slots = slot_statuses(bundle);
    let total_slots = slots.len();
    let ready_slots = slots.iter().filter(|s| s.status == "ok").count();
    let pl_hospital = best_sheet(bundle, "RAW_병원PL", parse_pl, pl_month);
    let pl_mso = best_sheet(bundle, "RAW_MSOPL", parse_pl, pl_month);
    let (brand, branch) = split_brand_branch(name);
    SiteExecutiveReport {
        id: name.to_string(),
        name: name.to_string(),
        brand,
        branch,
        generated_at: bundle
            .get("generated_at")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        ready_slots,
        total_slots,
        readiness_pct: if total_slots > 0 {
            (ready_slots as f64 / total_slots as f64 * 1000.0).round() / 10.0
        } else {
            0.0
        },
        pl_combined: combine_pl(&pl_hospital, &pl_mso),
        pl_hospital,
        pl_mso,
        cash_hospital: best_sheet(bundle, "RAW_자금_병원", parse_cash, cash_month),
        cash_mso: best_sheet(bundle, "RAW_자금_MSO", parse_cash, cash_month),
        funnel: best_sheet(bundle, "RAW_퍼널", parse_funnel, funnel_month),
        payroll_summary: payroll_of(bundle),
        slots,
    }
}

// ------------------------------------------------------------------ 전사 집계 · 알림

fn eok(v: f64) -> String {
    format!("{:.1}억", v / 1e8)
}

fn pct(v: f64) -> String {
    format!("{:.1}%", v * 100.0)
}

fn build_company(sites: &[SiteExecutiveReport]) -> Vec<CompanyMonthSummary> {
    let mut map: BTreeMap<String, CompanyMonthSummary> = BTreeMap::new();
    fn slot<'a>(
        map: &'a mut BTreeMap<String, CompanyMonthSummary>,
        month: &str,
    ) -> &'a mut CompanyMonthSummary {
        map.entry(month.to_string())
            .or_insert_with(|| CompanyMonthSummary {
                month: month.to_string(),
                hospital_revenue: 0.0,
                mso_revenue: 0.0,
                hospital_operating_profit: 0.0,
                mso_operating_profit: 0.0,
                combined_revenue: 0.0,
                combined_operating_profit: 0.0,
                cash_closing: 0.0,
                funnel_revenue: 0.0,
                funnel_target: 0.0,
                marketing_cost: 0.0,
                sites_reporting: 0,
            })
    }
    for s in sites {
        let mut months_seen: Vec<String> = Vec::new();
        for m in &s.pl_hospital {
            let e = slot(&mut map, &m.month);
            e.hospital_revenue += m.revenue;
            e.hospital_operating_profit += m.operating_profit;
            if !months_seen.contains(&m.month) {
                months_seen.push(m.month.clone());
            }
        }
        for m in &s.pl_mso {
            let e = slot(&mut map, &m.month);
            e.mso_revenue += m.revenue;
            e.mso_operating_profit += m.operating_profit;
        }
        for m in s.cash_hospital.iter().chain(s.cash_mso.iter()) {
            slot(&mut map, &m.month).cash_closing += m.closing;
        }
        for m in &s.funnel {
            let e = slot(&mut map, &m.month);
            e.funnel_revenue += m.total_revenue;
            e.funnel_target += m.target_revenue;
            e.marketing_cost += m.marketing_cost;
        }
        for month in months_seen {
            slot(&mut map, &month).sites_reporting += 1;
        }
    }
    let out: Vec<CompanyMonthSummary> = map
        .into_values()
        .map(|mut m| {
            m.combined_revenue = m.hospital_revenue + m.mso_revenue;
            m.combined_operating_profit = m.hospital_operating_profit + m.mso_operating_profit;
            m
        })
        .collect();
    tail_months(out)
}

fn severity_rank(s: &str) -> u8 {
    match s {
        "high" => 0,
        "medium" => 1,
        _ => 2,
    }
}

fn build_alerts(sites: &[SiteExecutiveReport]) -> Vec<FpaAlert> {
    let mut alerts: Vec<FpaAlert> = Vec::new();
    let mut push = |severity: &str, site: &str, month: &str, rule: &str, message: String| {
        alerts.push(FpaAlert {
            severity: severity.to_string(),
            site: site.to_string(),
            month: month.to_string(),
            rule: rule.to_string(),
            message,
        });
    };
    for s in sites {
        if s.ready_slots < s.total_slots {
            let missing: Vec<&str> = s
                .slots
                .iter()
                .filter(|x| x.status != "ok")
                .take(5)
                .map(|x| x.label.as_str())
                .collect();
            push(
                "medium",
                &s.name,
                "",
                "자료 수집 미완료",
                format!(
                    "수집 {}/{}칸 — 빠진 자료: {}",
                    s.ready_slots,
                    s.total_slots,
                    missing.join(", ")
                ),
            );
        }
        if let Some(last) = s.pl_hospital.last() {
            if last.operating_profit < 0.0 {
                push(
                    "high",
                    &s.name,
                    &last.month,
                    "병원 영업적자",
                    format!("병원 영업이익 {} (적자)", eok(last.operating_profit)),
                );
            }
            if s.pl_hospital.len() >= 2 {
                let prev = &s.pl_hospital[s.pl_hospital.len() - 2];
                if let (Some(a), Some(b)) = (prev.margin_rate, last.margin_rate) {
                    if a - b >= 0.03 {
                        push(
                            "high",
                            &s.name,
                            &last.month,
                            "이익률 하락",
                            format!(
                                "병원 영업이익률 {} → {} ({:+.1}%p)",
                                pct(a),
                                pct(b),
                                (b - a) * 100.0
                            ),
                        );
                    }
                }
            }
        }
        if let Some(last) = s.funnel.last() {
            if let Some(att) = last.target_attainment {
                if att < 0.9 {
                    push(
                        if att < 0.8 { "high" } else { "medium" },
                        &s.name,
                        &last.month,
                        "목표 미달",
                        format!(
                            "목표 달성률 {} (매출 {} / 목표 {})",
                            pct(att),
                            eok(last.total_revenue),
                            eok(last.target_revenue)
                        ),
                    );
                } else if att > 1.15 {
                    push(
                        "info",
                        &s.name,
                        &last.month,
                        "목표 초과",
                        format!(
                            "목표 달성률 {} — 일회성인지 반복 가능한 성장인지 확인",
                            pct(att)
                        ),
                    );
                }
            }
            if let Some(ad) = last.ad_ratio {
                if ad > 0.35 {
                    push(
                        if ad > 0.45 { "high" } else { "medium" },
                        &s.name,
                        &last.month,
                        "광고비 비중",
                        format!("광고비 비중 {} (매출 대비)", pct(ad)),
                    );
                }
            }
        }
        if s.cash_hospital.len() >= 2 {
            let last = &s.cash_hospital[s.cash_hospital.len() - 1];
            let prev = &s.cash_hospital[s.cash_hospital.len() - 2];
            if prev.closing > 0.0 && (prev.closing - last.closing) / prev.closing >= 0.2 {
                push(
                    "high",
                    &s.name,
                    &last.month,
                    "현금 급감",
                    format!(
                        "병원 기말 현금 {} → {} ({:+.1}%)",
                        eok(prev.closing),
                        eok(last.closing),
                        (last.closing - prev.closing) / prev.closing * 100.0
                    ),
                );
            }
        }
    }
    alerts.sort_by(|a, b| {
        severity_rank(&a.severity)
            .cmp(&severity_rank(&b.severity))
            .then_with(|| a.site.cmp(&b.site))
    });
    alerts
}

fn assemble(data_mode: &str, mut sites: Vec<SiteExecutiveReport>) -> FpaSnapshot {
    sites.sort_by(|a, b| {
        let rank = |n: &str| SITE_ORDER.iter().position(|x| *x == n).unwrap_or(usize::MAX);
        rank(&a.name).cmp(&rank(&b.name)).then_with(|| a.name.cmp(&b.name))
    });
    let company_monthly = build_company(&sites);
    let months: Vec<String> = company_monthly.iter().map(|m| m.month.clone()).collect();
    let latest_month = company_monthly
        .iter()
        .rev()
        .find(|m| m.hospital_revenue > 0.0 || m.funnel_revenue > 0.0)
        .map(|m| m.month.clone())
        .or_else(|| months.last().cloned())
        .unwrap_or_default();
    let mut brands: Vec<String> = Vec::new();
    for s in &sites {
        if !brands.contains(&s.brand) {
            brands.push(s.brand.clone());
        }
    }
    let alerts = build_alerts(&sites);
    FpaSnapshot {
        data_mode: data_mode.to_string(),
        generated_at: sites
            .iter()
            .map(|s| s.generated_at.as_str())
            .filter(|g| !g.is_empty())
            .max()
            .unwrap_or_default()
            .to_string(),
        months,
        latest_month,
        brands,
        sites,
        company_monthly,
        alerts,
    }
}

// ------------------------------------------------------------------ 배포본 찾기 · 읽기

fn bundle_dirs_layout_b(root: &Path) -> Vec<(String, PathBuf)> {
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    let bases = [
        root.join("state").join("out").join("사업장"),
        root.join("사업장"),
        root.to_path_buf(),
    ];
    for base in bases {
        let Ok(entries) = fs::read_dir(&base) else {
            continue;
        };
        for e in entries.flatten() {
            let path = e.path().join("최신").join("배포본.json");
            let Some(name) = e.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if path.is_file() && !found.iter().any(|(n, _)| *n == name) {
                found.push((name, path));
            }
        }
    }
    found
}

fn bundle_files_layout_a(root: &Path) -> Vec<(String, PathBuf)> {
    for dir in [root.join("sites"), root.join("data").join("sites")] {
        if !dir.is_dir() {
            continue;
        }
        let mut names: Vec<String> = Vec::new();
        if let Ok(raw) = fs::read(dir.join("index.json")) {
            if let Ok(v) = serde_json::from_slice::<Value>(&raw) {
                if let Some(list) = v.get("sites").and_then(|s| s.as_array()) {
                    names.extend(
                        list.iter()
                            .filter_map(|s| s.get("name").and_then(|n| n.as_str()))
                            .map(str::to_string),
                    );
                }
            }
        }
        if names.is_empty() {
            if let Ok(entries) = fs::read_dir(&dir) {
                for e in entries.flatten() {
                    let p = e.path();
                    if p.extension().and_then(|x| x.to_str()) == Some("json") {
                        if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                            if stem != "index" {
                                names.push(stem.to_string());
                            }
                        }
                    }
                }
            }
        }
        let out: Vec<(String, PathBuf)> = names
            .into_iter()
            .filter(|n| !n.contains('/') && !n.contains('\\') && !n.contains(".."))
            .map(|n| {
                let p = dir.join(format!("{n}.json"));
                (n, p)
            })
            .filter(|(_, p)| p.is_file())
            .collect();
        if !out.is_empty() {
            return out;
        }
    }
    Vec::new()
}

fn read_bundle(canonical_root: &Path, path: &Path) -> Option<Value> {
    let canon = path.canonicalize().ok()?;
    if !canon.starts_with(canonical_root) {
        return None;
    }
    let meta = fs::metadata(&canon).ok()?;
    if !meta.is_file() || meta.len() > MAX_BUNDLE_BYTES {
        return None;
    }
    let raw = fs::read(&canon).ok()?;
    serde_json::from_slice::<Value>(&raw).ok()
}

fn load_live_snapshot(root: &Path) -> Option<FpaSnapshot> {
    let canonical_root = root.canonicalize().ok()?;
    let mut candidates = bundle_dirs_layout_b(&canonical_root);
    if candidates.is_empty() {
        candidates = bundle_files_layout_a(&canonical_root);
    }
    let mut sites: Vec<SiteExecutiveReport> = Vec::new();
    for (name, path) in candidates {
        if let Some(bundle) = read_bundle(&canonical_root, &path) {
            sites.push(build_site_report(&name, &bundle));
        }
    }
    if sites.is_empty() {
        None
    } else {
        Some(assemble("live", sites))
    }
}

/// `FPA_DATA_DIR`에서 실제 배포본을 읽는다. 폴더가 없거나 읽을 수 있는 배포본이 없으면 합성 데이터.
pub fn load_executive_snapshot(fpa_data_dir: Option<&Path>) -> FpaSnapshot {
    fpa_data_dir
        .and_then(load_live_snapshot)
        .unwrap_or_else(build_synthetic_snapshot)
}

// ------------------------------------------------------------------ 합성 데이터

struct SynthSpec {
    name: &'static str,
    scale: f64,
    last_margin_drop: f64,
    last_target_ratio: f64,
    last_ad_ratio: f64,
    cash_drop: bool,
    missing_slots: usize,
}

const SYNTH_MONTHS: [&str; 6] = ["2026-05", "2026-06", "2026-07", "2026-08", "2026-09", "2026-10"];

const SYNTH_SLOTS: [(&str, &str, &str); 10] = [
    ("RAW_병원PL", "병원 손익", "재무실"),
    ("RAW_MSOPL", "MSO 손익", "재무실"),
    ("RAW_자금_병원", "병원 자금수지표", "재무실"),
    ("RAW_자금_MSO", "MSO 자금수지표", "재무실"),
    ("RAW_채권채무", "채권 · 채무 · 차입금", "재무실"),
    ("RAW_퍼널", "퍼널 성과지표", "데이터분석실"),
    ("RAW_목표설정", "목표설정안", "데이터분석실"),
    ("RAW_구매", "구매 사용량", "구매실"),
    ("RAW_급여대장", "급여대장", "인사실"),
    ("RAW_보수표", "보수표", "기획실"),
];

fn ko_month(ym: &str) -> String {
    let (y, m) = ym.split_once('-').unwrap_or((ym, "1"));
    format!("{}년 {}월", y, m.trim_start_matches('0'))
}

fn synth_pl_sheet(title: &str, revenue: &[f64], cogs_ratio: f64, sga_ratio: &[f64]) -> Value {
    let mut head: Vec<Value> = vec![Value::Null, json!("과목")];
    for m in SYNTH_MONTHS {
        head.push(json!(ko_month(m)));
        head.push(json!("(%)"));
    }
    let line = |label: &str, f: &dyn Fn(usize) -> f64| -> Value {
        let mut r: Vec<Value> = vec![Value::Null, json!(label)];
        for i in 0..SYNTH_MONTHS.len() {
            r.push(json!(f(i).round()));
            r.push(json!(0.0));
        }
        Value::Array(r)
    };
    let rev = |i: usize| revenue[i];
    let cogs = |i: usize| revenue[i] * cogs_ratio;
    let gp = |i: usize| rev(i) - cogs(i);
    let sga = |i: usize| revenue[i] * sga_ratio[i];
    let op = |i: usize| gp(i) - sga(i);
    let net = |i: usize| op(i) * 0.85;
    let rows = vec![
        Value::Array(vec![Value::Null, json!(title)]),
        Value::Array(head),
        line("Ⅰ.매출액", &rev),
        line("Ⅱ.매출원가", &cogs),
        line("Ⅲ.매출총이익", &gp),
        line("Ⅳ.판매비와관리비", &sga),
        line("Ⅴ.영업이익", &op),
        line("Ⅹ.당기순이익", &net),
    ];
    json!({ "rows": rows })
}

fn synth_cash_sheet(title: &str, inflow: &[f64], outflow: &[f64], start: f64) -> Value {
    let n = SYNTH_MONTHS.len();
    let mut opening = vec![0.0; n];
    let mut closing = vec![0.0; n];
    let mut bal = start;
    for i in 0..n {
        opening[i] = bal;
        bal += inflow[i] - outflow[i];
        closing[i] = bal;
    }
    let mut head: Vec<Value> = vec![Value::Null, json!("구분")];
    head.extend(SYNTH_MONTHS.iter().map(|m| json!(m)));
    let line = |label: &str, vals: &[f64]| -> Value {
        let mut r: Vec<Value> = vec![Value::Null, json!(label)];
        r.extend(vals.iter().map(|v| json!(v.round())));
        Value::Array(r)
    };
    let rows = vec![
        Value::Array(vec![Value::Null, json!(title)]),
        Value::Null,
        Value::Array(head),
        line("기초잔액", &opening),
        Value::Null,
        line("기말잔액", &closing),
        Value::Null,
        line("입금", inflow),
        line("출금", outflow),
    ];
    json!({ "rows": rows })
}

fn synth_funnel_sheet(revenue: &[f64], target: &[f64], marketing: &[f64], ad: &[f64]) -> Value {
    let mut head: Vec<Value> = vec![Value::Null; 4];
    head.push(json!("지표"));
    head.extend(SYNTH_MONTHS.iter().map(|m| json!(m)));
    let line = |label: &str, vals: &[f64]| -> Value {
        let mut r: Vec<Value> = vec![Value::Null; 4];
        r.push(json!(label));
        r.extend(vals.iter().map(|v| json!(v.round())));
        Value::Array(r)
    };
    let db: Vec<f64> = revenue.iter().map(|r| (r / 1.0e6 * 0.9).round()).collect();
    let call_in: Vec<f64> = db.iter().map(|d| (d * 0.18).round()).collect();
    let call_out: Vec<f64> = db.iter().map(|d| (d * 0.07).round()).collect();
    let rows = vec![
        Value::Null,
        Value::Null,
        Value::Null,
        Value::Null,
        Value::Array(head),
        Value::Null,
        line("총매출", revenue),
        line("총매출 목표", target),
        line("총마케팅비", marketing),
        line("총광고비합계", ad),
        line("총 DB", &db),
        line("콜_인_내원수", &call_in),
        line("콜_아웃_내원수", &call_out),
    ];
    json!({ "rows": rows })
}

fn synth_payroll_sheet(headcount: usize) -> Value {
    let depts = ["상담실", "간호실", "진료실", "경영지원"];
    let mut rows: Vec<Value> = vec![
        Value::Null,
        json!(["NO", "사 번", "성명", "실", "계약연봉"]),
    ];
    for i in 0..headcount {
        rows.push(json!([
            i + 1,
            format!("SYN{:04}", i + 1),
            format!("합성직원{:02}", i + 1),
            depts[i % depts.len()],
            36_000_000 + (i as i64) * 500_000
        ]));
    }
    rows.push(json!(["합계", Value::Null, Value::Null, Value::Null, 0]));
    json!({ "rows": rows })
}

fn synth_bundle(spec: &SynthSpec) -> Value {
    let n = SYNTH_MONTHS.len();
    let growth = |i: usize| spec.scale * (1.0 + 0.03 * i as f64);
    let hospital_rev: Vec<f64> = (0..n).map(growth).collect();
    let mso_rev: Vec<f64> = hospital_rev.iter().map(|r| r * 0.18).collect();
    let sga_h: Vec<f64> = (0..n)
        .map(|i| if i + 1 == n { 0.50 + spec.last_margin_drop } else { 0.50 })
        .collect();
    let sga_m: Vec<f64> = vec![0.55; n];

    let inflow_h: Vec<f64> = hospital_rev.iter().map(|r| r * 0.98).collect();
    let mut outflow_h: Vec<f64> = hospital_rev.iter().map(|r| r * 0.90).collect();
    let start_h = spec.scale * 0.9;
    if spec.cash_drop {
        let mut bal = start_h;
        for i in 0..n - 1 {
            bal += inflow_h[i] - outflow_h[i];
        }
        outflow_h[n - 1] = inflow_h[n - 1] + bal * 0.30;
    }
    let inflow_m: Vec<f64> = mso_rev.iter().map(|r| r * 1.0).collect();
    let outflow_m: Vec<f64> = mso_rev.iter().map(|r| r * 0.85).collect();

    let funnel_rev: Vec<f64> = hospital_rev.iter().map(|r| r * 1.02).collect();
    let funnel_target: Vec<f64> = funnel_rev
        .iter()
        .enumerate()
        .map(|(i, r)| {
            if i + 1 == n {
                r / spec.last_target_ratio
            } else {
                r / 1.01
            }
        })
        .collect();
    let marketing: Vec<f64> = funnel_rev.iter().map(|r| r * 0.22).collect();
    let ad: Vec<f64> = funnel_rev
        .iter()
        .enumerate()
        .map(|(i, r)| if i + 1 == n { r * spec.last_ad_ratio } else { r * 0.2 })
        .collect();

    let sheet_of = |slot: &str| -> Option<(String, Value)> {
        let file = format!("{}_{}.xlsx", spec.name, slot);
        let sheet = match slot {
            "RAW_병원PL" => synth_pl_sheet("합성 병원", &hospital_rev, 0.27, &sga_h),
            "RAW_MSOPL" => synth_pl_sheet("합성 MSO", &mso_rev, 0.0, &sga_m),
            "RAW_자금_병원" => synth_cash_sheet("합성 병원", &inflow_h, &outflow_h, start_h),
            "RAW_자금_MSO" => synth_cash_sheet("합성 MSO", &inflow_m, &outflow_m, spec.scale * 0.3),
            "RAW_퍼널" => synth_funnel_sheet(&funnel_rev, &funnel_target, &marketing, &ad),
            "RAW_급여대장" => synth_payroll_sheet(((spec.scale / 2.0e8) as usize).clamp(8, 40)),
            _ => return None,
        };
        let sheet_name = match slot {
            "RAW_급여대장" => "급여대장",
            "RAW_퍼널" => "대시보드",
            "RAW_병원PL" | "RAW_MSOPL" => "기간별손익",
            _ => "자금수지표",
        };
        Some((file, json!({ "sheets": { sheet_name: sheet } })))
    };

    // 합성 데이터에서 '수집 누락' 알림만 만들고 화면 위젯(손익·자금·퍼널·급여)은 그대로 두기 위해 빠진 칸은 여기서만 고른다.
    const DROPPABLE: [&str; 3] = ["RAW_채권채무", "RAW_목표설정", "RAW_보수표"];
    let mut slots: Vec<Value> = Vec::new();
    let mut files = serde_json::Map::new();
    for (id, label, dept) in SYNTH_SLOTS.iter() {
        let missing = DROPPABLE.iter().take(spec.missing_slots).any(|d| d == id);
        let mut entries: Vec<Value> = Vec::new();
        if !missing {
            if let Some((file, body)) = sheet_of(id) {
                entries.push(json!({ "output_name": file }));
                files.insert(file, body);
            }
        }
        slots.push(json!({
            "id": id, "label": label, "dept": dept,
            "status": if missing { "missing" } else { "ok" },
            "files": entries,
        }));
    }
    json!({
        "schema": 1,
        "kind": "synthetic-demo-bundle",
        "generated_at": "2026-11-05T09:00:00+09:00",
        "slots": slots,
        "files": files,
    })
}

pub fn build_synthetic_snapshot() -> FpaSnapshot {
    let specs = [
        SynthSpec {
            name: "샘플메디컬강남",
            scale: 4.2e9,
            last_margin_drop: 0.0,
            last_target_ratio: 1.04,
            last_ad_ratio: 0.21,
            cash_drop: false,
            missing_slots: 0,
        },
        SynthSpec {
            name: "샘플메디컬대구",
            scale: 2.6e9,
            last_margin_drop: 0.0,
            last_target_ratio: 1.22,
            last_ad_ratio: 0.24,
            cash_drop: false,
            missing_slots: 0,
        },
        SynthSpec {
            name: "샘플웰니스서울",
            scale: 3.1e9,
            last_margin_drop: 0.045,
            last_target_ratio: 0.86,
            last_ad_ratio: 0.2,
            cash_drop: false,
            missing_slots: 0,
        },
        SynthSpec {
            name: "샘플웰니스부산",
            scale: 1.4e9,
            last_margin_drop: 0.0,
            last_target_ratio: 1.0,
            last_ad_ratio: 0.41,
            cash_drop: true,
            missing_slots: 2,
        },
    ];
    let sites: Vec<SiteExecutiveReport> = specs
        .iter()
        .map(|spec| {
            let mut report = build_site_report(spec.name, &synth_bundle(spec));
            let (brand, branch) = if let Some(rest) = spec.name.strip_prefix("샘플메디컬") {
                ("샘플메디컬".to_string(), rest.to_string())
            } else {
                (
                    "샘플웰니스".to_string(),
                    spec.name.trim_start_matches("샘플웰니스").to_string(),
                )
            };
            report.brand = brand;
            report.branch = branch;
            report
        })
        .collect();
    assemble("synthetic", sites)
}

// ------------------------------------------------------------------ 테스트

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &str) -> Value {
        json!(v)
    }

    #[test]
    fn parse_ym_handles_all_header_styles() {
        assert_eq!(parse_ym(&s("2026년 9월")).as_deref(), Some("2026-09"));
        assert_eq!(parse_ym(&s("2026년 09월")).as_deref(), Some("2026-09"));
        assert_eq!(parse_ym(&s("2026_10")).as_deref(), Some("2026-10"));
        assert_eq!(parse_ym(&s("2026-09")).as_deref(), Some("2026-09"));
        assert_eq!(parse_ym(&s("2026.10")).as_deref(), Some("2026-10"));
        assert_eq!(parse_ym(&json!(46296.0)).as_deref(), Some("2026-10"));
        assert_eq!(parse_ym(&json!(45658.0)).as_deref(), Some("2025-01"));
        for bad in ["2026 합계", "(%)", "과목", "2026년 13월", "누적(%)", "", "2026"] {
            assert_eq!(parse_ym(&s(bad)), None, "{bad:?} must not parse");
        }
        assert_eq!(parse_ym(&json!(3602137429.0)), None);
        assert_eq!(parse_ym(&json!(12.0)), None);
        assert_eq!(parse_ym(&Value::Null), None);
    }

    /// 리팅 대구 스타일: `과목` + `2026년 9월` + `(%)` 열, 자금수지는 `2026-09` 문자열.
    fn riting_style_bundle() -> Value {
        let pl = json!({ "rows": [
            [null, "리팅성형외과(대구)"],
            [null, "과목", "2026년 8월", null, "2026년 9월", null, "2026 합계"],
            [null, "Ⅰ.매출액", 1000.0, null, 1200.0, null, 2200.0],
            [null, "Ⅱ.매출원가", 300.0, 0.3, 360.0, 0.3, 660.0],
            [null, "Ⅲ.매출총이익", 700.0, null, 840.0, null, 1540.0],
            [null, "Ⅳ.판매비와관리비", 500.0, null, 600.0, null, 1100.0],
            [null, "Ⅴ.영업이익", 200.0, null, 240.0, null, 440.0],
            [null, "Ⅹ.당기순이익", 150.0, null, 180.0, null, 330.0],
            [null, "영업이익", 999999.0, null, 999999.0]
        ]});
        let cash = json!({ "rows": [
            [null, "리팅성형외과(대구)"],
            [],
            [null, "구분", "2026-08", "2026-09", "2026-10"],
            [null, "기초잔액", 100.0, 150.0, 120.0],
            [null, "증감", 50.0, -30.0, 0.0],
            [null, "기말잔액", 150.0, 120.0, 120.0],
            [null, "입금", 900.0, 800.0, 0.0],
            [null, "출금", 850.0, 830.0, 0.0],
            [null, "입금", 1.0, 1.0, 1.0]
        ]});
        let funnel = json!({ "rows": [
            [],[],[],[],
            [null, null, null, null, "지표", "2026-08", "2026-09"],
            [null, null, null, null, "총매출", 1000.0, 1200.0],
            [null, null, null, null, "총매출 목표", 1000.0, 1000.0],
            [null, null, null, null, "총마케팅비", 200.0, 250.0],
            [null, null, null, null, "총광고비합계", 150.0, 180.0],
            [null, "DB"],
            [null, null, null, null, "인DB", 50.0, 60.0],
            [null, null, null, null, "총 아웃 DB", 10.0, 20.0],
            [null, "내원수"],
            [null, null, null, null, "콜_인_내원수", 30.0, 35.0],
            [null, null, null, null, "콜_아웃_내원수", 5.0, 5.0]
        ]});
        let payroll = json!({ "rows": [
            [null, "리팅(대구) 급여대장"],
            [],
            [null, "NO", "사번", "성명", "주민등록번호", "실", "계약연봉"],
            [null, 1, "RT0001", "김민감", "SYN-RRN-0001", "상담실", 50000000],
            [null, 2, "RT0002", "이비밀", "SYN-RRN-0002", "상담실", 45000000],
            [null, 3, "RT0003", "박개인", "SYN-RRN-0003", "간호실", 40000000],
            [null, "합계", null, null, null, null, 135000000]
        ]});
        json!({
            "generated_at": "2026-11-30T09:46:09+09:00",
            "slots": [
                {"id":"RAW_병원PL","label":"병원 손익","dept":"재무실","status":"ok","files":[{"output_name":"pl.xlsx"}]},
                {"id":"RAW_자금_병원","label":"병원 자금수지표","dept":"재무실","status":"ok","files":[{"output_name":"cash.xlsx"}]},
                {"id":"RAW_퍼널","label":"퍼널","dept":"데이터분석실","status":"ok","files":[{"output_name":"funnel.xlsx"}]},
                {"id":"RAW_급여대장","label":"급여대장","dept":"인사실","status":"ok","files":[{"output_name":"pay.xlsx"}]}
            ],
            "files": {
                "pl.xlsx": {"sheets": {"단기차입금": {"rows": [[null,"단기차입금"]]}, "기간별손익(보고)": pl}},
                "cash.xlsx": {"sheets": {"자금수지표-2026": cash}},
                "funnel.xlsx": {"sheets": {"대시보드": funnel}},
                "pay.xlsx": {"sheets": {"급여대장": payroll}}
            }
        })
    }

    #[test]
    fn riting_style_bundle_parses_pl_cash_funnel_and_headcount() {
        let r = build_site_report("대구", &riting_style_bundle());
        assert_eq!((r.brand.as_str(), r.branch.as_str()), ("리팅", "대구"));
        assert_eq!(r.pl_hospital.len(), 2);
        let sep = r.pl_hospital.last().unwrap();
        assert_eq!(sep.month, "2026-09");
        assert_eq!(sep.revenue, 1200.0);
        assert_eq!(sep.operating_profit, 240.0, "first 영업이익 row wins over memo rows");
        assert!((sep.margin_rate.unwrap() - 0.2).abs() < 1e-9);

        assert_eq!(r.cash_hospital.len(), 2, "months with no inflow/outflow are dropped");
        let c = r.cash_hospital.last().unwrap();
        assert_eq!((c.month.as_str(), c.closing, c.net_change), ("2026-09", 120.0, -30.0));

        assert_eq!(r.funnel.len(), 2);
        let f = r.funnel.last().unwrap();
        assert_eq!(f.total_db, 80.0, "인DB + 총아웃DB when 총DB row is absent");
        assert_eq!(f.visits, 40.0);
        assert!((f.target_attainment.unwrap() - 1.2).abs() < 1e-9);
        assert!((f.ad_ratio.unwrap() - 0.15).abs() < 1e-9);
        assert!((f.cpa.unwrap() - 2.25).abs() < 1e-9);

        assert_eq!(r.payroll_summary.headcount, 3);
        assert_eq!(r.payroll_summary.dept_counts[0].dept, "상담실");
        assert_eq!(r.payroll_summary.dept_counts[0].count, 2);
        assert_eq!((r.ready_slots, r.total_slots), (4, 4));
    }

    /// 다이트 스타일: `과 목` + `2026_10` + `(%)`, 자금수지는 엑셀 일련번호, 아래쪽 PE/메모 중복 행.
    fn dite_style_bundle() -> Value {
        let pl = json!({ "rows": [
            [null, "다이트한의원(창원)"],
            [],
            [null, "과 목", "2026_09", "(%)", "2026_10", "(%)", "2026 합계", "(%)"],
            ["매출", "Ⅰ.매출액", 500.0, 1.0, 600.0, 1.0, 1100.0, 1.0],
            [null, "Ⅱ. 매출원가", 100.0, 0.2, 120.0, 0.2, 220.0, 0.2],
            [null, "Ⅲ.매출총이익", 400.0, null, 480.0, null, 880.0, null],
            [null, "Ⅳ.판매비와관리비", 300.0, null, 350.0, null, 650.0, null],
            [null, "Ⅴ.영업이익", 100.0, null, 130.0, null, 230.0, null],
            [null, "Ⅹ. 당기순이익", 80.0, null, 100.0, null, 180.0, null],
            ["PE매출액", "PE매출액", 7.0, null, 7.0],
            [null, "영업이익", 1.0, null, 1.0]
        ]});
        let cash = json!({ "rows": [
            [null, "다이트한의원(창원)"],
            [],
            [null, "구분", null, null, 46266.0, 46296.0, 46327.0],
            [null, "기초잔액", null, null, 100.0, 110.0, 105.0],
            [null, "증감", null, null, 10.0, -5.0, 0.0],
            [null, "기말잔액", null, null, 110.0, 105.0, 105.0],
            [null, "입금", null, null, 700.0, 650.0, 0.0],
            [null, "출금", null, null, 690.0, 655.0, 0.0]
        ]});
        json!({
            "generated_at": "2026-11-30T09:46:25+09:00",
            "slots": [
                {"id":"RAW_병원PL","label":"병원 손익","dept":"재무실","status":"ok","files":[{"output_name":"pl.xlsx"}]},
                {"id":"RAW_자금_병원","label":"병원 자금수지표","dept":"재무실","status":"ok","files":[{"output_name":"cash.xlsx"}]}
            ],
            "files": {
                "pl.xlsx": {"sheets": {"기간별손익": pl, "미지급금": {"rows": [[null,"미 지 급 금 명 세 서"],[null, 46326.0]]}}},
                "cash.xlsx": {"sheets": {"자금수지표": cash}}
            }
        })
    }

    #[test]
    fn dite_style_bundle_parses_underscore_months_and_excel_serials() {
        let r = build_site_report("다이트창원", &dite_style_bundle());
        assert_eq!((r.brand.as_str(), r.branch.as_str()), ("다이트", "창원"));
        assert_eq!(r.pl_hospital.len(), 2);
        let oct = r.pl_hospital.last().unwrap();
        assert_eq!((oct.month.as_str(), oct.revenue, oct.cogs), ("2026-10", 600.0, 120.0));
        assert_eq!(oct.operating_profit, 130.0, "PE/memo rows at the bottom must not overwrite");
        assert_eq!(r.cash_hospital.len(), 2);
        assert_eq!(r.cash_hospital[0].month, "2026-09");
        assert_eq!(r.cash_hospital[1].month, "2026-10");
        assert_eq!(r.cash_hospital[1].closing, 105.0);
        assert!(r.funnel.is_empty() && r.cash_mso.is_empty());
    }

    #[test]
    fn busan_style_bundle_without_pl_degrades_gracefully_and_alerts() {
        let bundle = json!({
            "generated_at": "2026-11-20T18:00:19+09:00",
            "slots": [
                {"id":"RAW_병원PL","label":"병원 손익","dept":"재무실","status":"ok","files":[{"output_name":"loans.xlsx"}]},
                {"id":"RAW_MSOPL","label":"MSO 손익","dept":"재무실","status":"missing","files":[]},
                {"id":"RAW_자금_MSO","label":"MSO 자금수지표","dept":"재무실","status":"missing","files":[]}
            ],
            "files": { "loans.xlsx": {"sheets": {"단기차입금": {"rows": [
                [null, "단 기 차 입 금 명 세 서"], [], [], [], [],
                [null, "과   목", "거래처", "원금", "차입일"]
            ]}}}}
        });
        let r = build_site_report("부산", &bundle);
        assert!(r.pl_hospital.is_empty() && r.pl_mso.is_empty() && r.pl_combined.is_empty());
        assert!(r.cash_hospital.is_empty() && r.cash_mso.is_empty() && r.funnel.is_empty());
        assert_eq!((r.ready_slots, r.total_slots), (1, 3));
        assert_eq!(r.payroll_summary.headcount, 0);
        let alerts = build_alerts(&[r]);
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].rule, "자료 수집 미완료");
        assert!(alerts[0].message.contains("MSO 손익"));
    }

    #[test]
    fn payroll_privacy_sentinels_never_reach_the_snapshot_json() {
        let mut bundle = riting_style_bundle();
        bundle["files"]["pay.xlsx"]["sheets"]["급여대장"]["rows"] = json!([
            [null, "NO", "사 번", "성명", "주민등록번호", "실", "계약연봉"],
            [null, 1, "EMP99999", "홍길동비밀이름", "SYN-RRN-9001", "상담실", 123456789],
            [null, 2, "EMP88888", "김둘째비밀", "SYN-RRN-9002", "간호실", 987654321]
        ]);
        let snapshot = assemble("live", vec![build_site_report("대구", &bundle)]);
        let json_text = serde_json::to_string(&snapshot).expect("snapshot serializes");
        for secret in [
            "홍길동비밀이름",
            "김둘째비밀",
            "EMP99999",
            "EMP88888",
            "SYN-RRN-9001",
            "123456789",
            "987654321",
        ] {
            assert!(!json_text.contains(secret), "leaked {secret}");
        }
        assert_eq!(snapshot.sites[0].payroll_summary.headcount, 2);
        assert!(json_text.contains("부서 합계만 집계"));
    }

    #[test]
    fn synthetic_snapshot_exercises_every_widget() {
        let snap = build_synthetic_snapshot();
        assert_eq!(snap.data_mode, "synthetic");
        assert_eq!(snap.sites.len(), 4);
        assert_eq!(snap.brands, vec!["샘플메디컬".to_string(), "샘플웰니스".to_string()]);
        assert_eq!(snap.latest_month, "2026-10");
        assert_eq!(snap.months.len(), 6);
        for s in &snap.sites {
            assert_eq!(s.pl_hospital.len(), 6, "{}", s.name);
            assert_eq!(s.pl_mso.len(), 6, "{}", s.name);
            assert_eq!(s.pl_combined.len(), 6, "{}", s.name);
            assert_eq!(s.cash_hospital.len(), 6, "{}", s.name);
            assert_eq!(s.funnel.len(), 6, "{}", s.name);
            assert!(s.payroll_summary.headcount >= 8, "{}", s.name);
        }
        let busan = snap.sites.iter().find(|s| s.name == "샘플웰니스부산").unwrap();
        assert_eq!((busan.ready_slots, busan.total_slots), (8, 10));
        let rules: Vec<&str> = snap.alerts.iter().map(|a| a.rule.as_str()).collect();
        for expected in ["자료 수집 미완료", "이익률 하락", "목표 미달", "목표 초과", "광고비 비중", "현금 급감"] {
            assert!(rules.contains(&expected), "missing alert {expected}: {rules:?}");
        }
        assert_eq!(snap.alerts[0].severity, "high", "alerts are sorted by severity");
        let company = snap.company_monthly.last().unwrap();
        assert!(company.combined_revenue > company.hospital_revenue);
        assert_eq!(company.sites_reporting, 4);
    }

    #[test]
    fn loader_reads_layout_b_and_falls_back_to_synthetic() {
        let base = std::env::temp_dir().join(format!("moa-fpa-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let dir = base.join("state/out/사업장/대구/최신");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("배포본.json"),
            serde_json::to_vec(&riting_style_bundle()).unwrap(),
        )
        .unwrap();
        let live = load_executive_snapshot(Some(&base));
        assert_eq!(live.data_mode, "live");
        assert_eq!(live.sites.len(), 1);
        assert_eq!(live.sites[0].name, "대구");

        let empty = base.join("empty");
        fs::create_dir_all(&empty).unwrap();
        assert_eq!(load_executive_snapshot(Some(&empty)).data_mode, "synthetic");
        assert_eq!(load_executive_snapshot(None).data_mode, "synthetic");
        assert_eq!(
            load_executive_snapshot(Some(&base.join("does-not-exist"))).data_mode,
            "synthetic"
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn loader_reads_layout_a_sites_index() {
        let base = std::env::temp_dir().join(format!("moa-fpa-test-a-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let sites = base.join("sites");
        fs::create_dir_all(&sites).unwrap();
        fs::write(
            sites.join("index.json"),
            r#"{"sites":[{"name":"다이트창원"},{"name":"../evil"}]}"#.as_bytes(),
        )
        .unwrap();
        fs::write(
            sites.join("다이트창원.json"),
            serde_json::to_vec(&dite_style_bundle()).unwrap(),
        )
        .unwrap();
        let live = load_executive_snapshot(Some(&base));
        assert_eq!(live.data_mode, "live");
        assert_eq!(live.sites.len(), 1);
        assert_eq!(live.sites[0].branch, "창원");
        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn loader_ignores_symlink_escaping_the_data_dir() {
        let base = std::env::temp_dir().join(format!("moa-fpa-test-s-{}", std::process::id()));
        let outside = std::env::temp_dir().join(format!("moa-fpa-outside-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let _ = fs::remove_dir_all(&outside);
        fs::create_dir_all(&outside).unwrap();
        fs::write(
            outside.join("배포본.json"),
            serde_json::to_vec(&riting_style_bundle()).unwrap(),
        )
        .unwrap();
        let dir = base.join("state/out/사업장/대구");
        fs::create_dir_all(&dir).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("최신")).unwrap();
        assert_eq!(load_executive_snapshot(Some(&base)).data_mode, "synthetic");
        let _ = fs::remove_dir_all(&base);
        let _ = fs::remove_dir_all(&outside);
    }

    /// 화면 점검용(평소에는 건너뜀): `FPA_DUMP_SYNTH=<경로> cargo test dump_synthetic -- --ignored`
    #[test]
    #[ignore]
    fn dump_synthetic_snapshot_for_ui_check() {
        let path = std::env::var("FPA_DUMP_SYNTH").expect("FPA_DUMP_SYNTH 경로가 필요합니다");
        fs::write(path, serde_json::to_vec(&build_synthetic_snapshot()).unwrap()).unwrap();
    }
}

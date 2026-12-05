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

use std::collections::{BTreeMap, HashMap, HashSet};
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

// ------------------------------------------------------------------ 6개월 추정손익용 정제 배포본
//
// 브라우저에서 6개월 추정(`fpa-calc.js`)을 돌리려면 손익·자금·채권채무·퍼널·보수표 시트가 필요하다.
// 하지만 급여대장의 개인 정보(성명·사번·주민등록번호·개인 급여)와 차입금 명세의 보증인·사업자번호는
// 절대 브라우저로 나가면 안 된다. 그래서 서버가 먼저
//   - 급여대장은 합계 행의 금액과 재직 인원만 뽑아 `payroll_aggregate` 로 바꾸고 시트 행은 버리며
//   - 외상매출금·미지급금·차입금 명세는 필요한 5칸(과목·거래처·만기일·감소·잔액)만 남기고 개인 이름은 가리고
//   - 구매 사용량 같은 계산에 안 쓰는 시트는 비운다.

/// 급여대장 합계. 개인 정보 없이 합계 행의 금액(백만원)과 재직 인원만 담는다.
#[derive(Debug, Clone, Serialize, Default, PartialEq)]
pub struct PayrollTotals {
    pub ok: bool,
    pub total: f64,
    pub counsel: f64,
    pub doctor: f64,
    pub bonus: f64,
    pub ot: f64,
    pub fixed: f64,
    pub heads: usize,
}

const COUNSEL_PREFIX: [&str; 9] = [
    "신규매출",
    "재방문",
    "실장기여",
    "워크인",
    "제품판매",
    "매출",
    "소개",
    "소개매출",
    "목표달성",
];
const OT_KEYS: [&str; 11] = [
    "OT",
    "OT수당",
    "특근수당",
    "숙직수당",
    "응급수당",
    "응급수술수당",
    "목표달성포상",
    "우수사원포상",
    "특별포상",
    "연차수당",
    "기타수당",
];
const CORP_KEYWORDS: [&str; 60] = [
    "은행", "캐피탈", "신협", "새마을", "약품", "주식회사", "(주)", "㈜", "테크랩스", "다이트", "리팅",
    "카드", "메타", "하나", "신한", "국민", "우리", "기업", "농협", "수협", "보증", "금융", "리스",
    "클라우드", "플란", "푸드", "위펀", "약국", "의원", "병원", "한의원", "허브", "메디카", "센타",
    "센터", "소프트", "솔루션", "바이오", "울쎄라", "슈링크", "버츄", "LMD", "RF", "법인", "세무",
    "회계", "노무", "공사", "공단", "본점", "지점", "상사", "산업", "물산", "유통",
    "제약", "의료", "랩", "코리아", "그룹",
];

fn strict_num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64().filter(|x| x.is_finite()),
        _ => None,
    }
}

fn norm_str(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

/// 급여대장 한 시트에서 합계 행의 금액과 재직 인원만 뽑는다. 개인 행은 읽어도 어디에도 담지 않는다.
/// 리팅: 머리글 아래 `합계` 행 · 다이트: 머리글 바로 위의 이름 없는 합계 행 · 둘 다 없으면 번호 있는 행의 합.
pub fn extract_payroll_totals(rows: &[Value]) -> PayrollTotals {
    let scan = rows.len().min(20);
    let mut hr: Option<usize> = None;
    for r in 0..scan {
        let hit = (0..row_len(rows, r)).any(|c| {
            let n = norm(cell(rows, r, c));
            n == "지급합계" || n == "급여합계"
        });
        if hit {
            hr = Some(r);
            break;
        }
    }
    let Some(hr) = hr else {
        return PayrollTotals::default();
    };
    // 같은 이름이 둘이면 뒤쪽 칸이 이긴다(원본 calc.js 와 같다).
    let mut cols: HashMap<String, usize> = HashMap::new();
    for c in 0..row_len(rows, hr) {
        let k = norm(cell(rows, hr, c));
        if !k.is_empty() {
            cols.insert(k, c);
        }
    }
    let Some(pay_col) = cols
        .get("지급합계")
        .or_else(|| cols.get("급여합계"))
        .copied()
    else {
        return PayrollTotals::default();
    };
    let no_col = cols.get("NO").copied().unwrap_or(1);
    let is_total_label = |r: usize| {
        (0..row_len(rows, r).min(15)).any(|c| {
            let n = norm(cell(rows, r, c));
            n == "합계" || n == "총계"
        })
    };
    let mut tot_row = (0..rows.len()).find(|&i| i < hr + 3 && is_total_label(i));
    if tot_row.is_none() && hr > 0 {
        let r = hr - 1;
        if strict_num(cell(rows, r, pay_col)).is_some_and(|v| v > 0.0)
            && strict_num(cell(rows, r, no_col)).is_none()
        {
            tot_row = Some(r);
        }
    }
    let emp_rows: Vec<usize> = (hr + 1..rows.len())
        .filter(|&r| {
            strict_num(cell(rows, r, no_col)).is_some()
                && strict_num(cell(rows, r, pay_col)).is_some()
        })
        .collect();
    let val = |col: usize| -> f64 {
        match tot_row {
            Some(t) => strict_num(cell(rows, t, col)).unwrap_or(0.0) / 1.0e6,
            None => {
                emp_rows
                    .iter()
                    .map(|&r| strict_num(cell(rows, r, col)).unwrap_or(0.0))
                    .sum::<f64>()
                    / 1.0e6
            }
        }
    };
    let by_name = |k: &str| cols.get(k).map(|&c| val(c)).unwrap_or(0.0);
    let pick = |pred: &dyn Fn(&str) -> bool| -> f64 {
        cols.iter()
            .filter(|(k, _)| pred(k.as_str()))
            .map(|(_, &c)| val(c))
            .sum()
    };
    let total = val(pay_col);
    let counsel = pick(&|k| {
        k.strip_suffix("인센티브")
            .is_some_and(|p| COUNSEL_PREFIX.contains(&p))
    });
    let doctor = pick(&|k| k.starts_with("의료진") && k.ends_with("인센티브"));
    let bonus = by_name("상여") + by_name("PS상여");
    let ot = pick(&|k| OT_KEYS.contains(&k));
    let fixed = total - counsel - doctor - bonus - ot;
    let out_col = cols
        .get("퇴사일")
        .or_else(|| cols.get("퇴사일자"))
        .copied();
    let heads = emp_rows
        .iter()
        .filter(|&&r| {
            out_col.is_none_or(|oc| match cell(rows, r, oc) {
                Value::Null => true,
                Value::String(s) => s.trim().is_empty(),
                _ => false,
            })
        })
        .count();
    PayrollTotals {
        ok: total > 0.0,
        total,
        counsel,
        doctor,
        bonus,
        ot,
        fixed,
        heads,
    }
}

fn is_hangul_syllable(c: char) -> bool {
    ('\u{AC00}'..='\u{D7A3}').contains(&c)
}

/// 괄호 안 내용을 정리한다. `(주)` 와 숫자만 든 괄호는 두고, 한글이 든 괄호(사람 이름 · 메모)는 통째로 버린다.
fn scrub_parens(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '(' || c == '（' {
            if let Some(rel) = chars[i + 1..].iter().position(|&x| x == ')' || x == '）') {
                let inner: String = chars[i + 1..i + 1 + rel].iter().collect();
                let keep = inner.trim() == "주" || !inner.chars().any(is_hangul_syllable);
                if keep {
                    out.push('(');
                    out.push_str(&inner);
                    out.push(')');
                }
                i += rel + 2;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

/// `국민카드 1234_홍길동` 처럼 `_` 뒤에 붙은 이름을 떼고, 한글이 든 괄호를 버린다.
fn scrub_counterparty(s: &str) -> String {
    let mut t = s.trim().to_string();
    if let Some(i) = t.rfind('_') {
        if t[i + 1..].chars().any(is_hangul_syllable) {
            t.truncate(i);
        }
    }
    scrub_parens(&t).trim().to_string()
}

/// 공백 · 숫자 없이 한글 2~4글자만으로 된 말.
fn is_pure_hangul_word(s: &str) -> bool {
    let n = s.chars().count();
    (2..=4).contains(&n) && s.chars().all(is_hangul_syllable)
}

const PERSON_TITLES: [&str; 11] = [
    "대표", "전무", "상무", "이사", "원장", "부장", "팀장", "실장", "과장", "차장", "본부장",
];
/// 짧은 한글 낱말이 사람 이름이 아니라 법인 · 금융기관으로 보이게 하는 끝말.
const ORG_SUFFIXES: [&str; 24] = [
    "은행", "캐피탈", "카드", "금융", "증권", "보험", "약품", "약국", "의원", "병원", "센터", "센타", "공사", "공단", "랩", "랩스", "푸드",
    "제약", "상사", "물산", "유통", "솔루션", "소프트", "클라우드",
];

/// 거래처 이름 정리. 사람 이름 꼴(2~4글자 한글 · 직함이 붙은 글)은 `개인/기타` 로 가린다.
/// `deny_default` 이면 법인·금융기관 낱말이 없는 이름도 `기타 거래처` 로 바꾼다(거래처 칸). 과목 칸은 `false`.
fn mask_counterparty(s: &str, deny_default: bool) -> String {
    let t = s.trim();
    if t.is_empty() || t.contains("합계") {
        return t.to_string();
    }
    let scrubbed = scrub_counterparty(t);
    if scrubbed.is_empty() || PERSON_TITLES.iter().any(|k| scrubbed.contains(k)) {
        return "개인/기타".to_string();
    }
    let parts: Vec<&str> = scrubbed.split(',').map(str::trim).collect();
    if parts.iter().all(|p| is_pure_hangul_word(p)) {
        let org = parts.len() == 1 && ORG_SUFFIXES.iter().any(|k| parts[0].ends_with(k));
        return if org { scrubbed } else { "개인/기타".to_string() };
    }
    if !deny_default || CORP_KEYWORDS.iter().any(|k| scrubbed.contains(k)) {
        return scrubbed;
    }
    "기타 거래처".to_string()
}

fn mask_cell(v: &Value, deny_default: bool) -> Value {
    match v {
        Value::String(s) => Value::String(mask_counterparty(s, deny_default)),
        other => other.clone(),
    }
}

/// 외상매출금·미지급금·차입금 명세에서 과목·거래처·만기일·감소·잔액 5칸만 남긴다.
/// 사업자번호·담보/지급보증·비고는 버리고, 합계 행에서 멈춘다.
pub fn sanitize_ledger_rows(rows: &[Value]) -> Vec<Value> {
    let scan = rows.len().min(12);
    let mut hdr: Option<usize> = None;
    for r in 0..scan {
        if (0..row_len(rows, r)).any(|c| norm(cell(rows, r, c)) == "잔액") {
            hdr = Some(r);
            break;
        }
    }
    let Some(h) = hdr else {
        return Vec::new();
    };
    let find = |names: &[&str]| -> Option<usize> {
        (0..row_len(rows, h)).find(|&c| names.contains(&norm(cell(rows, h, c)).as_str()))
    };
    let c_sub = find(&["과목"]);
    let c_name = find(&["거래처", "거래처명"]);
    let c_due = find(&["만기일"]);
    let c_dec = find(&["감소"]);
    let c_bal = find(&["잔액"]);
    let get = |r: usize, c: Option<usize>| -> Value {
        c.map(|c| cell(rows, r, c).clone()).unwrap_or(Value::Null)
    };
    let label_span = c_name.unwrap_or(1).max(c_sub.unwrap_or(0)) + 1;
    let mut out: Vec<Value> = vec![json!(["과목", "거래처", "만기일", "감소", "잔액"])];
    for r in h + 1..rows.len() {
        let is_total = (0..label_span.min(row_len(rows, r)))
            .any(|c| norm(cell(rows, r, c)).contains("합계"));
        if is_total {
            out.push(json!([Value::Null, "합계", Value::Null, Value::Null, get(r, c_bal)]));
            break;
        }
        let bal = get(r, c_bal);
        if strict_num(&bal).is_none() {
            continue;
        }
        out.push(Value::Array(vec![
            mask_cell(&get(r, c_sub), false),
            mask_cell(&get(r, c_name), true),
            get(r, c_due),
            get(r, c_dec),
            bal,
        ]));
    }
    out
}

fn is_ledger_sheet(name: &str) -> bool {
    let n = norm_str(name);
    ["외상매출금", "미지급금", "차입금"]
        .iter()
        .any(|k| n.contains(k))
}

fn is_payroll_like_sheet(name: &str) -> bool {
    let n = norm_str(name);
    n.contains("급여") || n.contains("인센티브") || n.contains("상여")
}

/// 손익·자금·퍼널·보수표 같은 시트 행 정리. 월별 숫자 오른쪽(7번째 칸부터)에 있는 한글 메모(비고 · 담당자 이름 등)는 버린다.
/// 윗 4줄(제목 · 머리글)과 앞 6칸(계정 이름)은 그대로 둔다. 월 머리글(`2026_10`)과 짧은 영문 표시(`(%)` · `#REF!`)는 남긴다.
fn scrub_sheet_rows(rows: &[Value]) -> Vec<Value> {
    rows.iter()
        .enumerate()
        .map(|(i, row)| match row {
            Value::Array(a) => {
                let mut v: Vec<Value> = a
                    .iter()
                    .enumerate()
                    .map(|(j, c)| match c {
                        Value::String(t) if i >= 4 && j >= 6 && !keep_far_text(t) => Value::Null,
                        other => other.clone(),
                    })
                    .collect();
                while matches!(v.last(), Some(Value::Null)) {
                    v.pop();
                }
                Value::Array(v)
            }
            other => other.clone(),
        })
        .collect()
}

fn keep_far_text(s: &str) -> bool {
    parse_ym_str(s).is_some() || (s.len() <= 12 && s.chars().all(|c| c.is_ascii()))
}

fn text_field(v: &Value, k: &str) -> Value {
    match v.get(k) {
        Some(Value::String(s)) => Value::String(s.clone()),
        _ => Value::Null,
    }
}

/// 원본 배포본에서 6개월 추정에 필요한 것만 남긴 사본을 만든다. 허용 목록 방식이라 모르는 필드는 모두 버린다.
pub fn sanitize_bundle_for_projection(site: &str, raw: &Value) -> Value {
    let raw_files = raw.get("files").and_then(|f| f.as_object());
    let mut slots_out: Vec<Value> = Vec::new();
    let mut payroll_names: HashSet<String> = HashSet::new();
    let mut other_names: HashSet<String> = HashSet::new();
    let mut purchase_names: HashSet<String> = HashSet::new();
    let mut order: Vec<String> = Vec::new();
    for slot in raw
        .get("slots")
        .and_then(|s| s.as_array())
        .into_iter()
        .flatten()
    {
        let id = slot.get("id").and_then(|v| v.as_str()).unwrap_or_default();
        let mut files_meta: Vec<Value> = Vec::new();
        for f in slot
            .get("files")
            .and_then(|f| f.as_array())
            .into_iter()
            .flatten()
        {
            let Some(out_name) = f.get("output_name").and_then(|v| v.as_str()) else {
                continue;
            };
            if id == "RAW_급여대장" {
                payroll_names.insert(out_name.to_string());
            } else if id.starts_with("RAW_구매") || id == "RAW_목표설정" {
                purchase_names.insert(out_name.to_string());
            } else {
                other_names.insert(out_name.to_string());
            }
            if !order.iter().any(|n| n == out_name) {
                order.push(out_name.to_string());
            }
            let sheets: Vec<Value> = f
                .get("sheets")
                .and_then(|s| s.as_array())
                .map(|a| {
                    a.iter()
                        .filter(|x| x.is_string())
                        .filter(|x| {
                            x.as_str()
                                .is_some_and(|n| id != "RAW_급여대장" || !is_payroll_like_sheet(n) || n == "급여대장")
                        })
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            files_meta.push(json!({
                "output_name": out_name,
                "source_name": text_field(f, "source_name"),
                "pattern": text_field(f, "pattern"),
                "sheets": sheets,
            }));
        }
        slots_out.push(json!({
            "id": id,
            "label": text_field(slot, "label"),
            "dept": text_field(slot, "dept"),
            "period": text_field(slot, "period"),
            "status": text_field(slot, "status"),
            "files": files_meta,
        }));
    }

    let mut files_out = serde_json::Map::new();
    for name in &order {
        let Some(file) = raw_files.and_then(|m| m.get(name)) else {
            continue;
        };
        let sheets = file.get("sheets").and_then(|s| s.as_object());
        let is_payroll = payroll_names.contains(name);
        let purchase_only = purchase_names.contains(name) && !other_names.contains(name);
        let mut entry = serde_json::Map::new();
        if is_payroll {
            let mut best = PayrollTotals::default();
            for (sn, sh) in sheets.into_iter().flatten() {
                if !norm_str(sn).contains("급여대장") {
                    continue;
                }
                if let Some(rows) = sh.get("rows").and_then(|r| r.as_array()) {
                    let t = extract_payroll_totals(rows);
                    if t.ok {
                        best = t;
                        break;
                    }
                }
            }
            entry.insert(
                "payroll_aggregate".to_string(),
                serde_json::to_value(best).unwrap_or(Value::Null),
            );
            entry.insert("sheets".to_string(), json!({}));
        } else {
            let mut sheets_map = serde_json::Map::new();
            if !purchase_only {
                for (sn, sh) in sheets.into_iter().flatten() {
                    if is_payroll_like_sheet(sn) {
                        continue;
                    }
                    let Some(rows) = sh.get("rows").and_then(|r| r.as_array()) else {
                        continue;
                    };
                    let rows_out: Vec<Value> = if is_ledger_sheet(sn) {
                        sanitize_ledger_rows(rows)
                    } else {
                        scrub_sheet_rows(rows)
                    };
                    sheets_map.insert(sn.clone(), json!({ "rows": rows_out }));
                }
            }
            entry.insert("sheets".to_string(), Value::Object(sheets_map));
        }
        files_out.insert(name.clone(), Value::Object(entry));
    }
    json!({
        "site": site,
        "generated_at": text_field(raw, "generated_at"),
        "slots": slots_out,
        "files": Value::Object(files_out),
    })
}

fn valid_site_name(site: &str) -> bool {
    !site.is_empty()
        && site.chars().count() <= 64
        && !site.contains(['/', '\\', '\0'])
        && !site.contains("..")
}

/// `GET /fpa/api/bundle/{site}` 가 돌려줄 정제 배포본. 실제 자료가 없으면 합성 배포본,
/// 실제 자료가 있는데 그 사업장이 없으면 `None`(404).
pub fn load_sanitized_bundle(fpa_data_dir: Option<&Path>, site: &str) -> Option<Value> {
    if !valid_site_name(site) {
        return None;
    }
    if let Some(root) = fpa_data_dir {
        if let Ok(canon) = root.canonicalize() {
            let mut candidates = bundle_dirs_layout_b(&canon);
            if candidates.is_empty() {
                candidates = bundle_files_layout_a(&canon);
            }
            if !candidates.is_empty() {
                let (_, path) = candidates.into_iter().find(|(n, _)| n == site)?;
                let bundle = read_bundle(&canon, &path)?;
                let mut out = sanitize_bundle_for_projection(site, &bundle);
                out["data_mode"] = json!("live");
                return Some(out);
            }
        }
    }
    synth_projection_bundle(site)
}

// ------------------------------------------------------------------ 합성 6개월 추정 배포본

struct ProjSpec {
    name: &'static str,
    scale: f64,
}

const PROJ_SPECS: [ProjSpec; 8] = [
    ProjSpec { name: "대구", scale: 7.0e8 },
    ProjSpec { name: "부산", scale: 2.8e8 },
    ProjSpec { name: "다이트강남", scale: 1.1e9 },
    ProjSpec { name: "다이트창원", scale: 3.6e8 },
    ProjSpec { name: "샘플메디컬강남", scale: 1.0e9 },
    ProjSpec { name: "샘플메디컬대구", scale: 6.0e8 },
    ProjSpec { name: "샘플웰니스서울", scale: 7.5e8 },
    ProjSpec { name: "샘플웰니스부산", scale: 3.3e8 },
];
const PROJ_HIST: usize = 24;
const PROJ_COLS: usize = 27;

fn proj_ym(i: usize) -> (i32, u32) {
    let t = 2024 * 12 + 9 + i as i32;
    (t / 12, (t % 12 + 1) as u32)
}

fn proj_dash(i: usize) -> String {
    let (y, m) = proj_ym(i);
    format!("{y:04}-{m:02}")
}

fn mrow(cat: Option<&str>, label: &str, vals: &[f64]) -> Value {
    let mut r: Vec<Value> = vec![cat.map_or(Value::Null, |c| json!(c)), json!(label)];
    r.extend(vals.iter().map(|v| json!(v.round())));
    Value::Array(r)
}

fn month_header(first: &str, second: &str, n: usize, korean: bool) -> Value {
    let mut r: Vec<Value> = vec![Value::Null, json!(first)];
    if !second.is_empty() {
        r.push(json!(second));
    }
    for i in 0..n {
        if korean {
            let (y, m) = proj_ym(i);
            r.push(json!(format!("{y}년 {m}월")));
        } else {
            r.push(json!(proj_dash(i)));
        }
    }
    Value::Array(r)
}

fn synth_payroll_raw(heads: usize, scale: f64, with_bonus: bool) -> Value {
    let depts = ["상담실", "간호실", "진료실", "경영지원"];
    let header = json!([
        "NO", "사번", "성명", "실", "계약연봉", "신규매출인센티브", "재방문인센티브",
        "의료진매출인센티브", "상여", "OT", "지급합계", "퇴사일"
    ]);
    let mut emp: Vec<Vec<f64>> = Vec::new();
    for i in 0..heads {
        let base = 3.4e6 + (i as f64) * 4.0e4;
        let inc1 = if i % 4 == 0 { scale * 0.012 } else { 0.0 };
        let inc2 = if i % 4 == 0 { scale * 0.004 } else { 0.0 };
        let doc = if i % 9 == 0 { scale * 0.01 } else { 0.0 };
        let bonus = if with_bonus { 8.0e5 } else { 0.0 };
        let ot = 2.5e5;
        let pay = base + inc1 + inc2 + doc + bonus + ot;
        emp.push(vec![base, inc1, inc2, doc, bonus, ot, pay]);
    }
    let sum = |k: usize| emp.iter().map(|e| e[k]).sum::<f64>();
    let mut rows: Vec<Value> = vec![
        Value::Null,
        header,
        json!([
            "합계", Value::Null, Value::Null, Value::Null, Value::Null,
            sum(1).round(), sum(2).round(), sum(3).round(), sum(4).round(), sum(5).round(), sum(6).round()
        ]),
    ];
    for (i, e) in emp.iter().enumerate() {
        rows.push(json!([
            i + 1,
            format!("SYN{:04}", i + 1),
            format!("합성직원{:02}", i + 1),
            depts[i % depts.len()],
            36_000_000 + (i as i64) * 500_000,
            e[1].round(), e[2].round(), e[3].round(), e[4].round(), e[5].round(), e[6].round(),
            Value::Null
        ]));
    }
    json!({ "rows": rows })
}

fn synth_projection_raw(spec: &ProjSpec) -> Value {
    let n = PROJ_HIST;
    let sc = spec.scale / 7.0e8;
    let mk = |f: &dyn Fn(usize) -> f64| -> Vec<f64> { (0..n).map(|i| f(i).round()).collect() };
    let med = mk(&|i| {
        let (_, m) = proj_ym(i);
        let season = 1.0 + 0.07 * ((m as f64 - 3.0) / 12.0 * std::f64::consts::TAU).sin();
        spec.scale * (1.0 + 0.011 * i as f64) * season
    });
    let prod = mk(&|i| med[i] * 0.045);
    let rev = mk(&|i| med[i] + prod[i]);
    let cogs_m = mk(&|i| med[i] * 0.074);
    let cogs_p = mk(&|i| prod[i] * 0.62);
    let cogs = mk(&|i| cogs_m[i] + cogs_p[i]);
    let labor = mk(&|i| rev[i] * 0.285);
    let welfare = mk(&|i| rev[i] * 0.0097);
    let welfare_core = mk(&|i| welfare[i] * 0.6);
    let bldg = mk(&|i| rev[i] * 0.032);
    let mso_fee = mk(&|i| med[i] * 0.405);
    let card = mk(&|i| rev[i] * 0.021);
    let fees = mk(&|i| rev[i] * 0.052);
    let dep = mk(&|i| rev[i] * 0.018);
    let intr = mk(&|i| rev[i] * 0.004);
    let sga = mk(&|i| labor[i] + welfare[i] + bldg[i] + mso_fee[i] + card[i] + fees[i] + dep[i]);
    let op = mk(&|i| rev[i] - cogs[i] - sga[i]);

    // 퍼널 (월 27칸: 이력 24 + 목표만 있는 미래 3)
    let price = 1.9e6;
    let consult = mk(&|i| med[i] / price);
    let visits = mk(&|i| consult[i] / 0.62);
    let out_visits = mk(&|i| visits[i] * 0.58);
    let db = mk(&|i| out_visits[i] / 0.22);
    let gather = mk(&|i| db[i] * 58_000.0);
    let other_mk = 2.2e7 * sc;
    let marketing = mk(&|i| gather[i] + other_mk);
    let m_ad = mk(&|i| marketing[i] * 0.88);

    // MSO 손익
    let m_other = 4.0e6 * sc;
    let m_labor = mk(&|i| mso_fee[i] * 0.10);
    let m_roy = mk(&|i| mso_fee[i] * 0.30);
    let m_fees = mk(&|i| mso_fee[i] * 0.05);
    let m_bldg = mk(&|i| mso_fee[i] * 0.03);
    let m_dep = mk(&|i| mso_fee[i] * 0.01);
    let m_rev = mk(&|i| mso_fee[i] + m_other);
    let m_sga = mk(&|i| m_labor[i] + m_roy[i] + m_fees[i] + m_bldg[i] + m_dep[i] + m_ad[i]);
    let m_op = mk(&|i| m_rev[i] - m_sga[i]);
    let m_other_v: Vec<f64> = vec![m_other.round(); n];

    // 병원 자금
    let in_sales = mk(&|i| rev[i] * 0.985);
    let in_other: Vec<f64> = vec![(3.0e6 * sc).round(); n];
    let promo = mk(&|i| med[i] * 0.010);
    let refund = mk(&|i| med[i] * 0.004);
    let rent = mk(&|i| bldg[i] * 0.6);
    let opex = mk(&|i| bldg[i] * 0.4 + fees[i] * 0.3);
    let mso_vat = mk(&|i| mso_fee[i] * 1.1);
    let tax = mk(&|i| {
        let (_, m) = proj_ym(i);
        if m % 3 == 1 { rev[i] * 0.06 } else { 0.0 }
    });
    let repay: Vec<f64> = vec![(1.8e7 * sc).round(); n];
    let draw = mk(&|i| med[i] * 0.05);
    let zeros: Vec<f64> = vec![0.0; n];
    let h_out = mk(&|i| {
        labor[i] + cogs_m[i] + cogs_p[i] + promo[i] + refund[i] + rent[i] + opex[i] + mso_vat[i]
            + tax[i] + repay[i] + intr[i] + draw[i]
    });
    let h_in = mk(&|i| in_sales[i] + in_other[i]);
    let mut h_open = vec![0.0; n];
    let mut h_close = vec![0.0; n];
    let mut bal = spec.scale * 0.7;
    for i in 0..n {
        h_open[i] = bal;
        bal += h_in[i] - h_out[i];
        h_close[i] = bal;
    }

    // MSO 자금
    let m_in_fee = mso_vat.clone();
    let m_int_in: Vec<f64> = vec![(1.0e6 * sc).round(); n];
    let m_in_etc: Vec<f64> = vec![(2.0e6 * sc).round(); n];
    let m_c_labor = m_labor.clone();
    let m_c_ins = mk(&|i| m_labor[i] * 0.10);
    let m_c_card: Vec<f64> = vec![(1.5e6 * sc).round(); n];
    let m_c_welf: Vec<f64> = vec![(1.0e6 * sc).round(); n];
    let m_c_rent = mk(&|i| m_bldg[i] * 0.5);
    let m_c_ad = mk(&|i| m_ad[i] * 1.1);
    let m_c_fees = m_fees.clone();
    let m_c_tel: Vec<f64> = vec![(5.0e5 * sc).round(); n];
    let m_c_taxf: Vec<f64> = vec![(3.0e5 * sc).round(); n];
    let m_c_supply: Vec<f64> = vec![(4.0e5 * sc).round(); n];
    let m_c_vat = mk(&|i| {
        let (_, m) = proj_ym(i);
        if m % 3 == 1 { ((mso_fee[i] - m_ad[i] - m_fees[i]) * 0.3).max(0.0) } else { 0.0 }
    });
    let m_c_cit = mk(&|i| {
        let (_, m) = proj_ym(i);
        if m == 4 { 2.0e7 * sc } else { 0.0 }
    });
    let m_in_tot = mk(&|i| m_in_fee[i] + m_int_in[i] + m_in_etc[i]);
    let m_out_tot = mk(&|i| {
        m_c_labor[i] + m_c_ins[i] + m_c_card[i] + m_c_welf[i] + m_c_rent[i] + m_c_ad[i]
            + m_c_fees[i] + m_c_tel[i] + m_c_taxf[i] + m_c_supply[i] + m_c_vat[i] + m_c_cit[i]
    });
    let mut m_open = vec![0.0; n];
    let mut m_close = vec![0.0; n];
    let mut mbal = spec.scale * 0.25;
    for i in 0..n {
        m_open[i] = mbal;
        mbal += m_in_tot[i] - m_out_tot[i];
        m_close[i] = mbal;
    }

    // 시트 조립
    let hosp_pl = json!({ "rows": [
        [Value::Null, format!("합성병원 {}", spec.name)],
        month_header("과목", "", n, true),
        mrow(None, "Ⅰ.매출액", &rev),
        mrow(Some("매출"), "상품매출", &prod),
        mrow(Some("매출"), "의료매출", &med),
        mrow(None, "Ⅱ.매출원가", &cogs),
        mrow(None, "의약품 매출원가", &cogs_m),
        mrow(None, "상품매출원가", &cogs_p),
        mrow(None, "Ⅳ.판매비와관리비", &sga),
        mrow(None, "인건비", &labor),
        mrow(None, "복리후생성 비용", &welfare),
        mrow(Some("복리후생성 비용"), "복리후생비", &welfare_core),
        mrow(None, "건물관리비 등", &bldg),
        mrow(None, "MSO수수료", &mso_fee),
        mrow(None, "카드수수료", &card),
        mrow(None, "지급수수료", &fees),
        mrow(None, "감가상각비", &dep),
        mrow(None, "Ⅴ.영업이익", &op),
        mrow(None, "이자비용", &intr),
    ]});
    let mso_pl = json!({ "rows": [
        [Value::Null, format!("합성MSO {}", spec.name)],
        month_header("과목", "", n, true),
        mrow(None, "Ⅰ.매출액", &m_rev),
        mrow(None, "수수료매출", &mso_fee),
        mrow(None, "기타매출", &m_other_v),
        mrow(None, "Ⅳ.판매비와관리비", &m_sga),
        mrow(None, "인건비", &m_labor),
        mrow(None, "MSO수수료", &m_roy),
        mrow(None, "지급수수료", &m_fees),
        mrow(None, "건물관리비 등", &m_bldg),
        mrow(None, "감가상각비", &m_dep),
        mrow(None, "광고선전비", &m_ad),
        mrow(None, "Ⅴ.영업이익", &m_op),
    ]});
    let hosp_cash = json!({ "rows": [
        [Value::Null, format!("합성병원 {}", spec.name)],
        Value::Null,
        month_header("구분", "", n, false),
        mrow(None, "기초잔액", &h_open),
        mrow(None, "기말잔액", &h_close),
        mrow(Some("매출대금입금"), "매출대금입금", &in_sales),
        mrow(Some("기타입금"), "기타입금", &in_other),
        mrow(Some("인건비"), "인건비", &labor),
        mrow(Some("의약품"), "의약품", &cogs_m),
        mrow(Some("상품"), "상품", &cogs_p),
        mrow(Some("판촉비"), "판촉비", &promo),
        mrow(Some("환불"), "환불", &refund),
        mrow(Some("지급임차료"), "지급임차료", &rent),
        mrow(Some("운영비"), "운영비", &opex),
        mrow(Some("MSO수수료"), "MSO수수료", &mso_vat),
        mrow(Some("세금"), "세금", &tax),
        mrow(Some("차입금상환"), "차입금상환", &repay),
        mrow(Some("이자비용"), "이자비용", &intr),
        mrow(Some("보증금"), "보증금", &zeros),
        mrow(Some("인출금"), "인출금", &draw),
    ]});
    let mso_cash = json!({ "rows": [
        [Value::Null, format!("합성MSO {}", spec.name)],
        Value::Null,
        month_header("구분", "", n, false),
        mrow(None, "기초잔액", &m_open),
        mrow(None, "기말잔액", &m_close),
        mrow(None, "입금", &m_in_tot),
        mrow(None, "MSO수수료", &m_in_fee),
        mrow(None, "이자수익", &m_int_in),
        mrow(None, "기타", &m_in_etc),
        mrow(None, "출금", &m_out_tot),
        mrow(None, "인건비", &m_c_labor),
        mrow(None, "4대보험", &m_c_ins),
        mrow(None, "법인카드", &m_c_card),
        mrow(None, "복리후생비", &m_c_welf),
        mrow(None, "지급임차료", &m_c_rent),
        mrow(None, "광고선전비", &m_c_ad),
        mrow(None, "지급수수료", &m_c_fees),
        mrow(None, "통신비", &m_c_tel),
        mrow(None, "세금과공과", &m_c_taxf),
        mrow(None, "소모품비", &m_c_supply),
        mrow(None, "이자비용", &zeros),
        mrow(None, "부가세", &m_c_vat),
        mrow(None, "법인세", &m_c_cit),
    ]});

    // 채권·채무·차입금 (실제 명세서와 같은 모양: 1열이 비고 2열부터 이름)
    let ar_total = (mso_fee[n - 1] * 1.1 * 1.5).round();
    let tech_bal = (m_ad[n - 1] * 1.1 * 0.6).round();
    let ar = json!({ "rows": [
        [Value::Null, "외 상 매 출 금 명 세 서"],
        [Value::Null],
        [Value::Null, "합성MSO"],
        [Value::Null, "거래처명", "기  초", "증  가", "감  소", "잔  액", "비  고", "사업자번호"],
        [Value::Null, "합성병원 본점", 0, 0, 0, ar_total, "MSO수수료", "000-00-00000"],
        [Value::Null, "합  계", 0, 0, 0, ar_total],
    ]});
    let ap = json!({ "rows": [
        [Value::Null, "미 지 급 금 명 세 서"],
        [Value::Null],
        [Value::Null, "합성MSO"],
        [Value::Null, "거래처", "사업자번호", "기  초", "증  가", "감  소", "잔  액", "비  고"],
        [Value::Null, "주식회사 테크랩스", "000-00-00000", 0, 0, 0, tech_bal, "광고비정산"],
        [Value::Null, "합성클라우드 주식회사", "000-00-00001", 0, 0, 0, 5_000_000, "서비스"],
        [Value::Null, "합  계", Value::Null, 0, 0, 0, tech_bal + 5_000_000.0],
    ]});
    let short_loan = json!({ "rows": [
        [Value::Null, "단 기 차 입 금 명 세 서"],
        [Value::Null],
        [Value::Null, "합성병원"],
        [Value::Null, "과   목", "거래처", "원금", "차입일", "만기일", "이율", "기  초", "증  가", "감  소", "잔  액", "담보/지급보증 유무"],
        [Value::Null, "단기차입금", "합성은행 (11111)", 1_000_000_000i64, 45824, 46568, 0.042, 1_000_000_000i64, 0, 0, 1_000_000_000i64, "합성보증기금"],
        [Value::Null, Value::Null, "가나다", 300_000_000i64, 45900, 46568, 0.05, 300_000_000i64, 0, 45_000_000, 255_000_000i64, "합성인 보증"],
        [Value::Null, "합  계", Value::Null, Value::Null, Value::Null, Value::Null, Value::Null, 1_300_000_000i64, 0, 45_000_000, 1_255_000_000i64],
    ]});
    let long_loan = json!({ "rows": [
        [Value::Null, "장 기 차 입 금 명 세 서"],
        [Value::Null],
        [Value::Null, "합성병원"],
        [Value::Null, "거래처", "원금", "차입일", "만기일", "이율", "기  초", "증  가", "감  소", "잔  액", "담보/지급보증 유무"],
        [Value::Null, "합성캐피탈 주식회사", 650_000_000i64, 45432, 47117, 0.0596, 650_000_000i64, 0, 24_000_000, 626_000_000i64, "토지담보"],
        [Value::Null, "합  계", Value::Null, Value::Null, Value::Null, Value::Null, 650_000_000i64, 0, 24_000_000, 626_000_000i64],
    ]});

    // 퍼널: 라벨은 5번째 칸, 월은 6번째 칸부터
    let fcols = PROJ_COLS;
    let fhead = {
        let mut r: Vec<Value> = vec![Value::Null, json!("카테고리"), json!("병원"), json!("지점"), json!("지표")];
        for i in 0..fcols {
            r.push(json!(proj_dash(i)));
        }
        Value::Array(r)
    };
    let ext = |v: &[f64], tail: f64| -> Vec<f64> {
        let mut o = v.to_vec();
        o.resize(fcols, tail);
        o
    };
    let target = (0..fcols)
        .map(|i| {
            let base = if i < n { rev[i] } else { rev[n - 1] * (1.0 + 0.01 * (i - n + 1) as f64) };
            (base * 1.06).round()
        })
        .collect::<Vec<f64>>();
    let gather_target: Vec<f64> = (0..fcols)
        .map(|i| if i >= n { (gather[n - 1] * 1.05).round() } else { 0.0 })
        .collect();
    let frow = |label: &str, vals: &[f64]| -> Value {
        let mut r: Vec<Value> = vec![Value::Null, json!("지표"), json!("합성"), json!("합성"), json!(label)];
        r.extend(vals.iter().map(|v| json!(v.round())));
        Value::Array(r)
    };
    let funnel = json!({ "rows": [
        Value::Null,
        Value::Null,
        Value::Null,
        Value::Null,
        fhead,
        frow("영업일", &ext(&vec![25.0; n], 0.0)),
        frow("총매출", &ext(&rev, 0.0)),
        frow("총매출 목표", &target),
        frow("수시술 매출", &ext(&med, 0.0)),
        frow("총 상담수", &ext(&consult, 0.0)),
        frow("전체 원내 내원수", &ext(&visits, 0.0)),
        frow("원내_아웃_내원수", &ext(&out_visits, 0.0)),
        frow("총 아웃 DB", &ext(&db, 0.0)),
        frow("DB게더링비", &ext(&gather, 0.0)),
        frow("총마케팅비", &ext(&marketing, 0.0)),
        frow("DB게더링비 목표", &gather_target),
    ]});

    // 보수표
    let mut tier_rows: Vec<Value> = vec![json!(["from", "to", "변경후보수료", "요율"]), json!([0, 0, "-", 0])];
    let mut a = 1.0f64;
    while a < 3.6e9 {
        let z = if a < 2.0 { 49_999_999.0 } else { a + 49_999_999.0 };
        let lo = if a < 2.0 { 1.0 } else { a };
        let mid = (lo + z) / 2.0;
        let fee = ((mid * 0.40) / 1.0e6).round() * 1.0e6;
        tier_rows.push(json!([lo, z, fee, 0.40]));
        a = if a < 2.0 { 50_000_000.0 } else { a + 50_000_000.0 };
    }
    let tier = json!({ "rows": tier_rows });

    let hosp_file = format!("합성병원_{}_명세서.xlsx", spec.name);
    let mso_file = format!("합성MSO_{}_명세서.xlsx", spec.name);
    let hosp_cash_file = format!("합성병원_{}_통합자금.xlsx", spec.name);
    let mso_cash_file = format!("합성MSO_{}_통합자금.xlsx", spec.name);
    let funnel_file = format!("합성_{}_퍼널.xlsx", spec.name);
    let goal_file = "합성_목표설정.xlsx".to_string();
    let drug_file = format!("합성_{}_의약품.xlsx", spec.name);
    let goods_file = format!("합성_{}_상품.xlsx", spec.name);
    let pay_a = format!("2610_합성{}_급여대장.xlsx", spec.name);
    let pay_b = format!("2609_합성{}_급여대장.xlsx", spec.name);
    let tier_file = format!("합성_{}_보수표.xlsx", spec.name);
    let heads = ((spec.scale / 2.0e7) as usize).clamp(12, 40);
    let stub = json!({ "rows": [[Value::Null, "합성"]] });

    let fe = |name: &str, sheets: &[&str]| -> Value {
        json!({ "output_name": name, "source_name": name, "pattern": "합성", "sheets": sheets })
    };
    let slot = |id: &str, label: &str, dept: &str, period: &str, files: Vec<Value>| -> Value {
        json!({ "id": id, "label": label, "dept": dept, "period": period, "status": "ok", "files": files })
    };
    let slots = vec![
        slot("RAW_병원PL", "병원 손익", "재무실", "전전월", vec![fe(&hosp_file, &["기간별손익", "단기차입금", "장기차입금"])]),
        slot("RAW_MSOPL", "MSO 손익", "재무실", "전전월", vec![fe(&mso_file, &["기간별손익", "외상매출금", "미지급금"])]),
        slot("RAW_자금_병원", "병원 자금수지표", "재무실", "전월", vec![fe(&hosp_cash_file, &["자금수지표-2026"])]),
        slot("RAW_자금_MSO", "MSO 자금수지표", "재무실", "전월", vec![fe(&mso_cash_file, &["2026자금수지표"])]),
        slot("RAW_채권채무", "채권·채무", "재무실", "전전월", vec![fe(&mso_file, &["외상매출금", "미지급금"]), fe(&hosp_file, &["단기차입금", "장기차입금"])]),
        slot("RAW_퍼널", "퍼널", "데이터분석실", "전월", vec![fe(&funnel_file, &["대시보드"])]),
        slot("RAW_목표설정", "목표설정안", "데이터분석실", "전월", vec![fe(&goal_file, &["조정결과"])]),
        slot("RAW_구매_의약품", "의약품", "구매실", "전월", vec![fe(&drug_file, &["SUMMARY"])]),
        slot("RAW_구매_상품", "상품", "구매실", "전월", vec![fe(&goods_file, &["SUMMARY"])]),
        slot("RAW_급여대장", "급여대장", "인사실", "전월", vec![fe(&pay_a, &["급여대장"]), fe(&pay_b, &["급여대장"])]),
        slot("RAW_보수표", "보수표", "기획실", "전월", vec![fe(&tier_file, &["보수표"])]),
    ];
    let mut files = serde_json::Map::new();
    files.insert(hosp_file, json!({ "sheets": { "기간별손익": hosp_pl, "단기차입금": short_loan, "장기차입금": long_loan }}));
    files.insert(mso_file, json!({ "sheets": { "기간별손익": mso_pl, "외상매출금": ar, "미지급금": ap }}));
    files.insert(hosp_cash_file, json!({ "sheets": { "자금수지표-2026": hosp_cash }}));
    files.insert(mso_cash_file, json!({ "sheets": { "2026자금수지표": mso_cash }}));
    files.insert(funnel_file, json!({ "sheets": { "대시보드": funnel }}));
    files.insert(goal_file, json!({ "sheets": { "조정결과": stub.clone() }}));
    files.insert(drug_file, json!({ "sheets": { "SUMMARY": stub.clone() }}));
    files.insert(goods_file, json!({ "sheets": { "SUMMARY": stub }}));
    files.insert(pay_a, json!({ "sheets": { "급여대장": synth_payroll_raw(heads, spec.scale, false) }}));
    files.insert(pay_b, json!({ "sheets": { "급여대장": synth_payroll_raw(heads, spec.scale, true) }}));
    files.insert(tier_file, json!({ "sheets": { "보수표": tier }}));
    json!({
        "schema": 1,
        "kind": "synthetic-projection-bundle",
        "generated_at": "2026-11-05T09:00:00+09:00",
        "slots": slots,
        "files": Value::Object(files),
    })
}

fn synth_projection_bundle(site: &str) -> Option<Value> {
    let spec = PROJ_SPECS.iter().find(|s| s.name == site)?;
    let raw = synth_projection_raw(spec);
    let mut out = sanitize_bundle_for_projection(site, &raw);
    out["data_mode"] = json!("synthetic");
    Some(out)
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

    // ---------------------------------------------------------- 6개월 추정용 정제 배포본

    fn raw_with_payrolls() -> Value {
        let riting_pay = json!({ "rows": [
            Value::Null,
            ["NO", "사번", "성명", "계약연봉", "신규매출인센티브", "재방문인센티브", "의료진매출인센티브", "상여", "OT", "지급합계", "퇴사일"],
            ["합계", Value::Null, Value::Null, Value::Null, 3_000_000, 1_000_000, 2_000_000, 500_000, 400_000, 30_000_000, Value::Null],
            [1, "SYN-ID-0001", "SYN-NAME-A", "SYN-RRN-0001", 3_000_000, 1_000_000, 2_000_000, 500_000, 400_000, 20_000_000, Value::Null],
            [2, "SYN-ID-0002", "SYN-NAME-B", "SYN-RRN-0002", 0, 0, 0, 0, 0, 10_000_000, Value::Null],
        ]});
        let dite_pay = json!({ "rows": [
            Value::Null, Value::Null, Value::Null, Value::Null,
            [Value::Null, Value::Null, Value::Null, Value::Null, Value::Null, 9_000_000, 600_000, 100_000, 0, 30_000_000],
            ["NO", "사번", "성명", "퇴사일자", "연봉", "매출인센티브", "PS상여", "OT수당", "기타", "지급합계"],
            [1, "SYN-ID-0003", "SYN-NAME-C", Value::Null, 0, 0, 0, 0, 0, 12_000_000],
            [2, "SYN-ID-0004", "SYN-NAME-D", "2026-09-30", 0, 0, 0, 0, 0, 5_000_000],
        ]});
        let slot_file = |n: &str| json!({ "output_name": n, "source_name": n, "pattern": "p", "sheets": ["급여대장"], "sha256": "SYN-HASH", "source_size": 1 });
        json!({
            "host": "SYN-HOST", "summary": {"secret": "SYN-SUMMARY"},
            "generated_at": "2026-11-05T09:00:00+09:00",
            "slots": [
                { "id": "RAW_급여대장", "label": "급여대장", "dept": "인사실", "period": "전월", "status": "ok",
                  "files": [slot_file("2610_a.xlsx"), slot_file("2610_b.xlsx")] },
            ],
            "files": {
                "2610_a.xlsx": { "sheets": { "급여대장": riting_pay, "인센티브_의료진": { "rows": [["SYN-NAME-A"]] } } },
                "2610_b.xlsx": { "sheets": { "급여대장": dite_pay } },
            }
        })
    }

    #[test]
    fn sanitize_bundle_strips_all_payroll_sheets_and_preserves_totals() {
        let raw = raw_with_payrolls();
        let out = sanitize_bundle_for_projection("대구", &raw);
        let text = serde_json::to_string(&out).unwrap();
        for sentinel in [
            "SYN-ID-", "SYN-NAME-", "SYN-RRN-", "SYN-HOST", "SYN-SUMMARY", "SYN-HASH", "인센티브_의료진",
        ] {
            assert!(!text.contains(sentinel), "leaked {sentinel}");
        }
        let a = &out["files"]["2610_a.xlsx"]["payroll_aggregate"];
        assert_eq!(a["ok"], json!(true));
        assert_eq!(a["total"].as_f64().unwrap(), 30.0);
        assert_eq!(a["counsel"].as_f64().unwrap(), 4.0);
        assert_eq!(a["doctor"].as_f64().unwrap(), 2.0);
        assert_eq!(a["bonus"].as_f64().unwrap(), 0.5);
        assert_eq!(a["ot"].as_f64().unwrap(), 0.4);
        assert_eq!(a["heads"].as_u64().unwrap(), 2);
        assert!(out["files"]["2610_a.xlsx"]["sheets"].as_object().unwrap().is_empty());
        // 다이트 꼴: 합계 행이 머리글 위, 퇴사일자 칸
        let b = &out["files"]["2610_b.xlsx"]["payroll_aggregate"];
        assert_eq!(b["total"].as_f64().unwrap(), 30.0);
        assert_eq!(b["counsel"].as_f64().unwrap(), 9.0);
        assert_eq!(b["bonus"].as_f64().unwrap(), 0.6);
        assert_eq!(b["heads"].as_u64().unwrap(), 1, "퇴사자는 재직 인원에서 뺀다");
    }

    #[test]
    fn sanitize_bundle_masks_personal_loan_names_and_drops_guarantor_col() {
        let rows = vec![
            Value::Null,
            json!([Value::Null, "과   목", "거래처", "원금", "차입일", "만기일", "이율", "기  초", "증  가", "감  소", "잔  액", "담보/지급보증 유무"]),
            json!([Value::Null, "단기차입금", "하나은행 00001", 100, 1, 46000, 0.05, 100, 0, 10, 90, "SYN-GUARANTOR"]),
            json!([Value::Null, Value::Null, "가나다", 100, 1, 46100, 0.05, 100, 0, 0, 100, "SYN-GUARANTOR"]),
            json!([Value::Null, Value::Null, "마바사(대표)", 100, 1, 46100, 0.05, 100, 0, 0, 50, Value::Null]),
            json!([Value::Null, "합계", Value::Null, Value::Null, Value::Null, Value::Null, Value::Null, 300, 0, 10, 240, 1000]),
            json!([Value::Null, "SYN-FOOTER", 5, 5, 5, 5, 5, 5, 5, 5, 5]),
        ];
        let out = sanitize_ledger_rows(&rows);
        let text = serde_json::to_string(&out).unwrap();
        assert!(!text.contains("SYN-GUARANTOR"));
        assert!(!text.contains("SYN-FOOTER"));
        assert!(!text.contains("가나다"));
        assert!(!text.contains("마바사"));
        assert!(text.contains("하나은행 00001"));
        assert!(text.contains("개인/기타"));
        assert_eq!(out.len(), 5, "머리글 + 3행 + 합계에서 멈춤");
        assert_eq!(out[0], json!(["과목", "거래처", "만기일", "감소", "잔액"]));
        assert_eq!(out[1][3], json!(10));
        assert_eq!(out[1][4], json!(90));
        assert_eq!(out[4][1], json!("합계"));
        assert_eq!(out[4][4], json!(240));
    }

    #[test]
    fn load_sanitized_bundle_rejects_traversal_and_unknown_site() {
        for bad in ["", "..", "a/b", "a\\b", "..\\x", "대구/..", "x\0y"] {
            assert!(load_sanitized_bundle(None, bad).is_none(), "{bad:?}");
        }
        assert!(load_sanitized_bundle(None, "없는곳").is_none());
        let base = std::env::temp_dir().join(format!("moa-fpa-test-b-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let dir = base.join("state/out/사업장/대구/최신");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("배포본.json"), serde_json::to_vec(&raw_with_payrolls()).unwrap()).unwrap();
        let live = load_sanitized_bundle(Some(&base), "대구").expect("live site");
        assert_eq!(live["data_mode"], json!("live"));
        assert!(!serde_json::to_string(&live).unwrap().contains("SYN-NAME-"));
        assert!(load_sanitized_bundle(Some(&base), "부산").is_none(), "자료가 있는 폴더에 없는 사업장은 404");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn synthetic_projection_bundle_serves_all_sites_without_pii() {
        for spec in PROJ_SPECS.iter() {
            let b = load_sanitized_bundle(None, spec.name).expect(spec.name);
            assert_eq!(b["data_mode"], json!("synthetic"));
            let text = serde_json::to_string(&b).unwrap();
            for bad in ["합성직원", "SYN0", "가나다", "합성보증기금", "합성인 보증", "000-00-0"] {
                assert!(!text.contains(bad), "{} leaked {bad}", spec.name);
            }
            assert!(text.contains("개인/기타"), "{} personal loan must be masked", spec.name);
            assert_eq!(b["slots"].as_array().unwrap().len(), 11);
            let pay = b["files"]
                .as_object()
                .unwrap()
                .iter()
                .filter(|(k, _)| k.contains("급여대장"))
                .count();
            assert_eq!(pay, 2);
            let hosp = b["files"].as_object().unwrap().iter().find(|(k, _)| k.starts_with("합성병원_") && k.contains("명세서")).unwrap().1;
            assert!(hosp["sheets"]["기간별손익"]["rows"].as_array().unwrap().len() > 10);
        }
    }

    /// 화면 점검용(평소엔 건너뜀): `FPA_DATA_DIR=<자료> FPA_DUMP_BUNDLES=<출력폴더> cargo test dump_sanitized -- --ignored`
    #[test]
    #[ignore]
    fn dump_sanitized_bundles_for_ui_check() {
        let out = std::path::PathBuf::from(std::env::var("FPA_DUMP_BUNDLES").expect("FPA_DUMP_BUNDLES"));
        let dir = std::env::var("FPA_DATA_DIR").ok().map(std::path::PathBuf::from);
        fs::create_dir_all(&out).unwrap();
        fs::write(out.join("_summary.json"), serde_json::to_vec(&load_executive_snapshot(dir.as_deref())).unwrap()).unwrap();
        for spec in PROJ_SPECS.iter() {
            if let Some(b) = load_sanitized_bundle(dir.as_deref(), spec.name) {
                fs::write(out.join(format!("{}.json", spec.name)), serde_json::to_vec(&b).unwrap()).unwrap();
            }
        }
    }

    #[test]
    fn counterparty_masking_removes_names_hidden_in_card_and_memo_text() {
        assert_eq!(mask_counterparty("국민카드 0001(기명식)_가나다", true), "국민카드 0001");
        assert_eq!(mask_counterparty("임직원신한카드 0002_마바사", true), "임직원신한카드 0002");
        assert_eq!(mask_counterparty("메타타워 12층(가나다)", true), "메타타워 12층");
        assert_eq!(mask_counterparty("메타타워(가나다)", true), "개인/기타");
        assert_eq!(mask_counterparty("가나다 전무 차량 리스", true), "개인/기타");
        assert_eq!(mask_counterparty("마바사대표", true), "개인/기타");
        assert_eq!(mask_counterparty("ABC Mart 12", true), "기타 거래처");
        assert_eq!(mask_counterparty("하나은행", true), "하나은행");
        assert_eq!(mask_counterparty("이하나", true), "개인/기타");
        assert_eq!(mask_counterparty("단기차입금", false), "단기차입금");
        assert_eq!(mask_counterparty("(주)사람인", true), "(주)사람인");
        assert_eq!(mask_counterparty("하나은행 00001(마이너스)", true), "하나은행 00001");
        assert_eq!(mask_counterparty("합계", true), "합계");
    }

    #[test]
    fn sheet_scrub_drops_far_right_korean_memos_but_keeps_months_and_labels() {
        let rows = vec![
            json!([Value::Null, "다이트한의원(강남)"]),
            json!([Value::Null, "과 목", "2026_10", "(%)", Value::Null, Value::Null, Value::Null, "2026 합계"]),
            Value::Null,
            Value::Null,
            json!(["복리후생성 비용", "리스료", 10, 20, Value::Null, Value::Null, Value::Null, Value::Null, "SYN가나다 전무 차량 심사중"]),
            json!([Value::Null, "인건비", 1, 2, 3, 4, 5, "#REF!", "2026_10"]),
        ];
        let out = scrub_sheet_rows(&rows);
        let text = serde_json::to_string(&out).unwrap();
        assert!(!text.contains("SYN가나다"));
        assert!(text.contains("리스료") && text.contains("2026_10") && text.contains("#REF!"));
        assert!(text.contains("다이트한의원(강남)"), "제목 줄은 그대로");
        assert_eq!(out[1][7], json!("2026 합계"), "윗 4줄은 손대지 않는다");
    }
}

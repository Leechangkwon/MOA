#![forbid(unsafe_code)]

use std::fmt::Write as _;
use std::io::{Cursor, Write as _};

use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::atlas_rag::{MergedAggregation, RagQueryIntent, RankedEvidence};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AtlasRagReportPayload {
    pub title: String,
    pub ai_mode: String,
    pub ai_model: String,
    pub intent: RagQueryIntent,
    pub aggregation: MergedAggregation,
    pub insight_markdown: String,
    pub kakao_summary: String,
    pub citations: Vec<RankedEvidence>,
}

pub fn format_krw_with_commas(v: i64) -> String {
    let neg = v < 0;
    let digits = v.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 2);
    if neg {
        out.push('-');
    }
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (digits.len() - idx) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub fn format_krw_human(v: i64) -> String {
    let abs = v.abs();
    if abs >= 100_000_000 {
        format!("{:.2}억원 ({}원)", (v as f64) / 100_000_000.0, format_krw_with_commas(v))
    } else if abs >= 10_000 {
        format!("{}만원 ({}원)", format_krw_with_commas(v / 10_000), format_krw_with_commas(v))
    } else {
        format!("{}원", format_krw_with_commas(v))
    }
}

pub fn build_deterministic_insight_and_kakao(
    intent: &RagQueryIntent,
    agg: &MergedAggregation,
    citations: &[RankedEvidence],
) -> (String, String) {
    let period_lbl = if !intent.period_start.is_empty() && !intent.period_end.is_empty() {
        format!("{} ~ {}", intent.period_start, intent.period_end)
    } else {
        "전체 기간".to_string()
    };

    let mut md = String::new();
    let _ = writeln!(md, "## {} ({})", intent.target_label, period_lbl);
    if agg.total_aligned_rows > 0 {
        let _ = writeln!(
            md,
            "- **확정 병합 합계**: **{}** (정렬 행 {}건, 출처 {}개)",
            format_krw_human(agg.grand_total_krw),
            agg.total_aligned_rows,
            agg.source_rollups.len()
        );
        for yr in &agg.annual_rollups {
            let yoy_txt = yr
                .yoy_growth_pct
                .map(|p| format!(", 전기 대비 {p:+.1}%"))
                .unwrap_or_default();
            let _ = writeln!(
                md,
                "- **{}년 소계**: {} ({}개월 확보{yoy_txt})",
                yr.year,
                format_krw_human(yr.total_krw),
                yr.covered_months_count
            );
        }
        if !agg.missing_months.is_empty() {
            let preview: Vec<&str> = agg.missing_months.iter().take(8).map(String::as_str).collect();
            let suffix = if agg.missing_months.len() > 8 {
                format!(" 외 {}개월", agg.missing_months.len() - 8)
            } else {
                String::new()
            };
            let _ = writeln!(
                md,
                "- **데이터 공백 경보**: 요청 기간 중 **{}개월** 미확보 (`{}{suffix}`)",
                agg.missing_months.len(),
                preview.join(", ")
            );
        }
    } else {
        let _ = writeln!(
            md,
            "- 정형 수치 표가 없거나 조건에 맞는 월별 금액 행이 없어 정성 문서 근거 위주로 요약합니다."
        );
    }

    if !citations.is_empty() {
        let _ = writeln!(md, "\n### 주요 근거 출처");
        for c in citations.iter().take(5) {
            let _ = writeln!(
                md,
                "- `[{}]` **{}** ({} · {})",
                c.citation_no, c.asset_title, c.source_system, c.location_label
            );
        }
    }

    let cit_tags: String = citations
        .iter()
        .take(4)
        .map(|c| format!("[{}]", c.citation_no))
        .collect::<Vec<_>>()
        .join("");

    let mut kakao = String::new();
    let _ = writeln!(kakao, "[MOA 보고] {} ({})", intent.target_label, period_lbl);
    if agg.total_aligned_rows > 0 {
        let _ = writeln!(kakao, "• 확정 합계: {} {cit_tags}", format_krw_human(agg.grand_total_krw));
        for yr in &agg.annual_rollups {
            let _ = writeln!(
                kakao,
                "• {}년: {} ({}개월)",
                yr.year,
                format_krw_human(yr.total_krw),
                yr.covered_months_count
            );
        }
        if !agg.missing_months.is_empty() {
            let _ = write!(
                kakao,
                "• 미확보 공백: {}개월 (인계 확인 필요)",
                agg.missing_months.len()
            );
        } else {
            let _ = write!(kakao, "• 요청 기간 전월 확보 완료");
        }
    } else {
        let _ = write!(
            kakao,
            "• 관련 근거 {}건 조회됨 {cit_tags} (상세는 데이터 지도 리포트 확인)",
            citations.len()
        );
    }

    (md, kakao.trim().to_string())
}

fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch == '\0' || (ch.is_control() && !matches!(ch, '\t' | '\n' | '\r')) {
            continue;
        }
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn safe_xlsx_text(raw: &str) -> String {
    let trimmed = raw.trim_start();
    if matches!(trimmed.chars().next(), Some('=' | '+' | '-' | '@')) {
        format!("'{raw}")
    } else {
        raw.to_string()
    }
}

fn col_letters(col_idx: usize) -> String {
    let mut n = col_idx + 1;
    let mut out = String::new();
    while n > 0 {
        let rem = (n - 1) % 26;
        out.insert(0, (b'A' + (rem as u8)) as char);
        n = (n - 1) / 26;
    }
    out
}

#[derive(Clone)]
enum XlsxCell {
    Text(String),
    Number(i64),
}

fn build_worksheet_xml(headers: &[&str], rows: &[Vec<XlsxCell>]) -> String {
    let mut xml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
    );
    // Header row (style 1: bold)
    xml.push_str(r#"<row r="1">"#);
    for (c_idx, h) in headers.iter().enumerate() {
        let rref = format!("{}1", col_letters(c_idx));
        let _ = write!(
            xml,
            r#"<c r="{rref}" t="inlineStr" s="1"><is><t>{}</t></is></c>"#,
            xml_escape(&safe_xlsx_text(h))
        );
    }
    xml.push_str("</row>");

    for (r_idx, row) in rows.iter().enumerate() {
        let row_num = r_idx + 2;
        let _ = write!(xml, r#"<row r="{row_num}">"#);
        for (c_idx, cell) in row.iter().enumerate() {
            let rref = format!("{}{row_num}", col_letters(c_idx));
            match cell {
                XlsxCell::Text(s) => {
                    let _ = write!(
                        xml,
                        r#"<c r="{rref}" t="inlineStr"><is><t>{}</t></is></c>"#,
                        xml_escape(&safe_xlsx_text(s))
                    );
                }
                XlsxCell::Number(v) => {
                    let _ = write!(xml, r#"<c r="{rref}" s="2"><v>{v}</v></c>"#);
                }
            }
        }
        xml.push_str("</row>");
    }
    xml.push_str("</sheetData></worksheet>");
    xml
}

pub fn build_rag_xlsx_bytes(report: &AtlasRagReportPayload) -> Result<Vec<u8>, String> {
    let mut cursor = Cursor::new(Vec::new());
    let mut zip = ZipWriter::new(&mut cursor);
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    let mut write_entry = |name: &str, content: &str| -> Result<(), String> {
        zip.start_file(name, opts)
            .map_err(|e| format!("XLSX 엔트리 생성 실패({name}): {e}"))?;
        zip.write_all(content.as_bytes())
            .map_err(|e| format!("XLSX 쓰기 실패({name}): {e}"))?;
        Ok(())
    };

    write_entry(
        "[Content_Types].xml",
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
  <Override PartName="/xl/worksheets/sheet2.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
  <Override PartName="/xl/worksheets/sheet3.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
</Types>"#,
    )?;

    write_entry(
        "_rels/.rels",
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#,
    )?;

    write_entry(
        "xl/workbook.xml",
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="1_요약집계" sheetId="1" r:id="rId1"/>
    <sheet name="2_정렬상세내역" sheetId="2" r:id="rId2"/>
    <sheet name="3_출처계보" sheetId="3" r:id="rId3"/>
  </sheets>
</workbook>"#,
    )?;

    write_entry(
        "xl/_rels/workbook.xml.rels",
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/>
  <Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet3.xml"/>
  <Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>"#,
    )?;

    write_entry(
        "xl/styles.xml",
        r##"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <numFmts count="1"><numFmt numFmtId="164" formatCode="#,##0"/></numFmts>
  <fonts count="2">
    <font><sz val="11"/><name val="Malgun Gothic"/></font>
    <font><b/><sz val="11"/><name val="Malgun Gothic"/></font>
  </fonts>
  <fills count="2">
    <fill><patternFill patternType="none"/></fill>
    <fill><patternFill patternType="gray125"/></fill>
  </fills>
  <borders count="1"><border/></borders>
  <cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs>
  <cellXfs count="3">
    <xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>
    <xf numFmtId="0" fontId="1" fillId="0" borderId="0" xfId="0" applyFont="1"/>
    <xf numFmtId="164" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/>
  </cellXfs>
</styleSheet>"##,
    )?;

    // Sheet 1: Monthly & Annual Summary
    let mut s1_rows = vec![vec![
        XlsxCell::Text("총합계".to_string()),
        XlsxCell::Number(report.aggregation.grand_total_krw),
        XlsxCell::Number(report.aggregation.total_aligned_rows as i64),
        XlsxCell::Text(report.aggregation.metric_label.clone()),
        XlsxCell::Text(if report.aggregation.missing_months.is_empty() {
            "공백 없음".to_string()
        } else {
            format!("미확보 {}개월: {}", report.aggregation.missing_months.len(), report.aggregation.missing_months.join(", "))
        }),
    ]];
    for m in &report.aggregation.monthly_rollups {
        s1_rows.push(vec![
            XlsxCell::Text(m.month.clone()),
            XlsxCell::Number(m.total_krw),
            XlsxCell::Number(m.row_count as i64),
            XlsxCell::Text(m.sources.join(", ")),
            XlsxCell::Text(
                m.citation_nos
                    .iter()
                    .map(|n| format!("[{n}]"))
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
        ]);
    }
    write_entry(
        "xl/worksheets/sheet1.xml",
        &build_worksheet_xml(&["구분/연월", "집계금액(원)", "행수", "출처시스템", "비고/근거번호"], &s1_rows),
    )?;

    // Sheet 2: Aligned Detail Rows
    let s2_rows: Vec<Vec<XlsxCell>> = report
        .aggregation
        .aligned_rows
        .iter()
        .map(|r| {
            vec![
                XlsxCell::Text(r.month.clone()),
                XlsxCell::Text(r.entity_or_item.clone()),
                XlsxCell::Text(r.raw_value.clone()),
                XlsxCell::Text(r.unit_label.clone()),
                XlsxCell::Number(r.amount_krw),
                XlsxCell::Number(r.citation_no as i64),
                XlsxCell::Text(r.asset_title.clone()),
                XlsxCell::Text(r.location_label.clone()),
                XlsxCell::Text(r.source_system.clone()),
            ]
        })
        .collect();
    write_entry(
        "xl/worksheets/sheet2.xml",
        &build_worksheet_xml(
            &["연월", "항목/거래처", "원본값", "단위", "환산금액(원)", "출처번호", "원천문서", "시트/위치", "시스템"],
            &s2_rows,
        ),
    )?;

    // Sheet 3: Citations
    let s3_rows: Vec<Vec<XlsxCell>> = report
        .citations
        .iter()
        .map(|c| {
            vec![
                XlsxCell::Number(c.citation_no as i64),
                XlsxCell::Text(c.asset_title.clone()),
                XlsxCell::Text(c.source_system.clone()),
                XlsxCell::Text(c.dept_code.clone()),
                XlsxCell::Text(c.location_label.clone()),
                XlsxCell::Text(c.period_months.join(", ")),
                XlsxCell::Text(c.external_url.clone()),
            ]
        })
        .collect();
    write_entry(
        "xl/worksheets/sheet3.xml",
        &build_worksheet_xml(
            &["근거번호", "문서명", "원천시스템", "부서", "위치/시트", "포함연월", "원본URL"],
            &s3_rows,
        ),
    )?;

    zip.finish().map_err(|e| format!("XLSX 마무리 실패: {e}"))?;
    Ok(cursor.into_inner())
}

fn html_escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

pub fn build_rag_four_slide_html(report: &AtlasRagReportPayload) -> String {
    let agg = &report.aggregation;
    let title_esc = html_escape(&report.title);
    let kakao_esc = html_escape(&report.kakao_summary);

    let mut annual_cards = String::new();
    for yr in &agg.annual_rollups {
        let yoy = yr
            .yoy_growth_pct
            .map(|p| format!("{p:+.1}%"))
            .unwrap_or_else(|| "-".to_string());
        let _ = write!(
            annual_cards,
            r#"<div class="kpi"><span class="kpi__lbl">{}년 소계 ({}개월)</span><strong class="kpi__val">{}</strong><small>전기 대비 {}</small></div>"#,
            html_escape(&yr.year),
            yr.covered_months_count,
            html_escape(&format_krw_human(yr.total_krw)),
            html_escape(&yoy),
        );
    }

    // Build static inline SVG bar chart for monthly rollups
    let max_val = agg
        .monthly_rollups
        .iter()
        .map(|m| m.total_krw.max(0))
        .max()
        .unwrap_or(1)
        .max(1);
    let mut svg_bars = String::new();
    let bar_count = agg.monthly_rollups.len().max(1);
    let chart_w = 880.0f64;
    let step = chart_w / (bar_count as f64);
    let bar_w = (step * 0.65).clamp(8.0, 44.0);
    for (idx, m) in agg.monthly_rollups.iter().enumerate() {
        let h = ((m.total_krw.max(0) as f64) / (max_val as f64)) * 150.0;
        let x = 20.0 + (idx as f64) * step + (step - bar_w) / 2.0;
        let y = 175.0 - h;
        let lbl = html_escape(m.month.get(2..).unwrap_or(&m.month));
        let _ = write!(
            svg_bars,
            r##"<rect x="{x:.1}" y="{y:.1}" width="{bar_w:.1}" height="{h:.1}" rx="4" fill="#0f6a5c"/><text x="{cx:.1}" y="196" text-anchor="middle" font-size="11" fill="#334155">{lbl}</text>"##,
            cx = x + bar_w / 2.0
        );
    }

    let mut monthly_rows_html = String::new();
    for m in &agg.monthly_rollups {
        let cits: String = m
            .citation_nos
            .iter()
            .map(|n| format!("[{n}]"))
            .collect::<Vec<_>>()
            .join(" ");
        let _ = write!(
            monthly_rows_html,
            "<tr><td>{}</td><td class=\"num\">{}원</td><td class=\"num\">{}</td><td>{}</td><td>{}</td></tr>",
            html_escape(&m.month),
            html_escape(&format_krw_with_commas(m.total_krw)),
            m.row_count,
            html_escape(&m.sources.join(", ")),
            html_escape(&cits),
        );
    }

    let missing_badges = if agg.missing_months.is_empty() {
        r#"<span class="pill pill--ok">요청 기간 전월 데이터 확보 완료</span>"#.to_string()
    } else {
        agg.missing_months
            .iter()
            .map(|m| format!("<span class=\"pill pill--miss\">{} 미확보</span>", html_escape(m)))
            .collect::<Vec<_>>()
            .join(" ")
    };

    let mut cit_rows = String::new();
    for c in &report.citations {
        let _ = write!(
            cit_rows,
            "<tr><td>[{}]</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            c.citation_no,
            html_escape(&c.asset_title),
            html_escape(&c.source_system),
            html_escape(&c.dept_code),
            html_escape(&c.location_label),
        );
    }

    format!(
        r#"<!doctype html>
<html lang="ko">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title_esc} · MOA 보고서</title>
<style>
@page {{ size: A4 landscape; margin: 0; }}
* {{ box-sizing: border-box; }}
body {{ margin: 0; font-family: 'Apple SD Gothic Neo', 'Malgun Gothic', sans-serif; background: #eef2f6; color: #0f172a; }}
.slide {{ width: min(1360px, calc(100% - 24px)); min-height: 765px; margin: 18px auto; padding: 42px 52px; background: #ffffff; border: 1px solid #cbd5e1; border-radius: 14px; page-break-after: always; display: flex; flex-direction: column; gap: 18px; }}
.kicker {{ font-size: 13px; font-weight: 700; color: #0f6a5c; letter-spacing: 0.04em; text-transform: uppercase; }}
h1, h2 {{ margin: 0; font-size: 28px; line-height: 1.3; }}
.kpis {{ display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 16px; }}
.kpi {{ padding: 18px; border: 1px solid #cbd5e1; border-radius: 12px; background: #f8fafc; }}
.kpi__lbl {{ display: block; font-size: 13px; color: #475569; }}
.kpi__val {{ display: block; margin-top: 6px; font-size: 24px; color: #0f172a; }}
.box {{ padding: 18px; border: 1px solid #cbd5e1; border-radius: 12px; background: #f8fafc; white-space: pre-wrap; line-height: 1.65; font-size: 15px; }}
.tbl-wrap {{ width: 100%; overflow-x: auto; -webkit-overflow-scrolling: touch; }}
table {{ width: 100%; border-collapse: collapse; font-size: 13px; }}
th, td {{ padding: 8px 10px; border-bottom: 1px solid #cbd5e1; text-align: left; }}
th {{ background: #f1f5f9; font-weight: 700; }}
.num {{ text-align: right; font-variant-numeric: tabular-nums; }}
.pill {{ display: inline-block; padding: 4px 10px; border-radius: 999px; font-size: 12px; font-weight: 700; margin: 3px; }}
.pill--ok {{ background: #dcfce7; color: #166534; }}
.pill--miss {{ background: #fee2e2; color: #991b1b; }}
@media (max-width: 900px) {{
  .slide {{ width: calc(100% - 16px); min-height: auto; margin: 10px auto; padding: 20px 16px; gap: 14px; }}
  h1, h2 {{ font-size: 20px; }}
  .kpis {{ grid-template-columns: minmax(0, 1fr); gap: 10px; }}
  .kpi {{ padding: 14px; }}
  .kpi__val {{ font-size: 20px; overflow-wrap: anywhere; }}
  .box {{ padding: 14px; font-size: 14px; overflow-wrap: anywhere; }}
}}
@media print {{
  .slide {{ width: 1360px; min-height: 765px; margin: 0; border: none; border-radius: 0; }}
}}
</style>
</head>
<body>
<section class="slide" data-label="Slide 1 · 핵심 결론">
  <div class="kicker">MOA Data Atlas · {mode}</div>
  <h1>{title_esc}</h1>
  <div class="kpis">
    <div class="kpi"><span class="kpi__lbl">확정 병합 합계 ({metric})</span><strong class="kpi__val">{grand}</strong><small>정렬 {rcnt}행 · 결정론적 합산</small></div>
    {annual_cards}
  </div>
  <div class="box">{kakao_esc}</div>
</section>
<section class="slide" data-label="Slide 2 · 월별 추이 및 상세">
  <div class="kicker">Slide 2 · 월별 확정 집계</div>
  <h2>월별 {metric} 추이 및 근거</h2>
  <svg viewBox="0 0 920 210" width="100%" height="210" role="img" aria-label="월별 추이 막대 차트">{svg_bars}</svg>
  <div class="tbl-wrap"><table><thead><tr><th>연월</th><th class="num">금액(원)</th><th class="num">행수</th><th>출처</th><th>근거</th></tr></thead><tbody>{monthly_rows_html}</tbody></table></div>
</section>
<section class="slide" data-label="Slide 3 · 커버리지 및 공백 진단">
  <div class="kicker">Slide 3 · 인수인계 공백 레이더</div>
  <h2>요청 기간({pstart} ~ {pend}) 확보 현황</h2>
  <div>{missing_badges}</div>
  <div class="box">{insight_esc}</div>
</section>
<section class="slide" data-label="Slide 4 · 원천 출처 계보">
  <div class="kicker">Slide 4 · 출처 계보 및 감사 추적</div>
  <h2>참조 원천 목록 ({cit_cnt}건)</h2>
  <div class="tbl-wrap"><table><thead><tr><th>번호</th><th>원천 자산명</th><th>시스템</th><th>부서</th><th>시트/위치</th></tr></thead><tbody>{cit_rows}</tbody></table></div>
</section>
</body>
</html>"#,
        mode = html_escape(&report.ai_mode),
        metric = html_escape(&agg.metric_label),
        grand = html_escape(&format_krw_human(agg.grand_total_krw)),
        rcnt = agg.total_aligned_rows,
        pstart = html_escape(&report.intent.period_start),
        pend = html_escape(&report.intent.period_end),
        insight_esc = html_escape(&report.insight_markdown),
        cit_cnt = report.citations.len(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atlas_rag::{aggregate_cross_source_tables, parse_atlas_query_intent};
    use std::io::Read;

    #[test]
    fn builds_valid_3tab_xlsx_and_scriptless_4slide_html() {
        let intent = parse_atlas_query_intent("25~26년 기공료 집계", None, None);
        let ev = RankedEvidence {
            citation_no: 1,
            block_id: 1,
            asset_public_id: "u1".to_string(),
            source_system: "google_sheets".to_string(),
            asset_title: "=SUM(A1) 기공료".to_string(),
            dept_code: "ops_support".to_string(),
            folder_trail: "Drive".to_string(),
            external_url: String::new(),
            is_reference_archive: false,
            block_index: 0,
            block_kind: "sheet_table".to_string(),
            block_title: "정산".to_string(),
            location_label: "정산".to_string(),
            headers: vec!["월".to_string(), "기공료".to_string()],
            rows: vec![vec!["2025-05".to_string(), "5000000".to_string()]],
            snippet: String::new(),
            full_text: String::new(),
            period_months: vec!["2025-05".to_string()],
            topic_tags: vec!["lab_fee".to_string()],
            rrf_score: 0.03,
            vec_sim: None,
        };
        let agg = aggregate_cross_source_tables(&intent, &[ev.clone()]);
        let (md, kakao) = build_deterministic_insight_and_kakao(&intent, &agg, &[ev.clone()]);
        let report = AtlasRagReportPayload {
            title: "25~26년 기공료 보고".to_string(),
            ai_mode: "deterministic".to_string(),
            ai_model: "none".to_string(),
            intent,
            aggregation: agg,
            insight_markdown: md,
            kakao_summary: kakao,
            citations: vec![ev],
        };

        let xlsx = build_rag_xlsx_bytes(&report).expect("xlsx must build");
        assert_eq!(&xlsx[..2], b"PK");
        let mut archive = zip::ZipArchive::new(Cursor::new(xlsx)).expect("valid zip");
        assert!(archive.by_name("xl/workbook.xml").is_ok());
        let mut s1 = String::new();
        archive.by_name("xl/worksheets/sheet1.xml").unwrap().read_to_string(&mut s1).unwrap();
        assert!(s1.contains("5000000"));
        let mut s3 = String::new();
        archive.by_name("xl/worksheets/sheet3.xml").unwrap().read_to_string(&mut s3).unwrap();
        assert!(s3.contains("&apos;=SUM(A1)"));

        let html = build_rag_four_slide_html(&report);
        assert_eq!(html.matches("<section class=\"slide\"").count(), 4);
        assert!(!html.to_ascii_lowercase().contains("<script"));
        assert!(html.contains("name=\"viewport\""));
        assert!(html.contains("@media (max-width: 900px)"));
    }
}

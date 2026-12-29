#![forbid(unsafe_code)]

use std::fmt::Write as _;
use std::io::{Cursor, Write as _};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::atlas_rag::{
    AdaptiveRagBlocks, AiCuratedDashboardSpec, DeptDomainCard, MergedAggregation, RagQueryIntent,
    RankedEvidence, ScheduleBriefing,
};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ReportFollowupEntry {
    pub id: String,
    pub created_at: String,
    pub question: String,
    pub focus_context: String,
    pub answer_summary: String,
    pub bullet_points: Vec<String>,
    pub action_recommendations: Vec<String>,
    pub citations: Vec<RankedEvidence>,
    pub ai_mode: String,
    pub ai_model: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AtlasRagReportPayload {
    pub title: String,
    pub ai_mode: String,
    pub ai_model: String,
    #[serde(default)]
    pub report_mode: String,
    pub intent: RagQueryIntent,
    pub aggregation: MergedAggregation,
    #[serde(default)]
    pub schedule: Option<ScheduleBriefing>,
    #[serde(default)]
    pub dashboard: Option<AiCuratedDashboardSpec>,
    #[serde(default)]
    pub adaptive_blocks: Option<AdaptiveRagBlocks>,
    #[serde(default)]
    pub gemini_hint: String,
    #[serde(default)]
    pub followups: Vec<ReportFollowupEntry>,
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

fn extract_doc_highlights(snippet: &str) -> String {
    let mut picks = Vec::new();
    for line in snippet.lines() {
        let t = line.trim();
        if t.is_empty()
            || t.starts_with('#')
            || t.starts_with("---")
            || t.starts_with('|')
            || t.starts_with("- **상태**")
            || t.starts_with("- **업무 마감일**")
            || t.starts_with("> **연결")
        {
            continue;
        }
        let cleaned = t
            .trim_start_matches("[콜아웃]")
            .trim_start_matches("- [ ] ")
            .trim_start_matches("- ")
            .trim();
        if cleaned.chars().count() >= 8 {
            picks.push(cleaned.chars().take(120).collect::<String>());
            if picks.len() >= 2 {
                break;
            }
        }
    }
    if picks.is_empty() {
        snippet.chars().take(140).collect()
    } else {
        picks.join(" / ")
    }
}

pub fn build_adaptive_insight_and_kakao(
    intent: &RagQueryIntent,
    agg: &MergedAggregation,
    schedule_opt: Option<&ScheduleBriefing>,
    citations: &[RankedEvidence],
) -> (String, String) {
    let cit_tags: String = citations
        .iter()
        .take(4)
        .map(|c| format!("[{}]", c.citation_no))
        .collect::<Vec<_>>()
        .join("");

    if agg.total_aligned_rows > 0 {
        let period_lbl = if !intent.period_start.is_empty() && !intent.period_end.is_empty() {
            format!("{} ~ {}", intent.period_start, intent.period_end)
        } else {
            "전체 기간".to_string()
        };
        let mut md = String::new();
        let _ = writeln!(md, "## {} ({})", intent.target_label, period_lbl);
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

        let mut kakao = String::new();
        let _ = writeln!(kakao, "[MOA 보고] {} ({})", intent.target_label, period_lbl);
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
            let _ = write!(kakao, "• 미확보 공백: {}개월 (인계 확인 필요)", agg.missing_months.len());
        } else {
            let _ = write!(kakao, "• 요청 기간 전월 확보 완료");
        }
        return (md, kakao.trim().to_string());
    }

    if let Some(sched) = schedule_opt {
        if !sched.upcoming_tasks.is_empty() || !sched.handover_docs.is_empty() || !sched.pending_decisions.is_empty() {
            let mut md = String::new();
            let _ = writeln!(md, "## 업무 일정 · 인수인계 브리핑 (기준일: {})", sched.anchor_date);
            let _ = writeln!(
                md,
                "- **예정·진행 과업**: **{}건** (단기 긴급 **{}건**, 미결·컨펌 대기 **{}건**, 인수인계 문서 **{}건**)",
                sched.upcoming_tasks.len(),
                sched.first_week_count,
                sched.pending_decisions.len(),
                sched.handover_docs.len()
            );

            if !sched.upcoming_tasks.is_empty() {
                let _ = writeln!(md, "\n### 1. 기준일 이후 예정 업무 · 마감 일정");
                for t in sched.upcoming_tasks.iter().take(15) {
                    let st = if t.status.is_empty() { "예정" } else { t.status.as_str() };
                    let cit = if t.citation_no > 0 {
                        format!(" `[{}]`", t.citation_no)
                    } else {
                        String::new()
                    };
                    let _ = writeln!(
                        md,
                        "- **{}** [{}] **{}** ({}){cit}",
                        t.due_raw, st, t.title, t.category
                    );
                    if let Some(act) = t.action_items.first() {
                        let _ = writeln!(md, "  - 실행: {act}");
                    } else if !t.summary_line.is_empty() {
                        let _ = writeln!(md, "  - 요약: {}", t.summary_line);
                    }
                }
            }

            if !sched.pending_decisions.is_empty() {
                let _ = writeln!(md, "\n### 2. 대표님 결정 대기 · 선행 확인 필요");
                for d in sched.pending_decisions.iter().take(6) {
                    let _ = writeln!(
                        md,
                        "- [{}] **{}** (기한: {})",
                        if d.status.is_empty() { "확인 필요" } else { d.status.as_str() },
                        d.title,
                        if d.due_raw.is_empty() { "-" } else { d.due_raw.as_str() }
                    );
                }
            }

            if !sched.handover_docs.is_empty() {
                let _ = writeln!(md, "\n### 3. 인수인계 · 운영 안정화 기준 문서");
                for h in sched.handover_docs.iter().take(5) {
                    let _ = writeln!(md, "- **{}** — {}", h.title, h.summary_line);
                }
            }

            let top_items: Vec<String> = sched
                .upcoming_tasks
                .iter()
                .take(3)
                .map(|t| {
                    let mmdd = t.due_end.get(5..).unwrap_or(&t.due_end).replace('-', "/");
                    format!("{} ({mmdd})", t.title.chars().take(24).collect::<String>())
                })
                .collect();
            let cats: Vec<String> = sched
                .bucket_counts
                .iter()
                .take(3)
                .map(|(k, v)| format!("{k} {v}건"))
                .collect();

            let mut kakao = String::new();
            let _ = writeln!(kakao, "[MOA 업무·일정 브리핑] 기준일 {}", sched.anchor_date);
            let _ = writeln!(
                kakao,
                "• 예정·진행 {}건 (단기 긴급 {}건 · 미결/컨펌 {}건)",
                sched.upcoming_tasks.len(),
                sched.first_week_count,
                sched.pending_decisions.len()
            );
            if !top_items.is_empty() {
                let _ = writeln!(kakao, "• 최우선 마감: {}", top_items.join(", "));
            }
            if !cats.is_empty() {
                let _ = write!(kakao, "• 일정 분포: {} {cit_tags}", cats.join(" · "));
            } else {
                let _ = write!(kakao, "• 주요 근거 {}건 조회됨 {cit_tags}", citations.len());
            }
            return (md, kakao.trim().to_string());
        }
    }

    // Qualitative Document Synthesis (non-numeric, non-schedule Q&A)
    let mut md = String::new();
    let _ = writeln!(md, "## {}", intent.target_label);
    if citations.is_empty() {
        let _ = writeln!(md, "- 조건에 일치하는 문서를 찾지 못했습니다. 키워드를 좁혀 다시 조회해 주세요.");
    } else {
        let _ = writeln!(md, "### 핵심 문서 요약 ({}건 참조)", citations.len());
        for c in citations.iter().take(6) {
            let hl = extract_doc_highlights(&c.snippet);
            let _ = writeln!(md, "- `[{}]` **{}** — {hl}", c.citation_no, c.asset_title);
        }
    }
    let top_hl = citations
        .first()
        .map(|c| format!("{} — {}", c.asset_title, extract_doc_highlights(&c.snippet).chars().take(70).collect::<String>()))
        .unwrap_or_else(|| "조회된 문서가 없습니다.".to_string());
    let kakao = format!(
        "[MOA 문서 요약] {}\n• 참조 {}건 {cit_tags}\n• 핵심: {top_hl}",
        intent.target_label,
        citations.len()
    );
    (md, kakao)
}

pub fn build_deterministic_insight_and_kakao(
    intent: &RagQueryIntent,
    agg: &MergedAggregation,
    citations: &[RankedEvidence],
) -> (String, String) {
    build_adaptive_insight_and_kakao(intent, agg, None, citations)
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
    if report.aggregation.total_aligned_rows > 0 {
        let mut s1_rows = vec![vec![
            XlsxCell::Text("총합계".to_string()),
            XlsxCell::Number(report.aggregation.grand_total_krw),
            XlsxCell::Number(report.aggregation.total_aligned_rows as i64),
            XlsxCell::Text(report.aggregation.metric_label.clone()),
            XlsxCell::Text(if report.aggregation.missing_months.is_empty() {
                "공백 없음".to_string()
            } else {
                format!(
                    "미확보 {}개월: {}",
                    report.aggregation.missing_months.len(),
                    report.aggregation.missing_months.join(", ")
                )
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
    } else if let Some(ref sched) = report.schedule {
        let s1_rows: Vec<Vec<XlsxCell>> = sched
            .upcoming_tasks
            .iter()
            .map(|t| {
                let pred_txt = t
                    .predecessor_links
                    .iter()
                    .map(|p| {
                        if p.due_end.is_empty() {
                            format!("[{}] {}", p.status, p.title)
                        } else {
                            format!("{} [{}] {}", p.due_end, p.status, p.title)
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" | ");
                vec![
                    XlsxCell::Text(if t.due_raw.is_empty() { t.due_end.clone() } else { t.due_raw.clone() }),
                    XlsxCell::Text(t.category.clone()),
                    XlsxCell::Text(t.status.clone()),
                    XlsxCell::Text(t.assignee.clone()),
                    XlsxCell::Text(t.title.clone()),
                    XlsxCell::Text(pred_txt),
                    XlsxCell::Text(t.action_items.join(" / ")),
                    XlsxCell::Text(t.summary_line.clone()),
                ]
            })
            .collect();
        write_entry(
            "xl/worksheets/sheet1.xml",
            &build_worksheet_xml(
                &["마감일", "갈래", "상태", "담당주체", "과업명", "연관 선행 일정(~1/3)", "핵심 할 일", "요약"],
                &s1_rows,
            ),
        )?;

        let mut s2_rows: Vec<Vec<XlsxCell>> = Vec::new();
        for p in &sched.prior_tasks {
            s2_rows.push(vec![
                XlsxCell::Text("선행 일정(~1/3)".to_string()),
                XlsxCell::Text(p.status.clone()),
                XlsxCell::Text(p.due_raw.clone()),
                XlsxCell::Text(p.title.clone()),
                XlsxCell::Text(p.summary_line.clone()),
            ]);
        }
        for d in &sched.pending_decisions {
            s2_rows.push(vec![
                XlsxCell::Text("결정/확인 대기".to_string()),
                XlsxCell::Text(d.status.clone()),
                XlsxCell::Text(d.due_raw.clone()),
                XlsxCell::Text(d.title.clone()),
                XlsxCell::Text(d.summary_line.clone()),
            ]);
        }
        for h in &sched.handover_docs {
            s2_rows.push(vec![
                XlsxCell::Text("인수인계 문서".to_string()),
                XlsxCell::Text(h.status.clone()),
                XlsxCell::Text(h.due_raw.clone()),
                XlsxCell::Text(h.title.clone()),
                XlsxCell::Text(h.summary_line.clone()),
            ]);
        }
        write_entry(
            "xl/worksheets/sheet2.xml",
            &build_worksheet_xml(&["구분", "상태", "기한", "문서명", "핵심 내용"], &s2_rows),
        )?;
    } else {
        let s1_rows: Vec<Vec<XlsxCell>> = report
            .citations
            .iter()
            .map(|c| {
                vec![
                    XlsxCell::Number(c.citation_no as i64),
                    XlsxCell::Text(c.asset_title.clone()),
                    XlsxCell::Text(c.dept_code.clone()),
                    XlsxCell::Text(c.source_system.clone()),
                    XlsxCell::Text(extract_doc_highlights(&c.snippet)),
                ]
            })
            .collect();
        write_entry(
            "xl/worksheets/sheet1.xml",
            &build_worksheet_xml(&["근거번호", "문서명", "부서", "시스템", "핵심 발췌"], &s1_rows),
        )?;
        let s2_rows: Vec<Vec<XlsxCell>> = report
            .insight_markdown
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| vec![XlsxCell::Text(l.to_string())])
            .collect();
        write_entry(
            "xl/worksheets/sheet2.xml",
            &build_worksheet_xml(&["종합 인사이트 요약"], &s2_rows),
        )?;
    }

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

fn sanitize_xlsx_sheet_name(raw: &str, idx: usize, used: &mut std::collections::HashSet<String>) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !matches!(c, '\\' | '/' | '?' | '*' | '[' | ']' | ':') && !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(28)
        .collect();
    let base = if cleaned.is_empty() {
        format!("Sheet{}", idx + 1)
    } else {
        cleaned
    };
    if used.insert(base.to_ascii_lowercase()) {
        return base;
    }
    for n in 2..=99 {
        let cand = format!("{}_{n}", base.chars().take(25).collect::<String>());
        if used.insert(cand.to_ascii_lowercase()) {
            return cand;
        }
    }
    format!("Sheet{}", idx + 1)
}

/// Builds a valid multi-sheet OOXML `.xlsx` from the Web Excel Editor `{ sheets: [...] }` JSON.
pub fn build_custom_workbook_xlsx_bytes(workbook: &Value) -> Result<Vec<u8>, String> {
    let sheets = workbook
        .get("sheets")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "시트 데이터가 비어 있습니다".to_string())?;
    if sheets.is_empty() || sheets.len() > 30 {
        return Err("시트 개수는 1~30개여야 합니다".to_string());
    }

    let mut cursor = Cursor::new(Vec::new());
    let mut zip = ZipWriter::new(&mut cursor);
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    let mut sheet_names = Vec::with_capacity(sheets.len());
    let mut used_names = std::collections::HashSet::new();
    for (idx, sh) in sheets.iter().enumerate() {
        let raw_name = sh.get("name").and_then(|v| v.as_str()).unwrap_or("");
        sheet_names.push(sanitize_xlsx_sheet_name(raw_name, idx, &mut used_names));
    }

    let mut ct_overrides = String::new();
    let mut wb_sheets = String::new();
    let mut wb_rels = String::new();
    for (idx, sname) in sheet_names.iter().enumerate() {
        let n = idx + 1;
        let _ = writeln!(
            ct_overrides,
            r#"  <Override PartName="/xl/worksheets/sheet{n}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>"#
        );
        let _ = writeln!(
            wb_sheets,
            r#"    <sheet name="{}" sheetId="{n}" r:id="rId{n}"/>"#,
            xml_escape(sname)
        );
        let _ = writeln!(
            wb_rels,
            r#"  <Relationship Id="rId{n}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet{n}.xml"/>"#
        );
    }
    let styles_rid = sheets.len() + 1;
    let _ = writeln!(
        wb_rels,
        r#"  <Relationship Id="rId{styles_rid}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>"#
    );

    let mut write_entry = |name: &str, content: &str| -> Result<(), String> {
        zip.start_file(name, opts)
            .map_err(|e| format!("XLSX 엔트리 생성 실패({name}): {e}"))?;
        zip.write_all(content.as_bytes())
            .map_err(|e| format!("XLSX 쓰기 실패({name}): {e}"))?;
        Ok(())
    };

    write_entry(
        "[Content_Types].xml",
        &format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>
{ct_overrides}</Types>"#
        ),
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
        &format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
{wb_sheets}  </sheets>
</workbook>"#
        ),
    )?;
    write_entry(
        "xl/_rels/workbook.xml.rels",
        &format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
{wb_rels}</Relationships>"#
        ),
    )?;
    write_entry(
        "xl/styles.xml",
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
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
    <xf numFmtId="3" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/>
  </cellXfs>
</styleSheet>"#,
    )?;

    for (idx, sh) in sheets.iter().enumerate() {
        let rows = sh
            .get("rows")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let formulas = sh.get("formulas").and_then(|v| v.as_object());
        let raw_nums = sh.get("raw_nums").and_then(|v| v.as_object());

        let mut xml = String::from(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
        );
        for (r_idx, row_v) in rows.iter().take(2000).enumerate() {
            let row_num = r_idx + 1;
            let Some(cells) = row_v.as_array() else {
                continue;
            };
            let _ = write!(xml, r#"<row r="{row_num}">"#);
            for (c_idx, cell_v) in cells.iter().take(100).enumerate() {
                let rref = format!("{}{row_num}", col_letters(c_idx));
                let ckey = format!("{r_idx},{c_idx}");
                let formula_opt = formulas
                    .and_then(|m| m.get(&ckey))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| s.starts_with('=') && s.len() > 1);
                let num_opt = raw_nums
                    .and_then(|m| m.get(&ckey))
                    .and_then(|v| v.as_f64())
                    .filter(|n| n.is_finite());

                if let Some(f_raw) = formula_opt {
                    let f_expr = f_raw.trim_start_matches('=');
                    if let Some(nv) = num_opt {
                        let _ = write!(
                            xml,
                            r#"<c r="{rref}" s="2"><f>{}</f><v>{nv}</v></c>"#,
                            xml_escape(f_expr)
                        );
                    } else {
                        let _ = write!(
                            xml,
                            r#"<c r="{rref}"><f>{}</f></c>"#,
                            xml_escape(f_expr)
                        );
                    }
                } else if let Some(nv) = num_opt {
                    let style = if r_idx == 0 { r#" s="1""# } else { r#" s="2""# };
                    let _ = write!(xml, r#"<c r="{rref}"{style}><v>{nv}</v></c>"#);
                } else {
                    let txt = match cell_v {
                        Value::String(s) => s.clone(),
                        Value::Number(n) => n.to_string(),
                        Value::Bool(b) => b.to_string(),
                        _ => String::new(),
                    };
                    let style = if r_idx == 0 { r#" s="1""# } else { "" };
                    let _ = write!(
                        xml,
                        r#"<c r="{rref}" t="inlineStr"{style}><is><t>{}</t></is></c>"#,
                        xml_escape(&safe_xlsx_text(&txt))
                    );
                }
            }
            xml.push_str("</row>");
        }
        xml.push_str("</sheetData></worksheet>");
        write_entry(&format!("xl/worksheets/sheet{}.xml", idx + 1), &xml)?;
    }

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

pub fn build_curated_dashboard_spec(
    report_mode: &str,
    intent: &RagQueryIntent,
    agg: &MergedAggregation,
    schedule_opt: Option<&ScheduleBriefing>,
    citations: &[RankedEvidence],
    dept_overview_seed: &[DeptDomainCard],
) -> AiCuratedDashboardSpec {
    if report_mode == "schedule_briefing" {
        if let Some(sched) = schedule_opt {
            let headline = format!(
                "기준일({}) 이후 {}건 과업 · 선행 {}건 연계 브리핑",
                sched.anchor_date,
                sched.upcoming_tasks.len(),
                sched.prior_tasks.len()
            );
            let top_ws: Vec<String> = sched
                .workstreams
                .iter()
                .take(3)
                .map(|w| format!("{}({}건)", w.stream_name, w.post_count))
                .collect();
            let executive_summary = format!(
                "1월 4일 이후 예정·진행 중인 핵심 과업 {}건 중 단기(1주차) 집중 마감이 {}건입니다. 이전 선행 일정 {}건의 완료·진행 맥락을 각 업무 갈래({})에 연결해 바로 참고할 수 있도록 정리했습니다.",
                sched.upcoming_tasks.len(),
                sched.first_week_count,
                sched.prior_tasks.len(),
                if top_ws.is_empty() { "전략기획 전 영역".to_string() } else { top_ws.join(", ") }
            );
            let mut key_takeaways = Vec::new();
            if sched.first_week_count > 0 {
                let top3: Vec<String> = sched
                    .upcoming_tasks
                    .iter()
                    .take(3)
                    .map(|t| format!("{} ({})", t.title, t.due_end))
                    .collect();
                key_takeaways.push(format!("출근 첫 주 최우선 마감: {}", top3.join(" · ")));
            }
            if !sched.pending_decisions.is_empty() {
                key_takeaways.push(format!(
                    "대표님 컨펌 대기·선행 확인 필요 {}건 (사전 결정 후 후속 착수 권장)",
                    sched.pending_decisions.len()
                ));
            }
            if !sched.workstreams.is_empty() {
                key_takeaways.push(format!(
                    "주요 업무 갈래 {}개에서 ~1/3 선행 일정과 1/4 이후 일정이 직접 연계됨",
                    sched.workstreams.len()
                ));
            }

            let cols = vec![
                "선행 (~1/3)".to_string(),
                "1월 1주차 (~1/10)".to_string(),
                "1월 2주차 (1/11~17)".to_string(),
                "1월 하순 (1/18~31)".to_string(),
                "2월~3월 이후".to_string(),
            ];
            let mut rows = Vec::new();
            let mut matrix = Vec::new();
            for ws in &sched.workstreams {
                rows.push(ws.stream_name.clone());
                let mut counts = vec![0usize; 5];
                counts[0] = ws.pre_count;
                for t in &sched.upcoming_tasks {
                    if t.category != ws.stream_name {
                        continue;
                    }
                    match t.period_bucket.as_str() {
                        "1월 1주차 (~1/10)" => counts[1] += 1,
                        "1월 2주차 (1/11~17)" => counts[2] += 1,
                        "1월 하순 (1/18~31)" => counts[3] += 1,
                        _ => counts[4] += 1,
                    }
                }
                matrix.push(counts);
            }

            return AiCuratedDashboardSpec {
                headline,
                executive_summary,
                key_takeaways,
                dept_domains: dept_overview_seed.to_vec(),
                workstreams: sched.workstreams.clone(),
                heatmap_rows: rows,
                heatmap_cols: cols,
                heatmap_matrix: matrix,
            };
        }
    }

    if agg.total_aligned_rows > 0 {
        let headline = format!(
            "{} 확정 집계: {}",
            intent.target_label,
            format_krw_human(agg.grand_total_krw)
        );
        let executive_summary = format!(
            "원천 {}건에서 추출한 정렬 행 {}건을 결정론적으로 합산했습니다. 요청 기간 내 미확보 공백은 {}개월입니다.",
            citations.len(),
            agg.total_aligned_rows,
            agg.missing_months.len()
        );
        let mut key_takeaways = Vec::new();
        for yr in &agg.annual_rollups {
            let yoy = yr
                .yoy_growth_pct
                .map(|p| format!(", 전기 대비 {p:+.1}%"))
                .unwrap_or_default();
            key_takeaways.push(format!(
                "{}년 소계: {} ({}개월 확보{yoy})",
                yr.year,
                format_krw_human(yr.total_krw),
                yr.covered_months_count
            ));
        }
        if !agg.missing_months.is_empty() {
            key_takeaways.push(format!(
                "미확보 공백 {}개월 확인 필요: {}",
                agg.missing_months.len(),
                agg.missing_months.iter().take(6).cloned().collect::<Vec<_>>().join(", ")
            ));
        }
        return AiCuratedDashboardSpec {
            headline,
            executive_summary,
            key_takeaways,
            dept_domains: dept_overview_seed.to_vec(),
            workstreams: Vec::new(),
            heatmap_rows: Vec::new(),
            heatmap_cols: Vec::new(),
            heatmap_matrix: Vec::new(),
        };
    }

    AiCuratedDashboardSpec {
        headline: format!("{} · 핵심 문서 {}건 종합 브리핑", intent.target_label, citations.len()),
        executive_summary: format!(
            "질의 '{}'와 관련된 원천 문서 {}건을 분석해 도메인별 핵심 내용을 구조화했습니다.",
            intent.raw_query,
            citations.len()
        ),
        key_takeaways: citations
            .iter()
            .take(4)
            .map(|c| format!("[{}] {}: {}", c.citation_no, c.asset_title, extract_doc_highlights(&c.snippet)))
            .collect(),
        dept_domains: dept_overview_seed.to_vec(),
        workstreams: Vec::new(),
        heatmap_rows: Vec::new(),
        heatmap_cols: Vec::new(),
        heatmap_matrix: Vec::new(),
    }
}

pub fn apply_gemini_dashboard_overlay(
    spec: &mut AiCuratedDashboardSpec,
    mut schedule_opt: Option<&mut ScheduleBriefing>,
    kakao_summary: &mut String,
    llm_json: &serde_json::Value,
) -> String {
    if let Some(h) = llm_json.get("headline").and_then(|v| v.as_str()).map(str::trim) {
        if !h.is_empty() {
            spec.headline = h.chars().take(160).collect();
        }
    }
    if let Some(ex) = llm_json.get("executive_summary").and_then(|v| v.as_str()).map(str::trim) {
        if !ex.is_empty() {
            spec.executive_summary = ex.chars().take(600).collect();
        }
    }
    if let Some(arr) = llm_json.get("key_takeaways").and_then(|v| v.as_array()) {
        let items: Vec<String> = arr
            .iter()
            .filter_map(|v| v.as_str().map(|s| s.trim().chars().take(180).collect::<String>()))
            .filter(|s| !s.is_empty())
            .take(6)
            .collect();
        if !items.is_empty() {
            spec.key_takeaways = items;
        }
    }
    if let Some(ws_arr) = llm_json.get("workstream_insights").and_then(|v| v.as_array()) {
        for item in ws_arr {
            let sname = item.get("stream_name").and_then(|v| v.as_str()).unwrap_or("").trim();
            if sname.is_empty() {
                continue;
            }
            if let Some(ws) = spec.workstreams.iter_mut().find(|w| w.stream_name == sname) {
                if let Some(pre) = item.get("pre_summary").and_then(|v| v.as_str()).map(str::trim) {
                    if !pre.is_empty() {
                        ws.pre_summary = pre.chars().take(240).collect();
                    }
                }
                if let Some(post) = item.get("post_summary").and_then(|v| v.as_str()).map(str::trim) {
                    if !post.is_empty() {
                        ws.post_summary = post.chars().take(240).collect();
                    }
                }
                if let Some(dep) = item.get("dependency_note").and_then(|v| v.as_str()).map(str::trim) {
                    if !dep.is_empty() {
                        ws.dependency_note = dep.chars().take(240).collect();
                    }
                }
            }
        }
        if let Some(ref mut sched) = schedule_opt {
            sched.workstreams = spec.workstreams.clone();
        }
    }
    if let Some(dept_arr) = llm_json.get("dept_insights").and_then(|v| v.as_array()) {
        for item in dept_arr {
            let dcode = item.get("domain_code").and_then(|v| v.as_str()).unwrap_or("").trim();
            let dname = item.get("domain_name").and_then(|v| v.as_str()).unwrap_or("").trim();
            if let Some(dc) = spec
                .dept_domains
                .iter_mut()
                .find(|d| (!dcode.is_empty() && d.domain_code == dcode) || (!dname.is_empty() && d.domain_name == dname))
            {
                if let Some(cf) = item.get("current_focus").and_then(|v| v.as_str()).map(str::trim) {
                    if !cf.is_empty() {
                        dc.current_focus = cf.chars().take(220).collect();
                    }
                }
                if let Some(sb) = item.get("status_badge").and_then(|v| v.as_str()).map(str::trim) {
                    if !sb.is_empty() {
                        dc.status_badge = sb.chars().take(32).collect();
                    }
                }
            }
        }
    }
    if let Some(kk) = llm_json.get("kakao_summary").and_then(|v| v.as_str()).map(str::trim) {
        if kk.chars().count() >= 20 {
            *kakao_summary = kk.chars().take(500).collect();
        }
    }
    if let Some(tc_arr) = llm_json.get("task_curations").and_then(|v| v.as_array()) {
        if let Some(ref mut sched) = schedule_opt {
            for tc in tc_arr {
                let tname = tc.get("title").and_then(|v| v.as_str()).unwrap_or("").trim();
                let summ = tc.get("summary").and_then(|v| v.as_str()).unwrap_or("").trim();
                if tname.is_empty() || summ.is_empty() {
                    continue;
                }
                if let Some(task) = sched
                    .upcoming_tasks
                    .iter_mut()
                    .find(|t| t.title == tname || t.title.contains(tname) || tname.contains(&t.title))
                {
                    task.summary_line = summ.chars().take(240).collect();
                }
            }
        }
    }

    let mut md = String::new();
    let _ = writeln!(md, "## {}", spec.headline);
    let _ = writeln!(md, "{}\n", spec.executive_summary);
    if !spec.key_takeaways.is_empty() {
        let _ = writeln!(md, "### 핵심 인사이트");
        for k in &spec.key_takeaways {
            let _ = writeln!(md, "- {k}");
        }
    }
    if !spec.workstreams.is_empty() {
        let _ = writeln!(md, "\n### 업무 갈래별 선행(~1/3) → 후속(1/4~) 연계");
        for ws in &spec.workstreams {
            let _ = writeln!(
                md,
                "- **{}** ({}): {} → {} | {}",
                ws.stream_name, ws.owner_hint, ws.pre_summary, ws.post_summary, ws.dependency_note
            );
        }
    }
    md
}

pub fn build_rag_interactive_dashboard_html(
    report: &AtlasRagReportPayload,
    css_href: &str,
    js_href: &str,
    include_ref: bool,
    run_public_id: &str,
    csrf_tok: &str,
) -> String {
    let title_esc = html_escape(&report.title);
    let css_esc = html_escape(css_href);
    let js_esc = html_escape(js_href);
    let run_esc = html_escape(run_public_id);
    let csrf_esc = html_escape(csrf_tok);
    let payload_json = serde_json::to_string(report).unwrap_or_else(|_| "{}".to_string());
    let payload_esc = html_escape(&payload_json);
    let headline_esc = report
        .dashboard
        .as_ref()
        .map(|d| html_escape(&d.headline))
        .unwrap_or_else(|| title_esc.clone());
    let summary_esc = report
        .dashboard
        .as_ref()
        .map(|d| html_escape(&d.executive_summary))
        .unwrap_or_else(|| html_escape(&report.kakao_summary));
    let ref_flag = if include_ref { "1" } else { "0" };

    format!(
        r#"<!doctype html>
<html lang="ko" data-theme="light">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title_esc} · MOA AI 인터랙티브 대시보드</title>
<link rel="stylesheet" href="{css_esc}">
<script src="{js_esc}" defer></script>
</head>
<body>
<main id="atlas-dash-root" class="adash" data-include-ref="{ref_flag}" data-run-id="{run_esc}" data-csrf="{csrf_esc}">
  <section class="adash-ssr-fallback">
    <p class="adash-kicker">MOA Data Atlas · AI Interactive Dashboard</p>
    <h1>{headline_esc}</h1>
    <p>{summary_esc}</p>
    <p class="adash-muted">대시보드 인터랙션 스크립트를 불러오는 중입니다…</p>
  </section>
</main>
<div id="atlas-dashboard-data" hidden>{payload_esc}</div>
</body>
</html>"#
    )
}

pub fn build_rag_four_slide_html(report: &AtlasRagReportPayload) -> String {
    let agg = &report.aggregation;
    let title_esc = html_escape(&report.title);
    let kakao_esc = html_escape(&report.kakao_summary);

    let (slide1_body, slide2_section, slide3_section) = if agg.total_aligned_rows > 0 {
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

        let s1 = format!(
            r#"<div class="kpis"><div class="kpi"><span class="kpi__lbl">확정 병합 합계 ({metric})</span><strong class="kpi__val">{grand}</strong><small>정렬 {rcnt}행 · 결정론적 합산</small></div>{annual_cards}</div><div class="box">{kakao_esc}</div>"#,
            metric = html_escape(&agg.metric_label),
            grand = html_escape(&format_krw_human(agg.grand_total_krw)),
            rcnt = agg.total_aligned_rows,
        );
        let s2 = format!(
            r#"<section class="slide" data-label="Slide 2 · 월별 추이 및 상세"><div class="kicker">Slide 2 · 월별 확정 집계</div><h2>월별 {metric} 추이 및 근거</h2><svg viewBox="0 0 920 210" width="100%" height="210" role="img" aria-label="월별 추이 막대 차트">{svg_bars}</svg><div class="tbl-wrap"><table><thead><tr><th>연월</th><th class="num">금액(원)</th><th class="num">행수</th><th>출처</th><th>근거</th></tr></thead><tbody>{monthly_rows_html}</tbody></table></div></section>"#,
            metric = html_escape(&agg.metric_label),
        );
        let s3 = format!(
            r#"<section class="slide" data-label="Slide 3 · 커버리지 및 공백 진단"><div class="kicker">Slide 3 · 인수인계 공백 레이더</div><h2>요청 기간({pstart} ~ {pend}) 확보 현황</h2><div>{missing_badges}</div><div class="box">{insight_esc}</div></section>"#,
            pstart = html_escape(&report.intent.period_start),
            pend = html_escape(&report.intent.period_end),
            insight_esc = html_escape(&report.insight_markdown),
        );
        (s1, s2, s3)
    } else if let Some(ref sched) = report.schedule {
        let max_cnt = sched.bucket_counts.iter().map(|(_, v)| *v).max().unwrap_or(1).max(1);
        let mut svg_bars = String::new();
        let bar_count = sched.bucket_counts.len().max(1);
        let chart_w = 880.0f64;
        let step = chart_w / (bar_count as f64);
        let bar_w = (step * 0.55).clamp(18.0, 56.0);
        for (idx, (lbl_raw, cnt)) in sched.bucket_counts.iter().enumerate() {
            let h = ((*cnt as f64) / (max_cnt as f64)) * 135.0;
            let x = 20.0 + (idx as f64) * step + (step - bar_w) / 2.0;
            let y = 165.0 - h;
            let lbl = html_escape(lbl_raw);
            let cx = x + bar_w / 2.0;
            let _ = write!(
                svg_bars,
                r##"<rect x="{x:.1}" y="{y:.1}" width="{bar_w:.1}" height="{h:.1}" rx="6" fill="#0f6a5c"/><text x="{cx:.1}" y="{ty:.1}" text-anchor="middle" font-size="12" font-weight="700" fill="#0f172a">{cnt}건</text><text x="{cx:.1}" y="192" text-anchor="middle" font-size="11" fill="#334155">{lbl}</text>"##,
                ty = (y - 6.0).max(14.0),
            );
        }

        let mut task_rows = String::new();
        for t in sched.upcoming_tasks.iter().take(18) {
            let act_txt = if !t.summary_line.is_empty() {
                t.summary_line.as_str()
            } else if !t.action_items.is_empty() {
                t.action_items[0].as_str()
            } else {
                "-"
            };
            let pre_txt = if t.predecessor_links.is_empty() {
                "-".to_string()
            } else {
                t.predecessor_links
                    .iter()
                    .take(2)
                    .map(|p| format!("{} {}", p.due_end.get(5..).unwrap_or(&p.due_end), p.title))
                    .collect::<Vec<_>>()
                    .join(" · ")
            };
            let _ = write!(
                task_rows,
                "<tr><td>{}</td><td>{}</td><td>{}</td><td><strong>{}</strong></td><td>{}</td><td>{}</td></tr>",
                html_escape(if t.due_raw.is_empty() { &t.due_end } else { &t.due_raw }),
                html_escape(&t.category),
                html_escape(if t.status.is_empty() { "예정" } else { &t.status }),
                html_escape(&t.title),
                html_escape(&pre_txt),
                html_escape(act_txt),
            );
        }

        let mut badge_html = String::new();
        for d in sched.pending_decisions.iter().take(6) {
            let _ = write!(
                badge_html,
                "<span class=\"pill pill--miss\">확인·컨펌: {}</span> ",
                html_escape(&d.title)
            );
        }
        for h in sched.handover_docs.iter().take(5) {
            let _ = write!(
                badge_html,
                "<span class=\"pill pill--ok\">인수인계: {}</span> ",
                html_escape(&h.title)
            );
        }

        let s1 = format!(
            r#"<div class="kpis">
  <div class="kpi"><span class="kpi__lbl">기준일 이후 예정·진행 과업</span><strong class="kpi__val">{up}건</strong><small>기준일 {anc}</small></div>
  <div class="kpi"><span class="kpi__lbl">단기(첫 주) 집중 마감</span><strong class="kpi__val">{fw}건</strong><small>우선 착수 필요</small></div>
  <div class="kpi"><span class="kpi__lbl">미결·컨펌 대기 / 인수인계</span><strong class="kpi__val">{pd}건 / {hd}건</strong><small>선행 확인 항목</small></div>
</div>
<div class="box">{kakao_esc}</div>"#,
            up = sched.upcoming_tasks.len(),
            anc = html_escape(&sched.anchor_date),
            fw = sched.first_week_count,
            pd = sched.pending_decisions.len(),
            hd = sched.handover_docs.len(),
        );
        let s2 = format!(
            r#"<section class="slide" data-label="Slide 2 · 주차별 마감 타임라인"><div class="kicker">Slide 2 · 업무 일정 로드맵</div><h2>마감 시기별 과업 분포 및 선행·후속 실행 목록</h2><svg viewBox="0 0 920 210" width="100%" height="210" role="img" aria-label="주차별 업무 일정 분포">{svg_bars}</svg><div class="tbl-wrap"><table><thead><tr><th>마감 기한</th><th>갈래</th><th>상태</th><th>과업명</th><th>연관 선행 일정</th><th>핵심 내용</th></tr></thead><tbody>{task_rows}</tbody></table></div></section>"#
        );
        let s3 = format!(
            r#"<section class="slide" data-label="Slide 3 · 종합 브리핑 및 인수인계"><div class="kicker">Slide 3 · 인수인계 · 결정 대기 체크포인트</div><h2>업무 내용 종합 및 선행 확인 사항</h2><div>{badge_html}</div><div class="box">{insight_esc}</div></section>"#,
            insight_esc = html_escape(&report.insight_markdown),
        );
        (s1, s2, s3)
    } else {
        let mut doc_rows = String::new();
        for c in report.citations.iter().take(10) {
            let _ = write!(
                doc_rows,
                "<tr><td>[{}]</td><td><strong>{}</strong></td><td>{}</td><td>{}</td></tr>",
                c.citation_no,
                html_escape(&c.asset_title),
                html_escape(&c.dept_code),
                html_escape(&extract_doc_highlights(&c.snippet)),
            );
        }
        let s1 = format!(
            r#"<div class="kpis">
  <div class="kpi"><span class="kpi__lbl">분석 주제</span><strong class="kpi__val">{lbl}</strong><small>정성 문서 종합</small></div>
  <div class="kpi"><span class="kpi__lbl">참조 원천 문서</span><strong class="kpi__val">{cnt}건</strong><small>근거 기반 추출</small></div>
  <div class="kpi"><span class="kpi__lbl">실행 모드</span><strong class="kpi__val">{mode}</strong><small>{model}</small></div>
</div>
<div class="box">{kakao_esc}</div>"#,
            lbl = html_escape(&report.intent.target_label),
            cnt = report.citations.len(),
            mode = html_escape(&report.ai_mode),
            model = html_escape(&report.ai_model),
        );
        let s2 = format!(
            r#"<section class="slide" data-label="Slide 2 · 종합 분석 인사이트"><div class="kicker">Slide 2 · 핵심 내용 종합</div><h2>문서 기반 종합 인사이트</h2><div class="box">{insight_esc}</div></section>"#,
            insight_esc = html_escape(&report.insight_markdown),
        );
        let s3 = format!(
            r#"<section class="slide" data-label="Slide 3 · 주요 근거 발췌"><div class="kicker">Slide 3 · 근거 문서 핵심 발췌</div><h2>참조 문서별 핵심 내용</h2><div class="tbl-wrap"><table><thead><tr><th>번호</th><th>문서명</th><th>부서</th><th>핵심 발췌</th></tr></thead><tbody>{doc_rows}</tbody></table></div></section>"#
        );
        (s1, s2, s3)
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
.pill {{ display: inline-block; padding: 4px 10px; border-radius: 999px; font-size: 12px; font-weight: 700; margin: 3px; white-space: nowrap; }}
.pill--ok {{ background: #dcfce7; color: #166534; }}
.pill--miss {{ background: #fee2e2; color: #991b1b; }}
td {{ overflow-wrap: break-word; }}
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
  {slide1_body}
</section>
{slide2_section}
{slide3_section}
<section class="slide" data-label="Slide 4 · 원천 출처 계보">
  <div class="kicker">Slide 4 · 출처 계보 및 감사 추적</div>
  <h2>참조 원천 목록 ({cit_cnt}건)</h2>
  <div class="tbl-wrap"><table><thead><tr><th>번호</th><th>원천 자산명</th><th>시스템</th><th>부서</th><th>시트/위치</th></tr></thead><tbody>{cit_rows}</tbody></table></div>
</section>
</body>
</html>"#,
        mode = html_escape(&report.ai_mode),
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
            report_mode: "metric_aggregation".to_string(),
            intent,
            aggregation: agg,
            schedule: None,
            dashboard: None,
            adaptive_blocks: None,
            gemini_hint: String::new(),
            followups: Vec::new(),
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

    #[test]
    fn builds_schedule_briefing_html_without_zero_krw_template() {
        use crate::atlas_rag::{ScheduleBriefing, ScheduleTaskItem};
        let intent = parse_atlas_query_intent("전략기획실 1월 4일 출근 이후 업무 일정 요약해 줘", None, None);
        let agg = aggregate_cross_source_tables(&intent, &[]);
        let sched = ScheduleBriefing {
            anchor_date: "2027-01-04".to_string(),
            upcoming_tasks: vec![ScheduleTaskItem {
                citation_no: 1,
                asset_public_id: "u1".to_string(),
                title: "[산업바우처] 원클릭 제출".to_string(),
                category: "산업·수출바우처".to_string(),
                status: "할 일".to_string(),
                due_raw: "2027-01-04 ~ 2027-01-05".to_string(),
                due_start: "2027-01-04".to_string(),
                due_end: "2027-01-05".to_string(),
                priority: "높음".to_string(),
                action_items: vec!["국민연금 EDI 명부 발급".to_string()],
                summary_line: String::new(),
                dept_code: "strategy".to_string(),
                source_system: "notion_page".to_string(),
                ..Default::default()
            }],
            first_week_count: 1,
            pending_decisions: vec![],
            handover_docs: vec![],
            bucket_counts: vec![("1월 1주차 (~1/10)".to_string(), 1)],
            prior_tasks: vec![],
            workstreams: vec![],
        };
        let (md, kakao) = build_adaptive_insight_and_kakao(&intent, &agg, Some(&sched), &[]);
        assert!(kakao.contains("예정·진행 1건"));
        let mut report = AtlasRagReportPayload {
            title: "전략기획실 업무 일정".to_string(),
            ai_mode: "deterministic".to_string(),
            ai_model: "none".to_string(),
            report_mode: "schedule_briefing".to_string(),
            intent: intent.clone(),
            aggregation: agg.clone(),
            schedule: Some(sched.clone()),
            dashboard: None,
            adaptive_blocks: None,
            gemini_hint: String::new(),
            followups: Vec::new(),
            insight_markdown: md,
            kakao_summary: kakao,
            citations: vec![],
        };
        report.dashboard = Some(build_curated_dashboard_spec(
            "schedule_briefing",
            &intent,
            &agg,
            Some(&sched),
            &[],
            &[],
        ));
        let html = build_rag_four_slide_html(&report);
        assert_eq!(html.matches("<section class=\"slide\"").count(), 4);
        assert!(!html.contains("0원"));
        assert!(html.contains("[산업바우처] 원클릭 제출"));

        let dash_html = build_rag_interactive_dashboard_html(
            &report,
            "/tbox/assets/atlas-dashboard.css",
            "/tbox/assets/atlas-dashboard.js",
            false,
            "run-uuid-test",
            "csrf-test",
        );
        assert!(dash_html.contains("id=\"atlas-dash-root\""));
        assert!(dash_html.contains("data-run-id=\"run-uuid-test\""));
        assert!(dash_html.contains("id=\"atlas-dashboard-data\""));
        assert!(!dash_html.contains("<script>"));

        let wb = serde_json::json!({
            "sheets": [
                {
                    "name": "기공료 집계",
                    "rows": [["월", "금액"], ["2026-01", "1000"], ["합계", "1000"]],
                    "formulas": { "2,1": "=SUM(B2:B2)" },
                    "raw_nums": { "1,1": 1000, "2,1": 1000 }
                }
            ]
        });
        let xlsx = build_custom_workbook_xlsx_bytes(&wb).expect("custom xlsx build");
        assert!(xlsx.starts_with(b"PK"));
        assert!(xlsx.len() > 200);
    }
}

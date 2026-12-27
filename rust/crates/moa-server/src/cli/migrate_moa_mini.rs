#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;

use moa_core::atlas_profiler::{
    classify_topics, extract_looker_studio_urls, extract_period_months, infer_data_type,
    detect_unit_hint, normalize_column_metric, period_bounds,
};
use moa_core::sensitive::scan_text_sensitive;
use moa_db::atlas::{UpsertAtlasAssetInput, UpsertAtlasBlockInput, UpsertAtlasColumnInput};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::{load_db_and_config, option_val, EXIT_BAD_USAGE, EXIT_FAIL, EXIT_OK};

#[derive(Deserialize)]
#[serde(tag = "kind")]
enum ExportRecord {
    #[serde(rename = "department")]
    Department {
        dept_code: String,
        dept_name: String,
        domain: String,
        #[serde(default)]
        notion_root_id: String,
    },
    #[serde(rename = "notion_item")]
    NotionItem {
        external_id: String,
        dept_code: String,
        title: String,
        summary: String,
        body_clean: String,
        content_sha256: String,
    },
    #[serde(rename = "vault_asset")]
    VaultAsset {
        external_id: String,
        folder_trail: String,
        node_kind: String,
        title: String,
        summary: String,
        dept_code: String,
        size_bytes: i64,
        file_ext: String,
        content_sha256: String,
        blocks: Vec<VaultBlock>,
    },
}

#[derive(Deserialize)]
struct VaultBlock {
    block_id: String,
    format_kind: String,
    block_title: String,
    location_label: String,
    headers_json: String,
    period_tags_json: String,
    table_rows_json: String,
    excerpt_text: String,
}

fn sha256_hex_str(s: &str) -> String {
    let mut h = Sha256::new();
    h.update(s.as_bytes());
    hex::encode(h.finalize())
}

fn clean_nul(s: &str) -> String {
    if s.contains('\0') {
        s.replace('\0', "")
    } else {
        s.to_string()
    }
}

fn clean_nul_json(v: Value) -> Value {
    match v {
        Value::String(s) => Value::String(clean_nul(&s)),
        Value::Array(arr) => Value::Array(arr.into_iter().map(clean_nul_json).collect()),
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(k, val)| (clean_nul(&k), clean_nul_json(val)))
                .collect(),
        ),
        other => other,
    }
}

fn map_block_kind(fmt: &str) -> &'static str {
    match fmt {
        "workbook_table" => "sheet_table",
        "ppt_slide" => "ppt_slide",
        "ppt_table" => "ppt_table",
        "pdf_page" => "pdf_page",
        "doc_section" => "doc_section",
        "doc_table" => "doc_table",
        _ => "file_note",
    }
}

fn map_doc_genre(node_kind: &str) -> &'static str {
    match node_kind {
        "workbook" => "sheet_ledger",
        "presentation" => "slide_report",
        "pdf" => "pdf_doc",
        "document" => "policy_sop",
        _ => "general",
    }
}

pub async fn cmd_migrate_moa_mini(args: &[String]) -> i32 {
    let Some(input_str) = option_val(args, "input") else {
        eprintln!("[사용법] moa_cli migrate-moa-mini --input <ndjson_path> [--owner-username pkdkak1] [--env <.env>]");
        return EXIT_BAD_USAGE;
    };
    let owner_username = option_val(args, "owner-username").unwrap_or("pkdkak1");
    let env_path = option_val(args, "env").map(PathBuf::from);

    let (_cfg, db) = match load_db_and_config(env_path.as_deref()).await {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[오류] {e}");
            return EXIT_FAIL;
        }
    };

    let owner = match db.find_user_by_username(owner_username).await {
        Ok(Some(u)) => u,
        Ok(None) => {
            eprintln!("[오류] 소유자 계정 '{owner_username}' 을 public.users 에서 찾을 수 없습니다");
            return EXIT_FAIL;
        }
        Err(e) => {
            eprintln!("[오류] 사용자 조회 실패: {e}");
            return EXIT_FAIL;
        }
    };

    let file = match File::open(input_str) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("[오류] NDJSON 파일 열기 실패({input_str}): {e}");
            return EXIT_FAIL;
        }
    };

    let reader = BufReader::new(file);
    let mut depts = 0usize;
    let mut notions = 0usize;
    let mut vaults = 0usize;
    let mut total_blocks = 0usize;
    let mut total_cols = 0usize;
    let mut discovered_lookers: Vec<(i64, String)> = Vec::new();

    for (line_no, line_res) in reader.lines().enumerate() {
        let line = match line_res {
            Ok(l) => l,
            Err(e) => {
                eprintln!("[오류] 줄 {} 읽기 실패: {e}", line_no + 1);
                return EXIT_FAIL;
            }
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let rec: ExportRecord = match serde_json::from_str(trimmed) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("[오류] 줄 {} JSON 파싱 실패: {e}", line_no + 1);
                return EXIT_FAIL;
            }
        };

        match rec {
            ExportRecord::Department {
                dept_code,
                dept_name,
                domain,
                notion_root_id,
            } => {
                let res = sqlx::query(
                    "INSERT INTO public.atlas_departments (dept_code, dept_name, domain, notion_root_id) \
                     VALUES ($1, $2, $3, $4) \
                     ON CONFLICT (dept_code) DO UPDATE SET \
                       notion_root_id = CASE WHEN EXCLUDED.notion_root_id <> '' THEN EXCLUDED.notion_root_id ELSE public.atlas_departments.notion_root_id END",
                )
                .bind(&dept_code)
                .bind(&dept_name)
                .bind(&domain)
                .bind(&notion_root_id)
                .execute(db.pool())
                .await;
                if let Err(e) = res {
                    eprintln!("[오류] 부서 업서트 실패({dept_code}): {e}");
                    return EXIT_FAIL;
                }
                depts += 1;
            }
            ExportRecord::NotionItem {
                external_id,
                dept_code,
                title,
                summary,
                body_clean,
                content_sha256,
            } => {
                let title = clean_nul(&title);
                let summary = clean_nul(&summary);
                let body_clean = clean_nul(&body_clean);
                let combined = format!("{title}\n{summary}\n{body_clean}");
                let months = extract_period_months(&combined);
                let (pmin, pmax) = period_bounds(&months);
                let topics = classify_topics(&combined);
                let sens = scan_text_sensitive(&combined);
                let sens_json = json!(sens);
                let empty_headers = json!([]);
                let empty_rows = json!([]);
                let block_sha = sha256_hex_str(&body_clean);
                let block = UpsertAtlasBlockInput {
                    block_index: 0,
                    block_kind: "notion_section",
                    block_title: &title,
                    location_label: "Notion 본문",
                    headers_json: &empty_headers,
                    rows_json: &empty_rows,
                    plain_text: &body_clean,
                    period_months: &months,
                    topic_tags: &topics,
                    row_count: 0,
                    block_sha256: &block_sha,
                };
                let dept = if dept_code.is_empty() { "strategy" } else { &dept_code };
                let asset_in = UpsertAtlasAssetInput {
                    connection_id: None,
                    source_system: "notion_page",
                    external_id: &external_id,
                    external_url: "",
                    folder_trail: "Notion (moa-mini 이관)",
                    title: &title,
                    summary: &summary,
                    dept_code: dept,
                    doc_genre: "meeting_handover",
                    work_status: "active",
                    is_reference_archive: false,
                    owner_user_id: owner.id,
                    team_id: None,
                    visibility: "company",
                    sensitivity_flags: &sens_json,
                    period_min: &pmin,
                    period_max: &pmax,
                    covered_months: &months,
                    topic_tags: &topics,
                    sheet_or_tab_names: &[],
                    row_count: 0,
                    block_count: 1,
                    byte_size: body_clean.len() as i64,
                    file_ext: "md",
                    content_sha256: &content_sha256,
                };
                match db.upsert_atlas_asset_with_children(&asset_in, &[], &[block]).await {
                    Ok(asset_id) => {
                        notions += 1;
                        total_blocks += 1;
                        for lurl in extract_looker_studio_urls(&combined) {
                            discovered_lookers.push((asset_id, lurl));
                        }
                    }
                    Err(e) => {
                        eprintln!("[오류] Notion 자산 적재 실패({external_id}): {e}");
                        return EXIT_FAIL;
                    }
                }
            }
            ExportRecord::VaultAsset {
                external_id,
                folder_trail,
                node_kind,
                title,
                summary,
                dept_code,
                size_bytes,
                file_ext,
                content_sha256,
                blocks,
            } => {
                let title = clean_nul(&title);
                let summary = clean_nul(&summary);
                let folder_trail = clean_nul(&folder_trail);
                let mut asset_months = BTreeSet::new();
                let mut asset_topics = BTreeSet::new();
                let mut tab_names = BTreeSet::new();
                let mut total_rows = 0i32;

                let mut parsed_blocks = Vec::with_capacity(blocks.len());
                let mut parsed_cols: Vec<(String, i32, String, String, String, String, Value)> =
                    Vec::new();

                for (idx, b) in blocks.iter().enumerate() {
                    let h_val: Value = clean_nul_json(
                        serde_json::from_str(&b.headers_json).unwrap_or_else(|_| json!([])),
                    );
                    let r_val: Value = clean_nul_json(
                        serde_json::from_str(&b.table_rows_json).unwrap_or_else(|_| json!([])),
                    );
                    let b_title = clean_nul(&b.block_title);
                    let b_loc = clean_nul(&b.location_label);
                    let b_excerpt = clean_nul(&b.excerpt_text);
                    let p_tags: Vec<String> =
                        serde_json::from_str(&b.period_tags_json).unwrap_or_default();

                    let mut b_months = extract_period_months(&format!(
                        "{}\n{}\n{}",
                        b_title,
                        b_loc,
                        &b_excerpt.chars().take(4000).collect::<String>()
                    ));
                    for pm in p_tags {
                        if pm.len() == 7 && !b_months.contains(&pm) {
                            b_months.push(pm);
                        }
                    }
                    b_months.sort();
                    b_months.dedup();
                    for m in &b_months {
                        asset_months.insert(m.clone());
                    }

                    let b_topics = classify_topics(&format!(
                        "{}\n{}\n{}",
                        b_title,
                        b.headers_json,
                        &b_excerpt.chars().take(4000).collect::<String>()
                    ));
                    for t in &b_topics {
                        asset_topics.insert(t.clone());
                    }

                    let rc = r_val.as_array().map(|a| a.len() as i32).unwrap_or(0);
                    total_rows += rc;
                    let kind = map_block_kind(&b.format_kind);
                    if kind == "sheet_table" && !b_loc.is_empty() {
                        tab_names.insert(b_loc.clone());
                    }
                    if let Some(h_arr) = h_val.as_array() {
                        for (c_idx, hv) in h_arr.iter().enumerate() {
                            if let Some(cname) = hv.as_str() {
                                let c_clean = cname.trim();
                                if !c_clean.is_empty() && parsed_cols.len() < 300 {
                                    parsed_cols.push((
                                        b_loc.clone(),
                                        c_idx as i32,
                                        c_clean.to_string(),
                                        normalize_column_metric(c_clean).to_string(),
                                        infer_data_type(&[]).to_string(),
                                        detect_unit_hint(c_clean, &[]).to_string(),
                                        json!([]),
                                    ));
                                }
                            }
                        }
                    }

                    parsed_blocks.push((
                        idx as i32,
                        kind,
                        b_title,
                        b_loc,
                        h_val,
                        r_val,
                        b_excerpt,
                        b_months,
                        b_topics,
                        rc,
                        sha256_hex_str(&b.block_id),
                    ));
                }

                for m in extract_period_months(&format!("{title}\n{folder_trail}\n{summary}")) {
                    asset_months.insert(m);
                }
                for t in classify_topics(&format!("{title}\n{folder_trail}\n{summary}")) {
                    asset_topics.insert(t);
                }

                let months_vec: Vec<String> = asset_months.into_iter().collect();
                let (pmin, pmax) = period_bounds(&months_vec);
                let topics_vec: Vec<String> = asset_topics.into_iter().collect();
                let tabs_vec: Vec<String> = tab_names.into_iter().collect();
                let sens_json = json!({});
                let dept = if dept_code.is_empty() { "strategy" } else { &dept_code };

                let col_inputs: Vec<UpsertAtlasColumnInput<'_>> = parsed_cols
                    .iter()
                    .map(|c| UpsertAtlasColumnInput {
                        sheet_or_section: &c.0,
                        col_ordinal: c.1,
                        col_name: &c.2,
                        normalized_metric: &c.3,
                        data_type: &c.4,
                        unit_hint: &c.5,
                        sample_values: &c.6,
                    })
                    .collect();

                let blk_inputs: Vec<UpsertAtlasBlockInput<'_>> = parsed_blocks
                    .iter()
                    .map(|b| UpsertAtlasBlockInput {
                        block_index: b.0,
                        block_kind: b.1,
                        block_title: &b.2,
                        location_label: &b.3,
                        headers_json: &b.4,
                        rows_json: &b.5,
                        plain_text: &b.6,
                        period_months: &b.7,
                        topic_tags: &b.8,
                        row_count: b.9,
                        block_sha256: &b.10,
                    })
                    .collect();

                let asset_in = UpsertAtlasAssetInput {
                    connection_id: None,
                    source_system: "reference_vault",
                    external_id: &external_id,
                    external_url: "",
                    folder_trail: &folder_trail,
                    title: &title,
                    summary: &summary,
                    dept_code: dept,
                    doc_genre: map_doc_genre(&node_kind),
                    work_status: "reference",
                    is_reference_archive: true,
                    owner_user_id: owner.id,
                    team_id: None,
                    visibility: "owner_only",
                    sensitivity_flags: &sens_json,
                    period_min: &pmin,
                    period_max: &pmax,
                    covered_months: &months_vec,
                    topic_tags: &topics_vec,
                    sheet_or_tab_names: &tabs_vec,
                    row_count: total_rows,
                    block_count: blk_inputs.len() as i32,
                    byte_size: size_bytes,
                    file_ext: &file_ext,
                    content_sha256: &content_sha256,
                };

                if let Err(e) = db
                    .upsert_atlas_asset_with_children(&asset_in, &col_inputs, &blk_inputs)
                    .await
                {
                    eprintln!("[오류] 이전 직장 금고 파일 적재 실패({external_id}): {e}");
                    return EXIT_FAIL;
                }
                vaults += 1;
                total_blocks += blk_inputs.len();
                total_cols += col_inputs.len();
            }
        }
    }

    // Register auto-discovered Looker Studio URLs from Notion
    let mut looker_count = 0usize;
    for (up_id, lurl) in discovered_lookers {
        let empty = json!({});
        let empty_arr = json!([]);
        let l_title = format!("Looker Studio 리포트 ({})", lurl.rsplit('/').next().unwrap_or("report"));
        let l_in = UpsertAtlasAssetInput {
            connection_id: None,
            source_system: "looker_studio",
            external_id: &lurl,
            external_url: &lurl,
            folder_trail: "Looker Studio (자동 발굴)",
            title: &l_title,
            summary: "Notion 문서 내 링크에서 자동 발굴된 무료 Looker Studio 리포트",
            dept_code: "data_team",
            doc_genre: "dashboard",
            work_status: "active",
            is_reference_archive: false,
            owner_user_id: owner.id,
            team_id: None,
            visibility: "company",
            sensitivity_flags: &empty,
            period_min: "",
            period_max: "",
            covered_months: &[],
            topic_tags: &[],
            sheet_or_tab_names: &[],
            row_count: 0,
            block_count: 1,
            byte_size: 0,
            file_ext: "url",
            content_sha256: &sha256_hex_str(&lurl),
        };
        let b = UpsertAtlasBlockInput {
            block_index: 0,
            block_kind: "looker_snapshot",
            block_title: &l_title,
            location_label: &lurl,
            headers_json: &empty_arr,
            rows_json: &empty_arr,
            plain_text: &lurl,
            period_months: &[],
            topic_tags: &[],
            row_count: 0,
            block_sha256: &sha256_hex_str(&lurl),
        };
        if let Ok(dn_id) = db.upsert_atlas_asset_with_children(&l_in, &[], &[b]).await {
            let _ = db
                .upsert_atlas_lineage_edge(up_id, dn_id, "doc_embeds_link", "Notion 본문 내 Looker Studio 링크", owner.id)
                .await;
            looker_count += 1;
        }
    }

    println!(
        "{}",
        json!({
            "ok": true,
            "owner_username": owner.username,
            "owner_user_id": owner.id,
            "departments": depts,
            "notion_assets": notions,
            "vault_assets": vaults,
            "blocks": total_blocks,
            "columns": total_cols,
            "looker_discovered": looker_count,
        })
    );
    EXIT_OK
}

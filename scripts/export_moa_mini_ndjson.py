#!/usr/bin/env python3
"""Read-only exporter: moa_mini.db (SQLite POC) -> NDJSON stream for `moa_cli migrate-moa-mini`."""

from __future__ import annotations

import argparse
import json
import sqlite3
from pathlib import Path


def build_folder_trails(conn: sqlite3.Connection) -> dict[str, str]:
    rows = conn.execute(
        "SELECT id, parent_id, name FROM archive_nodes WHERE node_kind = 'folder' AND is_trashed = 0"
    ).fetchall()
    nodes = {r[0]: (r[1], r[2]) for r in rows}
    cache: dict[str, str] = {}

    def resolve(fid: str | None) -> str:
        if not fid or fid not in nodes:
            return ""
        if fid in cache:
            return cache[fid]
        seen = set()
        parts = []
        cur = fid
        while cur and cur in nodes and cur not in seen:
            seen.add(cur)
            pid, name = nodes[cur]
            parts.append(name)
            cur = pid
        trail = " / ".join(reversed(parts))
        cache[fid] = trail
        return trail

    for fid in nodes:
        resolve(fid)
    return cache


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--sqlite", required=True, help="Path to moa_mini.db")
    parser.add_argument("--output", required=True, help="Output NDJSON path")
    args = parser.parse_args()

    db_path = Path(args.sqlite).resolve()
    conn = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True)
    conn.row_factory = sqlite3.Row

    out_path = Path(args.output)
    out_path.parent.mkdir(parents=True, exist_ok=True)

    counts = {"department": 0, "notion_item": 0, "vault_asset": 0, "vault_blocks": 0}
    with out_path.open("w", encoding="utf-8") as fh:
        # 1. Departments
        for r in conn.execute(
            "SELECT dept_code, dept_name, domain, notion_root_id, notion_root_label, last_collected_at "
            "FROM collector_departments ORDER BY dept_code"
        ):
            rec = {
                "kind": "department",
                "dept_code": r["dept_code"],
                "dept_name": r["dept_name"],
                "domain": r["domain"],
                "notion_root_id": r["notion_root_id"] or "",
            }
            fh.write(json.dumps(rec, ensure_ascii=False) + "\n")
            counts["department"] += 1

        # 2. Notion items (real collected items, excluding synthetic seed demos)
        for r in conn.execute(
            "SELECT ai.id, ai.title, ai.summary, ai.body_clean, ai.lineage_sha256, ai.updated_at, "
            "       COALESCE(cr.external_id, ai.id) AS ext_id, "
            "       COALESCE(cr.owner_dept_code, 'strategy') AS dept_code, "
            "       COALESCE(cr.content_sha256, ai.lineage_sha256) AS content_sha "
            "FROM archive_items ai "
            "LEFT JOIN collector_registry cr ON cr.archive_item_id = ai.id "
            "WHERE ai.source_type = 'notion'"
        ):
            rec = {
                "kind": "notion_item",
                "external_id": r["ext_id"],
                "dept_code": r["dept_code"],
                "title": r["title"],
                "summary": r["summary"],
                "body_clean": r["body_clean"],
                "content_sha256": r["content_sha"],
                "updated_at": r["updated_at"],
            }
            fh.write(json.dumps(rec, ensure_ascii=False) + "\n")
            counts["notion_item"] += 1

        # 3. Reference vault files + smart blocks
        trails = build_folder_trails(conn)
        for r in conn.execute(
            "SELECT id, parent_id, node_kind, name, summary, dept_code, mime_type, size_bytes, "
            "       lineage_sha256, file_ext, updated_at "
            "FROM archive_nodes WHERE node_kind != 'folder' AND is_trashed = 0"
        ):
            node_id = r["id"]
            blocks = []
            for b in conn.execute(
                "SELECT block_id, format_kind, block_title, location_label, sheet_idx, "
                "       headers_json, period_tags_json, table_rows_json, excerpt_text "
                "FROM archive_smart_blocks WHERE node_id = ? ORDER BY sheet_idx ASC, block_id ASC",
                (node_id,),
            ):
                blocks.append(
                    {
                        "block_id": b["block_id"],
                        "format_kind": b["format_kind"],
                        "block_title": b["block_title"],
                        "location_label": b["location_label"],
                        "sheet_idx": b["sheet_idx"],
                        "headers_json": b["headers_json"],
                        "period_tags_json": b["period_tags_json"],
                        "table_rows_json": b["table_rows_json"],
                        "excerpt_text": b["excerpt_text"],
                    }
                )
            counts["vault_blocks"] += len(blocks)
            rec = {
                "kind": "vault_asset",
                "external_id": node_id,
                "folder_trail": trails.get(r["parent_id"], "참조 자료함 (이전 직장)"),
                "node_kind": r["node_kind"],
                "title": r["name"],
                "summary": r["summary"] or "",
                "dept_code": r["dept_code"] or "strategy",
                "size_bytes": int(r["size_bytes"] or 0),
                "file_ext": r["file_ext"] or "",
                "content_sha256": r["lineage_sha256"] or "",
                "blocks": blocks,
            }
            fh.write(json.dumps(rec, ensure_ascii=False) + "\n")
            counts["vault_asset"] += 1

    conn.close()
    print(json.dumps({"ok": True, "exported": counts}, ensure_ascii=False))


if __name__ == "__main__":
    main()

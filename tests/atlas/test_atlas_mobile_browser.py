"""Automated Headless Chrome mobile & responsive verification for MOA Data Atlas (/atlas/)."""
import hashlib
import os
import secrets
import subprocess
import sys
from pathlib import Path

from playwright.sync_api import sync_playwright

BASE_LOCAL = "http://127.0.0.1:8080"
BASE_HTTPS = "https://moa.qaredi.com"
SHOT_DIR = Path(
    os.environ.get(
        "ATLAS_MOBILE_SHOT_DIR",
        r"C:\Users\user\.gemini\antigravity\brain\46c298f0-4a6d-405a-89eb-d429ea2f2657",
    )
)
UA_MOBILE = "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Mobile/15E148 Safari/604.1"


def psql(sql: str) -> str:
    res = subprocess.run(
        [
            "wsl.exe",
            "-d",
            "Ubuntu-24.04",
            "-u",
            "root",
            "--",
            "sudo",
            "-u",
            "postgres",
            "psql",
            "-d",
            "tbox_re",
            "-Atq",
            "-v",
            "ON_ERROR_STOP=1",
            "-c",
            sql,
        ],
        capture_output=True,
        text=True,
        encoding="utf-8",
        check=True,
    )
    return res.stdout.strip()


def add_auth_cookies(context, raw_token: str, base_url: str, theme: str = "light"):
    if base_url.startswith("https://"):
        context.add_cookies(
            [
                {"name": "__Host-tbox_session", "value": raw_token, "url": base_url, "secure": True, "httpOnly": True, "sameSite": "Lax"},
                {"name": "tbox_session", "value": raw_token, "url": base_url},
                {"name": "qaredi_theme", "value": theme, "url": base_url},
                {"name": "tbox_theme", "value": theme, "url": base_url},
            ]
        )
    else:
        context.add_cookies(
            [
                {"name": "__Host-tbox_session", "value": raw_token, "domain": "127.0.0.1", "path": "/", "secure": True, "httpOnly": True, "sameSite": "Lax"},
                {"name": "tbox_session", "value": raw_token, "url": base_url},
                {"name": "qaredi_theme", "value": theme, "url": base_url},
                {"name": "tbox_theme", "value": theme, "url": base_url},
            ]
        )


def assert_no_horizontal_overflow(page, label: str):
    dims = page.evaluate("() => ({ sw: document.documentElement.scrollWidth, iw: window.innerWidth })")
    assert dims["sw"] <= dims["iw"], f"[{label}] Horizontal overflow: scrollWidth={dims['sw']} > innerWidth={dims['iw']}"


def audit_touch_and_font(page, label: str):
    bad_touch = page.evaluate(
        """() => {
            const out = [];
            const root = document.getElementById('atlas-app');
            if (!root) return out;
            const els = root.querySelectorAll('button, a.btn, .atlas-tab, .atlas-ref-switch, .atlas-cell-btn, input.atlas-input, select.atlas-select');
            for (const el of els) {
                const st = getComputedStyle(el);
                if (st.display === 'none' || st.visibility === 'hidden') continue;
                const r = el.getBoundingClientRect();
                if (r.width === 0 && r.height === 0) continue;
                if (Math.round(r.height) < 44 || Math.round(r.width) < 44) {
                    out.push({ tag: el.tagName, cls: el.className, text: (el.innerText || '').trim().slice(0, 24), w: Math.round(r.width), h: Math.round(r.height) });
                }
            }
            return out;
        }"""
    )
    assert not bad_touch, f"[{label}] Touch target < 44px: {bad_touch[:5]}"

    bad_fonts = page.evaluate(
        """() => {
            const out = [];
            const els = document.querySelectorAll('#atlas-app .atlas-input, #atlas-app .atlas-select, #atlas-app .atlas-textarea');
            for (const el of els) {
                const r = el.getBoundingClientRect();
                if (r.width === 0 && r.height === 0) continue;
                const fs = parseFloat(getComputedStyle(el).fontSize || '0');
                if (fs < 16) out.push({ cls: el.className, fs });
            }
            return out;
        }"""
    )
    assert not bad_fonts, f"[{label}] Mobile input fontSize < 16px (iOS zoom risk): {bad_fonts}"


def main():
    SHOT_DIR.mkdir(parents=True, exist_ok=True)
    raw_token = secrets.token_hex(32)
    sess_hash = hashlib.sha256(raw_token.encode("ascii")).hexdigest()
    created_runs = []

    try:
        psql(
            f"INSERT INTO public.sessions (id, user_id, expires_at, origin) "
            f"VALUES ('{sess_hash}', 1, now() + interval '1 hour', 'login');"
        )

        a1_id = int(
            psql(
                "INSERT INTO public.atlas_assets (source_system, external_id, title, summary, dept_code, doc_genre, work_status, is_reference_archive, owner_user_id, visibility, covered_months, topic_tags, row_count, block_count) "
                "VALUES ('google_sheets', 'e2e_mob_sheet25', '25년 외주기공료 정산 시트 (단위: 만원)', '모바일 검증용 25년 시트', 'ops_support', 'settlement', 'active', false, 1, 'company', ARRAY['2025-03','2025-04'], ARRAY['lab_fee'], 3, 1) RETURNING id;"
            )
        )
        psql(
            f"INSERT INTO public.atlas_blocks (asset_id, block_index, block_kind, block_title, location_label, headers_json, rows_json, plain_text, period_months, topic_tags, row_count) "
            f"VALUES ({a1_id}, 0, 'sheet_table', '25년 기공료 정산', '정산탭 (단위: 만원)', "
            f"'[\"정산월\",\"기공료(만원)\",\"비고\"]'::jsonb, "
            f"'[[\"2025-03\",\"1,250\",\"임플란트\"],[\"2025-04\",\"1,500\",\"보철\"],[\"합계\",\"2,750\",\"소계제외검증\"]]'::jsonb, "
            f"'25년 외주기공료 정산 2025-03 1,250만원 2025-04 1,500만원', ARRAY['2025-03','2025-04'], ARRAY['lab_fee'], 3);"
        )

        a2_id = int(
            psql(
                "INSERT INTO public.atlas_assets (source_system, external_id, title, summary, dept_code, doc_genre, work_status, is_reference_archive, owner_user_id, visibility, covered_months, topic_tags, row_count, block_count) "
                "VALUES ('bigquery_query', 'e2e_mob_bq26', '26년 치과 기공료 가공 마트 (단위: 원)', '모바일 검증용 26년 BQ', 'finance', 'bq_mart', 'recurring', false, 1, 'company', ARRAY['2026-01','2026-02'], ARRAY['lab_fee'], 2, 1) RETURNING id;"
            )
        )
        psql(
            f"INSERT INTO public.atlas_blocks (asset_id, block_index, block_kind, block_title, location_label, headers_json, rows_json, plain_text, period_months, topic_tags, row_count) "
            f"VALUES ({a2_id}, 0, 'bq_table', '월별 기공료 마트', 'mart.lab_fee_monthly', "
            f"'[\"계정과목\",\"2026-01\",\"2026-02\"]'::jsonb, "
            f"'[[\"외주기공료\",\"18,000,000\",\"19,500,000\"],[\"합계\",\"18,000,000\",\"19,500,000\"]]'::jsonb, "
            f"'26년 치과 기공료 가공 마트 외주기공료 2026-01 18000000 2026-02 19500000', ARRAY['2026-01','2026-02'], ARRAY['lab_fee'], 2);"
        )

        errors = []
        server_5xx = []
        report_url_path = None

        with sync_playwright() as p:
            browser = p.chromium.launch(channel="chrome", headless=True)

            viewports = [
                ("galaxy_s23_light", 360, 800, True, "light"),
                ("galaxy_s23_dark", 360, 800, True, "dark"),
                ("iphone_se", 375, 667, True, "light"),
                ("iphone_14", 390, 844, True, "light"),
                ("ipad_mini", 768, 1024, True, "light"),
                ("desktop_1440", 1440, 900, False, "light"),
            ]

            for label, w, h, is_mob, theme in viewports:
                ctx = browser.new_context(
                    viewport={"width": w, "height": h},
                    is_mobile=is_mob,
                    has_touch=is_mob,
                    device_scale_factor=3 if is_mob else 1,
                    user_agent=UA_MOBILE if is_mob else "MOA-Desktop-E2E/1.0",
                )
                add_auth_cookies(ctx, raw_token, BASE_LOCAL, theme)
                page = ctx.new_page()
                page.on("pageerror", lambda e: errors.append(f"{label} pageerror: {e}"))
                page.on("console", lambda m: errors.append(f"{label} console: {m.text}") if m.type == "error" else None)
                page.on("response", lambda r: server_5xx.append(f"{label} {r.status} {r.url}") if r.status >= 500 else None)

                resp = page.goto(f"{BASE_LOCAL}/atlas/", wait_until="networkidle")
                assert resp and resp.status == 200, f"[{label}] /atlas/ status={resp.status if resp else None}"
                assert "/tbox/login" not in page.url, f"[{label}] Redirected to login: {page.url} (cookies={ctx.cookies()})"
                page.wait_for_selector("#atlas-app .atlas-header", timeout=10000)

                # Check all 7 tabs (Track A Workboard default + Track B RAG + Collector + 4 Atlas tabs)
                tabs = [
                    (0, "workboard"),
                    (1, "rag"),
                    (2, "departments"),
                    (3, "coverage"),
                    (4, "explorer"),
                    (5, "collector"),
                    (6, "connectors"),
                ]
                def click_tab(t_idx: int, t_name: str):
                    if w >= 960:
                        page.locator(f'[data-atlas-tab="{t_name}"]').first.click()
                    else:
                        page.locator(".atlas-tab").nth(t_idx).click()

                for tab_idx, tab_name in tabs:
                    click_tab(tab_idx, tab_name)
                    page.wait_for_timeout(450)
                    if tab_name == "workboard":
                        page.wait_for_selector(".awb-priority-row", timeout=10000)
                        if label == "galaxy_s23_light":
                            page.screenshot(path=str(SHOT_DIR / "atlas_workboard_mobile_360.png"), full_page=True)
                        elif label == "desktop_1440":
                            page.screenshot(path=str(SHOT_DIR / "atlas_workboard_desktop_1440.png"), full_page=True)
                    if tab_name == "explorer":
                        first_item = page.locator(".atlas-asset-item").first
                        if first_item.count() > 0:
                            first_item.click()
                            page.wait_for_timeout(300)
                    assert_no_horizontal_overflow(page, f"{label}/{tab_name}")
                    if w in (360, 390):
                        audit_touch_and_font(page, f"{label}/{tab_name}")

                # Workboard server-persisted checkbox + 0-KRW unchanged refresh check
                if label == "galaxy_s23_light":
                    click_tab(0, "workboard")
                    page.wait_for_selector(".awb-check-btn", timeout=8000)
                    first_wb_chk = page.locator(".awb-check-btn").first
                    before_pressed = first_wb_chk.get_attribute("aria-pressed")
                    first_wb_chk.click()
                    page.wait_for_timeout(400)
                    assert first_wb_chk.get_attribute("aria-pressed") != before_pressed, "Workboard check did not toggle"
                    # Toggle back cleanly so we leave user's board clean
                    first_wb_chk.click()
                    page.wait_for_timeout(400)

                # Gemini / New Connector modal on mobile (works whether Gemini key is already active or not)
                if label in ("galaxy_s23_light", "iphone_se"):
                    click_tab(1, "rag")
                    page.wait_for_timeout(400)
                    if page.locator("#atlas-open-gemini-dialog").count() > 0:
                        page.locator("#atlas-open-gemini-dialog").click()
                    else:
                        click_tab(6, "connectors")
                        page.wait_for_selector("button:has-text('새 커넥터')", timeout=8000)
                        page.locator("button:has-text('새 커넥터')").click()
                    page.wait_for_selector("dialog.atlas-dialog[open]", timeout=5000)
                    dbox = page.locator("dialog.atlas-dialog").bounding_box()
                    assert dbox and dbox["x"] >= 0 and (dbox["x"] + dbox["width"]) <= w and dbox["height"] <= h, (
                        f"[{label}] Dialog exceeds viewport: {dbox} vs {w}x{h}"
                    )
                    if label == "iphone_se":
                        page.screenshot(path=str(SHOT_DIR / "atlas_mobile_375_gemini_modal.png"), full_page=False)
                    page.locator("dialog.atlas-dialog button:has-text('닫기')").first.click()
                    page.wait_for_timeout(200)

                if label in ("galaxy_s23_light", "desktop_1440"):
                    click_tab(1, "rag")
                    q_input = page.locator('#atlas-app input[type="search"]').first
                    q_input.fill("25~26년 기공료 집계해서 보고해 줘")
                    page.locator('#atlas-app button:has-text("집계 · 인사이트 생성")').click()
                    page.wait_for_selector('.awb-dock', timeout=45000)
                    # Verify adaptive modular blocks rendered + 0-KRW block add/remove dock works
                    kpi_txt = page.locator(".awb-flat-kpi__val").first.inner_text()
                    assert "원" in kpi_txt and kpi_txt.strip() != "0원", f"[{label}] Unexpected KPI: {kpi_txt}"
                    before_blks = page.locator(".awb-block").count()
                    add_btn = page.locator(".awb-dock__buttons button[aria-pressed='false']").first
                    if add_btn.count() > 0:
                        add_btn.click()
                        page.wait_for_timeout(200)
                        assert page.locator(".awb-block").count() == before_blks + 1, f"[{label}] 0-KRW add block failed"
                    assert_no_horizontal_overflow(page, f"{label}/rag_adaptive_blocks")
                    if w in (360, 390):
                        audit_touch_and_font(page, f"{label}/rag_adaptive_blocks")

                    href = page.locator('a:has-text("새 창 크게 보기")').get_attribute("href")
                    assert href and "/atlas/api/rag/runs/" in href, f"Missing report.html href: {href}"
                    report_url_path = href
                    run_uid = href.split("/atlas/api/rag/runs/")[1].split("/")[0]
                    created_runs.append(run_uid)
                    if label == "galaxy_s23_light":
                        page.screenshot(path=str(SHOT_DIR / "atlas_mobile_360_rag.png"), full_page=True)
                    elif label == "desktop_1440":
                        page.screenshot(path=str(SHOT_DIR / "atlas_rag_blocks_desktop_1440.png"), full_page=True)

                    # Verify 0-KRW toggle into Legacy 4-Cut view and back
                    page.locator('button:has-text("4컷 상세 뷰")').click()
                    page.wait_for_selector(".adash-kpis", timeout=5000)
                    assert_no_horizontal_overflow(page, f"{label}/rag_legacy_4cut")
                    page.locator('button:has-text("가변 블록 뷰로 돌아가기")').click()
                    page.wait_for_selector(".awb-dock", timeout=5000)

                    # Test standalone report.html and review_static 4-slide HTML
                    rpage = ctx.new_page()
                    r_resp = rpage.goto(f"{BASE_LOCAL}{report_url_path}", wait_until="networkidle")
                    assert r_resp and r_resp.status == 200
                    rpage.wait_for_selector("#atlas-dash-root .awb-dock", timeout=8000)
                    assert_no_horizontal_overflow(rpage, f"{label}/dashboard_html")
                    rpage.close()

                    spage = ctx.new_page()
                    sep = "&" if "?" in report_url_path else "?"
                    s_resp = spage.goto(f"{BASE_LOCAL}{report_url_path}{sep}format=review_static", wait_until="networkidle")
                    assert s_resp and s_resp.status == 200
                    assert spage.locator("section.slide").count() == 4
                    assert_no_horizontal_overflow(spage, f"{label}/slides_html")
                    if label == "galaxy_s23_light":
                        spage.screenshot(path=str(SHOT_DIR / "atlas_mobile_360_report_html.png"), full_page=False)
                    spage.close()

                if label == "ipad_mini":
                    dfold = ctx.new_page()
                    rfold = dfold.goto(f"{BASE_LOCAL}/atlas/api/rag/runs/bfceca02-cd75-4da3-a9f4-2ca8d4a5ebb5/report.html", wait_until="networkidle")
                    assert rfold and rfold.status == 200
                    dfold.wait_for_selector("#adash-timeline-section", timeout=8000)
                    assert_no_horizontal_overflow(dfold, "ipad_mini/run43_dashboard")
                    dfold.screenshot(path=str(SHOT_DIR / "atlas_dashboard_fold_768.png"), full_page=False)
                    dfold.close()

                ctx.close()
                print(f"MOBILE_VIEWPORT_OK: {label} ({w}x{h}, theme={theme})")

            # HTTPS mobile smoke at 390x844
            h_ctx = browser.new_context(
                viewport={"width": 390, "height": 844},
                is_mobile=True,
                has_touch=True,
                device_scale_factor=3,
                user_agent=UA_MOBILE,
            )
            add_auth_cookies(h_ctx, raw_token, BASE_HTTPS, "light")
            h_page = h_ctx.new_page()
            h_resp = h_page.goto(f"{BASE_HTTPS}/atlas/", wait_until="networkidle")
            assert h_resp and h_resp.status == 200, f"HTTPS mobile /atlas/ failed: {h_resp.status if h_resp else None}"
            h_page.wait_for_selector("#atlas-app .atlas-header", timeout=10000)
            assert_no_horizontal_overflow(h_page, "https_iphone_14")
            h_ctx.close()
            print("HTTPS_MOBILE_390_OK")

            browser.close()

        assert not errors, f"Console/Page errors: {errors}"
        assert not server_5xx, f"Server 5xx errors: {server_5xx}"

    finally:
        for rid in created_runs:
            psql(f"DELETE FROM public.atlas_rag_runs WHERE public_id = '{rid}';")
        psql("DELETE FROM public.atlas_assets WHERE external_id LIKE 'e2e_mob_%';")
        psql(f"DELETE FROM public.sessions WHERE id = '{sess_hash}';")

    counts = psql(
        "SELECT "
        "(SELECT count(*) FROM public.users) || ',' || "
        "(SELECT count(*) FROM public.files) || ',' || "
        "(SELECT count(*) FROM public.sql_assets) || ',' || "
        "(SELECT count(*) FROM public.review_documents) || ',' || "
        "(SELECT count(*) FROM public.atlas_assets WHERE is_reference_archive=false) || ',' || "
        "(SELECT count(*) FROM public.atlas_assets WHERE is_reference_archive=true);"
    )
    print(f"BASELINE_COUNTS: {counts}")
    parts = [int(x) for x in counts.split(",")]
    assert (parts[0], parts[1], parts[2], parts[5]) == (11, 156, 1, 798) and parts[3] >= 3 and parts[4] >= 175, (
        f"Baseline count mismatch: {counts}"
    )
    print("ATLAS_MOBILE_BROWSER_TESTS: ALL PASSED")


if __name__ == "__main__":
    main()

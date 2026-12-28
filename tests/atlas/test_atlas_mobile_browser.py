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

                # Check all 5 tabs
                tabs = [
                    (0, "departments"),
                    (1, "coverage"),
                    (2, "explorer"),
                    (3, "connectors"),
                    (4, "rag"),
                ]
                for tab_idx, tab_name in tabs:
                    page.locator(".atlas-tab").nth(tab_idx).click()
                    page.wait_for_timeout(350)
                    if tab_name == "explorer":
                        first_item = page.locator(".atlas-asset-item").first
                        if first_item.count() > 0:
                            first_item.click()
                            page.wait_for_timeout(300)
                    assert_no_horizontal_overflow(page, f"{label}/{tab_name}")
                    if w in (360, 390):
                        audit_touch_and_font(page, f"{label}/{tab_name}")

                # Gemini / New Connector modal on mobile (works whether Gemini key is already active or not)
                if label in ("galaxy_s23_light", "iphone_se"):
                    page.locator(".atlas-tab").nth(4).click()
                    page.wait_for_timeout(400)
                    if page.locator("#atlas-open-gemini-dialog").count() > 0:
                        page.locator("#atlas-open-gemini-dialog").click()
                    else:
                        page.locator(".atlas-tab").nth(3).click()
                        page.wait_for_selector("button:has-text('새 커넥터')", timeout=8000)
                        page.locator("button:has-text('새 커넥터')").click()
                    page.wait_for_selector("dialog.atlas-dialog[open]", timeout=5000)
                    dbox = page.locator("dialog.atlas-dialog").bounding_box()
                    assert dbox and dbox["x"] >= 0 and (dbox["x"] + dbox["width"]) <= w and dbox["height"] <= h, (
                        f"[{label}] Dialog exceeds viewport: {dbox} vs {w}x{h}"
                    )
                    if label == "iphone_se":
                        page.screenshot(path=str(SHOT_DIR / "atlas_mobile_375_gemini_modal.png"), full_page=False)
                    page.locator("dialog.atlas-dialog button:has-text('닫기')").click()
                    page.wait_for_timeout(200)

                if label in ("galaxy_s23_light", "iphone_14"):
                    page.locator(".atlas-tab").nth(4).click()
                    q_input = page.locator('#atlas-app input[type="search"]').first
                    q_input.fill("25~26년 기공료 집계해서 보고해 줘")
                    page.locator('#atlas-app button:has-text("집계 · 인사이트 생성")').click()
                    page.wait_for_selector('a:has-text("전체화면 대시보드 열기")', timeout=45000)
                    kpi_txt = page.locator(".adash-kpi__val").first.inner_text()
                    assert "원" in kpi_txt and kpi_txt.strip() != "0원", f"[{label}] Unexpected KPI: {kpi_txt}"
                    assert_no_horizontal_overflow(page, f"{label}/rag_result")
                    audit_touch_and_font(page, f"{label}/rag_result")
                    href = page.locator('a:has-text("전체화면 대시보드 열기")').get_attribute("href")
                    assert href and "/atlas/api/rag/runs/" in href, f"Missing report.html href: {href}"
                    report_url_path = href
                    run_uid = href.split("/atlas/api/rag/runs/")[1].split("/")[0]
                    created_runs.append(run_uid)
                    if label == "galaxy_s23_light":
                        page.screenshot(path=str(SHOT_DIR / "atlas_mobile_360_rag.png"), full_page=True)

                    # Test Interactive Dashboard (both default and ?format=slides) and static 4-slide (?format=review_static)
                    rpage = ctx.new_page()
                    r_resp = rpage.goto(f"{BASE_LOCAL}{report_url_path}", wait_until="networkidle")
                    assert r_resp and r_resp.status == 200
                    rpage.wait_for_selector("#atlas-dash-root .adash-kpis", timeout=8000)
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

                # Schedule + Predecessor + Interactive Dashboard verification at galaxy_s23_light & iphone_14
                if label in ("galaxy_s23_light", "iphone_14"):
                    page.locator(".atlas-tab").nth(4).click()
                    q_input = page.locator('#atlas-app input[type="search"]').first
                    q_input.fill("부서별 업무 현황 정리해 줘 특히 기획실의 1월 4일 이후의 일정이 중요해 그 이후의 일정에서, 이전 일정과 연관 되어 있다면 참고할 수 있게 정리해 줘")
                    page.locator('#atlas-app button:has-text("집계 · 인사이트 생성")').click()
                    page.wait_for_selector('h2:has-text("생키 흐름도")', timeout=45000)
                    assert_no_horizontal_overflow(page, f"{label}/rag_schedule")
                    # Ensure inline dashboard rendered Sankey, Heatmap, Slope, Comparison SVGs
                    assert page.locator("#atlas-app svg.adash-svg").count() >= 4, f"[{label}] Expected >=4 inline chart SVGs"
                    squished = page.evaluate(
                        """() => {
                            const out = [];
                            for (const b of document.querySelectorAll('.adash-badge')) {
                                const r = b.getBoundingClientRect();
                                if (r.height > 36) out.push({ text: b.innerText, h: Math.round(r.height) });
                            }
                            return out;
                        }"""
                    )
                    assert not squished, f"[{label}] Badge wrapped vertically: {squished}"

                    sched_href = page.locator('a:has-text("전체화면 대시보드 열기")').get_attribute("href")
                    sched_uid = sched_href.split("/atlas/api/rag/runs/")[1].split("/")[0]
                    created_runs.append(sched_uid)

                    dpage = ctx.new_page()
                    dpage.on("pageerror", lambda e: errors.append(f"{label} dash pageerror: {e}"))
                    dpage.on("console", lambda m: errors.append(f"{label} dash console: {m.text}") if m.type == "error" else None)
                    d_resp = dpage.goto(f"{BASE_LOCAL}{sched_href}", wait_until="networkidle")
                    assert d_resp and d_resp.status == 200
                    dpage.wait_for_selector("#atlas-dash-root .adash-task-card", timeout=8000)
                    assert dpage.locator("#atlas-dash-root svg.adash-svg").count() >= 4
                    assert_no_horizontal_overflow(dpage, f"{label}/schedule_dashboard")
                    ctrl_pos = dpage.evaluate("() => getComputedStyle(document.querySelector('.adash-controls')).position")
                    assert ctrl_pos == "static", f"[{label}] Expected .adash-controls position=static, got {ctrl_pos}"
                    dpage.locator("#adash-filter-collapse-toggle").click()
                    dpage.wait_for_timeout(150)
                    assert dpage.locator(".adash-controls__body").is_hidden(), f"[{label}] Filter collapse toggle did not hide body"
                    dpage.locator("#adash-filter-collapse-toggle").click()
                    dpage.wait_for_timeout(150)

                    # Verify 4-cut quick-jump buttons work
                    dpage.locator(".adash-cut-btn").nth(2).click()
                    dpage.wait_for_timeout(150)
                    assert dpage.locator("#atlas-dash-root svg.adash-svg").count() >= 4
                    dpage.locator(".adash-cut-btn").nth(0).click()
                    dpage.wait_for_timeout(150)

                    # Verify 4-Quadrant dot click updates Task Inspector
                    dots = dpage.locator(".adash-quad-dot")
                    assert dots.count() > 0, f"[{label}] Expected quadrant scatter dots"
                    if dots.count() > 1:
                        dots.nth(1).click()
                        dpage.wait_for_timeout(150)
                    assert dpage.locator("#adash-task-inspector .adash-task-title").count() == 1

                    # Verify Project Timeline 3-way separation modes + dept filter
                    assert dpage.locator("#adash-timeline-section").count() == 1
                    dpage.locator(".adash-tl-mode-btn").nth(1).click()
                    dpage.wait_for_timeout(150)
                    proj_only_rows = dpage.locator(".adash-tl-row-btn--project").count()
                    assert proj_only_rows > 0, f"[{label}] Expected project master rows"
                    dpage.locator(".adash-tl-mode-btn").nth(2).click()
                    dpage.wait_for_timeout(150)
                    assert dpage.locator(".adash-tl-row-btn").count() > 0
                    dpage.locator(".adash-tl-mode-btn").nth(0).click()
                    dpage.wait_for_timeout(150)

                    # Verify interactive filter pill click updates task count
                    before_cnt = dpage.locator(".adash-task-card").count()
                    dpage.locator('[data-filter-group="category"] .adash-pill-btn').nth(1).click()
                    dpage.wait_for_timeout(200)
                    after_cnt = dpage.locator(".adash-task-card").count()
                    assert after_cnt <= before_cnt and after_cnt > 0, f"Filter pill did not narrow tasks cleanly: {before_cnt} -> {after_cnt}"
                    dpage.locator('[data-filter-group="category"] .adash-pill-btn').nth(0).click()
                    dpage.wait_for_timeout(200)

                    # Verify live In-Report AI Follow-up Query on galaxy_s23_light
                    if label == "galaxy_s23_light":
                        dpage.locator("#adash-followup-input").fill("1월 5일까지 최우선으로 처리할 산업바우처 항목만 간단히 요약해 줘")
                        dpage.locator("#adash-followup-submit").click()
                        dpage.wait_for_selector(".adash-followup-card", timeout=45000)
                        assert dpage.locator(".adash-followup-card").count() >= 1
                        # Reload page and confirm follow-up persisted in DB
                        dpage.reload(wait_until="networkidle")
                        dpage.wait_for_selector(".adash-followup-card", timeout=10000)
                        assert dpage.locator(".adash-followup-card").count() >= 1

                    # Verify interactive to-do checkbox updates progress KPI
                    first_cb = dpage.locator(".adash-check-input").first
                    if first_cb.count() > 0:
                        first_cb.click()
                        dpage.wait_for_timeout(200)
                        kpi4_txt = dpage.locator(".adash-kpi__val").nth(3).inner_text()
                        assert kpi4_txt != "0%", f"[{label}] Checklist KPI did not update: {kpi4_txt}"

                    if label == "galaxy_s23_light":
                        dpage.screenshot(path=str(SHOT_DIR / "atlas_dashboard_mobile_360_light.png"), full_page=True)
                        dpage.locator("#adash-theme-toggle").click()
                        dpage.wait_for_timeout(200)
                        dpage.screenshot(path=str(SHOT_DIR / "atlas_dashboard_mobile_360_dark.png"), full_page=False)
                    dpage.close()

                if label == "ipad_mini":
                    dfold = ctx.new_page()
                    rfold = dfold.goto(f"{BASE_LOCAL}/atlas/api/rag/runs/bfceca02-cd75-4da3-a9f4-2ca8d4a5ebb5/report.html", wait_until="networkidle")
                    assert rfold and rfold.status == 200
                    dfold.wait_for_selector("#adash-timeline-section", timeout=8000)
                    assert_no_horizontal_overflow(dfold, "ipad_mini/run43_dashboard")
                    dfold.screenshot(path=str(SHOT_DIR / "atlas_dashboard_fold_768.png"), full_page=False)
                    dfold.close()

                if label == "desktop_1440" and report_url_path:
                    # Also verify Run 43 (or latest schedule run) at 1440x900 including ?format=slides
                    d1440 = ctx.new_page()
                    r1440 = d1440.goto(f"{BASE_LOCAL}/atlas/api/rag/runs/bfceca02-cd75-4da3-a9f4-2ca8d4a5ebb5/report.html?format=slides", wait_until="networkidle")
                    assert r1440 and r1440.status == 200
                    d1440.wait_for_selector("#atlas-dash-root svg.adash-svg", timeout=8000)
                    assert d1440.locator("#atlas-dash-root svg.adash-svg").count() >= 4
                    ctrl_pos_1440 = d1440.evaluate("() => getComputedStyle(document.querySelector('.adash-controls')).position")
                    assert ctrl_pos_1440 == "static", f"[desktop_1440] Expected .adash-controls position=static, got {ctrl_pos_1440}"
                    assert_no_horizontal_overflow(d1440, "desktop_1440/run43_dashboard")
                    d1440.screenshot(path=str(SHOT_DIR / "atlas_dashboard_desktop_1440.png"), full_page=True)
                    d1440.close()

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
    assert (parts[0], parts[1], parts[2], parts[4], parts[5]) == (11, 156, 1, 163, 798) and parts[3] >= 3, (
        f"Baseline count mismatch: {counts}"
    )
    print("ATLAS_MOBILE_BROWSER_TESTS: ALL PASSED")


if __name__ == "__main__":
    main()

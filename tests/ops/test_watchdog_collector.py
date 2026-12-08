#!/usr/bin/env python3
"""Unit tests for deploy/watchdog/moa-watchdog.py and moa-ops-collector.py (stdlib only)."""

import importlib.util
import json
import os
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def load_module(name: str, rel_path: str):
    path = ROOT / rel_path
    spec = importlib.util.spec_from_file_location(name, str(path))
    if spec is None or spec.loader is None:
        raise RuntimeError(f"cannot load module: {path}")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


watchdog_mod = load_module("moa_watchdog", "deploy/watchdog/moa-watchdog.py")
collector_mod = load_module("moa_ops_collector", "deploy/watchdog/moa-ops-collector.py")


class _Clock:
    def __init__(self, start: float = 10000.0):
        self.now = start

    def __call__(self) -> float:
        return self.now

    def advance(self, sec: float):
        self.now += sec


class WatchdogEngineTest(unittest.TestCase):
    def _base_cfg(self, tmp: Path, webhook_url: str = "") -> dict:
        return {
            "ops_data_dir": str(tmp / "ops-data"),
            "watchdog_state_file": str(tmp / "ops-data" / "watchdog-internal.json"),
            "queue_dir": str(tmp / "ops-data" / "watchdog-queue"),
            "alerts_log_path": str(tmp / "alerts.log"),
            "source_name": "test-watchdog",
            "webhook_url": webhook_url,
            "webhook_token_env": "TEST_MOA_WD_TOKEN",
            "uptime_guard_sec": 180,
            "fail_threshold": 2,
            "recovery_cooldown_sec": 900,
            "servers": [
                {
                    "id": "moa-app",
                    "name": "테스트 MOA 노드",
                    "host": "127.0.0.1",
                    "role": "app",
                    "mode": "local",
                    "units": [],
                }
            ],
            "targets": [
                {
                    "id": "moa-server",
                    "name": "MOA 웹 서버",
                    "kind": "http",
                    "url": "http://127.0.0.1:8080/tbox/api/health",
                    "recovery": {
                        "type": "systemd_restart",
                        "unit": "moa-rust.service",
                        "label": "moa-rust 재시작",
                    },
                }
            ],
        }

    def test_uptime_guard_suppresses_recovery(self):
        with tempfile.TemporaryDirectory() as td:
            tmp = Path(td)
            clock = _Clock(10000.0)
            recoveries = []
            cfg = self._base_cfg(tmp)

            engine = watchdog_mod.WatchdogEngine(
                cfg,
                probe_fn=lambda _t: (False, "HTTP 503"),
                recover_fn=lambda spec, _t: recoveries.append(spec) or (True, "ok"),
                post_fn=lambda *_a: (True, ""),
                uptime_fn=lambda: 45,
                now_fn=clock,
            )

            r1 = engine.run_once()
            self.assertEqual(r1["targets"][0]["status"], "degraded")
            self.assertEqual(len(r1["events"]), 1)
            self.assertEqual(r1["events"][0]["event_type"], "degraded")
            self.assertEqual(recoveries, [])

            clock.advance(15)
            r2 = engine.run_once()
            self.assertEqual(r2["targets"][0]["status"], "down")
            self.assertEqual(len(r2["events"]), 1)
            self.assertEqual(r2["events"][0]["event_type"], "incident")
            self.assertEqual(recoveries, [], "uptime_guard_sec must block early recovery")

    def test_threshold_cooldown_recovery_offline_queue_and_http_flush(self):
        with tempfile.TemporaryDirectory() as td:
            tmp = Path(td)
            clock = _Clock(10000.0)
            os.environ["TEST_MOA_WD_TOKEN"] = "t" * 40
            try:
                probe_ok = False
                recover_calls = []
                cfg = self._base_cfg(tmp, webhook_url="http://127.0.0.1:9/unreachable")

                engine = watchdog_mod.WatchdogEngine(
                    cfg,
                    probe_fn=lambda _t: (probe_ok, "HTTP 200" if probe_ok else "connect_error"),
                    recover_fn=lambda spec, _t: recover_calls.append(dict(spec)) or (True, "restarted"),
                    post_fn=lambda *_a: (False, "network down"),
                    uptime_fn=lambda: 600,
                    now_fn=clock,
                )

                # Fail 1 -> degraded
                r1 = engine.run_once()
                self.assertEqual(r1["targets"][0]["status"], "degraded")
                self.assertEqual(r1["events"][0]["event_type"], "degraded")
                self.assertEqual(len(recover_calls), 0)

                # Fail 2 -> incident + recovery triggered
                clock.advance(30)
                r2 = engine.run_once()
                self.assertEqual(r2["targets"][0]["status"], "down")
                self.assertEqual(r2["events"][0]["event_type"], "incident")
                self.assertEqual(r2["events"][0]["recovery_action"], "moa-rust 재시작")
                self.assertEqual(len(recover_calls), 1)
                self.assertEqual(r2["queue_remaining"], 1)

                # Fail 3 within cooldown -> recovery NOT repeated
                clock.advance(60)
                r3 = engine.run_once()
                self.assertEqual(r3["targets"][0]["status"], "down")
                self.assertEqual(len(r3["events"]), 0)
                self.assertEqual(len(recover_calls), 1, "cooldown must suppress repeat recovery")

                # Probe succeeds -> recovery event + alerts.log fallback present
                clock.advance(30)
                probe_ok = True
                r4 = engine.run_once()
                self.assertEqual(r4["targets"][0]["status"], "ok")
                self.assertEqual(r4["targets"][0]["consecutive_fails"], 0)
                self.assertEqual(len(r4["events"]), 1)
                self.assertEqual(r4["events"][0]["event_type"], "recovery")
                self.assertEqual(r4["events"][0]["recovery_action"], "moa-rust 재시작")

                queue_files = list((tmp / "ops-data" / "watchdog-queue").glob("*.json"))
                self.assertEqual(len(queue_files), 3)

                alerts_lines = (tmp / "alerts.log").read_text(encoding="utf-8").splitlines()
                rules = [json.loads(line)["rule"] for line in alerts_lines]
                self.assertEqual(rules, ["AL-30", "AL-30", "AL-31"])

                # Start real local HTTP server expecting Bearer token and flush spooled queue
                received = []

                class Handler(BaseHTTPRequestHandler):
                    def do_POST(self):
                        auth = self.headers.get("Authorization", "")
                        if auth != f"Bearer {'t' * 40}":
                            self.send_response(401)
                            self.end_headers()
                            return
                        length = int(self.headers.get("Content-Length", "0"))
                        raw = self.rfile.read(length).decode("utf-8")
                        received.append(json.loads(raw))
                        self.send_response(200)
                        self.send_header("Content-Type", "application/json")
                        self.end_headers()
                        self.wfile.write(b'{"ok":true}')

                    def log_message(self, fmt, *args):
                        return

                srv = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
                port = srv.server_address[1]
                th = threading.Thread(target=srv.serve_forever, daemon=True)
                th.start()
                try:
                    cfg_live = self._base_cfg(tmp, webhook_url=f"http://127.0.0.1:{port}/tbox/api/ops/watchdog/events")
                    flush_engine = watchdog_mod.WatchdogEngine(
                        cfg_live,
                        probe_fn=lambda _t: (True, "HTTP 200"),
                        uptime_fn=lambda: 900,
                        now_fn=clock,
                    )
                    clock.advance(60)
                    r5 = flush_engine.run_once()
                    self.assertEqual(r5["queue_sent"], 3)
                    self.assertEqual(r5["queue_remaining"], 0)
                    self.assertEqual(len(received), 3)
                    self.assertEqual(
                        [e["event_type"] for e in received],
                        ["degraded", "incident", "recovery"],
                    )
                    self.assertEqual(list((tmp / "ops-data" / "watchdog-queue").glob("*.json")), [])
                finally:
                    srv.shutdown()
                    srv.server_close()
            finally:
                os.environ.pop("TEST_MOA_WD_TOKEN", None)


class CollectorTest(unittest.TestCase):
    def test_build_action_argv_allowlist(self):
        self.assertEqual(
            collector_mod.build_action_argv("health_check", None),
            ["systemctl", "--failed", "--no-pager"],
        )
        self.assertEqual(
            collector_mod.build_action_argv("service_restart", "moa-rust.service"),
            ["systemctl", "restart", "moa-rust.service"],
        )
        self.assertEqual(
            collector_mod.build_action_argv("entry_close", "moa-cloudflared"),
            ["docker", "stop", "moa-cloudflared"],
        )
        self.assertEqual(
            collector_mod.build_action_argv("entry_open", "moa-cloudflared"),
            ["docker", "start", "moa-cloudflared"],
        )
        # Reject unknown actions, empty targets, traversal, or shell metacharacters
        self.assertIsNone(collector_mod.build_action_argv("arbitrary_cmd", None))
        self.assertIsNone(collector_mod.build_action_argv("service_restart", None))
        self.assertIsNone(collector_mod.build_action_argv("service_restart", ""))
        self.assertIsNone(collector_mod.build_action_argv("service_restart", "../etc/passwd"))
        self.assertIsNone(collector_mod.build_action_argv("container_restart", "moa;id"))

    def test_process_queued_jobs_and_collect_snapshot(self):
        with tempfile.TemporaryDirectory() as td:
            ops_dir = Path(td)
            jobs_dir = ops_dir / "jobs"
            jobs_dir.mkdir(parents=True, exist_ok=True)
            cfg = {
                "servers": [
                    {
                        "id": "moa-app",
                        "name": "MOA 노드",
                        "host": "192.0.2.10",
                        "role": "app",
                        "mode": "local",
                        "units": [],
                    }
                ]
            }

            (jobs_dir / "01-unknown-srv.json").write_text(
                json.dumps(
                    {
                        "job_id": "00000000-0000-0000-0000-000000000001",
                        "server_id": "missing-node",
                        "action_id": "health_check",
                        "status": "queued",
                    }
                ),
                encoding="utf-8",
            )
            (jobs_dir / "02-bad-target.json").write_text(
                json.dumps(
                    {
                        "job_id": "00000000-0000-0000-0000-000000000002",
                        "server_id": "moa-app",
                        "action_id": "service_restart",
                        "target": "../evil",
                        "status": "queued",
                    }
                ),
                encoding="utf-8",
            )
            (jobs_dir / "03-ok.json").write_text(
                json.dumps(
                    {
                        "job_id": "00000000-0000-0000-0000-000000000003",
                        "server_id": "moa-app",
                        "action_id": "entry_close",
                        "target": "moa-cloudflared",
                        "status": "queued",
                    }
                ),
                encoding="utf-8",
            )
            (jobs_dir / "04-done.json").write_text(
                json.dumps(
                    {
                        "job_id": "00000000-0000-0000-0000-000000000004",
                        "server_id": "moa-app",
                        "action_id": "health_check",
                        "status": "succeeded",
                    }
                ),
                encoding="utf-8",
            )

            seen_argv = []

            def fake_exec(argv, timeout=180):
                seen_argv.append((argv, timeout))
                return 0, "moa-cloudflared", ""

            processed = collector_mod.process_queued_jobs(ops_dir, cfg, exec_fn=fake_exec)
            self.assertEqual(len(processed), 3)
            self.assertEqual(processed[0]["status"], "failed")
            self.assertIn("unknown server_id", processed[0]["output"])
            self.assertEqual(processed[1]["status"], "rejected")
            self.assertIn("disallowed action or target", processed[1]["output"])
            self.assertEqual(processed[2]["status"], "succeeded")
            self.assertEqual(processed[2]["exit_code"], 0)
            self.assertEqual(processed[2]["output"], "moa-cloudflared")
            self.assertEqual(seen_argv, [(["docker", "stop", "moa-cloudflared"], 180)])

            servers = collector_mod.collect_snapshot(ops_dir, cfg)
            self.assertEqual(len(servers), 1)
            snap = json.loads((ops_dir / "snapshot.json").read_text(encoding="utf-8"))
            sec = json.loads((ops_dir / "security.json").read_text(encoding="utf-8"))
            self.assertEqual(snap["servers"][0]["summary"]["id"], "moa-app")
            self.assertEqual(sec["checks"][0]["server_id"], "moa-app")


if __name__ == "__main__":
    unittest.main()

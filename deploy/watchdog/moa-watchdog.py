#!/usr/bin/env python3
"""MOA out-of-band watchdog (Python 3 stdlib only).

Runs outside moa-server (e.g. systemd timer/service) so MOA outages are still
detected, recovered via strict allowlisted commands with cooldown guards, and
delivered to MOA (/tbox/api/ops/watchdog/events) with offline queue + AL-30/31
alerts.log fallback.
"""

import argparse
import datetime as dt
import json
import os
import re
import subprocess
import time
import urllib.error
import urllib.request
import uuid
from pathlib import Path

VALID_TARGET_RE = re.compile(r"^[a-zA-Z0-9][a-zA-Z0-9_.@-]{0,63}$")


def now_kst_iso():
    kst = dt.timezone(dt.timedelta(hours=9))
    return dt.datetime.now(kst).isoformat(timespec="seconds")


def atomic_write_json(path: Path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.parent / f".{path.name}.tmp-{uuid.uuid4()}"
    raw = json.dumps(data, ensure_ascii=False, indent=2)
    with open(tmp, "w", encoding="utf-8", newline="\n") as f:
        f.write(raw + "\n")
        f.flush()
        os.fsync(f.fileno())
    os.replace(tmp, path)


def load_json(path: Path, default):
    if not path.is_file():
        return default
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return default


def read_local_uptime_sec():
    try:
        txt = Path("/proc/uptime").read_text(encoding="utf-8").strip()
        return int(float(txt.split()[0]))
    except (OSError, ValueError, IndexError):
        return 99999


def probe_http(url: str, timeout: float = 5.0):
    req = urllib.request.Request(url, method="GET", headers={"Accept": "application/json"})
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            code = getattr(resp, "status", 200)
            body = resp.read(2048).decode("utf-8", errors="replace")
            return code == 200, f"HTTP {code}", body
    except urllib.error.HTTPError as e:
        return False, f"HTTP {e.code}", ""
    except Exception as exc:
        return False, f"connect_error: {exc}", ""


def probe_systemd_unit(unit: str):
    if not VALID_TARGET_RE.match(unit) or ".." in unit:
        return False, "invalid unit"
    try:
        res = subprocess.run(
            ["systemctl", "is-active", unit],
            capture_output=True,
            text=True,
            timeout=5,
            shell=False,
        )
        state = (res.stdout or res.stderr or "").strip()
        return res.returncode == 0 and state == "active", f"unit={state}"
    except Exception as exc:
        return False, f"unit_check_error: {exc}"


def probe_ssh_health(ssh_alias: str, timeout: int = 8):
    if not VALID_TARGET_RE.match(ssh_alias) or ".." in ssh_alias:
        return False, {}, "invalid ssh alias"
    try:
        res = subprocess.run(
            [
                "ssh",
                "-n",
                "-o",
                "BatchMode=yes",
                "-o",
                f"ConnectTimeout={timeout}",
                ssh_alias,
                "check",
            ],
            capture_output=True,
            text=True,
            timeout=timeout + 4,
            shell=False,
        )
        kv = {}
        for line in (res.stdout or "").splitlines():
            if "=" in line:
                k, v = line.split("=", 1)
                kv[k.strip()] = v.strip()
        ok = res.returncode == 0 and kv.get("end") == "1"
        return ok, kv, (res.stderr or "").strip()[:200]
    except Exception as exc:
        return False, {}, str(exc)[:200]


def run_recovery_command(action_spec, target_cfg):
    """Execute strictly allowlisted recovery without invoking a shell."""
    kind = action_spec.get("type")
    if kind == "systemd_restart":
        unit = action_spec.get("unit", "")
        if not VALID_TARGET_RE.match(unit) or ".." in unit:
            return False, "invalid unit"
        res = subprocess.run(
            ["systemctl", "restart", unit],
            capture_output=True,
            text=True,
            timeout=30,
            shell=False,
        )
        return res.returncode == 0, (res.stdout + res.stderr).strip()[:300]
    if kind == "ssh_health_cmd":
        ssh_alias = target_cfg.get("ssh_alias", "")
        cmd = action_spec.get("cmd", "")
        if cmd not in ("restart-moa", "restart-erp", "restart-tailscale", "restart-tunnel"):
            return False, "disallowed ssh recovery cmd"
        if not VALID_TARGET_RE.match(ssh_alias) or ".." in ssh_alias:
            return False, "invalid ssh alias"
        res = subprocess.run(
            ["ssh", "-n", "-o", "BatchMode=yes", "-o", "ConnectTimeout=8", ssh_alias, cmd],
            capture_output=True,
            text=True,
            timeout=30,
            shell=False,
        )
        return res.returncode == 0, (res.stdout + res.stderr).strip()[:300]
    return False, "unsupported recovery type"


def post_webhook_event(webhook_url: str, token: str, event: dict, timeout: float = 8.0):
    data = json.dumps(event, ensure_ascii=False).encode("utf-8")
    req = urllib.request.Request(
        webhook_url,
        data=data,
        method="POST",
        headers={
            "Content-Type": "application/json",
            "Authorization": f"Bearer {token}",
        },
    )
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            return 200 <= getattr(resp, "status", 0) < 300, ""
    except urllib.error.HTTPError as e:
        return False, f"HTTP {e.code}"
    except Exception as exc:
        return False, str(exc)[:200]


def append_alerts_log_fallback(alerts_log_path: Path, event: dict):
    if event.get("event_type") not in ("incident", "degraded", "recovery"):
        return False
    rule = "AL-31" if event["event_type"] == "recovery" else "AL-30"
    subject = "recovered" if event["event_type"] == "recovery" else "incident"
    record = {
        "raised_at": event.get("timestamp") or now_kst_iso(),
        "rule": rule,
        "origin": "system",
        "dispatch": "immediate",
        "title": event.get("title", "워치독 알림")[:300],
        "evidence": {
            "subject": subject,
            "source": event.get("source", "moa-watchdog"),
            "target": event.get("target", ""),
            "event_id": event.get("event_id", ""),
            "severity": event.get("severity", "warn"),
        },
    }
    try:
        alerts_log_path.parent.mkdir(parents=True, exist_ok=True)
        with open(alerts_log_path, "a", encoding="utf-8", newline="\n") as f:
            f.write(json.dumps(record, ensure_ascii=False) + "\n")
            f.flush()
        return True
    except OSError:
        return False


class WatchdogEngine:
    def __init__(
        self,
        cfg: dict,
        probe_fn=None,
        recover_fn=None,
        post_fn=None,
        uptime_fn=None,
        now_fn=None,
    ):
        self.cfg = cfg
        self.ops_dir = Path(cfg.get("ops_data_dir", "/var/lib/tbox-v2/ops-data"))
        self.state_file = Path(cfg.get("watchdog_state_file", str(self.ops_dir / "watchdog-internal.json")))
        self.queue_dir = Path(cfg.get("queue_dir", str(self.ops_dir / "watchdog-queue")))
        self.alerts_log_path = Path(cfg.get("alerts_log_path", "/var/log/tbox-v2/alerts.log"))
        self.source = cfg.get("source_name", "moa-watchdog")
        self.webhook_url = cfg.get("webhook_url", "")
        self.token = self._resolve_token(cfg)
        self.uptime_guard_sec = int(cfg.get("uptime_guard_sec", 180))
        self.fail_threshold = max(1, int(cfg.get("fail_threshold", 2)))
        self.cooldown_sec = max(60, int(cfg.get("recovery_cooldown_sec", 900)))

        self.probe_fn = probe_fn or self._default_probe
        self.recover_fn = recover_fn or run_recovery_command
        self.post_fn = post_fn or post_webhook_event
        self.uptime_fn = uptime_fn or read_local_uptime_sec
        self.now_fn = now_fn or time.time

    @staticmethod
    def _resolve_token(cfg: dict) -> str:
        env_name = cfg.get("webhook_token_env", "MOA_WATCHDOG_TOKEN")
        if env_name and os.environ.get(env_name):
            return os.environ[env_name].strip()
        tf = cfg.get("webhook_token_file", "")
        if tf and Path(tf).is_file():
            return Path(tf).read_text(encoding="utf-8").strip()
        return ""

    @staticmethod
    def _default_probe(target: dict):
        kind = target.get("kind", "http")
        if kind == "http":
            ok, msg, _ = probe_http(target["url"], float(target.get("timeout_sec", 5)))
            unit = target.get("unit")
            if ok and unit:
                u_ok, u_msg = probe_systemd_unit(unit)
                return u_ok, f"{msg} · {u_msg}"
            return ok, msg
        if kind == "systemd":
            return probe_systemd_unit(target["unit"])
        if kind == "ssh-health":
            ok, kv, err = probe_ssh_health(target["ssh_alias"], int(target.get("timeout_sec", 8)))
            if not ok:
                return False, err or "ssh check failed"
            req_key = target.get("require_key", "moa_health")
            val = kv.get(req_key, "")
            return val == "ok", f"{req_key}={val or 'missing'}"
        return False, "unknown target kind"

    def _enqueue_event(self, ev: dict):
        self.queue_dir.mkdir(parents=True, exist_ok=True)
        fname = f"{int(self.now_fn() * 1000)}_{ev['event_id']}.json"
        atomic_write_json(self.queue_dir / fname, ev)

    def _flush_queue(self):
        if not self.webhook_url or not self.token or not self.queue_dir.is_dir():
            return 0, 0
        sent = 0
        failed = 0
        for p in sorted(self.queue_dir.glob("*.json")):
            ev = load_json(p, None)
            if not isinstance(ev, dict):
                continue
            ok, _ = self.post_fn(self.webhook_url, self.token, ev)
            if ok:
                sent += 1
                try:
                    p.unlink()
                except OSError:
                    pass
            else:
                failed += 1
                break
        return sent, failed

    def run_once(self):
        now_epoch = self.now_fn()
        now_iso = now_kst_iso()
        uptime = self.uptime_fn()
        internal = load_json(self.state_file, {"targets": {}})
        tstate_map = internal.setdefault("targets", {})
        targets_out = []
        generated_events = []

        for tcfg in self.cfg.get("targets", []):
            tid = tcfg["id"]
            tname = tcfg.get("name", tid)
            kind = tcfg.get("kind", "http")
            st = tstate_map.setdefault(
                tid,
                {
                    "status": "ok",
                    "consecutive_fails": 0,
                    "last_recovery_epoch": 0,
                    "last_recovery_at": None,
                    "pending_recovery_action": None,
                },
            )
            prev_status = st.get("status", "ok")
            ok, detail = self.probe_fn(tcfg)

            if ok:
                st["consecutive_fails"] = 0
                st["status"] = "ok"
                if prev_status in ("degraded", "down"):
                    ev = {
                        "event_id": str(uuid.uuid4()),
                        "timestamp": now_iso,
                        "event_type": "recovery",
                        "severity": "ok",
                        "source": self.source,
                        "target": tid,
                        "title": f"{tname} 복구 완료",
                        "detail": detail,
                        "recovery_action": st.get("pending_recovery_action"),
                    }
                    st["pending_recovery_action"] = None
                    generated_events.append(ev)
            else:
                fails = int(st.get("consecutive_fails", 0)) + 1
                st["consecutive_fails"] = fails
                new_status = "down" if fails >= self.fail_threshold else "degraded"
                st["status"] = new_status

                recovery_spec = tcfg.get("recovery")
                action_label = None
                if (
                    fails >= self.fail_threshold
                    and recovery_spec
                    and uptime >= self.uptime_guard_sec
                    and (now_epoch - float(st.get("last_recovery_epoch", 0))) >= self.cooldown_sec
                ):
                    rec_ok, rec_msg = self.recover_fn(recovery_spec, tcfg)
                    action_label = recovery_spec.get("label") or recovery_spec.get("cmd") or recovery_spec.get("unit")
                    st["last_recovery_epoch"] = now_epoch
                    st["last_recovery_at"] = now_iso
                    st["pending_recovery_action"] = action_label
                    detail = f"{detail} | 자동 복구({action_label}): {'성공' if rec_ok else '실패'} {rec_msg}".strip()

                if prev_status == "ok" or (prev_status == "degraded" and new_status == "down"):
                    ev = {
                        "event_id": str(uuid.uuid4()),
                        "timestamp": now_iso,
                        "event_type": "incident" if new_status == "down" else "degraded",
                        "severity": "crit" if new_status == "down" else "warn",
                        "source": self.source,
                        "target": tid,
                        "title": f"{tname} {'응답 없음' if new_status == 'down' else '응답 지연/실패'}",
                        "detail": detail,
                        "recovery_action": action_label,
                    }
                    generated_events.append(ev)

            targets_out.append(
                {
                    "id": tid,
                    "name": tname,
                    "kind": kind,
                    "status": st["status"],
                    "uptime_sec": uptime,
                    "consecutive_fails": st["consecutive_fails"],
                    "last_check_at": now_iso,
                    "last_recovery_at": st.get("last_recovery_at"),
                    "detail": detail,
                }
            )

        atomic_write_json(self.state_file, internal)
        atomic_write_json(
            self.ops_dir / "watchdog.json",
            {"updated_at": now_iso, "targets": targets_out},
        )

        for ev in generated_events:
            self._enqueue_event(ev)

        sent, failed = self._flush_queue()
        if failed > 0 and generated_events:
            for ev in generated_events:
                append_alerts_log_fallback(self.alerts_log_path, ev)

        return {
            "updated_at": now_iso,
            "targets": targets_out,
            "events": generated_events,
            "queue_sent": sent,
            "queue_remaining": failed,
        }


def main():
    parser = argparse.ArgumentParser(description="MOA out-of-band watchdog")
    parser.add_argument("--config", required=True, help="Path to watchdog config JSON")
    parser.add_argument("--once", action="store_true", help="Run a single check cycle")
    parser.add_argument("--daemon", action="store_true", help="Run continuously")
    args = parser.parse_args()

    cfg = json.loads(Path(args.config).read_text(encoding="utf-8"))
    engine = WatchdogEngine(cfg)
    interval = max(15, int(cfg.get("watchdog_interval_sec", 60)))

    if args.daemon and not args.once:
        while True:
            engine.run_once()
            time.sleep(interval)
    else:
        res = engine.run_once()
        print(json.dumps({"targets": len(res["targets"]), "events": len(res["events"]), "sent": res["queue_sent"]}))


if __name__ == "__main__":
    main()

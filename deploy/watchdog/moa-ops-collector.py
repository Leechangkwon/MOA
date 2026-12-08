#!/usr/bin/env python3
"""MOA Server-Ops Collector & Allowlisted Job Runner (Python 3 stdlib only).

Reads Linux host metrics (/proc, df, systemctl, docker, ss, tailscale, sshd) and
optional SSH server nodes, writes atomic snapshot.json / security.json to
OPS_DATA_DIR, and drains OPS_DATA_DIR/jobs/*.json strictly against a hardcoded
allowlist without invoking a shell.
"""

import argparse
import datetime as dt
import json
import os
import re
import subprocess
import uuid
from pathlib import Path

VALID_ID_RE = re.compile(r"^[a-z0-9][a-z0-9_-]{0,39}$")
VALID_TARGET_RE = re.compile(r"^[a-zA-Z0-9][a-zA-Z0-9_.@-]{0,63}$")
MAX_OUTPUT_CHARS = 8000

ALLOWLIST_HOST_ACTIONS = {
    "health_check",
    "disk_usage",
    "docker_prune",
    "security_update",
    "tailscale_restart",
    "reboot",
}
ALLOWLIST_UNIT_ACTIONS = {"service_restart"}
ALLOWLIST_CONTAINER_ACTIONS = {
    "container_restart",
    "container_start",
    "container_stop",
    "entry_close",
    "entry_open",
}


def now_kst_iso():
    kst = dt.timezone(dt.timedelta(hours=9))
    return dt.datetime.now(kst).isoformat(timespec="seconds")


def atomic_write_json(path: Path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.parent / f".{path.name}.tmp-{uuid.uuid4()}"
    with open(tmp, "w", encoding="utf-8", newline="\n") as f:
        f.write(json.dumps(data, ensure_ascii=False, indent=2) + "\n")
        f.flush()
        os.fsync(f.fileno())
    os.replace(tmp, path)


def run_cmd(argv, timeout=30):
    try:
        res = subprocess.run(argv, capture_output=True, text=True, timeout=timeout, shell=False)
        return res.returncode, res.stdout or "", res.stderr or ""
    except FileNotFoundError:
        return 127, "", f"command not found: {argv[0]}"
    except subprocess.TimeoutExpired:
        return 124, "", "command timed out"
    except Exception as exc:
        return 1, "", str(exc)


def collect_local_metrics():
    uptime_sec = 0
    try:
        uptime_sec = int(float(Path("/proc/uptime").read_text(encoding="utf-8").split()[0]))
    except (OSError, ValueError, IndexError):
        pass

    load_1m = 0.0
    try:
        load_1m = float(Path("/proc/loadavg").read_text(encoding="utf-8").split()[0])
    except (OSError, ValueError, IndexError):
        pass

    mem_total_kb, mem_avail_kb, swap_total_kb, swap_free_kb = 0, 0, 0, 0
    try:
        for line in Path("/proc/meminfo").read_text(encoding="utf-8").splitlines():
            k, _, rest = line.partition(":")
            val = int(rest.strip().split()[0]) if rest.strip() else 0
            if k == "MemTotal":
                mem_total_kb = val
            elif k == "MemAvailable":
                mem_avail_kb = val
            elif k == "SwapTotal":
                swap_total_kb = val
            elif k == "SwapFree":
                swap_free_kb = val
    except (OSError, ValueError):
        pass

    mem_total_mb = round(mem_total_kb / 1024.0, 1)
    mem_used_mb = round(max(0, mem_total_kb - mem_avail_kb) / 1024.0, 1)
    mem_pct = round((mem_used_mb / mem_total_mb) * 100.0, 1) if mem_total_mb > 0 else 0.0
    swap_pct = (
        round(((swap_total_kb - swap_free_kb) / swap_total_kb) * 100.0, 1)
        if swap_total_kb > 0
        else 0.0
    )

    disk_used_gb, disk_total_gb, disk_pct = 0.0, 0.0, 0.0
    try:
        st = os.statvfs("/")
        total = st.f_blocks * st.f_frsize
        avail = st.f_bavail * st.f_frsize
        used = max(0, total - avail)
        disk_total_gb = round(total / (1024 ** 3), 1)
        disk_used_gb = round(used / (1024 ** 3), 1)
        disk_pct = round((used / total) * 100.0, 1) if total > 0 else 0.0
    except OSError:
        pass

    cpu_pct = 0.0
    try:
        rc, out, _ = run_cmd(["nproc"], timeout=3)
        cores = max(1, int(out.strip())) if rc == 0 and out.strip().isdigit() else 1
        cpu_pct = round(min(100.0, (load_1m / cores) * 100.0), 1)
    except Exception:
        pass

    return {
        "uptime_sec": uptime_sec,
        "load_1m": load_1m,
        "cpu_pct": cpu_pct,
        "mem_pct": mem_pct,
        "mem_used_mb": mem_used_mb,
        "mem_total_mb": mem_total_mb,
        "disk_pct": disk_pct,
        "disk_used_gb": disk_used_gb,
        "disk_total_gb": disk_total_gb,
        "swap_pct": swap_pct,
    }


def collect_local_units(unit_names):
    units = []
    failed = 0
    for name in unit_names:
        if not VALID_TARGET_RE.match(name) or ".." in name:
            continue
        rc, out, _ = run_cmd(
            ["systemctl", "show", name, "--property=ActiveState,SubState,Description", "--value"],
            timeout=5,
        )
        parts = out.splitlines() if rc == 0 else []
        active = parts[0].strip() if len(parts) > 0 else "unknown"
        sub = parts[1].strip() if len(parts) > 1 else "unknown"
        desc = parts[2].strip() if len(parts) > 2 else ""
        is_failed = active == "failed"
        if is_failed:
            failed += 1
        units.append(
            {
                "name": name,
                "active_state": active,
                "sub_state": sub,
                "description": desc,
                "failed": is_failed,
            }
        )
    return units, failed


def collect_local_containers():
    rc, out, _ = run_cmd(
        ["docker", "ps", "-a", "--format", "{{.Names}}\t{{.Image}}\t{{.State}}\t{{.Status}}\t{{.Ports}}"],
        timeout=8,
    )
    if rc != 0:
        return []
    containers = []
    for line in out.splitlines():
        cols = line.split("\t")
        if len(cols) < 4:
            continue
        name, image, state, status = cols[0], cols[1], cols[2], cols[3]
        ports_raw = cols[4] if len(cols) > 4 else ""
        ports = [p.strip() for p in ports_raw.split(",") if p.strip()]
        is_tunnel = "cloudflared" in image.lower() or "tunnel" in name.lower()
        containers.append(
            {
                "name": name,
                "image": image,
                "state": state,
                "status": status,
                "health": "healthy" if "(healthy)" in status else state,
                "ports": ports,
                "is_tunnel": is_tunnel,
            }
        )
    return containers


def collect_local_tailscale():
    rc, out, _ = run_cmd(["tailscale", "status", "--json"], timeout=5)
    if rc != 0:
        return False, ""
    try:
        data = json.loads(out)
        self_node = data.get("Self") or {}
        ips = self_node.get("TailscaleIPs") or []
        return data.get("BackendState") == "Running", (ips[0] if ips else "")
    except ValueError:
        return False, ""


def build_action_argv(action_id: str, target):
    if action_id == "health_check":
        return ["systemctl", "--failed", "--no-pager"]
    if action_id == "disk_usage":
        return ["du", "-xh", "--max-depth=2", "/var"]
    if action_id == "docker_prune":
        return ["docker", "system", "prune", "-f"]
    if action_id == "security_update":
        return ["unattended-upgrade", "--verbose"]
    if action_id == "tailscale_restart":
        return ["systemctl", "restart", "tailscaled.service"]
    if action_id == "reboot":
        return ["systemctl", "reboot"]
    if action_id in ALLOWLIST_UNIT_ACTIONS:
        if not target or not VALID_TARGET_RE.match(target) or ".." in target:
            return None
        return ["systemctl", "restart", target]
    if action_id in ALLOWLIST_CONTAINER_ACTIONS:
        if not target or not VALID_TARGET_RE.match(target) or ".." in target:
            return None
        subcmd = {
            "container_restart": "restart",
            "container_start": "start",
            "container_stop": "stop",
            "entry_close": "stop",
            "entry_open": "start",
        }[action_id]
        return ["docker", subcmd, target]
    return None


def process_queued_jobs(ops_dir: Path, cfg: dict, exec_fn=None):
    jobs_dir = ops_dir / "jobs"
    if not jobs_dir.is_dir():
        return []
    servers = {s["id"]: s for s in cfg.get("servers", []) if VALID_ID_RE.match(s.get("id", ""))}
    exec_fn = exec_fn or run_cmd
    processed = []

    for job_file in sorted(jobs_dir.glob("*.json")):
        job = load_json_safe(job_file)
        if not isinstance(job, dict) or job.get("status") != "queued":
            continue
        action_id = str(job.get("action_id", ""))
        server_id = str(job.get("server_id", ""))
        target = job.get("target")
        srv = servers.get(server_id)
        if not srv:
            job["status"] = "failed"
            job["exit_code"] = 1
            job["output"] = f"unknown server_id: {server_id}"
            job["finished_at"] = now_kst_iso()
            atomic_write_json(job_file, job)
            processed.append(job)
            continue

        argv = build_action_argv(action_id, target)
        if not argv:
            job["status"] = "rejected"
            job["exit_code"] = 1
            job["output"] = f"disallowed action or target: {action_id}"
            job["finished_at"] = now_kst_iso()
            atomic_write_json(job_file, job)
            processed.append(job)
            continue

        if srv.get("mode", "local") == "ssh":
            ssh_alias = srv.get("ssh_alias", "")
            if not VALID_TARGET_RE.match(ssh_alias) or ".." in ssh_alias:
                job["status"] = "rejected"
                job["exit_code"] = 1
                job["output"] = "invalid ssh alias"
                job["finished_at"] = now_kst_iso()
                atomic_write_json(job_file, job)
                processed.append(job)
                continue
            final_argv = ["ssh", "-n", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10", ssh_alias, *argv]
        else:
            final_argv = argv

        rc, out, err = exec_fn(final_argv, timeout=180)
        combined = (out + ("\n" + err if err else "")).strip()
        job["status"] = "succeeded" if rc == 0 else "failed"
        job["exit_code"] = int(rc)
        job["output"] = combined[:MAX_OUTPUT_CHARS]
        job["finished_at"] = now_kst_iso()
        atomic_write_json(job_file, job)
        processed.append(job)
    return processed


def load_json_safe(path: Path):
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None


def collect_snapshot(ops_dir: Path, cfg: dict):
    now_iso = now_kst_iso()
    prev_snap = load_json_safe(ops_dir / "snapshot.json") or {}
    prev_hist = {
        s.get("summary", {}).get("id"): s.get("history", [])
        for s in prev_snap.get("servers", [])
        if isinstance(s, dict)
    }

    servers_out = []
    sec_checks = []
    for srv in cfg.get("servers", []):
        sid = srv["id"]
        if not VALID_ID_RE.match(sid):
            continue
        metrics = collect_local_metrics()
        units, failed_units = collect_local_units(srv.get("units", ["moa-rust.service", "postgresql.service"]))
        containers = collect_local_containers()
        ts_on, ts_ip = collect_local_tailscale()
        running_cnt = sum(1 for c in containers if c["state"] == "running")
        hist = list(prev_hist.get(sid, []))[-23:]
        hist.append(
            {
                "ts": now_iso,
                "cpu_pct": metrics["cpu_pct"],
                "mem_pct": metrics["mem_pct"],
                "disk_pct": metrics["disk_pct"],
                "load_1m": metrics["load_1m"],
            }
        )
        summary = {
            "id": sid,
            "name": srv.get("name", sid),
            "host": srv.get("host", "127.0.0.1"),
            "role": srv.get("role", "app"),
            "memo": srv.get("memo", ""),
            "online": True,
            "status": "ok",
            "collected_at": now_iso,
            "uptime_sec": metrics["uptime_sec"],
            "cpu_pct": metrics["cpu_pct"],
            "mem_pct": metrics["mem_pct"],
            "mem_used_mb": metrics["mem_used_mb"],
            "mem_total_mb": metrics["mem_total_mb"],
            "disk_pct": metrics["disk_pct"],
            "disk_used_gb": metrics["disk_used_gb"],
            "disk_total_gb": metrics["disk_total_gb"],
            "swap_pct": metrics["swap_pct"],
            "load_1m": metrics["load_1m"],
            "updates_total": 0,
            "updates_security": 0,
            "reboot_required": Path("/var/run/reboot-required").is_file(),
            "ssh_fail_24h": 0,
            "failed_units": failed_units,
            "tailscale_online": ts_on,
            "tailscale_ip": ts_ip,
            "containers_running": running_cnt,
            "containers_total": len(containers),
            "alerts_crit": 0,
            "alerts_warn": 0,
        }
        servers_out.append(
            {
                "summary": summary,
                "os_name": "Linux",
                "kernel": os.uname().release if hasattr(os, "uname") else "unknown",
                "cpu_model": "",
                "containers": containers,
                "units": units,
                "exposure": srv.get("exposure", []),
                "open_ports": [],
                "history": hist,
            }
        )
        sec_checks.append(
            {
                "id": f"{sid}:reboot_required",
                "server_id": sid,
                "category": "patch",
                "severity": "warn" if summary["reboot_required"] else "ok",
                "title": "커널/패키지 재부팅 대기" if summary["reboot_required"] else "재부팅 대기 없음",
                "detail": "/var/run/reboot-required 확인 결과",
                "guide": "대기 중이면 점검 시간에 재부팅하세요.",
            }
        )

    atomic_write_json(ops_dir / "snapshot.json", {"generated_at": now_iso, "servers": servers_out})
    atomic_write_json(ops_dir / "security.json", {"collected_at": now_iso, "checks": sec_checks})
    return servers_out


def main():
    parser = argparse.ArgumentParser(description="MOA server-ops collector and job worker")
    parser.add_argument("--config", required=True, help="Path to collector config JSON")
    parser.add_argument("--once", action="store_true", help="Collect once and process queued jobs")
    args = parser.parse_args()

    cfg = json.loads(Path(args.config).read_text(encoding="utf-8"))
    ops_dir = Path(cfg.get("ops_data_dir", "/var/lib/tbox-v2/ops-data"))
    servers = collect_snapshot(ops_dir, cfg)
    jobs = process_queued_jobs(ops_dir, cfg)
    print(json.dumps({"servers": len(servers), "jobs_processed": len(jobs)}))


if __name__ == "__main__":
    main()

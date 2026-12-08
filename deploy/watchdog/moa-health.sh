#!/usr/bin/env bash
# Forced command or standalone out-of-band health probe / recovery helper.
# Install to /usr/local/bin/moa-health with restricted sudoers for allowlisted restarts only.
set -u
export PATH="/usr/sbin:/usr/bin:/sbin:/bin"

MOA_HEALTH_URL="${MOA_HEALTH_URL:-http://127.0.0.1:8080/tbox/api/health}"
ERP_HEALTH_URL="${ERP_HEALTH_URL:-http://127.0.0.1:8781/__rea/health}"
MOA_TUNNEL_CONTAINER="${MOA_TUNNEL_CONTAINER:-moa-cloudflared}"

probe_http() {
  local url="$1"
  local timeout="${2:-5}"
  local code
  code="$(curl -sS -o /dev/null --max-time "$timeout" -w '%{http_code}' "$url" 2>/dev/null || printf '000')"
  printf '%s' "$code"
  [ "$code" = "200" ]
}

case "${SSH_ORIGINAL_COMMAND:-${1:-check}}" in
  check)
    printf 'moa_unit=%s\n' "$(systemctl is-active moa-rust.service 2>/dev/null || printf 'unknown')"
    if moa_code="$(probe_http "$MOA_HEALTH_URL" 5)"; then
      printf 'moa_health=ok\n'
    else
      printf 'moa_health=fail\n'
    fi
    printf 'moa_http=%s\n' "$moa_code"
    printf 'erp_unit=%s\n' "$(systemctl is-active rea-erp.service 2>/dev/null || printf 'unknown')"
    if erp_code="$(probe_http "$ERP_HEALTH_URL" 5)"; then
      printf 'erp_health=ok\n'
    else
      printf 'erp_health=fail\n'
    fi
    printf 'erp_http=%s\n' "$erp_code"
    printf 'pg_unit=%s\n' "$(systemctl is-active postgresql.service 2>/dev/null || printf 'unknown')"
    printf 'ts_unit=%s\n' "$(systemctl is-active tailscaled.service 2>/dev/null || printf 'unknown')"
    printf 'cf_unit=%s\n' "$(systemctl is-active cloudflared.service 2>/dev/null || printf 'unknown')"
    printf 'uptime_sec=%s\n' "$(awk '{print int($1)}' /proc/uptime 2>/dev/null || printf '0')"
    printf 'end=1\n'
    ;;
  restart-moa)
    if sudo -n /bin/systemctl restart moa-rust.service; then
      printf 'restarted=ok\n'
    else
      printf 'restarted=fail\n'
      exit 1
    fi
    ;;
  restart-erp)
    if sudo -n /bin/systemctl restart rea-erp.service; then
      printf 'restarted=ok\n'
    else
      printf 'restarted=fail\n'
      exit 1
    fi
    ;;
  restart-tailscale)
    if sudo -n /bin/systemctl restart tailscaled.service; then
      printf 'restarted=ok\n'
    else
      printf 'restarted=fail\n'
      exit 1
    fi
    ;;
  restart-tunnel)
    if systemctl list-unit-files cloudflared.service >/dev/null 2>&1 && sudo -n /bin/systemctl restart cloudflared.service; then
      printf 'restarted=ok\n'
    elif command -v docker >/dev/null 2>&1 && docker restart "$MOA_TUNNEL_CONTAINER" >/dev/null 2>&1; then
      printf 'restarted=ok\n'
    else
      printf 'restarted=fail\n'
      exit 1
    fi
    ;;
  *)
    printf 'unknown command\n' >&2
    exit 2
    ;;
esac

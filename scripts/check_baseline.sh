#!/usr/bin/env bash
# scripts/check_baseline.sh — MOA 순수 Rust 서버 보안 기준선 점검 (읽기 전용)
set -uo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
LOCAL_HTTP="http://127.0.0.1:8080/tbox"
AUDIT_LOG="/var/log/tbox-v2/audit.log"
MOA_SERVICE="/etc/systemd/system/moa-rust.service"
MOA_ENV="${REPO_DIR}/rust/.env"

OK=0; WARN=0; TODO=0; UNKNOWN=0

hdr()  { printf '\n\033[1m── %s\033[0m\n' "$*"; }
ok()   { printf '  [OK]       %s\n' "$*"; OK=$((OK+1)); }
warn() { printf '  [주의]     %s\n' "$*"; WARN=$((WARN+1)); }
todo() { printf '  [미적용]   %s\n' "$*"; TODO=$((TODO+1)); }
unk()  { printf '  [확인불가] %s\n' "$*"; UNKNOWN=$((UNKNOWN+1)); }
raw()  { sed 's/^/      | /'; }

printf '\033[1m== MOA 순수 Rust 서버 기준선 점검 (읽기 전용) %s ==\033[0m\n' "$(date -Is)"
printf '   호스트: %s · 실행 계정: %s\n' "$(hostname)" "$(id -un)"

hdr "T-17-1  SSH (키 인증만 · root 로그인 금지 · MaxAuthTries)"
if command -v sshd >/dev/null 2>&1 || [ -x /usr/sbin/sshd ]; then
  SSHD_OUT="$(/usr/sbin/sshd -T 2>/dev/null | grep -iE '^(passwordauthentication|permitrootlogin|maxauthtries|pubkeyauthentication|kbdinteractiveauthentication)')"
  if [ -z "$SSHD_OUT" ]; then
    unk "sshd -T 를 읽지 못했다 (root 권한 필요)"
  else
    printf '%s\n' "$SSHD_OUT" | raw
    grep -qi '^passwordauthentication no'  <<<"$SSHD_OUT" && ok "PasswordAuthentication no" || warn "PasswordAuthentication 이 no 가 아니다"
    grep -qiE '^permitrootlogin (no|prohibit-password)' <<<"$SSHD_OUT" && ok "PermitRootLogin 제한됨" || warn "PermitRootLogin 이 열려 있다"
    MAXTRY="$(grep -i '^maxauthtries' <<<"$SSHD_OUT" | awk '{print $2}')"
    if [ -n "${MAXTRY:-}" ] && [ "$MAXTRY" -le 3 ] 2>/dev/null; then ok "MaxAuthTries ${MAXTRY}"
    else warn "MaxAuthTries ${MAXTRY:-?} (기준 3 이하)"; fi
  fi
else
  unk "sshd 가 없다"
fi

hdr "T-18  리스닝 포트 (PostgreSQL 127.0.0.1 · 앱 127.0.0.1:8080 · 외부 PHP/Nginx 미노출)"
if command -v ss >/dev/null 2>&1; then
  SS_OUT="$(ss -tlnp 2>/dev/null)"
  printf '%s\n' "$SS_OUT" | raw
  PG_PUB="$(awk 'NR>1 && $4 ~ /:5432$/ && $4 !~ /^(127\.0\.0\.1|\[::1\])/ {print $4}' <<<"$SS_OUT")"
  if [ -z "$PG_PUB" ]; then ok "PostgreSQL 은 127.0.0.1 에서만 듣는다"
  else warn "PostgreSQL 이 외부 주소에서 듣는다: ${PG_PUB}"; fi
  APP_PUB="$(awk 'NR>1 && $4 ~ /:8080$/ && $4 !~ /^(127\.0\.0\.1|\[::1\])/ {print $4}' <<<"$SS_OUT")"
  if [ -z "$APP_PUB" ]; then ok "moa-server(:8080) 은 루프백에서만 듣는다"
  else warn "moa-server(:8080) 이 외부 주소에 열려 있다: ${APP_PUB}"; fi
else
  unk "ss 가 없다"
fi

hdr "T-19  런타임 · 탈PHP/탈Nginx 검증"
printf '      OS        : %s\n' "$(lsb_release -ds 2>/dev/null || cat /etc/os-release 2>/dev/null | sed -n 's/^PRETTY_NAME=//p' | tr -d '"')"
printf '      psql      : %s\n' "$(psql -V 2>/dev/null)"
printf '      Postgres  : %s\n' "$(runuser -u postgres -- psql -Atc 'SHOW server_version' 2>/dev/null || echo '확인 불가')"
printf '      moa-server: %s\n' "$(ls -l /usr/local/bin/moa-server 2>/dev/null || echo '없음')"
printf '      moa_cli   : %s\n' "$(ls -l /usr/local/bin/moa_cli 2>/dev/null || echo '없음')"
[ -x /usr/local/bin/moa-server ] && ok "moa-server 바이너리 설치됨" || warn "/usr/local/bin/moa-server 없음"
[ -x /usr/local/bin/moa_cli ]    && ok "moa_cli 바이너리 설치됨"    || warn "/usr/local/bin/moa_cli 없음"
if command -v php >/dev/null 2>&1; then warn "php 바이너리가 아직 남아 있음: $(command -v php)"; else ok "php 바이너리 제거됨 (0건)"; fi
if command -v nginx >/dev/null 2>&1; then warn "nginx 바이너리가 아직 남아 있음: $(command -v nginx)"; else ok "nginx 바이너리 제거됨 (0건)"; fi
if pgrep -fa 'php|nginx' >/dev/null 2>&1; then warn "php/nginx 프로세스가 실행 중"; else ok "php/nginx 실행 프로세스 0건"; fi

hdr "moa-rust.service 및 헬스 확인"
if systemctl is-active --quiet moa-rust 2>/dev/null; then
  ok "moa-rust.service active"
else
  warn "moa-rust.service 가 실행 중이 아니다"
fi
if [ -r "$MOA_SERVICE" ]; then
  grep -q 'NoNewPrivileges=true' "$MOA_SERVICE" && ok "systemd NoNewPrivileges=true" || warn "NoNewPrivileges 미설정"
  grep -q 'ProtectSystem=strict' "$MOA_SERVICE" && ok "systemd ProtectSystem=strict" || warn "ProtectSystem=strict 미설정"
fi
HEALTH="$(curl -s --max-time 5 "${LOCAL_HTTP}/api/health" 2>/dev/null || true)"
if [ -n "$HEALTH" ]; then
  printf '      GET %s/api/health -> %s\n' "$LOCAL_HTTP" "$HEALTH"
  ok "MOA Rust 서버 응답 정상"
else
  warn "앱이 응답하지 않는다 (${LOCAL_HTTP}/api/health)"
fi

hdr "파일 권한 · 설정 · 감사 로그"
WORLD_W="$(find "$REPO_DIR" \( -path "${REPO_DIR}/.git" -o -path "${REPO_DIR}/rust/target" \) -prune -o -perm -o+w -print 2>/dev/null)"
if [ -z "$WORLD_W" ]; then ok "other 쓰기 권한 파일 0건"
else printf '%s\n' "$WORLD_W" | raw; warn "other 가 쓸 수 있는 파일이 있다"; fi
if [ -e "$MOA_ENV" ]; then
  ENV_PERM="$(stat -c '%a' "$MOA_ENV" 2>/dev/null || echo '')"
  printf '      rust/.env : %s\n' "$(ls -l "$MOA_ENV")"
  if [ "$ENV_PERM" = "640" ] || [ "$ENV_PERM" = "600" ]; then ok "rust/.env 권한 안전 (${ENV_PERM})"
  else warn "rust/.env 권한이 ${ENV_PERM} 이다 (기준 640)"; fi
else
  unk "rust/.env 를 찾지 못했다"
fi

if command -v lsattr >/dev/null 2>&1; then
  LSA="$(lsattr "$AUDIT_LOG" 2>/dev/null || true)"
  if [ -z "$LSA" ]; then unk "lsattr 로 읽지 못했다: ${AUDIT_LOG}"
  else
    printf '      %s\n' "$LSA"
    case "$LSA" in *a*) ok "audit.log 가 추가 전용(a)이다" ;; *) warn "audit.log 에 추가 전용 속성이 없다" ;; esac
  fi
fi

hdr "백업 · 크론 · 악성코드 검사"
if [ -d /var/backups/tbox-v2 ]; then
  PERM="$(stat -c %a /var/backups/tbox-v2 2>/dev/null)"
  [ "$PERM" = "700" ] && ok "백업 디렉터리 0700" || warn "백업 디렉터리 권한 ${PERM}"
  [ -r /etc/tbox-v2/backup.key ] && ok "백업 키 있음" || warn "백업 키 없음"
else
  unk "백업 디렉터리를 읽지 못했다"
fi
if [ -r /etc/cron.d/tbox-v2 ]; then
  grep -q '/usr/local/bin/moa_cli scan-pending' /etc/cron.d/tbox-v2 \
    && ok "cron 에 moa_cli scan-pending 등록됨" \
    || warn "cron 에 moa_cli scan-pending 없음"
else
  unk "/etc/cron.d/tbox-v2 를 읽지 못했다"
fi
if command -v clamscan >/dev/null 2>&1; then
  ok "clamscan 있음: $(clamscan --version 2>/dev/null | head -1)"
else
  warn "clamscan 없음"
fi

printf '\n\033[1m── 요약 ──\033[0m\n'
printf '  OK %d · 주의 %d · 미적용 %d · 확인불가 %d\n' "$OK" "$WARN" "$TODO" "$UNKNOWN"
exit 0

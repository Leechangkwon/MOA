#!/usr/bin/env bash
# MOA 순수 Rust 보안 린트 — 금지 패턴 0건이면 통과(exit 0), 있으면 exit 1.
# 사용: scripts/security_lint.sh [검사 루트, 기본: 저장소 루트]
set -u
ROOT="${1:-$(cd "$(dirname "$0")/.." && pwd)}"
RS_DIR="$ROOT/rust/crates"
JS_DIR="$ROOT/public"
EXCLUDE=(--exclude-dir=.git --exclude-dir=target --exclude-dir=node_modules --exclude-dir=vendor --exclude-dir=scripts)
fail=0

check_dir() { # $1 설명  $2 dir  $3 include  $4 regex  $5 rule
  local hits
  if [ ! -d "$2" ]; then
    echo "✔ $1 (대상 없음: $2)  [$5]"
    return 0
  fi
  hits=$(grep -rnE --include="$3" "${EXCLUDE[@]}" -- "$4" "$2" 2>/dev/null || true)
  if [ -n "$hits" ]; then
    echo "✖ $1  [$5]"
    echo "$hits" | sed 's/^/    /'
    fail=1
  else
    echo "✔ $1  [$5]"
  fi
}

echo "== MOA pure-Rust security lint : $ROOT =="

# 1. JS / HTML DOM XSS 금지 (vendor 제외)
check_dir "innerHTML / outerHTML / document.write 사용 (JS)" "$JS_DIR" '*.js'   'innerHTML|outerHTML|document\.write\(' 'S-03'
check_dir "innerHTML / outerHTML / document.write 사용 (Rust)" "$RS_DIR" '*.rs'  'innerHTML|outerHTML|document\.write\(' 'S-03'

# 2. Rust unsafe 금지
check_dir "Rust unsafe 블록/함수 사용" "$RS_DIR" '*.rs' '\bunsafe[[:space:]]*(\{|fn[[:space:]]|impl[[:space:]])' 'R-PURE-01'

# 3. 셸 우회 실행 금지 (sh -c / bash -c)
check_dir "Command::new(\"sh\"|\"bash\") 셸 실행" "$RS_DIR" '*.rs' 'Command::new\([[:space:]]*"(sh|bash|/bin/sh|/bin/bash)"' 'S-09'

# 4. SQL 문자열 직접 포맷 삽입 금지 (format!("...SELECT|INSERT|UPDATE|DELETE..."))
check_dir "format! 내 SQL 구문 결합" "$RS_DIR" '*.rs' 'format!\([^;]*(SELECT[[:space:]]|INSERT[[:space:]]+INTO|UPDATE[[:space:]].*SET|DELETE[[:space:]]+FROM)' 'S-04'

# 5. tbox_perm (perm_pool) 격리 — moa-db/src/{lib,admin}.rs 및 moa-server admin 권한 핸들러 밖 사용 금지
perm_hits=$(grep -rnE --include='*.rs' "${EXCLUDE[@]}" -- 'perm_pool' "$RS_DIR" 2>/dev/null \
  | grep -vE 'moa-db/src/(lib|admin)\.rs:' || true)
if [ -n "$perm_hits" ]; then
  echo "✖ perm_pool 사용이 moa-db 밖에 있음  [F-25 · R-60]"
  echo "$perm_hits" | sed 's/^/    /'
  fail=1
else
  echo "✔ perm_pool 사용이 moa-db 로 격리됨  [F-25 · R-60]"
fi

# 6. 아웃바운드 HTTP 자동 리다이렉트 금지 (SSRF 단계별 IP 검증 우회 방지)
redir_hits=$(grep -rnE --include='*.rs' "${EXCLUDE[@]}" -- 'redirect::Policy::(limited|default)' "$RS_DIR" 2>/dev/null || true)
if [ -n "$redir_hits" ]; then
  echo "✖ reqwest redirect Policy::limited/default 사용 금지  [F-43 · R-77]"
  echo "$redir_hits" | sed 's/^/    /'
  fail=1
else
  echo "✔ 아웃바운드 HTTP redirect::Policy::none 준수  [F-43 · R-77]"
fi

# 7. 저장소 내 레거시 PHP / MJS 잔재 금지 (tests/fixtures 제외 추적 파일 기준은 별도 git ls-files 검증)
php_hits=$(find "$RS_DIR" -type f \( -name '*.php' -o -name '*.phtml' \) 2>/dev/null || true)
if [ -n "$php_hits" ]; then
  echo "✖ rust/crates 내 PHP 파일 존재"
  echo "$php_hits" | sed 's/^/    /'
  fail=1
else
  echo "✔ rust/crates 내 PHP 잔재 0건"
fi

echo
if [ "$fail" -eq 0 ]; then
  echo "결과: 통과 (금지 패턴 0건)"
else
  echo "결과: 실패 — 위 항목을 고치기 전엔 커밋 금지"
fi
exit $fail

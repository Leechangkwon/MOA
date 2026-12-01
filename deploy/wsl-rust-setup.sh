#!/usr/bin/env bash
# deploy/wsl-rust-setup.sh — WSL2 Ubuntu에서 Rust 기반 MOA(moa.qaredi.com) 구축 점검·안내 스크립트
# 기본 실행(--check)은 읽기 전용 점검만 수행하며 DB나 시스템을 변경하지 않습니다.
set -euo pipefail

MODE="${1:---check}"

usage() {
  cat <<'EOF'
사용법:
  bash deploy/wsl-rust-setup.sh --check   (기본: 현재 WSL2/도구/F: 백업 상태 읽기 전용 점검)
  bash deploy/wsl-rust-setup.sh --help    (WSL2 설치·Rust 빌드·GPG 백업 복원·Cloudflare Tunnel 안내 출력)
EOF
}

print_guide() {
  cat <<'EOF'
=== MOA Rust (moa.qaredi.com) WSL2 구축 가이드 ===

1) F: 드라이브 권장 배치 (Windows 관리자 PowerShell):
   - Git 저장소: F:\MOA  (OneDrive 동기화 폴더 바깥)
   - WSL2 가상 디스크: F:\WSL\Ubuntu-MOA
   - 백업 보관: F:\MOA-Backups

2) WSL2 Ubuntu 필수 패키지 설치 (WSL2 Ubuntu 셸):
   sudo apt-get update
   sudo apt-get install -y build-essential pkg-config libssl-dev postgresql postgresql-client gnupg curl

3) Rust 툴체인 설치:
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
   source "$HOME/.cargo/env"

4) Rust 빌드 및 단위 테스트:
   cd /srv/moa/rust   # (또는 F:\MOA의 git clone 경로; ext4 영역 권장)
   cargo check
   cargo test

5) 기존 Qaredi GPG 백업 확인 (F:\MOA-Backups → /mnt/f/MOA-Backups):
   ls -la /mnt/f/MOA-Backups
   # 체크섬 파일(.sha256)이 있다면:
   # (cd /mnt/f/MOA-Backups && sha256sum -c *.sha256)
   # 복원은 리허설 DB(tbox_re_restore)에 먼저 시험한 뒤 운영 DB(tbox_re)에 적용하세요.

6) Cloudflare Tunnel (moa.qaredi.com -> http://127.0.0.1:8080):
   cloudflared tunnel login
   cloudflared tunnel create moa-qaredi
   cloudflared tunnel route dns moa-qaredi moa.qaredi.com
   cloudflared tunnel run --url http://127.0.0.1:8080 moa-qaredi
EOF
}

check_env() {
  echo "== MOA Rust WSL2 환경 점검 (읽기 전용) =="
  if grep -qi microsoft /proc/version 2>/dev/null; then
    echo "   [OK] WSL 환경 감지됨"
  else
    echo "   [안내] WSL Linux 커널이 아닌 환경입니다."
  fi

  for cmd in cargo rustc psql gpg cloudflared systemctl; do
    if command -v "$cmd" >/dev/null 2>&1; then
      echo "   [OK] $cmd: $(command -v "$cmd")"
    else
      echo "   [미설치] $cmd"
    fi
  done

  if [ -d /mnt/f ]; then
    echo "   [OK] /mnt/f 접근 가능 (F: 드라이브)"
  else
    echo "   [안내] /mnt/f 경로가 아직 보이지 않습니다."
  fi
}

case "$MODE" in
  --check)
    check_env
    ;;
  --help|-h)
    usage
    echo ""
    print_guide
    ;;
  *)
    usage >&2
    exit 2
    ;;
esac

# MOA 서버 운영 수집기 · 외부 워치독 (Phase 3.5)

MOA(`moa-server`)가 내려가거나 응답하지 않을 때도 장애를 감지·자동 복구한 뒤 복구 즉시 MOA 경보(`AL-30` · `AL-31`)와 관리자 메신저 알림으로 전달하는 독립 구성입니다.

## 구성 파일

| 파일 | 역할 |
|---|---|
| `moa-health.sh` | 제한된 forced-command / 상태 점검 및 허용 목록 재시작 도우미 (`/usr/local/bin/moa-health`) |
| `moa-watchdog.py` | MOA 밖 독립 워치독. 연속 실패 임계치·재부팅 유예·쿨다운 적용 후 허용 목록 복구 및 오프라인 큐 재전송 |
| `moa-ops-collector.py` | 로컬/원격 서버 자원·도커·서비스·보안 스냅샷 수집 + `OPS_DATA_DIR/jobs/*.json` 허용 목록 작업 실행 |
| `moa-vm-watchdog.ps1` | Windows 호스트용 Hyper-V · WSL2 감시 스크립트 (MOA 웹훅 연동) |
| `config.example.json` | 설정 예시 (실제 토큰·비밀값·운영 호스트는 Git에 넣지 않음) |
| `deploy/systemd/moa-*.service`, `*.timer` | systemd 타이머·서비스 정의 |

## MOA `.env` 설정 (선택)

- `OPS_DATA_DIR=/var/lib/tbox-v2/ops-data` (미설정 시 관리자 콘솔은 `합성 데모` 모드로 동작)
- `OPS_WATCHDOG_TOKEN=<32바이트 이상 난수>` (외부 워치독 웹훅 `POST /tbox/api/ops/watchdog/events` Bearer 인증)
- `OPS_WATCHDOG_SENDER_USER=<아이디>` (설정 시 워치독 장애/복구 이벤트를 활성 관리자 계정에 메신저 1:1 알림으로도 전송)

## 권한 분리 원칙

1. `moa-rust.service`는 `NoNewPrivileges=true`를 그대로 유지합니다.
2. 웹 콘솔은 `OPS_DATA_DIR/jobs/{uuid}.json`에 허용 목록 작업만 스풀하며, 실제 `systemctl` / `docker` 실행은 외부 워커(`moa-ops-collector.py`)가 자기 허용 목록으로 재검증한 뒤 실행합니다.
3. 고위험 작업(`container_stop`, `entry_close`, `security_update`, `reboot`)은 15분 재인증에 더해 6자리 OTP 확인을 필수로 요구합니다.

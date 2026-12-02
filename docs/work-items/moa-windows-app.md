# 모아 업무 Windows 앱 0.2.0 · 구현 및 검수 인계

- 상태: 클라우드 구현·로컬 Windows 패키징 및 WSL 서버 웹 자산 검증 완료 (`cloud/asana-work-ux` 브랜치, `deploy/production-state.json` 미갱신)
- 작업 브랜치: `cloud/asana-work-ux` (초기 0.1.0 기원: `cloud/moa-windows-app` `e06d3ae`, 웹 기준 커밋: `d6ee123`)
- 기준 main 커밋: `64cc21c3c1d1`
- 담당 환경: Windows x64 + 로컬 WSL2 Ubuntu-24.04 `/srv/moa`

## 목적과 범위

`moa-asana-handoff`(`WINDOWS_DESKTOP.md`, `WINDOWS_LIVE.md`, `windows-desktop.json`, `windows-live.json`)의 실측·인수 명세와 0.1.0 초기 프로토타입을 이어받아 Windows x64 데스크톱 앱(`MoaWork.exe` 0.2.0) 및 모아 웹 연동을 완성했다.

- **포함된 기능 (`0.2.0` 신규 + 0.1.0 보완)**:
  1. **창 · 딥링크 · 다중 모니터 복구 (`1단계`)**:
     - `WorkLinks.cs` · `ProtocolRegistrar.cs`: `moawork://open?url=...` 및 `moawork://community/...` 딥링크 파싱/허용Origin(`https://moa.qaredi.com`) 검증 및 `HKCU\Software\Classes\moawork` 사용자 범위 프로토콜 등록/해제(`--register-protocol` / `--unregister-protocol`).
     - `Program.cs`: 앱 종료 상태 인자 및 실행 중 단일 인스턴스 재호출(`OnStartupNextInstance`) 시 대상 작업 링크를 바로 여는 라우팅, 로그인/재인증 관문 리다이렉트 시 원래 목적지(`returnTarget`) 보존.
     - `DesktopSettings.cs`: `%LOCALAPPDATA%\MoaWork\settings.json`에 창 위치·최대화·배율·집중 시간·알림 설정 저장(손상된 JSON 시 안전 기본값 복구) 및 다중 모니터 분리 후 화면 이탈을 자동 복구하는 `WindowBoundsHelper.EnsureVisible`.
     - `WorkPage.cs`: 연결 실패/오프라인 시 한국어 복구 패널(`다시 연결 시도` · `업무 홈 열기`) 및 `RefreshPage` 목적지 재연결.
  2. **트레이 내 작업 미니 창 · 빠른 작성 · 알림 · 계정/로그아웃 격리 (`2단계`)**:
     - `TrayPopupForm.cs`: 트레이 아이콘 좌클릭으로 열리는 `396×540` 미니 창(작업 표시줄 인접 모니터 내 배치, `고정` 토글, `＋ 새 창` 독립 빠른 작성, 기한순 내 작업 목록, `[✓]` 즉시 완료, 항목 클릭으로 작업 상세 열기).
     - 트레이 한 줄 추가 + `work.js` 빠른 작성 모달: 빈 제목 제출 비활성화, `X-Idempotency-Key` UUID 유지로 재시도/중복 방지, 저장 실패 시 입력 초안 유지.
     - `MainWindow.cs` · `desktop.js`: `Ctrl+Shift+=` 및 숫자패드 `Ctrl+Shift+Add` 전역 단축키로 `741×791` 독립 작성 창 전면 활성화, 알림 미리 보기(`preview=1`)와 실제 업무 이벤트 분리, 알림 클릭 시 대상 작업·댓글 이동 및 읽음 처리(`PATCH /community/api/notifications/{id}`), `/tbox/login` 또는 계정 전환 감지 시 이전 계정의 트레이·방문 기록(15개)·닫은 탭·OS 토스트 기록(`ToastNotificationManagerCompat.History.Clear()`) 초기화.
  3. **다중 탭 · 실시간 동기화 · 방문 기록 · 집중 타이머 (`3단계`)**:
     - `MainWindow.cs`: 탭별 `×` 닫기 및 휠 클릭 닫기, `Ctrl+Tab` / `Ctrl+Shift+Tab`, `Ctrl+Shift+T` 닫은 탭 다시 열기, 계정별 최근 방문 기록 **15개** 드롭다운, `Ctrl+Shift+C` 링크 복사, `브라우저에서 열기`, `Ctrl+=`/`Ctrl+-`/`Ctrl+0` 확대·축소, `F11` 전체 화면, `DesktopSettingsDialog.cs`(버전·프로토콜·알림 미리 보기·배율 초기화).
     - `FocusTimer.cs` + `SystemEvents.PowerModeChanged`: UTC 벽시계(`EndsAtUtc`) 기반으로 PC 절전 복귀 후에도 실제 경과 시간을 즉시 반영하는 집중 타이머(`15/25/50분`), 집중 중 알림 일시 중지(기준선 보류) 및 종료 시 미열람 알림(최대 3개) 자동 전달.
     - `public/assets/community/work.js`: `BroadcastChannel('moa:work-sync')`로 탭 간 작업 생성·수정·완료·삭제 실시간 동기화, 브라우저 작업 상세 `더보기`의 `PC 앱에서 열기`(`moawork://open?url=...`), `?focus=comments` 비동기 댓글 로딩 후 스크롤 보정.
- **변경 파일**:
  - Windows 클라이언트: `clients/windows/{Moa.Work.csproj,MainWindow.cs,WorkPage.cs,WorkLinks.cs,Notifications.cs,Program.cs,desktop.js}` + 신규 `clients/windows/{ProtocolRegistrar.cs,DesktopSettings.cs,FocusTimer.cs,TrayPopupForm.cs,DesktopSettingsDialog.cs}`
  - Windows 검수: `tests/windows-client/Program.cs`
  - 모아 웹 JS: `public/assets/community/work.js` 및 `moa_cli asset-version` 해시(`5fb09744e3dc`) 갱신 10개(`public/assets/community/{dashboard,database,editor-runtime,editor,gantt,page,suggestions,table-editor,templates}.js`, `public/assets/messenger.js`)
- **범위 밖 후속 작업**:
  - 회사 코드 서명(Authenticode) 및 자동 업데이트(Squirrel/MSIX 등) 배포 서버 구축.

## 사용 · 배포 · 복구

- Windows x64 배포물 위치: `C:\Users\이창권\OneDrive - 주식회사 플란랩스\바탕 화면\asana\모아 업무 PC\MoaWork.exe` 및 `모아업무-Windows-x64.zip`(내부에 `MoaWork.exe`, `사용 및 검수.md` 포함).
- **재현 및 단일 EXE 빌드 명령** (`.NET 10 SDK` + `Microsoft Edge WebView2 Evergreen Runtime`):
  ```powershell
  dotnet restore clients/windows/Moa.Work.csproj --locked-mode
  dotnet build clients/windows/Moa.Work.csproj -c Release --no-restore -warnaserror
  dotnet run --project tests/windows-client -c Release -- .
  dotnet publish clients/windows/Moa.Work.csproj -c Release -r win-x64 --self-contained true -p:PublishSingleFile=true -p:IncludeNativeLibrariesForSelfExtract=true -p:EnableCompressionInSingleFile=true -p:DebugType=None -p:DebugSymbols=false -o clients/windows/publish
  ```
- **실패 시 대응 / 복구**: 트레이에서 `종료`를 누른 뒤 이전 버전 `MoaWork.exe`로 교체 실행한다. 필요 시 `MoaWork.exe --unregister-protocol`로 `HKCU\Software\Classes\moawork`를 제거할 수 있으며, 설정·프로필 경로는 `%LOCALAPPDATA%\MoaWork\`다.

## 검사

- **Windows 빌드 & 릴리스 발행**:
  - `dotnet build clients/windows/Moa.Work.csproj -c Release --no-restore -warnaserror` — 종료 0 (경고 0개, 오류 0개).
  - `dotnet publish ... -p:PublishSingleFile=true` — 종료 0, `clients/windows/publish/MoaWork.exe` 생성.
- **C# 도메인·보안·타이머·알림 검수 (`tests/windows-client`)**:
  - `dotnet run --project tests/windows-client -c Release -- .` — 종료 0, **21 checks passed** (허용 출처, `moawork:` 딥링크 왕복/악성 스킴 차단, 명령줄 파싱, 프로토콜 레지스트리 포맷, 다중 모니터 창 이탈 복구, 손상 설정 JSON 폴백, 최근 방문 15개 한도, 닫은 탭 복원, 계정 전환 시 기록 초기화, 절전 복귀 벽시계 집중 타이머, 집중 중 알림 보류 및 해제 후 전달, 토스트 미리 보기 vs 작업 알림 분리, 댓글 포커스 주소, 계정 전환/알림 미존재 폴백).
  - 비대화형 에이전트 Win32 데스크톱 세션 제약으로 out-of-process WebView2 HWND 호스트 검사(`0x80070578`)는 자동 건너뛰었으며(대화형 사용자 데스크톱 또는 `--require-webview`에서 실행 가능), `desktop.js` + `work.js` 실제 서버 계약은 아래 Playwright 격리 E2E로 교차 검증했다.
- **Rust 테스트 · 보안 린트 · 자산 버전 · 위키**:
  - `RUSTFLAGS="-D warnings" cargo test --workspace` (WSL `/srv/moa/rust`) — 종료 0 (**115 passed; 0 failed**).
  - `bash /srv/moa/scripts/security_lint.sh /srv/moa` — 종료 0 (`금지 패턴 0건`).
  - `/usr/local/bin/moa_cli asset-version --check --root /srv/moa` — 종료 0 (부품 버전 `5fb09744e3dc`).
  - `/usr/local/bin/moa_cli wiki-check --root /srv/moa` — 종료 0 (71편).
- **격리 DB(`tbox_re_desktop_test`, `127.0.0.1:18082`) Playwright E2E 검증 (`scratch/verify_desktop_web_contract.py`)**:
  - 일반 브라우저 작업 상세 `더보기` → `PC 앱에서 열기`(`moawork://open?url=...`) 노출 및 빠른 작성 빈 제목 제출 버튼 비활성화 확인.
  - WebView2 모사 컨텍스트에서 실제 `clients/windows/desktop.js` 주입 후 `PC 앱에서 열기` 미노출, `compose` 대화상자 열림·`Esc` 닫힘(`composeClosed`), `trayCreateTask` UUID 멱등성(동일 키 2회 전송 시 1건 생성), `inbox(includeTasks: true)` 조회, `trayCompleteTask` 완료, `BroadcastChannel('moa:work-sync')` 다중 탭 실시간 생성/완료 반영, `?task=<uuid>&focus=comments` 진입 확인.
  - 검증 후 임시 서비스 중지 및 `tbox_re_desktop_test` 삭제 완료.
- **프로토콜 등록 및 WSL 운영 서비스 상태**:
  - 바탕화면 `MoaWork.exe --register-protocol` 실행 및 `HKCU:\Software\Classes\moawork\shell\open\command` 확인.
  - `moa-rust.service` `active`, `http://127.0.0.1:8080/tbox/assets/community/work.js?v=5fb09744e3dc` HTTP `200`, 운영 `tbox_re` 핵심 행 수 보존(`users=11 | files=156 | passkeys=2 | api_tokens=6`).
- **미검증 항목**:
  - 실물 사용자 데스크톱 세션에서 `MoaWork.exe` 직접 클릭 시 WebView2 실서버 로그인·트레이 UI·Windows 알림 센터 토스트 수동 클릭·절전 실제 복귀·멀티 모니터 실제 분리·회사 Authenticode 서명·자동 업데이트.

## 서버 적용

- **DB 변경**: 없음.
- **패키지/설정/서비스**: `public/assets/` JS 자산(`5fb09744e3dc`) WSL `/srv/moa` 동기화 및 `moa-rust.service` 재시작 (`active`).
- **기존 데이터 보존**: `tbox_re` 핵심 테이블 행 수 변동 없음(`11|156|2|6`).

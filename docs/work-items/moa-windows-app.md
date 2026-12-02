# 모아 업무 Windows 앱 0.1.0 · Gemini 인계

Gemini의 Rust 업무 웹을 Windows 창에서 사용한다. 로그인, 프로젝트 보기, 권한 검사, 작업 작성과 저장은 기존 모아 웹이 담당한다. 데스크톱 코드는 `clients/windows/`, 회귀 검사는 `tests/windows-client/`에 있다. 개발 브랜치는 `cloud/moa-windows-app`, 출발점은 웹 작업 커밋 `098f4ddf92cd`이다. 당시 원격 main은 `64cc21c3c1d1`이었다.

## 사용

Windows x64에서 `MoaWork.exe`를 실행하고 모아 계정으로 로그인한다. 브라우저와 독립된 WebView2 프로필을 같은 앱의 모든 창이 공유한다. 상단에서 업무 홈·내 작업·수신함을 열거나 탭을 추가한다. 트레이 아이콘을 왼쪽 또는 오른쪽 클릭하고 **새 작업**을 선택하면 작은 별도 창에 웹의 기존 작성 폼이 열린다. 다른 프로그램에서도 `Ctrl+Shift+=`로 같은 창을 부른다. 이미 다른 앱이 단축키를 등록했으면 트레이 메뉴에 ‘단축키 사용 중’이 표시된다. 메인 창을 닫으면 트레이에 남고 트레이의 **종료**로 끝낸다.

**Windows 업무 알림**은 트레이에서 켜거나 끌 수 있다. 업무 화면이 선택된 동안 45초마다 현재 계정의 수신함을 확인한다. 최초 목록은 기준점으로 삼고 이후 새로 들어온 미열람 알림을 한 번에 최대 3개까지 표시한다. 알림을 누르면 서버에서 현재 계정과 알림을 다시 읽고 해당 작업 또는 댓글 영역을 새 앱 탭에 연다. 최근 목록에 대상이 없거나 계정이 달라졌으면 수신함을 표시한다. 앱이 완전히 종료된 동안에는 새 알림을 수집하지 않는다.

## 웹이 제공하는 계약

| 앱의 진입점 | 재사용한 웹 동작 |
|---|---|
| 업무 홈·내 작업·수신함 | `/community/`, `/community/my-tasks`, `/community/inbox` |
| 빠른 작성 | 내 작업의 `#my-tasks-add[data-work-new-task]`와 `#work-new-task-dialog`. 저장은 기존 `work.js`의 작업 생성 흐름이 수행한다. |
| 수신함 확인 | `GET /tbox/api/me`의 `username`, `GET /community/api/notifications?limit=50`의 `notifications[].{id,read,page.id,comment_id}`. 자동 요청에는 `X-Qaredi-Background: 1`을 보낸다. |
| 알림 도착지 | 허용된 UUID로 `/community/my-tasks?task=<uuid>`를 연다. 댓글은 `&focus=comments`를 덧붙인다. 원래 웹 상세 화면이 접근 권한을 확인한다. |

Git 통합 단위에는 Windows 클라이언트·시험·이 문서만 들어간다. 서버 코드, DB, 웹 자산, 기존 로그인 설정 변경은 없다. 웹의 작성 버튼이나 알림 응답을 바꾸면 아래 검사를 함께 실행한다.

## 재현과 배포

Windows x64, .NET 10 SDK, Microsoft Edge WebView2 Evergreen Runtime이 빌드·검사 환경이다. 배포용 단일 EXE에는 .NET 런타임이 들어 있다. 실행할 PC에는 WebView2 Runtime이 필요하다. [Microsoft 배포 안내](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/distribution)

저장소 루트에서 실행한다.

```powershell
dotnet restore clients/windows/Moa.Work.csproj --locked-mode
dotnet build clients/windows/Moa.Work.csproj -c Release --no-restore
dotnet run --project tests/windows-client -c Release -- .
dotnet publish clients/windows/Moa.Work.csproj -c Release -r win-x64 --self-contained true -p:PublishSingleFile=true -p:IncludeNativeLibrariesForSelfExtract=true -p:EnableCompressionInSingleFile=true -p:DebugType=None -p:DebugSymbols=false -o clients/windows/publish
```

## 확인한 결과와 남은 검수

- Windows 빌드 경고 0·오류 0. 격리 WebView2 검사 13개 통과. 실제 저장소의 `work.js`를 로드해 기존 작성 폼을 열고 한글 작업 한 건을 합성 저장소에 전달한 뒤 같은 UUID로 상세를 여는 동작을 확인했다. 알림 응답, 댓글 도착 주소, 계정 변경·권한 소실 대체 경로도 검사했다.
- 배포용 단일 EXE를 이 PC에서 실행해 운영 사이트의 ‘로그인 · 모아’ 화면과 주소 `https://moa.qaredi.com/tbox/login?to=community`를 확인했다. 같은 실행 파일을 다시 실행했을 때 한 인스턴스가 유지됐다.
- 운영 계정에 로그인한 저장, 실사용자의 새 알림 수신과 Windows 알림 센터에서의 클릭, 회사 서명·자동 업데이트는 후속 검수 범위다. 현재 산출물은 서명되지 않은 로컬 검수용 실행 파일이다.
- 서버 배포나 마이그레이션 없이 실행할 수 있다. 버전을 되돌릴 때는 트레이에서 종료한 뒤 이전 EXE를 같은 위치에서 실행한다. 로그인 프로필 경로는 `%LOCALAPPDATA%\MoaWork\WebView2`다.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/win-hero-dark-ko.webp">
  <img src="assets/win-hero-light-ko.webp" alt="Windows 바탕화면에 놓인 Tsuta Win 막대와 가득 펼침">
</picture>

<p align="right"><a href="README.md">English</a> · <b>한국어</b></p>

<h1 align="center">Tsuta Win</h1>

<p align="center">유리처럼 비치는 Windows 11용 작업 표시줄과 편의 도구 모음입니다.<br>Rust로 만든 Tsuta Win과 컬럼 탐색기 Tsuta Trellis, 여덟 가지 도구를 한 번에 내려받으세요.</p>

<p align="center">
  <a href="https://github.com/Phytoritas/tsuta-win/releases/latest/download/Tsuta-Win-Setup.exe"><img src="assets/download-ko.webp" height="52" alt="Windows용 내려받기"></a>
  &nbsp;
  <a href="https://phytoritas.github.io/tsuta-win/ko/"><img src="assets/homepage-ko.webp" height="52" alt="홈페이지 보기"></a>
</p>

<p align="center">
  <a href="https://github.com/Phytoritas/tsuta-win/releases/latest"><img src="https://img.shields.io/github/v/release/Phytoritas/tsuta-win?label=release&color=106854" alt="최신 릴리스"></a>
  <a href="https://github.com/Phytoritas/tsuta-win/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Phytoritas/tsuta-win/ci.yml?branch=main&label=tests" alt="테스트 상태"></a>
  <img src="https://img.shields.io/badge/Windows%2011-x64-106854" alt="Windows 11 64비트">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-106854" alt="MIT 라이선스"></a>
</p>

담쟁이잎을 누르면 클립보드, 메모, 일정과 미디어 조절이 한눈에 펼쳐집니다. 바로 글자를 입력하면 같은 자리에서 파일과 앱을 찾습니다. 시계를 누르면 달력과 일정이 열립니다. 스피커를 누르면 출력 장치를 고르거나 풍경 소리를 열 수 있습니다.

Tsuta Trellis에서는 폴더가 초록 가지로 이어진 컬럼으로 열리고 PDF, Office, 한글 문서가 그 옆에 펼쳐집니다. 작업하던 책상을 저장해 두거나 창을 정리하고, 여러 곳의 파일을 서랍에 모으세요. 작은 안내창에서 받은 파일을 옮기고 전송 상황을 살피고, 화면에서 글자를 뽑거나 방금 한 일 하나만 되돌릴 수 있습니다.

Tsuta Win은 Direct2D와 Windows Composition으로 직접 그립니다. 화면이 그대로면 다시 그리지 않습니다. [측정 결과 보기](https://phytoritas.github.io/tsuta-win/ko/#speed)

관리자 권한 없이 내 계정에만 설치합니다. Windows 동작을 바꾸는 스위치는 모두 꺼진 채로 시작합니다. 파일과 설정은 내 PC에 남습니다.

## Tsuta Win으로 보내는 하루

<picture>
  <source media="(prefers-reduced-motion: reduce) and (prefers-color-scheme: dark)" srcset="assets/win-sheet-dark-ko.webp">
  <source media="(prefers-reduced-motion: reduce)" srcset="assets/win-sheet-light-ko.webp">
  <source media="(prefers-color-scheme: dark)" srcset="assets/win-tour-dark-ko.webp">
  <img src="assets/win-tour-light-ko.webp" alt="상단 막대에서 가득 펼침, 한 줄 찾기, 배경 바꾸기, 빠른 설정, 풍경 소리, 창 전환, 작업 이어하기와 모음 서랍을 여는 모습.">
</picture>

| 도구 | 이렇게 써 보세요 |
| --- | --- |
| 가득 펼침 | 담쟁이잎을 누르세요. 복사한 내용을 고정하거나 붙여넣고, 할 일에 시간을 정하거나 짧은 메모를 남깁니다. |
| 풍경 소리 | 스피커 메뉴에서 **풍경 소리**를 열어 언덕에서 들리는 새와 파도, 전차 소리를 섞어 보세요. [다섯 곳의 소리 듣기](https://phytoritas.github.io/tsuta-win/ko/#listen) |
| 배경화면 | 표시줄의 그림 아이콘을 눌러 다섯 풍경 중 하나를 모든 모니터에 깝니다. 그 풍경의 소리도 함께 들리고, 옆의 단추로 재생하거나 멈춥니다. 마지막 칸을 누르면 이전 배경화면이 돌아옵니다. |
| 밝게와 어둡게 | 표시줄의 반쪽 원을 눌러 테마를 바꿉니다. 배경 바꾸는 창 위쪽에도 같은 단추가 있고, Windows 테마를 따르게 할 수도 있습니다. |
| 창 전환 | <kbd>Alt</kbd>를 누른 채 <kbd>Tab</kbd>을 누르세요. 창이 앱별로 묶이고, 창마다 실시간 미리보기와 놓인 모니터가 보입니다. |
| 화면 분할 | Tsuta Win이 작업 표시줄을 대신할 때 최대화 버튼에 포인터를 올리거나 창을 화면 위쪽으로 끌어 보세요. 창을 놓을 칸을 고르면 빈칸에 다른 창의 실시간 미리보기가 뜹니다. 두 창 사이의 경계를 끌면 두 창의 크기가 함께 바뀝니다. 잎을 오른쪽 버튼으로 눌러 **화면 분할에 Tsuta Win 사용**을 끌 수 있습니다. |
| 바탕 화면 메뉴 | Tsuta Win이 작업 표시줄을 대신할 때 바탕 화면의 빈 곳이나 아이콘을 오른쪽 버튼으로 누르면 같은 테마의 메뉴가 열립니다. 아이콘을 정렬하거나 파일을 만들고 배경을 바꿔 보세요. <kbd>Shift</kbd>를 누른 채 오른쪽 버튼을 누르면 Windows 메뉴가 열립니다. 잎을 오른쪽 버튼으로 눌러 **바탕 화면 메뉴에 Tsuta Win 사용**을 끌 수 있습니다. |
| 한 줄 찾기 | <kbd>Alt</kbd>+<kbd>Space</kbd>로 파일을 찾고 앱을 엽니다. Windows 설정 화면도 이름으로 열립니다. 계산을 하거나 일정도 추가할 수 있습니다. 낱말 앞에 내용:을 붙이면 문서 속까지 찾습니다. 모든 NTFS 드라이브에서 찾도록 설정하면 Tsuta Win이 백그라운드에서 색인을 만듭니다. 처음에는 몇 분이 걸릴 수 있고, 그동안 일부 파일은 검색 결과에 나타나지 않습니다. |
| 앱 아이콘 | 표시줄의 앱을 오른쪽 버튼으로 눌러 최근에 연 파일과 그 앱의 작업을 봅니다. 파일을 아이콘 위에 끌어다 놓으면 그 앱에서 열립니다. |
| 작업 이어하기 | 지금 쓰는 책상을 메모와 함께 저장했다가 폴더와 창을 다시 엽니다. 활동 기록을 켜면 오늘 한 일을 돌아볼 수도 있습니다. |
| 창 정리 | 잎을 오른쪽 버튼으로 눌러 모니터 하나 또는 모든 모니터의 창을 반씩 나누거나 세 칸에 배치합니다. 주로 쓰는 창의 너비를 바꾸거나 배치를 되돌려 보세요. 탐색기 바탕 화면을 쓸 때는 여기서 가상 데스크톱도 바꿉니다. |
| 빠른 설정 | 네트워크나 Bluetooth 아이콘을 눌러 Wi-Fi와 기기, VPN, 핫스팟을 연결합니다. 모니터마다 밝기를 맞추고 음량도 바꿉니다. |
| 알림 | 츠타 윈 바탕화면에서 화면 위쪽의 알림을 누르면 보낸 앱이 열리고, **×**를 누르면 배너만 사라집니다. 종을 누르면 앱별로 묶은 알림과 이달의 달력이 보입니다. 날짜를 누르면 그날 일정이 나옵니다. |
| 출력 장치와 음량 | 표시줄의 스피커나 빠른 설정의 **출력 장치**를 눌러 소리를 들을 장치를 고릅니다. Windows의 기본 출력 장치와 통화용 출력 장치가 함께 바뀝니다. 스피커를 오른쪽 클릭하면 음소거를 켜거나 끄고, 표시줄 위에서 휠을 굴리면 음량을 조절합니다. |
| Windows 대신 | 잎을 오른쪽 버튼으로 눌러 **Windows 대신**을 여세요. 첫 스위치를 켜면 Tsuta Win이 바탕 화면과 작업 표시줄을 맡습니다. 가상 데스크톱과 일부 Store 앱은 탐색기와 함께 시작하는 서비스가 필요해 이때는 쓸 수 없습니다. 다른 스위치로 NTFS 파일 테이블을 검색하거나 Tsuta Win과 Trellis에서 열 도구를 고릅니다. Windows 검색을 끄면 이 PC의 모든 계정에 적용됩니다. |
| 도구 | 메모장, 작업 관리자, 레지스트리 편집기, 이벤트 뷰어, 장치 관리자, 디스크 관리, 계산기, 미디어 플레이어를 Trellis와 같은 모습으로 씁니다. |
| Tsuta 메모장 | `.txt`와 `.log`는 편집기로, `.md`와 `.markdown`은 서식을 적용한 미리 보기로 열립니다. **원문 편집**과 **미리 보기**는 <kbd>Ctrl+Shift+V</kbd>로 전환합니다. <kbd>Ctrl+Alt+V</kbd>를 누르면 원문과 결과를 나란히 볼 수 있습니다. |
| 실행 중인 프로그램 | CPU, RAM, GPU 고리를 눌러 어떤 프로그램이 많이 쓰는지 보고, 멈춘 프로그램을 끝냅니다. 옆 탭에서는 시작 프로그램을 켜고 끕니다. |
| 캘린더 연결 | 직접 만든 앱 키로 Google 캘린더와 카카오톡 톡캘린더를 연결합니다. 이 PC에 적어 둔 일정과 한 목록에 보이고, 새 일정은 고른 캘린더에 저장합니다. |
| 트레이 아이콘 | 화살표를 눌러 숨은 아이콘을 보고 표시줄에 고정합니다. 바탕화면을 전환해도 USB 아이콘은 제자리에 있습니다. 눌러서 드라이브를 열거나 안전하게 꺼냅니다. |
| 폴더 아이콘 | 배경 바꾸는 창에서 여덟 색 중 하나를 고르면 폴더와 홈, 갤러리, 내 PC, 네트워크, 개인 폴더에 적용됩니다. 바탕화면에 보이는 항목은 Windows 바탕 화면 아이콘 설정을 따릅니다. |
| 화면 공유 모드 | 잎을 오른쪽 버튼으로 눌러 켜면 Windows에 표시줄과 패널을 캡처에서 빼 달라고 요청합니다. 화면 전송을 시작하거나 다른 앱을 숨기지는 않습니다. 표시줄의 **공유 중**을 누르면 꺼집니다. |
| 모음 서랍 | 파일과 링크, 그림, 글을 모아 한 폴더에 담거나 ZIP으로 묶습니다. |
| 그때그때 | 받은 파일을 옮기고 전송을 잠시 멈춥니다. 화면에서 글자를 뽑거나 최근 작업 하나만 되돌릴 수도 있습니다. |
| Tsuta Trellis | 폴더를 컬럼이나 바둑판으로 열고 문서를 미리 봅니다. **위치 → 내 PC**에서 드라이브와 남은 공간을 확인합니다. |

<details>
<summary>화면으로 살펴보기</summary>

**아까 복사한 그 문장**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/win-sheet-dark-ko.webp">
  <img src="assets/win-sheet-light-ko.webp" alt="가득 펼침에 오늘 할 일과 복사한 내용, 일정이 보이는 모습.">
</picture>

**파일 이름도 계산도 한 줄에**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/win-find-dark-ko.webp">
  <img src="assets/win-find-light-ko.webp" alt="한 줄 찾기에 입력한 글 아래로 결과가 나타나는 모습.">
</picture>

**배경이 바뀌면 소리도 함께**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/win-walls-dark-ko.webp">
  <img src="assets/win-walls-light-ko.webp" alt="다섯 풍경과 밝고 어두운 테마를 고르는 배경 바꾸기 창.">
</picture>

**연결도 알림도 막대 끝에서**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/win-links-dark-ko.webp">
  <img src="assets/win-links-light-ko.webp" alt="Wi-Fi와 Bluetooth, VPN을 켜고 밝기와 음량을 맞추는 빠른 설정.">
</picture>

**유리 지붕에 떨어지는 빗소리**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/win-sound-dark-ko.webp">
  <img src="assets/win-sound-light-ko.webp" alt="풍경 곳곳에서 소리 크기를 따로 조절하는 모습.">
</picture>

**창이 많아도 앱별로 한눈에**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/win-switcher-dark-ko.webp">
  <img src="assets/win-switcher-light-ko.webp" alt="앱 아이콘 줄 아래에 고른 앱의 창 네 개가 미리보기로 놓인 모습.">
</picture>

**Trellis를 닮은 여덟 가지 도구**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/win-tools-dark-ko.webp">
  <img src="assets/win-tools-light-ko.webp" alt="작업 관리자의 성능 그래프 다섯 개 옆에 메모장의 찾기와 바꾸기, 레지스트리 편집기의 키와 값이 보입니다.">
</picture>

**츠타 설정과 제어판을 한곳에서**

<kbd>Win</kbd>+<kbd>I</kbd> 또는 가득 펼침의 톱니바퀴로 엽니다. 제어판은 여덟 분류로 나뉩니다. **앱 → 설치된 데스크톱 앱**에서 이름이나 게시자로 검색할 수 있습니다.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="site/media/clips/win-settings-dark-ko.webp">
  <img src="site/media/clips/win-settings-light-ko.webp" alt="츠타 설정의 왼쪽 분류 목록, 가운데 빠른 설정과 오른쪽 PC 정보.">
</picture>

**메모장에서 마크다운 원문과 결과를 나란히**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="site/media/clips/win-markdown-dark-ko.webp">
  <img src="site/media/clips/win-markdown-light-ko.webp" alt="왼쪽에 온실 기록의 마크다운 원문이 있고 오른쪽에는 할 일 목록과 작물별 잎 길이 표가 보입니다.">
</picture>

**어제 펼쳐 둔 창 그대로**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/win-resume-dark-ko.webp">
  <img src="assets/win-resume-light-ko.webp" alt="작업 이어하기에 저장한 책상과 창 배치가 작게 보이는 모습.">
</picture>

**조금씩 모아서 한 번에**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/win-drawer-dark-ko.webp">
  <img src="assets/win-drawer-light-ko.webp" alt="여러 곳에서 모은 항목을 폴더에 담거나 ZIP으로 묶는 모음 서랍.">
</picture>

</details>

## Tsuta Trellis

Tsuta Trellis는 유리처럼 비치는 Windows 11용 파일 탐색기입니다. 폴더는 옆 컬럼으로 이어서 열리고, 지나온 길은 초록 가지로 남고, 문서는 목록 바로 옆에 펼쳐집니다.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/hero-dark-ko.webp">
  <img src="assets/hero-light-ko.webp" alt="토마토 정원에 걸린 Tsuta Trellis 창. 폴더 네 개가 나란히 열려 초록 가지로 이어지고, 오른쪽에 익어 가는 토마토 화방 사진이 보입니다.">
</picture>

<picture>
  <source media="(prefers-reduced-motion: reduce) and (prefers-color-scheme: dark)" srcset="assets/columns-dark-ko.webp">
  <source media="(prefers-reduced-motion: reduce)" srcset="assets/columns-light-ko.webp">
  <source media="(prefers-color-scheme: dark)" srcset="assets/tour-dark-ko.webp">
  <img src="assets/tour-light-ko.webp" alt="20초 둘러보기. 폴더를 따라 사진까지 가고, PDF를 한 쪽씩 읽고, 다운로드 폴더를 종류별로 묶고, 폴더를 채운 것을 지도로 봅니다.">
</picture>

**바둑판 보기와 내 PC**

경로 옆의 격자 단추나 <kbd>Ctrl</kbd>+<kbd>3</kbd>으로 보기 방식을 바꿉니다. ↑ 단추나 <kbd>Alt</kbd>+<kbd>↑</kbd>로 한 단계씩 올라가세요. 드라이브의 맨 위에서 한 번 더 올라가거나 **위치 → 내 PC**를 누르면 드라이브별 남은 공간이 보입니다.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="site/media/clips/tiles-dark-ko.webp">
  <img src="site/media/clips/tiles-light-ko.webp" alt="위에는 과수원 폴더와 사진이 바둑판으로, 아래 내 PC에는 드라이브별 사용량과 남은 공간이 보입니다.">
</picture>

<table>
  <tr>
    <td width="50%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="assets/read-dark-ko.webp">
        <img src="assets/read-light-ko.webp" alt="PDF를 고르자 첫 쪽이 목록 옆에 나타난 모습.">
      </picture>
      <h3>열기 전에 먼저 읽기</h3>
      PDF, Word, PowerPoint, Excel, 한글 문서가 목록 옆에 쪽 그대로 나타납니다. <kbd>Space</kbd>를 누르면 크게 보고 방향키로 넘깁니다. Office나 한컴오피스가 없어도 됩니다.
    </td>
    <td width="50%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="assets/room-dark-ko.webp">
        <img src="assets/room-light-ko.webp" alt="폴더 안의 항목이 크기에 따라 넓고 좁은 초록 칸으로 나뉜 지도.">
      </picture>
      <h3>무엇이 자리를 차지하는지 한눈에</h3>
      폴더에서 <kbd>Space</kbd>를 누르면 내용이 지도로 바뀝니다. 칸이 클수록 자리를 많이 차지합니다. 칸을 누르면 그 안으로 들어갑니다.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="assets/groups-dark-ko.webp">
        <img src="assets/groups-light-ko.webp" alt="다운로드 폴더의 파일이 종류별로 묶이고 묶음마다 개수와 크기가 보이는 모습.">
      </picture>
      <h3>다운로드 폴더를 단축키 하나로 정리해서 보기</h3>
      <kbd>Ctrl</kbd>+<kbd>G</kbd>를 누르면 파일이 종류별로 모이고, 묶음마다 개수와 크기가 보입니다. 날짜별로도 묶을 수 있습니다. 파일의 실제 위치는 그대로입니다.
    </td>
    <td width="50%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="assets/search-dark-ko.webp">
        <img src="assets/search-light-ko.webp" alt="화방이라는 말이 든 문서들과 그 문장, 쪽과 슬라이드와 행 번호.">
      </picture>
      <h3>문장으로 파일 찾기</h3>
      <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>F</kbd>는 문서와 표와 텍스트의 안쪽까지 찾아서 몇 쪽, 몇 번째 슬라이드, 몇 행인지 알려 줍니다. 결과를 고르면 미리보기가 그 자리에서 열립니다.
    </td>
  </tr>
</table>

- **지나온 길이 눈앞에.** 고른 폴더들이 가지로 이어져 있어서 어느 단계로든 한 번에 돌아갑니다.
- **되돌리기.** <kbd>Ctrl</kbd>+<kbd>Z</kbd>로 복사, 이동, 이름 바꾸기, 휴지통으로 보낸 일을 되돌립니다.
- **내 순서대로 즐겨찾기.** 위아래로 끌어 순서를 바꿉니다. 맨 위에 둔 폴더가 처음에 열립니다.
- **탭과 두 칸.** 폴더를 탭으로 열거나, 창을 나눠 이쪽에서 저쪽으로 복사합니다.
- **따라다니는 태그.** Trellis에서 옮기거나 이름을 바꾸면 태그도 따라갑니다. 파일에는 아무것도 쓰지 않습니다.
- **원하는 만큼 투명하게.** 밝은 화면과 어두운 화면에서 유리의 투명도를 조절합니다.
- **망가진 문서 앞에서도 차분하게.** 문서는 별도 프로세스에서 읽으므로 하나가 잘못돼도 창은 계속 움직입니다.
- **한국어와 영어.** Windows의 언어를 따르고, 설정에서 바꿀 수 있습니다.
- **여러 이름을 한 번에.** 파일을 여러 개 고르고 <kbd>F2</kbd>를 누르세요. 이름에서 일부를 바꾸거나 일련번호를 붙입니다. 바뀔 이름을 먼저 확인할 수 있습니다.
- **이 파일을 쓰는 프로그램.** 사용 중인 파일을 옮기거나 이름을 바꾸지 못할 때 어떤 프로그램에서 열어 두었는지 볼 수 있습니다. 닫기를 요청하기 전에 먼저 저장하세요.
- **WSL과 클라우드도 왼쪽 창에.** WSL 배포판과 클라우드 폴더를 바로 찾아봅니다. 휴대폰과 카메라는 탐색기로 엽니다.
- **개발 도구로 바로.** 고른 파일과 폴더를 VS Code로 열거나, 지금 폴더에서 관리자 터미널을 시작합니다.
- **폴더마다 다른 색.** 로컬 폴더에 여덟 가지 색을 입히고 언제든 원래 아이콘으로 되돌립니다.
- **Trellis에서 속성 보기.** <kbd>Alt</kbd>+<kbd>Enter</kbd>를 눌러 크기와 날짜를 확인하고 이름이나 읽기 전용·숨김 특성을 바꿉니다. 보안과 공유 설정은 **Windows 속성**에서 엽니다.

## Windows와 나란히 재 본 시간

2027년 1월 1일 · Tsuta Win 0.3.16 · GitHub에서 제공한 Windows Server 2025, 코어 2개

같은 컴퓨터에서 양쪽 모두 7번씩 측정을 마친 항목만 비교했습니다. 중앙값은 밀리초 단위로 소수점 첫째 자리까지만 남겼습니다. 같은 측정을 새 가상 컴퓨터 3대에서 되풀이했고, 여기에는 첫 번째 컴퓨터의 값을 실었습니다. 메모장과 레지스트리 편집기는 컴퓨터마다 더 빠른 쪽이 달랐고, 나머지는 모두 Tsuta가 빨랐습니다.

도구를 실행한 뒤 내용이 나타나 120 ms 동안 유지된 첫 화면까지 쟀습니다. 더 짧은 시간을 굵게 표시했습니다.

| 도구 | Windows | Tsuta |
| --- | ---: | ---: |
| 메모장 | 176.7 ms | **164.2 ms** |
| 레지스트리 편집기 | **176.0 ms** | 177.7 ms |
| 작업 관리자 | 1,035.8 ms | **252.7 ms** |
| 이벤트 뷰어 | 1,002.8 ms | **209.2 ms** |
| 장치 관리자 | 339.4 ms | **206.7 ms** |
| 디스크 관리 | 398.3 ms | **211.8 ms** |

Win+E를 누른 뒤 첫 항목의 이름이 보일 때까지 쟀습니다. Windows 바탕 화면에서는 탐색기가, Tsuta Win 바탕 화면에서는 Trellis가 각자의 기본 위치를 열었습니다. 같은 폴더를 열 때는 그 안에 든 파일 하나의 이름이 보일 때까지 쟀습니다. 복사와 ZIP 작업에는 4,096바이트짜리 파일 512개를 쓰고 결과를 원본과 바이트 단위로 대조했습니다.

| 작업 | Windows 탐색기 | Tsuta Trellis |
| --- | ---: | ---: |
| Win+E로 열기 | 1,127.9 ms | **109.1 ms** |
| 같은 폴더 열기 | 1,289.0 ms | **493.0 ms** |
| 폴더 복사 | 1,091.8 ms | **149.5 ms** |
| ZIP으로 압축 | 206.7 ms | **35.0 ms** |
| ZIP 압축 풀기 | 897.0 ms | **125.5 ms** |

색인이 준비된 뒤 Tsuta Win에서 처음 Win+S를 눌러 검색 결과가 보이기까지 175.8 ms가 걸렸습니다. 같은 파일을 6번 더 찾았을 때 가운데 두 값 중 작은 쪽은 43.4 ms였습니다.

[컴퓨터 3대의 측정값 보기](site/data/benchmarks.json) · [측정 도구](scripts/benchmark.ps1)

## 0.3.15에서 줄어든 시간과 메모리

2027년 1월 1일 · Windows 11 (26300) · AMD Ryzen 9 7950X3D · 64 GB

0.3.14와 0.3.15에 같은 일을 시키고 걸린 시간, 최대 메모리, 디스크에 쓴 양을 비교했습니다.

| 작업 | 0.3.14 | 0.3.15 |
| --- | ---: | ---: |
| 메모장에서 25,000자 입력 | 907 ms | **4.53 ms** |
| 단어 100만 개를 바꾼 직후 10자 입력 | 764 ms | **0.025 ms** |
| 메모장에서 실행 취소 1,000번 | 144 ms | **0.11 ms** |
| ZIP에 넣을 같은 이름 2,000개에 번호 매기기 | 2,914 ms | **3.84 ms** |
| 창 400개에서 작업 표시줄에 고정한 앱 찾기 | 5.88 ms | **0.12 ms** |
| 파일 50,000개의 이름 정렬 뒤집기 | 12.2 ms | **6.16 ms** |
| 최소화한 Trellis 창 여섯 개의 메모리 | 483 MB | **150 MB** |
| 44 MB CSV를 미리 볼 때 최대 메모리 | 108 MB | **61.7 MB** |
| 새 파일 5,000개를 색인에 저장할 때 쓴 양 | 1,542 MB | **0.55 MB** |

같은 PC에서 두 버전을 번갈아 실행해 쟀습니다. 정렬은 7번씩, 최소화한 창은 3번씩, 색인 저장을 뺀 나머지는 5번씩 잰 중앙값입니다. 측정하는 동안 다른 빌드도 돌고 있었습니다. 메모장은 글을 고치는 처리만, ZIP은 이름에 번호를 매기는 단계만 쟀습니다. 화면에 그리는 시간과 압축하는 시간은 들어 있지 않습니다. 최소화한 창의 0.3.14 값은 폴더를 덜 자주 새로 읽게 한 중간 빌드에서 쟀습니다.

색인 저장은 파일 정보 14,717,984건이 든 실제 색인의 사본으로 한 번 쟀습니다. 0.3.14는 색인 전체를 다시 쓰므로 색인 파일의 크기를 적었습니다.

프로그램을 여는 시간과 파일 복사 시간에는 뚜렷한 차이가 없었습니다. 평소 쓰는 PC에서 Tsuta Win의 CPU 사용량은 코어 하나를 기준으로 0.3.14에서 10분 평균 36.8%, 0.3.16에서 5분 평균 6.9%였습니다. 그때 하던 작업이 서로 달라 참고로만 보세요.

[측정값 보기](site/data/versions.json)

## 내려받기

| 파일 | 내용 |
| --- | --- |
| [Tsuta-Win-Setup.exe](https://github.com/Phytoritas/tsuta-win/releases/latest/download/Tsuta-Win-Setup.exe) | Tsuta Win과 Tsuta Trellis, 여덟 가지 도구를 내 계정에 설치하고 시작 메뉴에 등록합니다. 제거 프로그램이 함께 들어 있고 관리자 권한은 필요 없습니다. |
| [Tsuta-Win-Portable.zip](https://github.com/Phytoritas/tsuta-win/releases/latest/download/Tsuta-Win-Portable.zip) | ZIP을 통째로 풀고 파일을 모두 같은 폴더에 둔 채 tsuta-win.exe를 여세요. 설정은 사용자 폴더에 남습니다. |
| [SHA256SUMS.txt](https://github.com/Phytoritas/tsuta-win/releases/latest/download/SHA256SUMS.txt) | 두 파일의 SHA-256 체크섬입니다. |

Windows 11 64비트(x64). Windows 10과 ARM에서는 시험하지 않았습니다.

아직 코드 서명이 없어 Windows에서 경고가 나올 수 있습니다. 아래 명령으로 얻은 SHA-256 값을 체크섬 목록에서 같은 파일 이름 옆의 값과 비교하세요. 두 번째 명령은 [GitHub CLI](https://cli.github.com)로 이 저장소에서 빌드한 파일인지 확인합니다. 무설치판은 두 명령에서 파일 이름을 ZIP 이름으로 바꾸세요.

```powershell
Get-FileHash .\Tsuta-Win-Setup.exe
gh attestation verify .\Tsuta-Win-Setup.exe --repo Phytoritas/tsuta-win
```

설치한 Tsuta Trellis 0.1.x를 업데이트하려면 진행 중인 파일 작업을 마치고 새 설치 파일을 실행하세요. 기존 폴더에 설치되며 설정은 유지됩니다. 새 버전 소식은 [릴리스](https://github.com/Phytoritas/tsuta-win/releases)에서 볼 수 있습니다.

## 처음 켜기와 Windows 설정 되돌리기

`tsuta-trellis.exe`, `tsuta-tools.exe` 등 모든 파일을 같은 폴더에 두고 `tsuta-win.exe`를 실행하세요. 첫 화면에서 Windows와 함께 켜기, 작업 표시줄 대신 쓰기, 배경화면으로 쓰기, Windows 창에도 테마 적용, 폴더와 <kbd>Win</kbd>+<kbd>E</kbd>를 Trellis로 열기를 고릅니다. 모두 꺼 두면 Windows 작업 표시줄과 나란히 써 볼 수 있습니다. Trellis만 따로 실행해도 됩니다.

- **작업 표시줄.** 잎을 오른쪽 버튼으로 누르고 **Windows 작업 표시줄 대신 쓰기**를 끄세요. **Tsuta Win 끝내기**로 종료해도 작업 표시줄이 돌아옵니다. 따로 바꾸기 전까지 바탕화면은 Windows 탐색기가 맡습니다. **Windows를 켤 때 함께 켜기**도 같은 메뉴에 있습니다. 작업 표시줄을 대신하는 동안에는 <kbd>Win</kbd> 키가 지금 한눈에를, <kbd>Win</kbd>+<kbd>N</kbd>이 알림을, <kbd>Win</kbd>+<kbd>A</kbd>가 빠른 설정을 엽니다. <kbd>Alt</kbd>+<kbd>Tab</kbd>은 창을 앱별로 묶어 보여 줍니다. 두 가지 모두 같은 메뉴에서 끌 수 있습니다.
- **Windows 대신.** 이 창의 스위치는 모두 꺼진 채로 시작하고, 필요한 항목에서만 Windows가 관리자 허용을 묻습니다. **모두 끄기**를 선택해 적용하고 확인하면 이전 설정으로 돌아갑니다. Tsuta Win을 제거해도 마찬가지입니다. 탐색기 바탕 화면을 바꿨다면 로그인할 때 <kbd>Shift</kbd>를 누르고 있으면 그때만 탐색기로 시작합니다. Tsuta Win이 1분 안에 두 번 갑자기 끝나면 탐색기가 저절로 돌아옵니다. 도구 스위치는 Tsuta Win과 Trellis에서 열 도구만 바꿉니다.
- **텍스트 파일을 여는 기본 앱.** 설치판은 츠타 메모장을 Windows에 등록합니다. 연결하지 않은 형식이 있으면 설치 마지막 화면에서 **Windows 기본 앱에서 Tsuta 메모장으로 열 파일 형식 선택**을 고르세요. 무설치판에서는 **Windows 대신**에서 메모장을 켜고 적용하세요. 메모장의 **파일 → 기본 앱 설정**에서도 `.txt`, `.log`, `.md`, `.markdown`의 연결을 확인하고 Windows에서 바꿀 수 있습니다.
- **츠타 설정.** 츠타 윈이 바탕화면이나 Windows 단축키를 맡고 있으면 <kbd>Win</kbd>+<kbd>I</kbd>로 엽니다. 디스플레이, 소리, 전원, 저장소, 제어판 항목을 찾으세요. **Windows 설정 열기** 등 Windows 창이 필요한 항목은 원래 창에서 열립니다. 츠타 윈 바탕화면에서는 먼저 탐색기로 전환할지 물어봅니다.
- **네이버 웨일을 기본 브라우저로 설정하기.** 웨일 설정에서 **기본 브라우저로 설정**을 누르세요. 츠타 윈 바탕화면에서 Windows 설정이 시작돼도 창이 나타나지 않으면 안내에서 **탐색기로 전환하고 설정 열기**를 선택하세요. Windows 설정에서 기본 브라우저 변경을 확인합니다. **츠타 설정 → 앱 → 기본 앱 → 네이버 웨일 기본 브라우저 설정**에서도 같은 화면을 열 수 있습니다.
- **테마.** 같은 메뉴의 **Windows 창에도 테마 적용**을 켜면 탐색기와 설정, 제목 표시줄이 Tsuta Win의 색을 씁니다. 제목 표시줄을 직접 그리는 앱은 원래 모습 그대로입니다. 끄거나 Tsuta Win을 끝내면 이전 색으로 돌아갑니다.
- **폴더 아이콘.** 색을 고르면 Windows가 관리자 허용을 한 번 묻고, 바탕화면의 폴더에는 숨김 파일 `desktop.ini`를 만듭니다. 직접 정한 폴더 그림은 그대로 둡니다. 배경 바꾸는 창에서 마지막 칸을 고르면 원래 아이콘으로 돌아갑니다. Tsuta Win을 끝내도 고른 색은 남습니다.
- **새 창과 탭.** Win+E와 다른 프로그램에서 연 폴더는 기본적으로 새 창에 표시됩니다. 기본 창의 탭은 그대로 유지됩니다. 한 창에 모으려면 Trellis 설정의 **켜기와 닫기**에서 **외부에서 열 때 새 탭 사용**을 켜세요.
- **앱에서 파일 선택.** Tsuta Win을 실행하고 **폴더를 Trellis로 열기**를 켜면 브라우저와 일반 앱에서 Windows 공통 파일 창 대신 Trellis가 열립니다. 열기, 다른 이름으로 저장, 폴더 선택에 적용됩니다. Alt+W로 원래 창에 돌아가서 파일 형식을 바꿀 수 있습니다. 덮어쓰기 확인은 앱에서 처리합니다. 앱 자체의 시작 화면, 독자적인 파일 선택기와 권한이 다른 창은 그대로 둡니다.
- **화면 캡처.** Tsuta 셸에서 Win+Shift+S 또는 PrtSc를 누르고 영역, 창, 모니터를 고르면 클립보드에 복사됩니다. Esc로 취소할 수 있습니다.
- **폴더 열기.** Trellis에서 <kbd>Ctrl</kbd>+<kbd>,</kbd>를 누르고 **켜기와 닫기**로 가세요. **폴더를 Trellis로 열기**와 **Win+E로 Trellis 열기**를 따로 끌 수 있습니다. 그동안 다른 프로그램에서 바꾸지 않은 연결은 이전 설정으로 돌아갑니다.
- **적용 범위.** 폴더나 드라이브 하나를 열 때 적용합니다. 내 PC, 휴지통, 네트워크, 바탕화면 폴더와 압축 폴더에는 이 설정이 적용되지 않습니다. 일부 Windows 11에서는 폴더와 <kbd>Win</kbd>+<kbd>E</kbd>가 탐색기로 열립니다. Tsuta Win이 켜져 있으면 Trellis로 넘겨주므로 탐색기 창이 잠깐 보일 수 있습니다. Tsuta Win 없이 쓸 때는 Trellis 실행 중에 <kbd>Win</kbd>+<kbd>Alt</kbd>+<kbd>E</kbd>를 쓰세요. 해당 단축키를 켜고 다른 프로그램이 쓰지 않을 때 작동합니다.
- **무설치판을 지울 때.** 무설치판 폴더를 지우기 전에 먼저 스위치를 끄세요. 벌써 지웠다면 <kbd>Win</kbd>+<kbd>R</kbd>에서 `explorer.exe`를 실행해 탐색기를 직접 여세요. 원래 경로에 ZIP을 다시 풀고 설정을 끄세요. 파일 작업이 끝나면 Tsuta Win과 Trellis, 열어 둔 도구를 모두 종료하세요. 자동 시작과 실행 파일 경로 등록까지 지우려면 그 폴더에서 아래 명령을 실행하세요. 저장해 둔 자료는 남습니다.

```powershell
.\tsuta-win.exe --forget
.\tsuta-trellis.exe --forget
```

<details>
<summary>Trellis 실행 파일을 다시 구할 수 없을 때</summary>

폴더를 Windows 탐색기로 다시 열려면 <kbd>Win</kbd>+<kbd>R</kbd>에서 `regedit`를 실행하세요. 먼저 바꾸려는 키를 내보내 백업하세요. 아래 조건과 일치하는 값만 지우고 키 전체나 다른 값은 그대로 두세요.

1. `HKEY_CURRENT_USER\Software\Classes\Directory\shell`과 `HKEY_CURRENT_USER\Software\Classes\Drive\shell`을 각각 확인하세요. `shell`의 기본값이 `Tsuta.Trellis`이고 아래에 있는 `Tsuta.Trellis\command`의 기본값이 지운 Trellis를 가리킬 때만 `shell`의 기본값을 지우세요.
2. Win+E는 `HKEY_CURRENT_USER\Software\Classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow\command`를 확인하세요. 기본값이 지운 Trellis의 경로와 `--new-window` 또는 이전 버전의 `--new-tab`이고 `DelegateExecute`가 비어 있을 때만 두 값을 지우세요.
3. 로그아웃했다가 다시 로그인하세요. 전에 다른 앱으로 폴더를 열었다면 그 앱의 설정에서 폴더 연결을 다시 켜세요. 수동으로 연결을 풀면 Trellis의 메뉴 항목이나 복구 기록이 남을 수 있습니다.

</details>

## 키보드

### Tsuta Win

다른 프로그램에서 <kbd>Alt</kbd>+<kbd>Space</kbd>를 쓰지 않으면 어디에서든 이 단축키로 지금 한눈에를 엽니다. 바로 글자를 입력해 검색하거나 빈 검색줄에서 <kbd>↓</kbd>를 눌러 최근 파일과 열린 창을 봅니다. <kbd>Esc</kbd>를 누르면 검색어가 지워지고 지금 한눈에로 돌아갑니다. 한 번 더 누르면 가득 펼침이 닫힙니다.

| 화면 | 단축키 | 하는 일 |
| --- | --- | --- |
| 가득 펼침 | <kbd>Ctrl</kbd>+<kbd>1</kbd>–<kbd>Ctrl</kbd>+<kbd>7</kbd> | 지금 한눈에, 클립보드, 메모, 일정, 작업 이어하기, 풍경 소리, 날씨 |
| 가득 펼침 | <kbd>Tab</kbd>, <kbd>Shift</kbd>+<kbd>Tab</kbd>, 방향키 | 컬럼과 항목 사이로 이동 |
| 클립보드 | <kbd>Enter</kbd>, <kbd>Ctrl</kbd>+<kbd>D</kbd> | 고른 항목 붙여넣기, 모음 서랍에 담기 |
| 메모 | <kbd>Space</kbd>, <kbd>Enter</kbd> | 고른 할 일의 완료 여부 바꾸기, 수정 또는 저장 |
| 한 줄 찾기 | <kbd>↑</kbd>, <kbd>↓</kbd>, <kbd>Enter</kbd> | 결과를 골라 열기 |
| 파일 검색 결과 | <kbd>Ctrl</kbd>+<kbd>Enter</kbd>, <kbd>Ctrl</kbd>+<kbd>C</kbd>, <kbd>Ctrl</kbd>+<kbd>D</kbd> | 폴더 열기, 선택한 글이 없을 때 경로 복사, 서랍에 담기 |
| 어디서나 | <kbd>Alt</kbd>+<kbd>Tab</kbd>, <kbd>Alt</kbd>+<kbd>`</kbd> | 다음 앱으로 가기, 같은 앱의 다음 창으로 가기 |
| <kbd>Alt</kbd>를 누르는 동안 | <kbd>↑</kbd>, <kbd>↓</kbd>, <kbd>1</kbd>–<kbd>9</kbd> | 그 앱의 창 고르기 |
| <kbd>Alt</kbd>를 누르는 동안 | <kbd>Space</kbd>, <kbd>Shift</kbd>+<kbd>Enter</kbd>, <kbd>Delete</kbd> | 모든 모니터나 이 모니터만 보기, 창을 이 모니터로 가져오기, 창 닫기 |
| 작업 표시줄 대신 쓸 때 | <kbd>Win</kbd>, <kbd>Win</kbd>+<kbd>S</kbd>, <kbd>Win</kbd>+<kbd>R</kbd>, <kbd>Win</kbd>+<kbd>V</kbd> | 지금 한눈에, 검색, 명령 실행, 클립보드 |
| 작업 표시줄 대신 쓸 때 | <kbd>Win</kbd>+<kbd>N</kbd>, <kbd>Win</kbd>+<kbd>A</kbd> | 알림과 달력, 빠른 설정 |
| 츠타 윈 바탕화면 또는 Windows 단축키 사용 중 | <kbd>Win</kbd>+<kbd>I</kbd> | 츠타 설정 열기 |
| 작업 표시줄 대신 쓸 때 | <kbd>Win</kbd>+<kbd>1</kbd>–<kbd>Win</kbd>+<kbd>0</kbd>, <kbd>Win</kbd>+<kbd>Ctrl</kbd>+<kbd>1</kbd>–<kbd>Win</kbd>+<kbd>Ctrl</kbd>+<kbd>9</kbd> | 표시줄의 앱 열기, 데스크톱 바꾸기 |
| 풍경 소리 | <kbd>Ctrl</kbd>+<kbd>1</kbd>–<kbd>Ctrl</kbd>+<kbd>5</kbd>, <kbd>Space</kbd> | 풍경 고르기, 재생하거나 고른 버튼 누르기 |
| 소리 크기 조절 | 방향키, <kbd>Page Up</kbd>, <kbd>Page Down</kbd>, <kbd>Home</kbd>, <kbd>End</kbd> | 조금씩 조절, 크게 조절, 최소와 최대 |
| 작업 이어하기 | <kbd>Ctrl</kbd>+<kbd>Tab</kbd>, <kbd>Ctrl</kbd>+<kbd>N</kbd>, <kbd>Ctrl</kbd>+<kbd>Enter</kbd> | 책상과 하루 사이를 전환, 책상 화면에서 새 책상 만들기, 저장 |
| 저장한 책상 | <kbd>F2</kbd>, <kbd>Ctrl</kbd>+<kbd>E</kbd>, <kbd>Delete</kbd> | 이름 바꾸기, 메모 고치기, 삭제 |
| 창 정리 | <kbd>Ctrl</kbd>+<kbd>←</kbd>, <kbd>Ctrl</kbd>+<kbd>→</kbd>, <kbd>Ctrl</kbd>+<kbd>Z</kbd> | 주로 쓰는 창을 둘 쪽 고르기, 배치 되돌리기 |
| 화면 분할 | <kbd>Win</kbd>+<kbd>Z</kbd>를 누른 뒤 숫자 두 개 | 배치 번호와 칸 번호 고르기. 방향키나 <kbd>Tab</kbd>으로 옮긴 뒤 <kbd>Enter</kbd>를 눌러도 됩니다. <kbd>Esc</kbd>를 누르면 남은 칸을 비워 둡니다. |
| 화면 분할 | <kbd>Win</kbd> + 방향키 | 창을 가장자리나 모서리, 다른 모니터로 옮기기, 최대화, 이전 크기로 복원, 최소화 |
| 바탕 화면 메뉴 | 메뉴 키 또는 <kbd>Shift</kbd>+<kbd>F10</kbd> | 빈 곳이나 선택한 아이콘의 메뉴 열기. 방향키로 옮긴 뒤 <kbd>Enter</kbd>로 선택합니다. <kbd>Esc</kbd>로 한 단계씩 닫습니다. |
| 모음 서랍 | <kbd>Ctrl</kbd>+<kbd>D</kbd>, <kbd>Alt</kbd>+<kbd>↑</kbd>, <kbd>Alt</kbd>+<kbd>↓</kbd>, <kbd>Delete</kbd> | 마지막으로 복사한 항목 담기, 순서 바꾸기, 목록에서 빼기 |
| 서랍 목록 | <kbd>Enter</kbd>, <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Z</kbd> | 한 폴더에 모으기, ZIP으로 묶기 |
| 그때그때 | <kbd>Tab</kbd>, <kbd>Enter</kbd>, <kbd>Ctrl</kbd>+<kbd>C</kbd> | 버튼 사이로 이동, 실행, 복사가 가능할 때 복사 |

### Tsuta Trellis

| 키 | 하는 일 |
| --- | --- |
| 방향키 | 컬럼 사이와 목록 안에서 움직이기 |
| 글자 입력 | 그 글자로 시작하는 이름으로 가기, 한글은 입력 중인 글자도 맞춤 |
| <kbd>Enter</kbd> | 열기 |
| <kbd>Space</kbd> | 파일은 크게 보기, 폴더는 공간 지도 |
| <kbd>Ctrl</kbd>+<kbd>F</kbd> | 지금 폴더 아래에서 이름으로 찾기 |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>F</kbd> | 파일 내용에서 찾기 |
| <kbd>Ctrl</kbd>+<kbd>G</kbd> | 확장자별로 묶어 보기 |
| <kbd>Ctrl</kbd>+<kbd>L</kbd> | 경로 입력 |
| <kbd>Ctrl</kbd>+<kbd>Z</kbd> | 마지막 작업 되돌리기, 진행 중이면 멈추고 되돌리기 |
| <kbd>Win</kbd>+<kbd>Alt</kbd>+<kbd>E</kbd> | 단축키 사용이 가능할 때 실행 중인 Trellis 불러내기와 숨기기 |

<details>
<summary><b>더 많은 단축키</b></summary>

| 키 | 하는 일 |
| --- | --- |
| <kbd>Ctrl</kbd>+<kbd>C</kbd>, <kbd>Ctrl</kbd>+<kbd>X</kbd>, <kbd>Ctrl</kbd>+<kbd>V</kbd> | 복사, 잘라내기, 붙여넣기 |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>D</kbd> | Tsuta Win 실행 중에 선택한 항목을 모음 서랍에 담기 |
| <kbd>F2</kbd> | 하나 또는 여러 항목의 이름 바꾸기 |
| <kbd>Delete</kbd>, <kbd>Ctrl</kbd>+<kbd>D</kbd> | 휴지통으로 보내기 |
| <kbd>Shift</kbd>+<kbd>Delete</kbd> | 물어본 뒤 완전히 지우기 |
| <kbd>Ctrl</kbd>+<kbd>A</kbd> | 모두 고르기 |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>N</kbd> | 새 폴더 |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>C</kbd> | 경로 복사 |
| <kbd>Alt</kbd>+<kbd>Enter</kbd> | 속성 |
| <kbd>Shift</kbd>+<kbd>F10</kbd> | Windows 메뉴 |
| <kbd>Ctrl</kbd>+<kbd>T</kbd>, <kbd>Ctrl</kbd>+<kbd>W</kbd>, <kbd>Ctrl</kbd>+<kbd>Tab</kbd> | 탭 열기, 닫기, 다음 탭 |
| <kbd>Ctrl</kbd>+<kbd>1</kbd>, <kbd>Ctrl</kbd>+<kbd>2</kbd> | 한 칸, 위아래로 나눈 두 칸 |
| <kbd>Ctrl</kbd>+<kbd>3</kbd> | 바둑판 보기와 컬럼 보기 전환 |
| <kbd>Tab</kbd> | 다른 칸으로 |
| <kbd>Alt</kbd>+<kbd>←</kbd>, <kbd>Alt</kbd>+<kbd>→</kbd>, <kbd>Alt</kbd>+<kbd>↑</kbd> | 뒤로, 앞으로, 상위 폴더 |
| <kbd>Ctrl</kbd>+<kbd>P</kbd>, <kbd>Ctrl</kbd>+<kbd>H</kbd> | 미리보기 패널, 숨김 항목 |
| <kbd>F5</kbd>, <kbd>Ctrl</kbd>+<kbd>R</kbd> | 새로 고침 |
| <kbd>Ctrl</kbd>+<kbd>,</kbd> | 설정 |
| <kbd>Ctrl</kbd>+<kbd>Q</kbd> | 트레이 아이콘까지 완전히 끝내기 |

크게 보기에서는 <kbd>Page Up</kbd>과 <kbd>Page Down</kbd>으로 읽어 내려가고, <kbd>←</kbd>와 <kbd>→</kbd>로 쪽이나 시트를 넘기고, <kbd>↑</kbd>와 <kbd>↓</kbd>로 다음 파일로 갑니다. 마우스 휠은 사진을 한 장씩 넘기고, 문서는 끝까지 읽은 뒤에 다음 파일로 갑니다. 파일 이름 위에서 굴리면 바로 다음 파일로 갑니다. <kbd>Ctrl</kbd>과 마우스 휠로 확대하고 <kbd>Ctrl</kbd>+<kbd>0</kbd>으로 되돌립니다.

</details>

## 미리보기

| 파일 | 보이는 모습 |
| --- | --- |
| PDF, XPS, HWP, HWPX, DOCX, PPTX, ODT, ODP, RTF | 쪽이나 슬라이드 |
| XLSX, XLSB, XLS, ODS, CELL, CSV, TSV | 표, 시트마다 이름표 |
| Markdown, HTML, Jupyter notebook, EPUB | 창 너비에 맞춘 글 |
| 그림, SVG, 동영상 | 그림과 첫 장면 |
| ZIP, 7z, RAR, TAR, GZ | 안에 든 목록 |
| TTF, OTF | 글꼴 견본 |
| 코드와 텍스트 | 줄 번호와 함께 |
| DOC, PPT | 배치 없이 글자만 |

## 다른 프로그램에서 부르기

| 명령 | 하는 일 |
| --- | --- |
| `tsuta-trellis [--line N] 경로` | 폴더는 탭으로 엽니다. 파일은 들어 있는 폴더에서 골라 주고, 미리보기는 N번째 줄부터 보여 줍니다. |
| `tsuta-trellis --choose-folder [--owner 창] [--start 폴더] [--recent 폴더]... [--title 제목] [--button 단추]` | 폴더를 고르는 창을 띄우고, 고른 경로를 표준 출력에 UTF-8로 씁니다. 종료 코드 0은 고름, 1은 취소입니다. 제목에는 무엇을 위한 폴더인지, 단추에는 고른 뒤 할 일을 적습니다. |
| `tsuta-trellis --tray` | 창 없이 트레이에서 시작합니다. |
| `tsuta-trellis --last-tabs` | 설정과 상관없이 마지막에 열려 있던 탭으로 시작합니다. `--tray`와 함께 쓰면 트레이에서 기다립니다. |
| `tsuta-trellis --quit` | 켜져 있는 Trellis를 끝냅니다. 종료 코드 0은 남은 것이 없음, 1은 아직 파일 작업 중입니다. |

한 번 켜고 나면 Windows가 이 이름을 기억하므로 실행 창에서 바로 부를 수 있고, 터미널에서는 `start tsuta-trellis`로 부릅니다.

## 개인정보와 저장 파일

계정 없이 쓸 수 있으며 사용자를 추적하지 않습니다. Trellis에는 네트워크 통신 코드가 없습니다. Tsuta Win은 날씨를 볼 도시를 고른 뒤에만 그 도시의 좌표를 Open-Meteo에 보내 날씨를 받아 옵니다. 하루에 한 번 GitHub에 새 버전이 나왔는지 확인합니다. 요청에는 사용자나 PC를 식별하는 정보를 넣지 않지만, 다른 웹 요청처럼 GitHub에 IP 주소가 보입니다. 설정의 **새 버전 알려 주기**에서 끌 수 있습니다. **웹에서 찾기**를 고르면 브라우저에서 검색합니다. 캘린더를 연결하면 Google이나 카카오와 직접 통신하고, 로그인은 브라우저에서 합니다. 클립보드 기록은 내 PC에 남고, 고정한 항목은 다시 켜도 보입니다. 작업 이어하기의 활동 기록은 처음에는 꺼져 있습니다. 켜면 이 PC에 30일치만 보관합니다.

Tsuta Win은 기본으로 `%LOCALAPPDATA%\Tsuta Win`에 저장합니다.

| 파일과 폴더 | 내용 |
| --- | --- |
| `settings.json`, `pins.json` | 언어, 모양, 풍경 소리 설정, 날씨를 볼 도시, 고정한 앱 |
| `notes.json` | 할 일, 짧은 메모, 일정 |
| `agenda.dat` | 연결한 캘린더의 앱 키와 로그인 정보, 일정 사본. 내 Windows 계정으로 암호화합니다 |
| `clipboard\pinned.json`, `clipboard\*.png` | 고정한 클립보드 항목과 그림 |
| `drawer.json`, `drawer\` | 서랍 목록과 담은 자료의 사본 |
| `desks\`, `days\` | 저장한 책상과 선택 사항인 활동 기록 |
| `index.bin`, `index-tables.bin`, `index.changes`, `index-tables.changes` | 내 폴더 또는 모든 NTFS 드라이브의 검색 색인. 처음 전체 색인을 백그라운드에서 만드는 데 몇 분이 걸릴 수 있습니다. 그동안 일부 파일은 검색 결과에 나타나지 않습니다. |
| `weather.json`, `download-folders.json` | 받아 둔 일기예보와 최근 파일을 옮긴 폴더 |
| `updates.json` | 새 버전을 마지막으로 확인한 때와 이미 보았거나 건너뛴 버전 |
| `icons\`, `folder-icons.json`, `desktop-folders.json`, `place-icons.json` | 폴더와 주요 위치의 아이콘 그림, 되돌릴 때 쓰는 원래 값 |
| `taskbar.json` | Windows 작업 표시줄을 숨긴 동안 보관하는 복구 정보 |
| `Tools\` | 도구 설정과 메모장에서 저장하지 않은 탭 |

Trellis는 기본으로 `%APPDATA%\Tsuta Trellis`에 저장합니다.

| 파일 | 내용 |
| --- | --- |
| `settings.json` | 모양, 즐겨찾기, 창 위치, 열린 탭 |
| `tags.json` | 태그와 태그가 붙은 경로 |
| `folder-icons\`, `folder-colours.json` | 색을 입힌 폴더와 되돌릴 때 쓰는 원래 값 |
| `unfinished.txt` | 복사가 중간에 끊겼을 때 다음 시작에서 치울 임시 파일 |
| `crash.txt` | 비정상 종료 기록 |

## 알아 두면 좋은 점

- PDF 쪽은 Windows에 들어 있는 렌더러로 그립니다. 투명해지는 그러데이션처럼 몇 가지 효과는 빠집니다.
- HWP, HWPX, DOCX, PPTX 쪽은 Trellis가 직접 그립니다. 글꼴과 줄 간격, 복잡한 표가 원래 프로그램과 다를 수 있습니다.
- 스캔한 문서는 글자가 그림으로 들어 있어서 내용 찾기로 찾을 수 없습니다.
- 미리보기는 문서 192 MiB, 시트마다 첫 50,000행, 텍스트 앞부분 256 KiB까지 보여 줍니다.
- 다른 프로그램에서 옮긴 파일에는 태그가 따라가지 않습니다.
- 지운 직후에 끝내면 Windows가 최근 폴더 목록을 정리하는 동안 프로세스가 몇 초 더 남아 있을 수 있습니다. 그사이에도 새 창은 바로 열립니다.
- 화면 읽기 프로그램, 네트워크 드라이브와 클라우드 드라이브에 쓰기는 아직 시험하지 않았습니다.

## 직접 빌드하기

Windows 11과 [Rust](https://rustup.rs) 1.98 이상이 필요합니다.

```powershell
git clone https://github.com/Phytoritas/tsuta-win
cd tsuta-win
cargo build --release --locked -p tsuta-win
cargo build --release --locked -p tsuta-trellis
cargo build --release --locked -p tsuta-tools
```

실행 파일 세 개는 `target\release`에 생깁니다. `.\target\release\tsuta-win.exe --trial`로 Windows 작업 표시줄을 유지한 채 막대를 띄워 볼 수 있습니다. 소스에서 설치하려면 `.\install.ps1`을 실행하세요. 프로그램을 모두 빌드하고 내 계정에 설치할 수 있는 창을 엽니다.

| 폴더 | 내용 |
| --- | --- |
| `crates/win` | 상단 막대와 각 화면, 메모, 날씨 |
| `crates/shell` | 창과 모니터, 클립보드, 저장한 책상과 활동 기록 |
| `crates/ui` | 공통 그리기, 유리, 글자, 움직임 |
| `crates/index`, `crates/audio` | 한 줄 찾기와 풍경 소리 |
| `crates/tools` | 메모장, 작업 관리자와 나머지 도구 |
| `crates/takeover` | Windows를 대신하는 스위치와 되돌리기 |
| `crates/app` | 창과 그리기, 키보드와 마우스, 태그, 설정 |
| `crates/files` | 목록, 정렬, 묶기, 찾기, 크기 계산, 변경 감시, 미리보기, 썸네일 |
| `crates/documents` | 문서를 쪽과 표로 읽기 |
| `crates/actions` | 복사, 이동, 이름 바꾸기, 휴지통, 되돌리기, 클립보드, 끌어다 놓기 |
| `crates/words` | Trellis의 영어와 한국어 문구 |
| `installer` | 설치 파일과 무설치판 |
| `site` | 홈페이지 |

의견, 문제 제보, 풀 리퀘스트 모두 환영합니다. 바꾼 것을 시험하는 방법과 언어를 더하는 방법은 [CONTRIBUTING.md](CONTRIBUTING.md)에 있습니다.

## 라이선스

Tsuta Win과 Tsuta Trellis는 [MIT 라이선스](LICENSE)로 자유롭게 쓸 수 있습니다. 함께 쓰인 라이브러리는 저마다의 라이선스를 따르며, 목록은 [THIRD-PARTY-LICENSES.md](THIRD-PARTY-LICENSES.md)에 있습니다.

사진은 생성한 것이고, 시연 화면의 파일과 레지스트리 항목, 그래프 수치는 지어낸 것입니다. *Tsuta*(蔦)는 담쟁이를 뜻하는 일본어이고, 컬럼은 담쟁이가 타고 오르는 시렁입니다.

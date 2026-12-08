<p align="center"><img src="crates/app/assets/brand/iris-96.png" width="96" alt="Iris 로고"></p>

<h1 align="center">Iris</h1>

<p align="center"><b>빠르고 가벼운 Windows 파일 탐색기</b><br>
Rust와 GPUI로 만든 Iris는 파일 탐색, 검색, 미리 보기, 실행기를 하나의 앱에 담았습니다.<br>
<sub><a href="https://github.com/Koimsurai/Arke">Arke</a>, <a href="https://www.voidtools.com/">Everything</a>, <a href="https://github.com/Flow-Launcher/Flow.Launcher">Flow Launcher</a>에서 영감을 얻었습니다.</sub></p>

<p align="center">
  <a href="https://github.com/Nyapurasu/Iris/releases/latest"><img src="https://img.shields.io/github/v/release/Nyapurasu/Iris?label=download" alt="최신 버전"></a>
  <a href="https://github.com/Nyapurasu/Iris/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Nyapurasu/Iris/ci.yml?label=CI" alt="CI"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4" alt="Windows 10 및 11">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue" alt="AGPL-3.0"></a>
</p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <b>한국어</b> · <a href="README.de.md">Deutsch</a> · <a href="README.es.md">Español</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.fr.md">Français</a> · <a href="README.ru.md">Русский</a></p>

<p align="center"><img src=".github/assets/icons-light.png" alt="밝은 테마의 Iris 파일 목록과 미리 보기 창"></p>

## 주요 기능

- **파일 탐색** — 자세히, 아이콘, 열 보기에서 폴더별 레이아웃과 정렬 순서를 기억합니다. 가로 또는 세로 탭과 저장된 작업 영역을 사용할 수 있으며, 분할 보기에서 폴더를 나란히 비교할 수 있습니다.
- **홈과 즐겨찾기** — 드라이브와 즐겨찾기, 최근 파일을 모아 볼 수 있습니다. 자주 여는 파일은 고정하고, 즐겨찾기 그룹에는 색상을 지정할 수 있습니다.
- **파일 검색** — NTFS 파일 이름 색인으로 현재 폴더, 하위 폴더, PC 전체를 검색합니다. 입력 중 결과를 미리 보고 Enter를 누르면 전체 결과를 볼 수 있습니다. 설정에서 실시간, 예약 또는 수동 색인 갱신을 선택할 수 있습니다.
- **전역 실행기** — Alt+Space로 앱과 색인된 파일을 검색하고, 결과를 실행하거나 미리 볼 수 있습니다.
- **빠른 보기** — Space로 이미지, PDF, 텍스트 및 동영상을 미리 봅니다. 텍스트를 선택해 복사할 수 있고, 동영상은 기본적으로 음소거 상태로 재생됩니다.
- **파일 작업** — 마우스 끌기와 확인란으로 여러 파일을 선택하고, 일괄 이름 바꾸기에서 찾아 바꾸기, 번호 삽입 및 저장한 템플릿을 사용할 수 있습니다. 휴지통에서는 원래 이름이나 위치로 항목을 찾고 속성을 확인할 수 있습니다.
- **Windows 연동** — 파일 탐색기 메뉴 명령, Google Drive 동기화 표시, BitLocker 잠금 해제를 지원합니다. 설정에서 터치패드와 마우스 제스처, 테마, 배경 효과, 도구 모음 배치를 바꿀 수 있습니다.
- **압축 파일** — 설정의 **확장 기능**에서 **Archive Tools**를 설치합니다. 압축 파일을 폴더처럼 탐색하고, 항목을 선택해 풀거나 파일을 끌어 넣을 수 있습니다. 지원되는 ZIP 및 7z 파일에서는 외부 편집기의 변경 사항을 확인 후 반영할 수 있습니다.

## 다운로드 및 설치

[최신 릴리스](https://github.com/Nyapurasu/Iris/releases/latest)에서 PC에 맞는 파일을 다운로드하세요.

| 파일 이름 | 용도 |
| --- | --- |
| iris-버전.exe | Windows x64 실행 파일 |
| iris-버전-setup.exe | Windows x64 설치 프로그램 |
| iris-버전-arm64.exe | Windows ARM64 실행 파일 |
| iris-버전-arm64-setup.exe | Windows ARM64 설치 프로그램 |

실행 파일과 같은 폴더에 비어 있는 portable.txt를 만들면 사용자 데이터가 옆의 data 폴더에 저장됩니다. 기본 모드에서는 Windows 사용자 프로필에 데이터를 저장합니다. 제거하려면 **설정 → 정보**에서 Iris 제거를 선택하세요. 설치 프로그램을 사용했다면 Windows의 **설치된 앱**에서도 제거할 수 있습니다.

## 검색과 단축키

파일 이름 검색에서는 +단어로 필수 검색어를 추가하고, -단어로 제외하며, 따옴표로 연속된 문구를 찾을 수 있습니다. 휴지통의 일치 항목은 검색 결과에서 별도로 표시됩니다.

| 키 | 동작 |
| --- | --- |
| Alt+Space | 전역 실행기 열기 |
| Ctrl+Shift+P | 명령 팔레트 열기 |
| Ctrl+N / Ctrl+W | 새 창 열기 / 현재 탭 또는 창 닫기 |
| Ctrl+F / Ctrl+Shift+F / Ctrl+K | 현재 폴더 / 하위 폴더 / PC 전체 검색 |
| Space | 빠른 보기 |
| F2 | 이름 바꾸기 또는 여러 항목의 이름 일괄 변경 |
| Alt+Enter | 속성 |
| Ctrl+, | 설정 열기 |

전체 목록은 [키보드 단축키 문서](docs/keyboard.md)에서 확인할 수 있습니다.

## 확장 기능 및 플러그인

**확장 기능**은 Iris에서 관리하는 선택 설치 기능입니다. **플러그인**은 API v1으로 동작하며, Windows AppContainer에서 실행되는 네이티브 프로그램이나 WebAssembly 모듈을 사용할 수 있습니다. 자세한 내용은 [플러그인 문서](docs/plugins.md)와 [API 크레이트](crates/plugin-api)를 참고하세요.

## 소스에서 빌드

Windows 10 또는 11, Visual Studio의 **C++를 사용한 데스크톱 개발** 워크로드와 Windows SDK, 그리고 [rust-toolchain.toml](rust-toolchain.toml)에 지정된 Rust가 필요합니다.

~~~powershell
cargo build --locked --profile release-fast -p iris-app
.\target\release-fast\iris.exe
~~~

테스트는 cargo nextest run --locked --workspace로 실행합니다. 명령줄과 외부 도구 연동에 관한 내용은 [영문 README의 JSON API 문서](README.md#integration-api-json-v1)를 참고하세요.

## 개인정보와 라이선스

Iris는 사용 통계를 수집하거나 전송하지 않습니다. 앱 업데이트와 공식 확장 기능에는 Minisign 서명 검증을 사용합니다.

Iris는 [Arke](https://github.com/Koimsurai/Arke)를 기반으로 합니다. 프로젝트는 [AGPL-3.0](LICENSE)으로 배포합니다. 제3자 라이선스는 [고지 사항](THIRD_PARTY_NOTICES.md)과 [라이선스 목록](THIRD_PARTY_LICENSES.md)에서 확인할 수 있습니다.

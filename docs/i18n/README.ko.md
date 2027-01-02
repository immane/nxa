<p align="center" role="img" aria-label="nxa">
  <samp>
    🟩&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;████████&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;████████&nbsp;&nbsp;<br />
    &nbsp;&nbsp;&nbsp;🟩&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██<br />
    &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;🟩&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;████████<br />
    &nbsp;&nbsp;&nbsp;🟩&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██<br />
    🟩&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;████████
  </samp>
</p>

<p align="center">
  <strong>어디서든 에이전트를 실행하세요.</strong><br />
  작은 컴퓨터부터 브라우저까지.
</p>

<p align="center">
  <strong><a href="https://nxa.lam.wiki/#demo">Playground 사용해 보기</a></strong> ·
  <a href="https://github.com/immane/nxa/releases">다운로드</a> ·
  <a href="#시작하기">CLI 설치</a> ·
  <a href="../index.md">문서</a>
</p>

<p align="center">
  <img src="../icons/nxa-floppy.svg" alt="1.44 MB 라벨이 붙은 nxa 플로피 디스크" width="216" /><br />
  <strong>플로피 디스크에 들어가는 코딩 에이전트.</strong><br />
  1.38 MiB Mac 디스크 이미지 하나로, 실행 방법은 다섯 가지.<br />
  <sub>App · Web · Server · CLI · TUI</sub>
</p>

<p align="center">
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg" alt="라이선스: MIT" /></a>
  <a href="../tasks/26-final-core-boundary-and-freeze.md"><img src="https://img.shields.io/badge/Stage-0.7.0--beta.0-orange.svg" alt="단계: 베타" /></a>
  <a href="https://github.com/immane/nxa/actions/workflows/ci.yml"><img src="https://github.com/immane/nxa/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
</p>

<p align="center">
  <a href="../../README.md">English</a> ·
  <a href="README.zh-CN.md">简体中文</a> ·
  <a href="README.zh-TW.md">繁體中文</a> ·
  <a href="README.ja.md">日本語</a> ·
  <strong>한국어</strong> ·
  <a href="README.de.md">Deutsch</a> ·
  <a href="README.fr.md">Français</a> ·
  <a href="README.es.md">Español</a> ·
  <a href="README.ru.md">Русский</a> ·
  <a href="README.pt-BR.md">Português (Brasil)</a>
</p>

# nxa

nxa에 버그 추적을 요청하거나, 코드베이스를 설명하게 하거나, 변경을 적용하고 검사를 실행하게 하세요. 터미널에서는 **Tab**을 눌러 **Plan**과 **Build** 사이를 전환합니다. Web 클라이언트에서는 **Read only**를 선택해 편집이나 명령 없이 조사할 수 있습니다. 동일한 Rust 런타임이 두 인터페이스와 데스크톱 앱을 구동합니다.

**[v0.7.0-beta.0이 공개된 Task 26 베타/프리릴리스입니다](https://github.com/immane/nxa/releases/tag/v0.7.0-beta.0).** 동결된 코어와 확장 경계, 세 가지 로컬 권한 모드(Strict, Development, 운영자가 선택하는 Unrestricted), 그리고 0.7 베타 패키지 매트릭스를 추가합니다. 안정적인 `0.7.0` 릴리스는 계획되어 있지 않습니다. GitHub Latest는 `v0.6.1-beta`(비프리릴리스)로 남아 있으므로 기본 curl/PowerShell 설치 프로그램은 계속 `v0.6.1-beta`를 가져옵니다. `v0.7.0-beta.0`은 릴리스 페이지에서 다운로드하거나 Homebrew로 설치하세요. macOS와 Linux에서는 Docker, 플러그인 또는 SDK를 설치하지 않고도 프로젝트를 살펴보고, 여러 파일을 편집하고, 검사를 실행하고, 실패를 수정할 수 있습니다. v0.6.0-beta에서 업그레이드해도 구성, 저장된 리비전 6 세션, 플러그인 권한이 유지됩니다. [v0.7.0-beta.0 릴리스 노트](../releases/v0.7.0-beta.0.md)를 참조하세요.

> **Windows Beta:** 네이티브 Windows x64는 여전히 제한된 Beta입니다. TUI 및 Headless 세션은 읽기/목록만 지원하며, 데스크톱/Windows Beta 서버는 범위가 제한된 검색, 새 파일 생성, 고정 형식의 MXC PowerShell을 추가합니다. `host_patch`, 덮어쓰기, Skills, Helpers, 플러그인, 백그라운드 작업, 컨테이너, 피어 런타임, Development/Unrestricted 모드가 없습니다. 데스크톱 런처에는 WebView2와 별도로 배포되는 고정 버전 MXC 구성 요소도 필요합니다. macOS/Linux와의 네이티브 Windows 동등성은 동결 후 플랫폼 작업이며, NTFS 체크아웃을 제자리에서 다룰 때 전체 기능을 제공하는 경로입니다. Windows Beta는 위에 설명된 제한된 도구 세트로 NTFS에서 제자리 실행됩니다. 현재 전체 기능을 사용하려면 macOS/Linux 패키지를 사용하세요. WSL2에서는 WSL ext4 파일 시스템에 보관된 저장소에 대해 Linux x86_64 패키지를 실행할 수 있지만, `/mnt/c`의 NTFS 체크아웃은 검증된 전체 기능 경로가 아닙니다. [Windows 패키지 세부 정보](../../packaging/windows/README.md)를 참조하세요.

## 실제 동작 보기

<p align="center">
  <img src="../images/demo.gif" alt="nxa 터미널 데모" width="45%" /> &nbsp; <img src="../images/tui.png" alt="nxa 터미널 워크스페이스" width="45%" />
  <br />
  <strong>터미널</strong> — 코딩과 변경 사항 리뷰를 위한 키보드 우선 워크스페이스.
</p>

<p align="center">
  <img src="../images/web.png" alt="nxa 내장 웹 클라이언트" width="45%" /> &nbsp; <img src="../images/appearance.png" alt="nxa 외관 설정" width="45%" />
  <br />
  <strong>Web &amp; 데스크톱</strong> — 프로젝트, 대화, 설정을 위한 시각적 워크스페이스.
</p>

## Playground 사용해 보기

**[Playground 열기 →](https://nxa.lam.wiki/#demo)** · 설치가 필요 없습니다.

브라우저 탭에서 Linux VM이 부팅됩니다. **App**, **터미널**, **파일**, **셸**, **미리보기**가 하나의 워크스페이스를 공유합니다. App 또는 터미널에서 **Free (Auto)**를 선택하면 API 키 없이 시작할 수 있습니다. 그런 다음 이 프롬프트를 붙여 넣으세요:

> `site/index.html`에 25분 카운트다운, 시작·일시정지·재설정 버튼, 진행 링이 있는 집중 타이머를 만들어 줘. HTML 파일 하나로 만들어.

**미리보기**를 열어 타이머를 사용해 보고, **파일**에서 코드를 살펴본 다음, nxa에 5분 휴식 시간을 추가해 달라고 요청하세요. 서버 측 예시로는 [QuickJS `.qjs` 엔드포인트](../../website/README.md)를 사용해 완료된 세션을 저장하도록 요청해 보세요. 이 브라우저에 체크포인트를 보관하려면 Playground 툴바의 **Save**를 사용하세요.

코드는 브라우저 VM에서 실행됩니다. 모델 요청은 선택한 프로바이더로 전송됩니다. [Free (Auto)](../../QUICKSTART.md#free-auto)는 대화 컨텍스트, 코드, 도구 결과를 Kilo 또는 Vireonix로 전송하며, 해당 서비스는 이를 기록하거나 학습에 사용할 수 있습니다.

<details>
<summary>Playground 아키텍처 · 브라우저에서 실행되는 것은 무엇인가요?</summary>

```mermaid
flowchart TB
    subgraph Browser["브라우저 탭"]
        Views["App · 터미널 · 파일 · 셸 · 미리보기"]
        Worker["WebVM 워커 · v86"]
        Storage[("로컬 체크포인트<br/>OPFS + IndexedDB")]
        Bridge["프로바이더 브리지"]

        subgraph Linux["Linux 게스트"]
            Agent["nxa-webvm-agent"]
            NXA["nxa 서버 · TUI + Headless"]
            Shell["셸"]
            Site["미리보기 서버 · QuickJS"]
            Files[("공유 파일 · /workspace")]

            Agent <--> NXA
            Agent <--> Shell
            Agent <--> Site
            NXA <--> Files
            Shell <--> Files
            Site <--> Files
        end

        Views <-->|"UI 요청 및 터미널 I/O"| Worker
        Worker <-->|"저장 및 복원"| Storage
        Worker <-->|"가상 콘솔 채널"| Agent
        Worker <-->|"모델 요청 및 응답"| Bridge
    end

    Bridge <-->|"HTTPS · 스트리밍"| Provider["선택된 모델 프로바이더"]
```

[WebVM 채널과 런타임 경계 살펴보기](../../website/README.md#runtime-boundaries)

</details>

## 빠르고 작게

| 측정 항목 | 결과 |
| --- | --- |
| [Task 26 Full DMG 베타 검증](../tasks/evidence/26m-release.md) | **1,436,998바이트** — App, Web 클라이언트, 서버, CLI, TUI가 1.44 MB 플로피 디스크에 들어가며, 엄격한 게이트보다 37,562바이트 아래입니다. 크기 게이트는 Full DMG에만 적용됩니다. |
| [로컬 서버, 0.6.0-beta 후보 측정](../measurements.md#task-25-combined-macos-builds) | 7회 시작 중 실행부터 첫 헬스 체크 성공까지의 중앙값 **18.5 ms** · 유휴 RSS 중앙값 **7.53 MiB**. 모델 프로바이더는 구성되지 않았습니다. |
| [웜 터미널 시작, M0 참조 빌드](../tasks/04-m0-gates.md) | Linux x86_64 **12.4 ms** · macOS arm64 **32.3 ms**. 호스트당 30회 실행에서 첫 입력 응답까지의 중앙값이며 모델 지연 시간은 제외합니다. |
| 로컬 Playground VM에서 10턴 후 TUI + Headless | 비례 세트 크기(PSS) **3.35 MiB** · 합산 상주 세트 크기(RSS) **7.63 MiB**. |

<details>
<summary>메모리 수치에 포함된 내용</summary>

Chrome의 128 MiB Linux WebVM에서 Kilo의 `kilo-auto/free` 모델로 nxa v0.5.2-beta.0을 실행했습니다. 짧은 산술 프롬프트 9개와 파일 읽기 작업 1개를 수행한 뒤, `/proc/<pid>/smaps_rollup`은 TUI에 1,794 KiB PSS, Headless 자식 프로세스에 1,634 KiB를 보고했습니다. 이는 모델 선택 직후보다 총 **230 KiB 더 많은** 수치입니다.

PSS는 공유 페이지를 프로세스 간에 나눕니다. RSS를 합산하면 공유 페이지가 중복으로 계산됩니다. 이 수치는 해당 두 프로세스의 실행 종료 시점 측정값이며, 최대 사용량이나 Chrome, 에뮬레이터, Web 서버의 메모리 비용이 아닙니다. 기록이 길어지거나 도구가 커지면 더 많은 메모리를 사용할 수 있습니다.

[자세한 측정값과 방법론](../measurements.md)

</details>

## 휴대폰과 소형 컴퓨터

**휴대폰과 태블릿.** 좁은 화면에서는 Web 클라이언트가 사이드바를 서랍에
넣고 메시지 작성 창에서 프로젝트를 전환할 수 있게 합니다. 다른 컴퓨터에서
실행 중인 nxa에 접근하려면 해당 호스트로 가는 보안 터널이 필요합니다.
[로컬 서버](#로컬에서-web-클라이언트-실행)는 루프백에서만 수신 대기합니다.

**라즈베리 파이.** **Raspberry Pi Zero W v1.1**과
**Raspberry Pi 3 B+** 모두에서 nxa를 테스트했습니다. 현재 릴리스에는
Raspberry Pi 바이너리가 포함되지 않습니다.

[Pi 3 B+ 테스트](../measurements.md#raspberry-pi-3-compatibility-probe)에서
v0.3.0-alpha의 맞춤 ARMv7 빌드가 927 MiB RAM이 장착된 보드에서 13회의 도구
호출이 포함된 11턴 실행을 완료했습니다. Pi가 에이전트와 도구를 실행하고
원격 프로바이더가 모델을 실행했습니다. 서버는 유휴 상태에서 **3.58 MiB RSS**를
사용했습니다.

Raspberry Pi Zero W에서는 두 번의 라이브 세션이
[Microcosm](https://github.com/immane/microcosm)을 구축하고 현지화했습니다. WorldBox에서 영감을 받은
문명 시뮬레이션으로, 외부 의존성이 없는 C++17 엔진과 Canvas/Web 클라이언트를 갖추고 있습니다.
최초의 [201턴 라이브 코딩 세션](../measurements.md#raspberry-pi-zero-w-live-coding-session-2026-12-26)은
6h15m(프로바이더 타임아웃 후 수동으로 한 번 재개했으며, 세션 총 실경과 시간은 6h47m)에 완료되었고,
TUI는 약 10.6 MiB RSS, 게임 서비스는 4.9 MiB를 사용했습니다.

<details>
<summary>두 번째 i18n 후속 세션 · 지표, 발견 사항, 데모 영상</summary>

두 번째 [i18n 후속 세션](../measurements.md#i18n-follow-up-2026-12-26)은 2h32m52s(289턴, 서비스에 반영하기
위한 2m57s 재시작 후속 작업 포함) 동안 영어 기본 및 중국어 전환 가능 UI를 추가해 C++ 및 Web
소스를 약 11.3k 줄로 늘렸으며, 두 세션의 정가 기준 추정 프로바이더 비용은 총 약 $1.10입니다.
측정 기록에는 온디바이스 컴파일로 인한 스왑 압박, 헤드리스 브라우저 점검, 그리고 이번 실행에서
드러난 하네스 문제도 포함됩니다. 600초 타임아웃 후 자동 재시도가 없는 점, i18n 실행 후
라이브 서비스가 이전 버전으로 남아 있던 점, 가짜 DOM smoke 테스트가 약 32분 동안 멈춰 있던
점입니다.

https://github.com/user-attachments/assets/5bc2164f-d3b6-4c6c-95a8-061459f012ad

<p align="center">
  <sub><strong>Microcosm</strong> — nxa가 Raspberry Pi Zero W에서 구축 및 현지화 · <a href="https://github.com/immane/microcosm">소스</a> · <a href="https://github.com/immane/microcosm/blob/main/media/microcosm-intro-16x9.mp4">1080p MP4(48.8초)</a></sub>
</p>

</details>

## 할 수 있는 일

- **변경 사항 리뷰.** 프로젝트를 검색하고 파일 간 호출을 따라가며 선택한 권한 모드(샌드박스화된 Development(기본값), Strict, 또는 외부 VM이 격리를 제공하는 환경을 위한 운영자 선택 Unrestricted)로 검사를 실행하세요. 편집하기 전에 nxa에 diff를 설명해 달라고 요청할 수 있습니다.
- **모델 선택.** Free를 사용하거나 DeepSeek, OpenAI, Anthropic, OpenRouter 같은 프로바이더를 연결하거나 [로컬에서 Ollama](../../QUICKSTART.md#test-a-real-llm-local-ollama-end-to-end)를 실행하세요.
- **실행 중에도 작업 계속.** Web과 데스크톱에서는 후속 요청을 대기열에 넣거나 다음 턴을 스티어링하거나 별도의 `/btw` 질문을 할 수 있습니다. 지원되는 로컬 프로젝트에서는 Helpers가 병렬로 탐색하거나 서로 다른 파일을 편집할 수 있습니다.
- **백그라운드 명령 확인.** macOS 또는 Linux의 새 로컬 개발 세션에서는 Web 또는 패키지된 TUI에서 `/tasks`를 사용해 최근 출력을 읽거나 명령을 중지할 수 있습니다. v0.6.1-beta 계열은 여러 명령이 한꺼번에 출력을 생성할 때 바이트가 누락될 수 있는 버그를 수정했습니다.
- **중단한 지점에서 이어서 하기.** macOS에서는 App에서 대화를 닫고 TUI에서 계속할 수 있습니다. Windows에서는 데스크톱, TUI, Headless, CLI 세션이 비공개 리비전 6 체크아웃 저장소를 공유합니다. 세션을 복원해도 도구 호출이 다시 재생되지 않습니다.
- **애플리케이션 또는 독립 클라이언트 연결.** [Python, Rust, TypeScript SDK](../../extensions/README.md)는 운영자 베어러나 승인 채널을 받지 않고 범위 지정 권한 부여, 관찰, 영수증을 사용합니다. Task 26 peer-v2 계약과 참조 호스트는 Task 27 프로덕션 호스트까지 실험적으로 남아 있습니다. [확장](#확장)을 참조하세요.
- **작업 자동화.** `nxa run "Explain HTTP 429"`로 [도구 없는 프롬프트](../../QUICKSTART.md#run-one-prompt-from-the-command-line)를 보내거나, [Python](../../extensions/sdk/python/README.md), [Rust](../../extensions/sdk/rust/README.md) 또는 [TypeScript](../../extensions/sdk/typescript/README.md)에서 Headless 세션을 구동하세요.

## 시작하기

**업그레이드하시나요?** 0.7 베타는 [v0.7.0-beta.0 릴리스 노트](../releases/v0.7.0-beta.0.md)를, GitHub Latest 채널은 [v0.6.1-beta 릴리스 노트](../releases/v0.6.1-beta.md)를 읽으세요. 기존 리비전 6 세션, 구성, 플러그인 권한은 v0.6.0-beta에서 호환됩니다. 오래되었거나 혼합된, 또는 `.migration.json`으로 표시된 세션 저장소는 수정 없이 거부됩니다. [기존 저장소를 백업하고 새로 시작하세요](../contracts/04-session-store.md#clean-cut-reset-downgrade-and-deletion). 현재 저장소는 이전 스냅샷을 가져오거나 변환하지 않으며, 거부해도 기존 파일은 그대로 유지됩니다. 0.7 베타 계열은 프리릴리스로 남아 있으며, 그 추출, 호환성, 마이그레이션 기록은 [26M 릴리스 기록](../tasks/evidence/26m-release.md)과 [기능 매트릭스](../tasks/evidence/26m-capability-matrix.md)에 있습니다.

**터미널 · macOS Apple Silicon / Linux x86_64**

```sh
curl -fsSL https://raw.githubusercontent.com/immane/nxa/main/scripts/get.sh | sh
```

**Windows x64 · PowerShell**

```powershell
irm https://raw.githubusercontent.com/immane/nxa/main/scripts/get.ps1 | iex
```

설치 프로그램은 GitHub Latest에서 최신 비프리릴리스 터미널 에셋(현재 `v0.6.1-beta`)을 가져오고 SHA-256 체크섬을 검증합니다. `v0.7.0-beta.0`은 프리릴리스로 표시되어 있으므로 터미널 에셋을 릴리스 페이지에서 명시적으로 다운로드하거나 Homebrew로 설치하세요. macOS와 Linux에서 설치 프로그램은 `nxa`를 `~/.local/bin`에 설치합니다. TUI를 시작하기 전에 서버의 프로젝트 카탈로그에 프로젝트 폴더를 등록하거나 [`tui.json`에서 기본 워크스페이스를 매핑](../../QUICKSTART.md#tui-shared-and-local-saved-sessions)하세요. TUI가 공유 기록을 열려면 이 매핑이 필요합니다.

프로젝트에서 `nxa`를 실행하고 **Free (Auto)**를 선택하거나 프로바이더에 연결한 다음, *“이 프로젝트가 어떻게 시작되는지 추적하고 테스트를 추가할 위치를 알려 줘.”*를 시도해 보세요. 프로바이더를 추가하려면 `:connect` 또는 `/connect`를, 모델을 전환하려면 `:model`을 사용하세요. `nxa sessions list`로 저장된 세션을 볼 수 있습니다(Windows에서는 `.\nxa-cli.exe sessions list --project <checkout> --json`을 사용하세요). Windows에서는 TUI와 데스크톱이 비공개 리비전 6 체크아웃 저장소를 사용합니다. 오래되었거나, 혼합되었거나, 지원되지 않는 스냅샷 레이아웃은 수정 없이 거부되며 백업 후 초기화할 수 있습니다.

[설치 프로그램 세부 정보 및 베타 폴백](../../QUICKSTART.md#install-the-terminal) ·
[소스에서 빌드](../../QUICKSTART.md#start-from-source)

### 패키지 및 수동 다운로드

`0.7` 베타 패키지 매트릭스는 전체 데스크톱 App, server+web+tui 터미널/브라우저 패키지, minimal CLI/headless/Server API 패키지를 구분합니다. 엄격한 `< 1,474,560`바이트 플로피 게이트는 macOS Full DMG에만 적용되며, minimal과 server+web+tui는 게이트 없이 측정됩니다. `0.7.0-beta.0` 아티팩트는 [릴리스 페이지](https://github.com/immane/nxa/releases/tag/v0.7.0-beta.0)에 게시되었고 Homebrew formula는 `immane/tap`에 게시되었습니다. 0.7 릴리스는 프리릴리스이므로 GitHub Latest는 `v0.6.1-beta`로 남아 있습니다.

| 플랫폼 | 패키지 | 내용 | 시작 |
| --- | --- | --- | --- |
| macOS, Apple Silicon | **Full** `.dmg` | App, 내장 Web, Server, TUI, CLI 및 Headless | `nxa.app`을 Applications로 드래그하세요. 터미널에서 사용하려면 `/Applications/nxa.app/Contents/Resources/nxa tui`를 실행하세요. |
| macOS, Apple Silicon | **server+web+tui** `.tar.gz` / Homebrew `nxa` | CLI, Headless, Server, 내장 Web, TUI. 데스크톱 App 없음 | 압축을 풀고 `python3 install.py "$HOME/.local/bin"`을 실행하세요. [tap](https://github.com/immane/homebrew-tap)에서: `brew install immane/tap/nxa`. |
| macOS, Apple Silicon | **minimal** `.tar.gz` / Homebrew `nxa-runtime` | CLI, `headless --stdio`, Server API. TUI/Web/App 비활성화 | 압축을 풀고 `python3 install.py "$HOME/.local/bin"`을 실행하세요. [tap](https://github.com/immane/homebrew-tap)에서: `brew install immane/tap/nxa-runtime`. |
| Linux, x86_64 | **minimal** / **server+web+tui** `.tar.gz` | 데스크톱 App 없이 동일한 minimal 및 server+web+tui 구분 | 압축을 풀고 `python3 install.py "$HOME/.local/bin"`을 실행하세요. 터미널 또는 Server용으로 `nxa`를 시작하세요. |
| Windows 11, x64 | **minimal** `.tar.gz` | CLI, Headless, Server API(`nxa-cli.exe`) | 압축을 풀고 CLI/Headless/Server용으로 `.\nxa-cli.exe`를 실행하세요. TUI/Web/App은 비활성화됩니다. |
| Windows 11, x64 | **Full** `.zip` | 데스크톱 App(`nxa.exe`) 및 WebView2/MXC가 포함된 콘솔/백엔드(`nxa-cli.exe`) | ZIP의 압축을 풀고 `.\nxa-cli.exe tui`를 실행하거나 데스크톱 베타용 `nxa.exe`를 여세요. |
| i686 WebVM | `nxa-i686-linux-musl` | 브라우저 게스트 바이너리. Task 26으로 변경되지 않음 | [Playground](#playground-사용해-보기)에서 사용. 네이티브 설치 없음. |

Homebrew formula `nxa`와 `nxa-runtime`은 모두 실행 파일 `nxa`를 설치하고 상호 충돌을 선언하므로 하나만 설치하세요. Windows 베타 데스크톱 런처에는 WebView2와 별도로 게시된 고정 버전의 [MXC 구성 요소](../../packaging/windows/README.md)(`mxc-component-v1.1.0`)가 필요합니다. 터미널은 MXC 없이 실행됩니다. macOS 베타 패키지는 임시(ad-hoc) 서명되어 있습니다. Homebrew와 `curl` 다운로드는 격리되지 않아 Gatekeeper 프롬프트 없이 실행됩니다. 반면 브라우저에서 다운로드한 DMG 또는 `.tar.gz`는 격리되며 명시적인 "Open Anyway"(그대로 열기)가 필요할 수 있습니다. Developer ID 서명과 공증은 향후 안정적인 릴리스 작업으로 남아 있습니다.

### 로컬에서 Web 클라이언트 실행

`nxa server`(Windows ZIP에서는 `.\nxa-cli.exe server`)를 실행하고 [http://127.0.0.1:8471/](http://127.0.0.1:8471/)을 열어 인터페이스를 살펴보세요. 서버에는 Web 클라이언트가 포함되어 있습니다. 기본적으로 워크스페이스 도구와 프로젝트 카탈로그는 꺼져 있습니다(`--tools none`). 제거된 `--tools fake`는 `--tools none`을 사용하라는 안내와 함께 거부됩니다. macOS와 Linux에서 `--tools real`을 사용하면 로컬 도구는 기본적으로 Development이며 `--permission-mode strict|development|unrestricted`를 받습니다. Unrestricted는 운영자만 선택할 수 있으며, 샌드박스가 없는 경우 Strict 또는 Development에서 네이티브 실행으로 폴백하지 않습니다. Linux와 macOS에서 `--tools real`과 필수 인증 토큰으로 시작된 독립 실행형 `nxa server`는 도구 루트가 선택되지 않은 경우 현재 디렉터리 대신 `~/nxa-workspace`를 기본 워크스페이스로 생성하거나 재사용합니다. 명시적 `--tools-root`는 `defaults.launch.tools_root`를 재정의하며, 사용할 수 없는 명시적 루트는 폴백 없이 시작을 실패시킵니다. 현재 디렉터리가 필요한 호출자는 `--tools-root "$PWD"`를 전달해야 합니다. TUI/Headless, WebVM, 컨테이너 명시적 권한 부여, 독립 실행형 Windows 베타는 기존 제약을 유지합니다. 데스크톱 앱은 선택한 시작 디렉터리를 재사용합니다. 이 기본 워크스페이스 동작은 공개된 `0.7.0-beta.0` 베타의 일부입니다.

**Free (Auto)**를 포함해 대화하려면 `NXA_SERVER_TOKEN`을 무작위 64자리 16진수 토큰으로 설정하세요. `nxa server --auth-token-env NXA_SERVER_TOKEN` 명령으로 시작하고 **Settings**에서 동일한 토큰을 입력하세요. 이는 모델 프로바이더가 아니라 로컬 서버에 브라우저를 인증합니다. 구성된 모델이 있으면 클라이언트는 실제 워크스페이스를 직접 엽니다. 구성된 모델이 없으면 동의 게이트가 적용된 Free (Auto)를 계속 사용할 수 있는 상태에서 프로바이더 설정을 열며, 시뮬레이션된 대화를 시작하지 않습니다. 프로젝트 도구와 권한은 [Web 설정](../design/14-web-client.md)을 참조하세요.

## 아키텍처

패키지화된 터미널은 stdio를 통해 비공개 Headless 자식 프로세스와 통신합니다. 브라우저와 데스크톱 앱은 루프백 HTTP/SSE 서버를 사용합니다. 두 경로 모두 `nxa-bootstrap`을 사용해 동일한 런타임을 조립하며, 이 런타임이 실행, 어드미션, 권한, 인간 승인, 자격 증명, 워크스페이스 격리, 예산, 취소, 내구성 있는 일관성을 소유합니다. 런타임은 확장 레지스트리가 아니라 인증된 피어와 범위 지정 요청을 인식하며, 외부 피어는 운영자 베어러, 인간 승인 채널 또는 무제한 비공개 파이프를 절대 받지 않습니다. [전송 계층이 하나의 엔진을 공유하는 방식](../tasks/17-shared-engine-bootstrap.md) · [Task 26 확장 경계](../tasks/26-final-core-boundary-and-freeze.md)

```mermaid
flowchart TB
    TUI["TUI<br/>터미널 표시"]
    Web["Web / 데스크톱 앱<br/>브라우저 또는 시스템 웹뷰"]
    CLI["CLI / 원샷"]

    subgraph Transports["전송 어댑터"]
        Headless["Headless stdio 어댑터<br/>비공개 파이프 + nxa-wire 프레임"]
        Server["Server HTTP/SSE 어댑터<br/>루프백, 인증, 정적 Web 에셋"]
    end

    Bootstrap["nxa-bootstrap<br/>구성, 자격 증명, 도구, 정책, 저장소"]
    Core["도메인 코어<br/>타입, 전이, 계약"]
    Runtime["에이전트 런타임<br/>어드미션, 실행, 예산, 취소"]
    Modes["실행 정책<br/>Development 샌드박스 · Strict 승인<br/>운영자 전용 Unrestricted(외부 VM)"]
    Context["컨텍스트 엔진: nxa-context<br/>추정, 안전한 축소, 메모리 투영"]
    Provider["프로바이더 어댑터<br/>프로토콜 및 직접/릴레이 라우팅"]
    Tools["도구 실행 어댑터"]
    Container["컨테이너 환경 크레이트<br/>명시적 기능 빌드<br/>0.7 베타 기본 패키지에서 제외"]
    Store["nxa-session<br/>TUI 기본값, 서버 옵트인"]
    Builtin["내장 Rust 코딩 도구"]
    Bridge["명령 플러그인 어댑터<br/>매니페스트 + 샌드박스화된 런타임"]
    Plugins["사용자 설치 로컬 명령<br/>검사, LSP, MCP 브리지"]
    Client["SDK / 독립 클라이언트 / 참조 피어<br/>Python · Rust · TypeScript · 테스트 호스트"]
    Boundary["nxa-extensions 경계<br/>범위 지정 권한 부여, 관찰, 콜백, 영수증<br/>베어러, 승인 채널, 무제한 파이프 없음"]

    TUI <-->|명령 / 이벤트| Headless
    CLI -->|원샷| Bootstrap
    TUI -. "인프로세스 개발 백엔드" .-> Bootstrap
    Web <-->|HTTP + SSE| Server
    Headless --> Bootstrap
    Server --> Bootstrap
    Bootstrap -->|세션 조립| Runtime
    Bootstrap -. "명시적 컨테이너 구성" .-> Container
    Bootstrap -->|"선택된 저장소 열기"| Store
    Core --- Runtime
    Runtime --> Context
    Context --> Core
    Runtime --> Modes
    Modes --> Tools
    Runtime <-->|프로바이더 포트| Provider
    Runtime <-->|"도구 포트 + 디스패치/전달 검사"| Tools
    Container -. "파일 및 명령 실행기" .-> Tools
    Runtime <-->|저장소 포트| Store
    Tools -->|직접 호출| Builtin
    Tools --> Bridge
    Bridge -->|"제한된 argv 또는 stdin"| Plugins
    Client -. "비공개 stdio 자식 프로세스 + SDK" .-> Headless
    Client -. "범위 지정 HTTP/SSE(옵트인)" .-> Server
    Client -. "peer-v2 Unix 전송 검사" .-> Boundary
    Server -. "호스트 설치 어댑터<br/>기본적으로 비활성화" .-> Boundary
    Boundary -. "범위 지정 호스트 작업<br/>디스패치/전달 시 재검사" .-> Runtime
```

<details>
<summary>컨테이너 토폴로지</summary>

로컬 실행이 기본입니다. 기본 `0.7` 베타 패키지는 Container 기능을 제외합니다. 명시적 소스 빌드에서는 여전히 `container`를 활성화할 수 있으며, 지원되는 배포는 Task 29에서 복원할 계획입니다. 다이어그램은 이 통합된 명시적 빌드 경로를 보여 줍니다. [실험적인 컴패니언](../../extensions/apps/container/README.md#local-container-backend-companion)에는 일치하는 호스트 빌드와 명시적 백엔드 경로가 필요합니다. 해당 백엔드를 사용할 수 없으면 nxa는 명령을 로컬에서 실행하지 않고 중지합니다.

```mermaid
flowchart LR
    Runtime["Bootstrap / 런타임<br/>로컬 또는 옵트인 컨테이너 도구"]
    ContainerTools["기능 게이트 컨테이너 어댑터<br/>파일 도구 + host_exec"]
    Session["일회용 또는 관리형 할당<br/>실행 리스, Plan / Build, 격리"]
    Transport["제한된 Docker CLI 전송"]
    Owner["소유자 전용 상태 기록<br/>잔여물 발생 시 페일 클로즈"]
    Daemon["로컬 Docker Engine<br/>또는 Docker Desktop VM"]
    Gateway["게이트웨이 컨테이너<br/>nftables + DNS"]
    Workload["Build 또는 Plan 워크로드 컨테이너<br/>키퍼 + 워커"]
    Workspace["선택된 호스트 프로젝트<br/>기본 + 명시적 추가 마운트"]

    Runtime -->|"명시적 컨테이너 선택"| ContainerTools
    ContainerTools <--> Session
    Session --> Transport
    Session --> Owner
    Transport <--> Daemon
    Daemon --> Gateway
    Daemon --> Workload
    Workload -. "네트워크 네임스페이스 공유" .-> Gateway
    Workspace -->|"읽기 전용 또는 읽기/쓰기 바인드"| Workload
```

</details>

<details>
<summary>에이전트 실행 시퀀스</summary>

이 시퀀스는 영속성이 활성화된 경우를 보여주며, 최종 체크포인트가 충돌 후 재개 가능한 실행을 의미하지는 않습니다.

```mermaid
sequenceDiagram
    autonumber
    participant UI as 프론트엔드
    participant Runtime
    participant Provider
    participant Tool
    participant Peer as 선택적 피어 / 확장
    participant Store as 세션 저장소

    UI->>Runtime: 작업 제출
    Runtime->>Runtime: 실효 권한 모드 및 프로필 확인
    Runtime-->>UI: RunStarted

    loop 제한 내 모델/도구 주기
        Runtime->>Provider: 제한된 턴 요청
        loop 스트림 프래그먼트
            Provider-->>Runtime: 정규화된 델타
            Runtime-->>UI: 배치된 텍스트 / 미리보기
        end
        Provider-->>Runtime: 턴 완료

        opt 턴 완료 시 도구 요청
            loop 선언된 순서대로 각 호출 처리
                Runtime->>Runtime: 모드, 범위, 권한 및 디스패치 검증
                opt 외부 결정 프로바이더 구성됨
                    Runtime-->>Peer: 범위 지정 요청 또는 관찰
                    Peer-->>Runtime: 형식화된 응답, 거부 또는 거절
                end
                opt 승인 필요
                    Runtime-->>UI: ApprovalRequired
                    UI->>Runtime: 정확한 호출 승인
                end
                opt 영속적 부작용 호출
                    Runtime->>Store: 작업 의도 기록
                    Store-->>Runtime: 내구성 확인
                end
                Runtime->>Runtime: 전달 시 권한 재검사
                Runtime->>Tool: 범위 지정 호출 실행
                Tool-->>Runtime: 결과 및 효과 상태
                Runtime->>Store: 턴 및 결과 기록
                Runtime-->>UI: ToolFinished
            end
        end
    end

    Runtime->>Store: 최종 체크포인트 저장
    Store-->>Runtime: 영속성 상태
    Runtime-->>UI: RunFinished
```

</details>

### 확장

- **nxa에 도구 추가.** Web 또는 데스크톱의 **Settings → Plugins**에서 로컬 명령 매니페스트를 가져오세요. [선택적 플러그인](../../plugins/README.md)은 Git 리뷰, 프로젝트 검사, 문서 조회, LSP 탐색, 선택한 stdio MCP 도구로의 브리지를 추가합니다. 각 호출은 실효 권한 모드와 정확한 호출 승인 정책을 따릅니다. [플러그인 가이드](../design/04-tool-plugins.md)
- **nxa를 중심으로 애플리케이션 구축.** [Python, Rust, TypeScript SDK](../../extensions/README.md)는 비공개 Headless 자식 프로세스 세션과 옵트인 [범위 지정 HTTP/SSE 제어](../contracts/07-extension-control.md)에 공유 [프로토콜](../../extensions/protocol/)을 사용합니다. 신뢰할 수 있는 호스트는 범위 지정 권한 부여, 관찰, 콜백, 영수증을 적용하며 운영자 베어러, 자격 증명, 권한, 인간 승인 채널을 보유합니다. Task 26은 peer-v2 협상 계약([계약](../contracts/08-peer-negotiation.md), [스키마](../../extensions/protocol/peer-v2.schema.json))과 최소한의 아웃오브프로세스 [참조 호스트](../../extensions/reference-host/README.md)가 실행하는 실험적 Unix 전송 검사(`nxa headless --peer-stdio` / `nxa server --peer-runtime`)를 추가합니다. 이는 테스트 호스트이며 Task 27 프로덕션 호스트가 아닙니다. 코어는 확장 레지스트리가 아니라 인증된 범위 지정 피어를 인식하며, 무제한 비공개 파이프를 절대 노출하지 않습니다.
- **독립 실행형 앱 사용해 보기.** [Goal](../../extensions/apps/goal/README.md)은 모델이 테스트를 선택하도록 요청하고 해당 선택이 지정된 레이블을 모두 포함하는지 검증합니다. 테스트는 실행하지 않습니다. 실험적인 [Goal 1.0.0 패키지](../../extensions/apps/goal/README.md#independent-local-distribution-experimental)는 nxa와 독립적으로 설치하거나 롤백할 수 있습니다. macOS 또는 Linux에서 Node.js 22.18.0 이상이 필요합니다.

애플리케이션 수준 확장 제어는 여전히 실험적이며 옵트인입니다. 기본 `0.7` 베타 패키지는 Container를 제외하고 프로덕션 Extension Host를 포함하지 않습니다. [Task 27](../tasks/27-external-extension-host-and-ecosystem.md)이 프로덕션 호스트와 패키지를 제공하고, [Task 29](../tasks/29-external-feature-parity.md)가 외부화된 자사 기능을 복원합니다.

## 안전과 신뢰

서버는 루프백에 바인딩됩니다. 구성된 프로바이더와 실제 도구에는 인증이 필요합니다. 로컬 명령은 선택한 권한 모드를 따릅니다. Development는 필수 OS 샌드박스(macOS에서는 `sandbox-exec`, Linux에서는 `bwrap`)를 사용하며 범위 밖 파일 접근 전에 확인합니다. Strict는 변경과 명령에 호출별 확인을 추가합니다. Unrestricted는 외부 VM이 격리를 제공하는 환경을 위한 운영자 전용 네이티브 실행입니다. 샌드박스 지원이 없거나 모드를 사용할 수 없으면 페일 클로즈하며, 제한된 모드를 Unrestricted로 다운그레이드하지 않습니다. 도구 네트워킹은 기본적으로 켜져 있으며 프로바이더 접근과 독립적으로 비활성화할 수 있습니다. 취소는 변경 사항을 되돌리지 않습니다. 외부 피어와 확장은 인증되고 범위가 지정되며 옵트인이고, 운영자 베어러, 승인 채널 또는 무제한 비공개 파이프를 절대 받지 않습니다. 기본 `0.7` 베타 패키지는 Container를 제외하며, 명시적 Container 빌드는 실험적으로 남아 있습니다. [보안](../../SECURITY.md) · [보안 설계](../design/06-security.md)

## 프로젝트 상태

**v0.7.0-beta.0 공개됨(Task 26 베타/프리릴리스).** Task 26은 26M까지 완료되었습니다. `0.7` 계열은 베타/프리릴리스로 남아 있으며, 안정적인 `0.7.0` 릴리스는 계획되어 있지 않습니다. 이 계열은 로컬 권한 모델(Strict, Development, 운영자 선택 Unrestricted), 참조 호스트를 갖춘 코어/확장 경계 및 peer-v2 계약, 그리고 0.7 베타 패키지 매트릭스(macOS Full DMG와 `immane/tap`의 Homebrew formula가 있는 minimal/server+web+tui 패키지, Linux minimal/server+web+tui `.tar.gz`, Windows minimal `.tar.gz`와 Full 포터블 ZIP, 변경 없는 i686 WebVM. Container는 Task 29까지 기본 패키지에서 제외)를 동결합니다. GitHub Latest는 기본 설치 프로그램을 위해 `v0.6.1-beta`(비프리릴리스)로 남아 있으며, `v0.7.0-beta.0`은 명시적인 프리릴리스 다운로드 및 Homebrew 설치입니다. 애플리케이션 수준 확장 제어는 여전히 실험적이며 옵트인입니다. 프로덕션 호스트와 자사 패키지는 Task 27 이후에 속하며, Windows 동등성은 Task 26W로 인계되었습니다. [Task 26 상태](../tasks/26-final-core-boundary-and-freeze.md), [26M 릴리스 기록](../tasks/evidence/26m-release.md), [기능 매트릭스](../tasks/evidence/26m-capability-matrix.md), [최신 게시 릴리스 노트](../releases/v0.7.0-beta.0.md), [기여 가이드](../../CONTRIBUTING.md)를 참조하세요.

### 테스트와 증거

[테스트 가이드](../testing.md) · [성능 측정](../measurements.md) ·
[SWE-bench 실행 기록](../research/agent-benchmarks.md) ·
[16K 컨텍스트 실험](../tasks/10-small-context-optimization.md#2-evidence-and-limits-of-the-existing-experiments)

### 비전

확장되는 트랜스크립트를 계속 재생하지 않고도 모델에 필요한 증거를 제공하면서 실행 코어를 작게 유지합니다. 컨텍스트 추정과 압축은 구현되어 있으며, [Semantic IR 및 컴파일러에서 영감을 받은 메모리](../research/task-context-compiler.md)는 연구 단계로 남아 있습니다.

## 라이선스

[MIT](../../LICENSE) · Copyright (c) 2026 Lam K.

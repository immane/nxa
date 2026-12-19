<p align="center" role="img" aria-label="nxa">
  <samp>
    🟩&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;████████&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;████████&nbsp;&nbsp;<br />
    &nbsp;&nbsp;&nbsp;🟩&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██<br />
    &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;🟩&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;████████<br />
    &nbsp;&nbsp;&nbsp;🟩&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██<br />
    🟩&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;████████
  </samp>
</p>

<p align="center">
  <strong>Nano eXecution Agent</strong><br />
  <em>설계부터 작게.</em>
</p>

<p align="center">
  <img src="../icons/nxa-floppy.svg" alt="1.44 MB 라벨이 붙은 nxa 플로피 디스크" width="216" /><br />
  <strong>Mac 다운로드 하나, 실행 방법 다섯 가지.</strong><br />
  <sub>App · Web · Server · CLI · TUI</sub>
</p>

<p align="center">
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg" alt="라이선스: MIT" /></a>
  <a href="../tasks/08-architecture-migration.md"><img src="https://img.shields.io/badge/Stage-0.5.1--beta.2-orange.svg" alt="단계: 베타" /></a>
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

하나의 Rust 런타임이 네이티브 터미널, 내장 Web 클라이언트, 그리고 macOS와 Windows용 네이티브 데스크톱 런처를 구동합니다. 모델 응답을 스트리밍하고, 로컬 프로젝트에서 작업하며, 별도의 프런트엔드 빌드 없이 저장된 대화를 이어갈 수 있습니다.

[다운로드](https://github.com/immane/nxa/releases) · [빠른 시작](../../QUICKSTART.md) · [문서](../index.md) · [테스트](../testing.md)

**터미널 · macOS Apple Silicon / Linux x86_64**

```sh
curl -fsSL https://raw.githubusercontent.com/immane/nxa/main/scripts/get.sh | sh
```

**Windows x64 · PowerShell**

```powershell
irm https://raw.githubusercontent.com/immane/nxa/main/scripts/get.ps1 | iex
```

프로젝트에서 `nxa`를 실행하세요. [Free (Auto)](../../QUICKSTART.md#free-auto)를 선택하면 API 키 없이 온라인 모델을 사용할 수 있습니다. 컨텍스트는 Vireonix 또는 OVHcloud로 전송되며 Vireonix는 이를 학습에 사용할 수 있습니다. 직접 프로바이더를 선택하려면 API 키를 붙여 넣고 Enter를 누릅니다. 로컬 Ollama는 키가 필요 없습니다. 다른 프로바이더를 추가하려면 `/connect`를, 모델을 전환하려면 `:model`을 사용하세요. [설치 프로그램 세부 정보 및 베타 폴백](../../QUICKSTART.md#install-the-terminal).

> Git 리뷰, 프로젝트 검사, 문서 가져오기, 다국어 코드 탐색, MCP 브리지를 위한 선택적 독립형 명령 도구는 [`plugins/`](../../plugins/README.md)에 있습니다. 실험적인 애플리케이션 수준 확장 지원, Goal 참조 호스트, TypeScript/Python SDK는 [`extensions/`](../../extensions/README.md)에 있습니다.

## 실제 동작 보기

<p align="center">
  <img src="../images/demo.gif" alt="nxa 터미널 데모" width="45%" /> &nbsp; <img src="../images/tui.png" alt="nxa 터미널 데모" width="45%" />
  <br />
  <strong>터미널</strong> — 코딩과 변경 사항 리뷰를 위한 키보드 우선 워크스페이스.
</p>

<p align="center">
  <img src="../images/web.png" alt="nxa 내장 웹 클라이언트" width="45%" /> &nbsp; <img src="../images/appearance.png" alt="nxa 내장 웹 클라이언트" width="45%" />
  <br />
  <strong>Web &amp; 데스크톱</strong> — 프로젝트, 대화, 설정을 위한 시각적 워크스페이스.
</p>

## 빠르고 작게

| 측정 항목 | 결과 |
| --- | --- |
| 워밍 상태의 TUI 실행부터 컴포저 입력 응답까지의 중앙값 | macOS arm64 **32.3 ms** · Linux x86_64 **12.4 ms** |
| 로컬 통합 macOS arm64 빌드 | APP / WEB / SERVER / CLI / TUI를 포함한 **1,426,561바이트**(약 1.36 MiB) DMG |

시작 수치는 참조 호스트당 30회 실행에서 나온 값이며 모델 지연 시간은 제외됩니다. macOS의 최초 실행 보안 스캔은 별도로 보고됩니다. DMG 크기는 로컬 측정값이며 모든 릴리스 빌드를 보장하지는 않습니다.
[시작 증거](../tasks/04-m0-gates.md) · [패키지 크기 및 호환성 측정](../measurements.md)

## 할 수 있는 일

- **모델 연결.** Chat Completions, OpenAI Responses 또는 Anthropic Messages로 스트리밍합니다. Web 프리셋에는 OpenCode Go, DeepSeek, OpenAI, Ollama, Anthropic, OpenRouter가 포함됩니다.
- **프로젝트에서 작업.** 파일을 읽고, 검색하고, 편집하며, 샌드박스화된 로컬 명령을 실행합니다. 조사에는 읽기 전용 Plan 모드로 전환하세요.
- **대화 유지.** TUI 또는 서버 영속성이 활성화된 Web/데스크톱에서 저장된 기록을 복원합니다. 기록을 복원해도 실행이 재개되거나 도구 호출이 재생되지 않습니다.
- **에이전트가 실행되는 동안 계속 작업.** Web/데스크톱에서는 프롬프트를 대기열에 넣고, 다음 안전한 모델 요청 경계에서 방향을 조정(스티어)하거나, 독립적인 `/btw` 질문을 할 수 있습니다. 자격을 갖춘 로컬 Web/데스크톱 Build 세션은 읽기 전용 탐색과, 기본적으로 호스트가 소유권을 강제하는 서로 겹치지 않는 파일을 패치하는 Edit Helpers에 작업을 위임할 수 있습니다. TUI는 읽기 전용 도우미 결과를 명시적으로 수집합니다.
- **로컬 도구로 확장.** Web과 데스크톱은 Settings → Plugins에서 로컬 명령의 JSON 매니페스트를 가져올 수 있습니다. 활성화된 도구는 기존 프로젝트 샌드박스에서 실행되며, 호출은 기본적으로 승인이 필요하고, 세션 기반 도구는 하나의 작업 또는 현재 세션에 대해 승인할 수 있습니다.
- **코드 탐색과 MCP 도구 추가.** 선택적 Node.js 도구는 Git 리뷰, 프로젝트 검사, 문서 가져오기, 다국어 LSP 탐색, 그리고 선택한 stdio MCP 도구를 위한 브리지(일회성 또는 세션 기반)를 추가합니다. 이 도구들은 번들로 포함되거나 자동으로 로드되지 않습니다.
- **신뢰할 수 있는 애플리케이션에 nxa 내장.** 호스트가 설치하는 옵트인 확장 제어 플레인(`nxa-extensions`와 옵트인 Server HTTP/SSE 어댑터)은 불투명한 프로젝트/모델 바인딩된 권한 부여, 제한된 영수증, 스냅샷, queue/steer/cancel, 명시적 복원, 투영된 이벤트 관찰을 제공합니다. 기본적으로 비활성화되어 있으며 모델 대상 도구가 아니고 승인 표면을 노출하지 않습니다.
- **필요할 때 컨테이너 사용.** 컨테이너 실행은 옵트인이며 실험적입니다. 로컬 실행이 기본값입니다.

## 시작하기

수동 설치의 경우 [GitHub Releases](https://github.com/immane/nxa/releases)에서 패키지를 선택하세요.
세 패키지 모두 터미널, 내장 Web을 포함한 Server, Headless를 포함합니다.

| 플랫폼 | 다운로드 | 시작 |
| --- | --- | --- |
| macOS, Apple Silicon | `.dmg` | `nxa.app`을 Applications 폴더로 드래그하세요. 터미널에서 사용하려면 `/Applications/nxa.app/Contents/Resources/nxa tui`를 실행하세요. |
| Linux, x86_64 | `.tar.gz` | 압축을 풀고 `python3 install.py "$HOME/.local/bin"`를 실행한 다음 `nxa tui`를 실행하세요. 데스크톱 런처는 없습니다. |
| Windows 11, x64 | `.zip` | ZIP 전체를 압축 해제하세요. PowerShell에서 `.\nxa-cli.exe tui`를 실행하거나, [WebView2 및 MXC](../../packaging/windows/README.md)와 함께 데스크톱 베타용 `nxa.exe`를 여세요. |

**Windows 베타:** 새로 설치한 경우 터미널을 사용하세요. 데스크톱에 고정된 MXC 다운로드는 아직 게시되지 않았으므로, 데스크톱을 시작하려면 해당 구성 요소가 이미 검증되어 설치되어 있어야 합니다.

소스 아카이브와 패키지 SHA-256 해시는 릴리스 페이지에 나열되어 있습니다.
소스 빌드와 설정은 [빠른 시작](../../QUICKSTART.md)을 참조하세요. Unix에서는 `nxa config`로 프로바이더 및 모델 마법사를 엽니다. 브라우저 클라이언트를 사용하려면 `nxa server`(Windows: `.\nxa-cli.exe server`)를 실행하고 `http://127.0.0.1:8471/`을 여세요. 실제 프로젝트 도구에는 명시적 구성이 필요합니다. [Web 설정](../design/14-web-client.md)을 참조하세요.

## 아키텍처

하나의 엔진이 두 개의 전송 계층을 제공합니다. `nxa-bootstrap`은 구성, 자격 증명, 도구, 정책, 선택된 세션 저장소를 확인한 다음 세션을 조립하고 `nxa-runtime` 핸들을 반환합니다. 루프백 HTTP/SSE Server 어댑터는 브라우저와 데스크톱 앱을 제공합니다. 패키지된 TUI 빌드는 `nxa-wire`의 stdio 프로토콜을 통해 비공개 Headless 자식 프로세스를 구동합니다. 일반 Cargo 빌드는 개발용으로 인프로세스 백엔드를 유지합니다.

코어는 타입과 계약을 정의합니다. 런타임은 실행과 정책을 소유하며, 전송 계층, 프로바이더, 도구, 저장소는 좁은 인터페이스를 통해 연결됩니다. 선택적 `nxa-extensions` 크레이트는 전송 중립적인 확장 도메인을 소유합니다. 호스트가 발급한 범위 지정 권한 부여와 영수증, 제한된 이벤트 투영, 조정(reconciliation), 닫힌 프로토콜 헬퍼입니다. 해당 HTTP/SSE 어댑터는 Server 내에 격리되어 있으며 명시적 호스트 API를 통해서만 활성화됩니다. `nxa-headless`는 별도의 v1 stdio 프로필을 유지하며 해당 제어 플레인을 설치하지 않습니다. 현재 멀티콜 릴리스는 라이브 상태이며 도구가 없는 [`nxa run`](../../QUICKSTART.md#run-one-prompt-from-the-command-line)을 노출하지만 이전 패키지는 그렇지 않습니다. 이전 `nxa headless TASK` 진입점은 스크립트 기반 테스트 러너로 남아 있습니다. [공유 엔진 작업](../tasks/17-shared-engine-bootstrap.md)에 전송 계층 분리와 패키징 단계가 기록되어 있습니다.

```mermaid
flowchart TB
    TUI["TUI<br/>터미널 표시"]
    Web["Web / 데스크톱 앱<br/>브라우저 또는 시스템 웹뷰"]

    subgraph Transports["전송 어댑터"]
        Headless["Headless stdio 어댑터<br/>비공개 파이프 + nxa-wire 프레임"]
        Server["Server HTTP/SSE 어댑터<br/>루프백, 인증, 정적 Web 에셋"]
    end

    Bootstrap["nxa-bootstrap<br/>구성, 자격 증명, 도구, 정책, 저장소"]
    Core["도메인 코어<br/>타입, 전이, 계약"]
    Runtime["에이전트 런타임<br/>정책, 수명 주기, 취소"]
    Context["컨텍스트 엔진: nxa-context<br/>추정, 안전한 축소, 메모리 투영"]
    Provider["프로바이더 어댑터<br/>프로토콜 및 직접/릴레이 라우팅"]
    Tools["도구 실행 어댑터"]
    Container["컨테이너 환경 크레이트<br/>게이트웨이, 워커, 할당, 수명 주기"]
    Store["nxa-session<br/>TUI 기본값, 서버 옵트인"]
    Builtin["내장 Rust 코딩 도구"]
    Bridge["명령 플러그인 어댑터<br/>매니페스트 + 샌드박스화된 런타임"]
    Plugins["사용자 설치 로컬 명령<br/>검사, LSP, MCP 브리지"]
    App["선택적 애플리케이션 호스트 / SDK<br/>TypeScript 또는 Python, 비공개 자식 프로세스 또는 범위 지정 HTTP"]
    Extension["nxa-extensions<br/>범위 지정 권한 부여, 영수증, 관찰, 프로토콜"]

    TUI <-->|명령 / 이벤트| Headless
    TUI -. "인프로세스 개발 백엔드" .-> Bootstrap
    Web <-->|HTTP + SSE| Server
    Headless --> Bootstrap
    Server --> Bootstrap
    Bootstrap -->|세션 조립| Runtime
    Bootstrap -. "옵트인 컨테이너 구성" .-> Container
    Bootstrap -->|"선택된 저장소 열기"| Store
    Core --- Runtime
    Runtime --> Context
    Context --> Core
    Runtime <-->|프로바이더 포트| Provider
    Runtime <-->|도구 포트| Tools
    Container -. "파일 및 명령 실행기" .-> Tools
    Runtime <-->|저장소 포트| Store
    Tools -->|직접 호출| Builtin
    Tools --> Bridge
    Bridge -->|"제한된 argv 또는 stdin"| Plugins
    App -. "비공개 stdio 자식 프로세스 + SDK" .-> Headless
    App -. "범위 지정 HTTP/SSE" .-> Server
    Server -. "호스트 설치 어댑터<br/>기본적으로 비활성화" .-> Extension
    Extension -.-> Core
```

<details>
<summary>컨테이너 토폴로지</summary>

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
    participant Store as 세션 저장소

    UI->>Runtime: 작업 제출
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
                Runtime->>Runtime: 검증 및 권한 부여
                opt 승인 필요
                    Runtime-->>UI: ApprovalRequired
                    UI->>Runtime: 정확한 호출 승인
                end
                opt 영속적 부작용 호출
                    Runtime->>Store: 작업 의도 기록
                    Store-->>Runtime: 내구성 확인
                end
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

내장 도구는 인프로세스에서 실행되거나, 컨테이너 실행이 선택된 경우 워크로드 내부에서 실행됩니다. Web과 데스크톱은 **Settings → Plugins**에서 로컬 명령 도구 매니페스트를 가져올 수 있습니다. v2 매니페스트는 스키마 검증된 JSON을 표준 입력으로 받고, 플러그인은 비공개 `TMPDIR` 및 `HOME`으로 실행되며, macOS에서는 v2 플러그인에 읽기 전용 런타임 디렉터리 하나를 부여할 수 있습니다. 세션 기반 도구는 한 번, 해당 작업에 대해, 또는 현재 세션에 대해 승인할 수 있습니다. 권한 부여는 하나의 도구에 범위가 지정되며 기록에서 복원되지 않습니다.

[`plugins/`](../../plugins/README.md)의 선택적 Node.js 도구는 Git 리뷰, 프로젝트 검사, 문서 가져오기, 다국어 LSP 탐색, 선택한 stdio MCP 도구용 브리지를 추가합니다. 코어는 일반적인 MCP 지원을 구현하지 않으며 브라우저 코드 플러그인 API도 없습니다. 브라우저 자동화는 선택한 MCP 서비스를 통해 사용할 수 있습니다. [플러그인 가이드](../design/04-tool-plugins.md)를 참조하세요.

애플리케이션 수준 제어를 위해 [`extensions/`](../../extensions/README.md)는 공유된 언어 중립 프로토콜을 언어별 코드와 분리합니다:

- [`extensions/protocol/`](../../extensions/protocol/)은 리비전된 스키마와 적합성/와이어 픽스처를 보관합니다.
- [`extensions/typescript/`](../../extensions/typescript/README.md)은 TypeScript SDK, 참조 Goal 호스트 및 정책, 결정론적 코딩 증거/검증기 헬퍼, Node 테스트를 보관합니다.
- [`extensions/python/`](../../extensions/python/README.md)은 비공개 stdio 자식 세션과 범위 지정 HTTP/SSE를 위한 의존성 없는 `nxa_sdk` Python 패키지를 보관하며, 표준 라이브러리만 사용하는 테스트를 갖추고 있습니다.

실험적 `nxa-extensions` 크레이트는 호스트가 발급한 프로젝트/모델 바인딩 권한 부여, 제한된 영수증과 선택적 비공개 영속 원장, 이벤트 투영 및 조정, 닫힌 프로토콜 헬퍼를 위한 전송 중립적 도메인입니다. Server는 옵트인 HTTP/SSE 어댑터만 소유하며 명시적 호스트 API를 통해 활성화됩니다. 기본적으로 비활성화되어 있고 CLI, 구성 또는 모델 도구 활성화 경로가 없으며 승인 표면을 노출하지 않습니다. `nxa-headless`는 별도의 v1 stdio 프로필을 유지합니다. 권한 부여와 토큰은 메모리에만 남습니다. 신뢰할 수 있는 호스트는 제한된 영수증과 생성 바닥(generation floors)을 위해 비공개 영속 원장을 선택적으로 열 수 있습니다. 테스트된 작업은 세션 생성/복원, 읽기 전용 제출, queue/steer/cancel, 스냅샷, 투영된 관찰을 포함합니다.

Goal 예제는 명시적으로 검토된 복구와 컨텍스트 회전을 갖춘 비공개 읽기 전용 Headless 자식 프로세스 위에서 신뢰할 수 있는 로컬 포그라운드 코드로 실행됩니다. 이는 샌드박스나 번들 구성 요소가 아니며, 매니페스트/증거 헬퍼는 자동 서드파티 로더가 아닌 테스트로 뒷받침되는 빌딩 블록입니다. [확장성 설계](../design/17-extensibility.md), [제어 계약](../contracts/07-extension-control.md), [작업 기록](../tasks/20-extensibility.md)을 참조하세요.

## 테스트와 증거

- **CI:** macOS와 Ubuntu의 워크스페이스 테스트와 포맷, Clippy, 문서, 오프라인 벤치마크 도구 검사.
- **별도 검사:** Web 회귀 테스트, Node 명령 플러그인 및 TypeScript 확장 테스트, Python SDK 테스트, 오프라인 릴리스 패키징 테스트, macOS 런처 스모크 테스트. 프로비저닝된 환경이 필요한 Docker 검사는 옵트인입니다. [테스트 가이드](../testing.md)를 참조하세요.
- **측정된 워크로드:** [M0 참조 증거](../tasks/04-m0-gates.md), [SWE-bench 실행 기록](../research/agent-benchmarks.md), [16K 컨텍스트 실험](../tasks/10-small-context-optimization.md#2-evidence-and-limits-of-the-existing-experiments). 이는 범위가 한정된 결과이며 전체 성공률이 아닙니다.

## 안전과 신뢰

서버는 루프백에 바인딩됩니다. 구성된 프로바이더와 실제 도구는 인증이 필요하며, 로컬 명령 실행에는 OS 샌드박스가 필요합니다. 개발 모드에서는 프로젝트/임시 작업이 허용되고 외부 접근 전에 확인을 요구합니다. `--strict-tools`는 변경과 명령도 추가로 확인합니다. 플러그인 작업 및 세션 승인은 메모리에 있으며 하나의 도구에 범위가 지정되고 기록에서 절대 복원되지 않습니다. 애플리케이션 수준 확장 제어는 호스트가 설치하는 옵트인 방식입니다. 권한 부여는 불투명하고 프로젝트/모델에 바인딩되며 만료되고, 디스패치와 전달 전에 다시 확인됩니다. 이벤트, 모델 텍스트, 관찰은 확장을 설치하거나 권한을 승격할 수 없으며, 확장 승인 표면도 없습니다. Goal 호스트는 신뢰할 수 있는 운영자 측 코드이며 적대적 코드 샌드박스가 아닙니다. 도구 네트워킹은 기본적으로 켜져 있으며 프로바이더 접근과 독립적으로 비활성화할 수 있습니다. 취소는 롤백이 아니며 실험적 컨테이너 실행은 승인된 격리 경계가 아닙니다. [보안](../../SECURITY.md)과 [보안 설계](../design/06-security.md)를 참조하세요.

## 프로젝트 상태

**0.5.1-beta.2.** 범위 지정된 M0–M4 게이트는 기록된 참조 환경에서 완료되었습니다. 수요 기반 M5 확장성 슬라이스는 실험적이며 옵트인입니다. 호스트 설치 범위 지정 확장 제어, 프로토콜/SDK 픽스처, TypeScript Goal 파일럿 및 Python SDK가 구현되어 로컬에서 검증되었지만, 서드파티 확장 마켓플레이스나 격리 보장은 아닙니다. 프로덕션 및 보안 준비 완료는 주장하지 않습니다.
[마이그레이션 상태](../tasks/08-architecture-migration.md) · [기여하기](../../CONTRIBUTING.md)

### 비전

확장되는 트랜스크립트를 계속 재생하지 않고도 모델에 필요한 증거를 제공하면서 실행 코어를 작게 유지합니다. 컨텍스트 추정과 압축은 구현되어 있으며, [Semantic IR 및 컴파일러에서 영감을 받은 메모리](../research/task-context-compiler.md)는 연구 단계로 남아 있습니다.

## 라이선스

[MIT](../../LICENSE) · Copyright (c) 2026 Lam K.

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
  <em>小巧，源於設計。</em>
</p>

<p align="center">
  <img src="../icons/nxa-floppy.svg" alt="標示 1.44 MB 的 nxa 軟碟" width="216" /><br />
  <strong>一次 Mac 下載。五種執行方式。</strong><br />
  <sub>應用程式 · Web · 伺服器 · CLI · TUI</sub>
</p>

<p align="center">
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg" alt="授權：MIT" /></a>
  <a href="../tasks/08-architecture-migration.md"><img src="https://img.shields.io/badge/Stage-0.5.1--beta.2-orange.svg" alt="階段：Beta" /></a>
  <a href="https://github.com/immane/nxa/actions/workflows/ci.yml"><img src="https://github.com/immane/nxa/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
</p>

<p align="center">
  <a href="../../README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <strong>繁體中文</strong> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.de.md">Deutsch</a> · <a href="README.fr.md">Français</a> · <a href="README.es.md">Español</a> · <a href="README.ru.md">Русский</a> · <a href="README.pt-BR.md">Português (Brasil)</a>
</p>

# nxa

一個 Rust 執行環境驅動原生終端機、內嵌 Web 用戶端，以及適用於 macOS 與 Windows 的原生桌面啟動器。以串流方式接收模型回應，在本機專案中作業，並接續已儲存的對話，無須另外建置前端。

[下載](https://github.com/immane/nxa/releases) · [快速入門](../../QUICKSTART.md) · [文件](../index.md) · [測試](../testing.md)

**終端機 · macOS Apple Silicon / Linux x86_64**

```sh
curl -fsSL https://raw.githubusercontent.com/immane/nxa/main/scripts/get.sh | sh
```

**Windows x64 · PowerShell**

```powershell
irm https://raw.githubusercontent.com/immane/nxa/main/scripts/get.ps1 | iex
```

在專案中執行 `nxa`。選擇 [Free (Auto)](../../QUICKSTART.md#free-auto) 即可免金鑰使用線上模型。系統會將上下文傳送至 Vireonix 或 OVHcloud，Vireonix 可能將其用於訓練。也可以選擇自己的供應商，貼上 API 金鑰並按 Enter。本機 Ollama 無須金鑰。使用 `/connect` 新增其他供應商，並使用 `:model` 切換模型。[安裝程式詳細資訊與 Beta 備援方案](../../QUICKSTART.md#install-the-terminal)。

> 選用的獨立指令工具（用於 Git 審查、專案檢查、文件擷取、多語言程式碼導覽，以及 MCP 橋接）位於 [`plugins/`](../../plugins/README.md)。實驗性的應用程式層級擴充功能支援、Goal 參考主機，以及 TypeScript/Python SDK 位於 [`extensions/`](../../extensions/README.md)。

## 實際效果

<p align="center">
  <img src="../images/demo.gif" alt="nxa 終端機示範" width="45%" /> &nbsp; <img src="../images/tui.png" alt="nxa 終端機示範" width="45%" />
  <br />
  <strong>終端機</strong> — 鍵盤優先的工作區，用於撰寫程式碼與審查變更。
</p>

<p align="center">
  <img src="../images/web.png" alt="nxa 內嵌 Web 用戶端" width="45%" /> &nbsp; <img src="../images/appearance.png" alt="nxa 內嵌 Web 用戶端" width="45%" />
  <br />
  <strong>Web 與桌面</strong> — 適用於專案、對話與設定的視覺化工作區。
</p>

## 快速且小巧

| 量測項目 | 結果 |
| --- | --- |
| TUI 暖啟動至輸入框回應輸入的時間（中位數） | macOS arm64 為 **32.3 ms** · Linux x86_64 為 **12.4 ms** |
| 本機整合的 macOS arm64 建置 | **1,426,561 位元組**（約 1.36 MiB）的 DMG，包含 APP / WEB / SERVER / CLI / TUI |

啟動資料來自每個參考主機的 30 次執行，不包含模型延遲。macOS 首次執行的安全掃描會另行報告。DMG 大小是本機量測值，並非對每個發行建置的保證。
[啟動證據](../tasks/04-m0-gates.md) · [套件大小與相容性量測](../measurements.md)

## 你可以做什麼

- **連接模型。** 以 Chat Completions、OpenAI Responses 或 Anthropic Messages 進行串流。Web 預設集包含 OpenCode Go、DeepSeek、OpenAI、Ollama、Anthropic 與 OpenRouter。
- **在專案中作業。** 讀取、搜尋與編輯檔案；執行沙箱化的本機指令。切換至唯讀的 Plan 模式進行調查。
- **保留對話。** 在 TUI 中，或是在啟用伺服器持續性的 Web/桌面端中還原已儲存的歷史紀錄。還原歷史紀錄絕不會繼續執行或重播工具呼叫。
- **在代理程式執行期間繼續作業。** 在 Web/桌面端中，可將提示排入佇列、在下一個安全的模型請求邊界進行引導，或提出獨立的 `/btw` 問題。符合條件的本機 Web/桌面 Build 工作階段可委派唯讀探索，並預設委派 Edit Helpers，由其修補互不重疊的檔案，且歸屬關係由主機強制執行；TUI 會明確收集唯讀協助程式的結果。
- **使用本機工具擴充。** Web 與桌面端可在**設定 → 外掛**下匯入本機指令工具的資訊清單。已啟用的工具會在現有的專案沙箱中執行；呼叫預設需要核准，以工作階段為基礎的工具可針對單一任務或進行中的工作階段取得核准。
- **新增程式碼導覽與 MCP 工具。** 選用的 Node.js 工具新增 Git 審查、專案檢查、文件擷取、多語言 LSP 導覽，以及針對所選 stdio MCP 工具的橋接（單次或工作階段式）。這些工具不會隨附提供，也不會自動載入。
- **將 nxa 嵌入受信任的應用程式。** 由主機安裝、需選擇性啟用的擴充功能控制平面（`nxa-extensions` 加上需選擇性啟用的 Server HTTP/SSE 轉接器）提供不透明且繫結專案/模型的授權、有界回執、快照、佇列/引導/取消、明確還原與投影事件觀察。此功能預設停用，並非供模型使用的工具，也不暴露任何核准介面。
- **需要時使用容器。** 容器執行需選擇性啟用且屬於實驗性功能。預設為本機執行。

## 開始使用

手動安裝時，請從 [GitHub Releases](https://github.com/immane/nxa/releases) 選擇套件。三個套件皆包含終端機、內嵌 Web 的 Server，以及 Headless。

| 平台 | 下載 | 啟動 |
| --- | --- | --- |
| macOS，Apple Silicon | `.dmg` | 將 `nxa.app` 拖移至「應用程式」資料夾。若要使用終端機，請執行 `/Applications/nxa.app/Contents/Resources/nxa tui`。 |
| Linux，x86_64 | `.tar.gz` | 解壓縮後，執行 `python3 install.py "$HOME/.local/bin"`，然後執行 `nxa tui`。沒有桌面啟動器。 |
| Windows 11，x64 | `.zip` | 解壓縮整個 ZIP。在 PowerShell 中執行 `.\nxa-cli.exe tui`，或開啟 `nxa.exe` 以使用桌面 Beta 版（搭配 [WebView2 與 MXC](../../packaging/windows/README.md)）。 |

**Windows Beta 版：** 全新安裝後請使用終端機。桌面端固定版本的 MXC 下載尚未發佈，因此桌面端啟動需要該元件已有經過驗證的安裝。

原始碼封存檔與套件的 SHA-256 雜湊值列於發行頁面。原始碼建置與設定請參閱[快速入門](../../QUICKSTART.md)。在 Unix 上，`nxa config` 會開啟供應商與模型精靈。若要使用瀏覽器用戶端，請執行 `nxa server`（Windows：`.\nxa-cli.exe server`），並開啟 `http://127.0.0.1:8471/`。實際的專案工具需要明確設定；請參閱 [Web 設定](../design/14-web-client.md)。

## 架構

一個引擎服務兩種傳輸。`nxa-bootstrap` 解析設定、憑證、工具、原則與所選的工作階段儲存，然後組裝工作階段並傳回其 `nxa-runtime` 控制代碼。迴路 HTTP/SSE Server 轉接器為瀏覽器與桌面應用程式提供服務。封裝的 TUI 建置會透過 `nxa-wire` 中的 stdio 通訊協定驅動私有的 Headless 子處理程序；一般 Cargo 建置在開發時保留程序內後端。

核心定義型別與契約。執行環境負責執行與原則；傳輸、供應商、工具與儲存透過窄介面連接。選用的 `nxa-extensions` crate 負責與傳輸無關的擴充功能領域：主機簽發的限定範圍授權與回執、有界事件投影、核對，以及封閉的通訊協定輔助函式。其 HTTP/SSE 轉接器隔離在 Server 中，僅能透過明確的主機 API 啟用；`nxa-headless` 保留其獨立的 v1 stdio 設定檔，且絕不安裝該控制平面。目前的 multicall 發行版本提供現行可用、無需工具的 [`nxa run`](../../QUICKSTART.md#run-one-prompt-from-the-command-line)；較舊的套件則未提供。較舊的 `nxa headless TASK` 進入點仍為腳本式測試執行器。[共用引擎任務](../tasks/17-shared-engine-bootstrap.md)記錄了傳輸拆分與封裝階段。

```mermaid
flowchart TB
    TUI["TUI<br/>終端機呈現"]
    Web["Web / 桌面應用程式<br/>瀏覽器或系統 webview"]

    subgraph Transports["傳輸轉接器"]
        Headless["Headless stdio 轉接器<br/>私有管道 + nxa-wire 訊框"]
        Server["Server HTTP/SSE 轉接器<br/>迴路、驗證、靜態 Web 資源"]
    end

    Bootstrap["nxa-bootstrap<br/>設定、憑證、工具、原則、儲存"]
    Core["領域核心<br/>型別、轉換、契約"]
    Runtime["代理程式執行環境<br/>原則、生命週期、取消"]
    Context["上下文引擎：nxa-context<br/>估算、安全縮減、記憶投影"]
    Provider["供應商轉接器<br/>通訊協定與直接/中繼路由"]
    Tools["工具執行轉接器"]
    Container["容器環境 crate<br/>閘道、工作程序、分配、生命週期"]
    Store["nxa-session<br/>TUI 預設；伺服器需選擇性啟用"]
    Builtin["內建 Rust 程式碼工具"]
    Bridge["指令外掛轉接器<br/>資訊清單 + 沙箱化執行環境"]
    Plugins["使用者安裝的本機指令<br/>檢查、LSP、MCP 橋接"]
    App["選用應用程式主機 / SDK<br/>TypeScript 或 Python，私有子處理程序或限定範圍的 HTTP"]
    Extension["nxa-extensions<br/>限定範圍授權、回執、觀察、通訊協定"]

    TUI <-->|指令 / 事件| Headless
    TUI -. "程序內開發後端" .-> Bootstrap
    Web <-->|HTTP + SSE| Server
    Headless --> Bootstrap
    Server --> Bootstrap
    Bootstrap -->|工作階段組裝| Runtime
    Bootstrap -. "需選擇性啟用的容器組合" .-> Container
    Bootstrap -->|"開啟所選的儲存"| Store
    Core --- Runtime
    Runtime --> Context
    Context --> Core
    Runtime <-->|供應商連接埠| Provider
    Runtime <-->|工具連接埠| Tools
    Container -. "檔案與指令執行器" .-> Tools
    Runtime <-->|儲存連接埠| Store
    Tools -->|直接呼叫| Builtin
    Tools --> Bridge
    Bridge -->|"有界 argv 或 stdin"| Plugins
    App -. "私有 stdio 子處理程序 + SDK" .-> Headless
    App -. "限定範圍的 HTTP/SSE" .-> Server
    Server -. "主機安裝的轉接器<br/>預設停用" .-> Extension
    Extension -.-> Core
```

<details>
<summary>容器拓撲</summary>

```mermaid
flowchart LR
    Runtime["Bootstrap / 執行環境<br/>本機或需選擇性啟用的容器工具"]
    ContainerTools["由功能旗標控制的容器轉接器<br/>檔案工具 + host_exec"]
    Session["一次性或受管理分配<br/>執行租約、Plan / Build、隔離區"]
    Transport["有界 Docker CLI 傳輸"]
    Owner["僅限擁有者存取的狀態紀錄<br/>有殘留時故障關閉"]
    Daemon["本機 Docker Engine<br/>或 Docker Desktop 虛擬機器"]
    Gateway["閘道容器<br/>nftables + DNS"]
    Workload["Build 或 Plan 工作負載容器<br/>keeper + worker"]
    Workspace["所選的主機專案<br/>主要專案 + 明確額外掛載"]

    Runtime -->|"明確容器選擇"| ContainerTools
    ContainerTools <--> Session
    Session --> Transport
    Session --> Owner
    Transport <--> Daemon
    Daemon --> Gateway
    Daemon --> Workload
    Workload -. "共用網路命名空間" .-> Gateway
    Workspace -->|"唯讀或讀寫繫結"| Workload
```

</details>

<details>
<summary>代理程式執行時序</summary>

此時序展示啟用持續性的情況；最終檢查點並不代表執行可在當機後繼續。

```mermaid
sequenceDiagram
    autonumber
    participant UI as 前端
    participant Runtime
    participant Provider
    participant Tool
    participant Store as 工作階段儲存

    UI->>Runtime: 提交任務
    Runtime-->>UI: RunStarted

    loop 限制範圍內的模型/工具循環
        Runtime->>Provider: 請求有界回合
        loop 串流片段
            Provider-->>Runtime: 正規化增量
            Runtime-->>UI: 批次文字 / 預覽
        end
        Provider-->>Runtime: 完成回合

        opt 完整回合請求工具
            loop 依宣告順序的每次呼叫
                Runtime->>Runtime: 驗證並授權
                opt 需要核准
                    Runtime-->>UI: ApprovalRequired
                    UI->>Runtime: 核准此次確切呼叫
                end
                opt 持久化且具副作用的呼叫
                    Runtime->>Store: 記錄操作意圖
                    Store-->>Runtime: 持續性已確認
                end
                Runtime->>Tool: 執行限定範圍的呼叫
                Tool-->>Runtime: 結果與效果狀態
                Runtime->>Store: 記錄回合與結果
                Runtime-->>UI: ToolFinished
            end
        end
    end

    Runtime->>Store: 儲存最終檢查點
    Store-->>Runtime: 持續性狀態
    Runtime-->>UI: RunFinished
```

</details>

### 擴充功能

內建工具會在程序內執行，或在選取容器執行時於工作負載內執行。Web 與桌面端可在**設定 → 外掛**下匯入本機指令工具的資訊清單。v2 資訊清單從 stdin 接收經結構描述驗證的 JSON，外掛在私有的 `TMPDIR` 與 `HOME` 下執行，且 macOS 可授予 v2 外掛一個唯讀的執行時目錄。以工作階段為基礎的工具可以核准一次、針對任務核准，或針對進行中的工作階段核准。授權範圍限於單一工具，且不會從歷史紀錄還原。

[`plugins/`](../../plugins/README.md) 中的選用 Node.js 工具新增 Git 審查、專案檢查、文件擷取、多語言 LSP 導覽，以及針對所選 stdio MCP 工具的橋接。核心並未實作一般 MCP 支援，也沒有瀏覽器程式碼外掛 API；瀏覽器自動化可透過所選的 MCP 服務使用。請參閱[外掛指南](../design/04-tool-plugins.md)。

針對應用程式層級控制，[`extensions/`](../../extensions/README.md) 將共用的語言中立通訊協定與各語言程式碼分離：

- [`extensions/protocol/`](../../extensions/protocol/) 包含具版本編號的結構描述，以及一致性/傳輸格式測試資料。
- [`extensions/typescript/`](../../extensions/typescript/README.md) 包含 TypeScript SDK、參考 Goal 主機與原則、確定性的程式編寫證據/驗證器輔助工具，以及 Node 測試。
- [`extensions/python/`](../../extensions/python/README.md) 包含無相依性的 `nxa_sdk` Python 套件，用於私有 stdio 子工作階段與限定範圍的 HTTP/SSE，並具備僅使用標準函式庫的測試。

實驗性的 `nxa-extensions` crate 是一個與傳輸無關的領域，用於主機簽發、繫結專案/模型的授權，有界回執與選用的私有持久化帳本，事件投影與核對，以及封閉的通訊協定輔助函式。Server 僅擁有需選擇性啟用的 HTTP/SSE 轉接器，且透過明確的主機 API 啟用；它預設停用，沒有 CLI、設定或模型工具啟用途徑，也不暴露任何核准介面。`nxa-headless` 保留其獨立的 v1 stdio 設定檔。授權與權杖僅保留在記憶體中；受信任的主機可選擇開啟私有持久化帳本，用於有界回執與世代下限。已測試的操作涵蓋工作階段建立/還原、唯讀提交、佇列/引導/取消、快照與投影觀察。

Goal 範例以受信任的本機前景程式碼執行，透過私有的唯讀 Headless 子處理程序，並明確進行經審查的復原與上下文輪替。它不是沙箱或隨附元件，資訊清單/證據協助程式是有測試支撐的建置區塊，而非自動的第三方載入器。請參閱[擴充性設計](../design/17-extensibility.md)、[控制契約](../contracts/07-extension-control.md)與[任務記錄](../tasks/20-extensibility.md)。

## 測試與證據

- **CI：** 在 macOS 與 Ubuntu 上進行工作區測試，以及格式、Clippy、文件與離線基準測試工具檢查。
- **個別檢查：** Web 迴歸測試、Node 指令外掛與 TypeScript 擴充功能測試、Python SDK 測試、離線發行封裝測試，以及 macOS 啟動器煙霧測試。需要預先佈建環境的 Docker 檢查為選擇性啟用。請參閱[測試指南](../testing.md)。
- **量測的工作負載：** [M0 參考證據](../tasks/04-m0-gates.md)、[SWE-bench 執行歷史](../research/agent-benchmarks.md)以及 [16K 上下文實驗](../tasks/10-small-context-optimization.md#2-evidence-and-limits-of-the-existing-experiments)。這些是限定範圍的結果，並非整體成功率。

## 安全與信任

伺服器繫結至迴路位址。已設定的供應商與實際工具需要驗證；本機指令執行需要作業系統沙箱。開發模式允許專案/暫存作業，並在存取外部資源前詢問；`--strict-tools` 也會要求確認變更與指令。外掛的任務與工作階段核准保留在記憶體中，範圍限於單一工具，且絕不會從歷史紀錄還原。應用程式層級擴充功能控制由主機安裝且需選擇性啟用：授權為不透明、繫結專案/模型、會到期，並在派送與交付前重新檢查；事件、模型文字與觀察結果無法安裝或提升擴充功能，且沒有擴充功能核准介面。Goal 主機是受信任的操作者端程式碼，而非惡意程式碼沙箱。工具網路功能預設開啟，並可獨立於供應商存取而停用。取消並非回滾，實驗性容器執行也不是經核准的隔離邊界。請參閱[安全性](../../SECURITY.md)與[安全性設計](../design/06-security.md)。

## 專案狀態

**0.5.1-beta.2。** 限定範圍的 M0–M4 關卡已在其記錄的參考環境中完成。由需求驅動的 M5 擴充性切片仍屬實驗性且需選擇性啟用：主機安裝的限定範圍擴充功能控制、通訊協定/SDK 測試資料、TypeScript Goal 先導專案與 Python SDK 均已實作並在本機驗證，但並非第三方擴充功能市集，也不構成隔離保證。未宣稱具備生產與安全就緒狀態。
[遷移狀態](../tasks/08-architecture-migration.md) · [參與貢獻](../../CONTRIBUTING.md)

### 願景

保持執行核心精簡，並為模型提供其所需的證據，而無須重播不斷成長的對話紀錄。上下文估算與壓縮已實作；[語意 IR 與受編譯器啟發的記憶機制](../research/task-context-compiler.md)仍屬研究範疇。

## 授權條款

[MIT](../../LICENSE) · 著作權所有 (c) 2026 Lam K.

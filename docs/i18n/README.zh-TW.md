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
  <strong>在任何地方執行代理程式。</strong><br />
  從小型電腦到瀏覽器。
</p>

<p align="center">
  <strong><a href="https://nxa.lam.wiki/#demo">試用 Playground</a></strong> ·
  <a href="https://github.com/immane/nxa/releases">下載</a> ·
  <a href="#開始使用">安裝 CLI</a> ·
  <a href="../index.md">文件</a>
</p>

<p align="center">
  <img src="../icons/nxa-floppy.svg" alt="標示 1.44 MB 的 nxa 軟碟" width="216" /><br />
  <strong>能裝進軟碟的程式碼代理程式。</strong><br />
  一份 1.38 MiB 的 Mac 磁碟映像。五種執行方式。<br />
  <sub>應用程式 · Web · 伺服器 · CLI · TUI</sub>
</p>

<p align="center">
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg" alt="授權：MIT" /></a>
  <a href="../tasks/26-final-core-boundary-and-freeze.md"><img src="https://img.shields.io/badge/Stage-0.7.0--beta.0-orange.svg" alt="階段：Beta" /></a>
  <a href="https://github.com/immane/nxa/actions/workflows/ci.yml"><img src="https://github.com/immane/nxa/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
</p>

<p align="center">
  <a href="../../README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <strong>繁體中文</strong> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.de.md">Deutsch</a> · <a href="README.fr.md">Français</a> · <a href="README.es.md">Español</a> · <a href="README.ru.md">Русский</a> · <a href="README.pt-BR.md">Português (Brasil)</a>
</p>

# nxa

請 nxa 追查錯誤、解釋程式碼庫，或進行變更並執行檢查。在終端機中，按 **Tab** 可在 **Plan** 與 **Build** 之間切換。在 Web 用戶端中，選擇 **Read only** 即可進行調查，而不會編輯檔案或執行指令。相同的 Rust 執行環境同時驅動這兩種介面與桌面應用程式。

**[v0.7.0-beta.0 是已發佈的 Task 26 Beta/預發行版本](https://github.com/immane/nxa/releases/tag/v0.7.0-beta.0)**。它加入凍結的核心與擴充功能邊界、三種本機權限模式（Strict、Development 以及由操作員選擇的 Unrestricted），以及 0.7 Beta 套件矩陣；目前沒有發佈穩定 `0.7.0` 的計畫。GitHub Latest 仍為 `v0.6.1-beta`（非預發行版本），因此預設的 curl/PowerShell 安裝程式會繼續取得 `v0.6.1-beta`；請從其發行頁面下載 `v0.7.0-beta.0`，或透過 Homebrew 安裝。在 macOS 與 Linux 上，無須安裝 Docker、外掛或 SDK，即可瀏覽專案、跨檔案修改程式碼、執行檢查並修正失敗。從 v0.6.0-beta 升級時，現有設定、已儲存的 revision-6 工作階段與外掛授權都會保留。請參閱 [v0.7.0-beta.0 發行說明](../releases/v0.7.0-beta.0.md)。

> **Windows Beta：** 原生 Windows x64 目前仍是受限 Beta：TUI 與 Headless 工作階段只能讀取與列出檔案；桌面/Windows Beta Server 增加有界搜尋、新建檔案以及固定形態的 MXC PowerShell；尚未支援 `host_patch`、覆寫、Skills、Helpers、外掛、背景工作、container、peer runtime 或 Development/Unrestricted 模式。桌面啟動器還依賴 WebView2 與另行發佈的固定版本 MXC 元件。原生 Windows 與 macOS/Linux 的功能對等屬於凍結後的平台工作，也是原地處理 NTFS checkout 時取得完整功能的途徑。Windows Beta 可在 NTFS 上原地使用上述受限工具集。目前如需完整功能，請使用 macOS/Linux 套件；WSL2 可以對存放在 WSL ext4 檔案系統的倉庫執行 Linux x86_64 套件，但 `/mnt/c` 上的 NTFS checkout 並不是經過驗證的完整功能路徑。詳見 [Windows 套件說明](../../packaging/windows/README.md)。

## 實際效果

<p align="center">
  <img src="../images/demo.gif" alt="nxa 終端機示範" width="45%" /> &nbsp; <img src="../images/tui.png" alt="nxa 終端機工作區" width="45%" />
  <br />
  <strong>終端機</strong> — 鍵盤優先的工作區，用於撰寫程式碼與審查變更。
</p>

<p align="center">
  <img src="../images/web.png" alt="nxa 內嵌 Web 用戶端" width="45%" /> &nbsp; <img src="../images/appearance.png" alt="nxa 外觀設定" width="45%" />
  <br />
  <strong>Web 與桌面</strong> — 適用於專案、對話與設定的視覺化工作區。
</p>

## 試用 Playground

**[開啟 Playground →](https://nxa.lam.wiki/#demo)** · 無須安裝。

Linux 虛擬機會在瀏覽器分頁中開機。**App**、**Terminal**、**Files**、**Shell** 與 **Preview** 共用同一個工作區。在 App 或 Terminal 中，選擇 **Free (Auto)** 即可無須 API 金鑰開始，然後貼上這段提示詞：

> 在 `site/index.html` 中建置一個專注計時器，包含 25 分鐘倒數、
> 開始、暫停與重設按鈕，以及進度環。請使用單一 HTML 檔案。

開啟 **Preview** 試用計時器，在 **Files** 中檢查程式碼，然後請 nxa 加入五分鐘的休息時間。若要看伺服器端範例，請它使用 [QuickJS `.qjs` 端點](../../website/README.md) 儲存已完成的工作階段。使用 Playground 工具列中的 **Save**，即可在此瀏覽器中保留檢查點。

程式碼會在瀏覽器 VM 中執行。模型請求會傳送至所選的供應商。[Free (Auto)](../../QUICKSTART.md#free-auto) 會將對話上下文、程式碼與工具結果傳送給 Kilo 或 Vireonix，他們可能會記錄這些內容或用於訓練。

<details>
<summary>Playground 架構 · 瀏覽器中執行了什麼？</summary>

```mermaid
flowchart TB
    subgraph Browser["瀏覽器分頁"]
        Views["App · Terminal · Files · Shell · Preview"]
        Worker["WebVM Worker · v86"]
        Storage[("本機檢查點<br/>OPFS + IndexedDB")]
        Bridge["供應商橋接"]

        subgraph Linux["Linux 客體"]
            Agent["nxa-webvm-agent"]
            NXA["nxa server · TUI + Headless"]
            Shell["Shell"]
            Site["預覽伺服器 · QuickJS"]
            Files[("共用檔案 · /workspace")]

            Agent <--> NXA
            Agent <--> Shell
            Agent <--> Site
            NXA <--> Files
            Shell <--> Files
            Site <--> Files
        end

        Views <-->|"UI 請求與終端機 I/O"| Worker
        Worker <-->|"儲存與還原"| Storage
        Worker <-->|"虛擬主控台通道"| Agent
        Worker <-->|"模型請求與回應"| Bridge
    end

    Bridge <-->|"HTTPS · 串流"| Provider["所選模型供應商"]
```

[探索 WebVM 通道與執行環境邊界](../../website/README.md#runtime-boundaries)

</details>

## 快速且小巧

| 量測項目 | 結果 |
| --- | --- |
| [Task 26 Full DMG Beta 驗證](../tasks/evidence/26m-release.md) | **1,436,998 位元組** — App、Web 用戶端、伺服器、CLI 與 TUI 可全部放入一張 1.44 MB 的軟碟，比嚴格門檻低 37,562 位元組。只有 Full DMG 受大小門檻限制。 |
| [本機伺服器，0.6.0-beta 候選版本量測](../measurements.md#task-25-combined-macos-builds) | 未設定模型供應商時，七次啟動到首次通過健康檢查的耗時中位數為 **18.5 ms**，閒置時的 RSS 中位數為 **7.53 MiB**。 |
| [終端機暖啟動，M0 參考建置](../tasks/04-m0-gates.md) | Linux x86_64 為 **12.4 ms** · macOS arm64 為 **32.3 ms**（每個主機 30 次啟動，至首次輸入回應的中位數時間，不含模型延遲）。 |
| 在本機 Playground VM 中經過 10 回合後的 TUI + Headless | **3.35 MiB** 比例集大小（PSS）· **7.63 MiB** 加總常駐集大小（RSS）。 |

<details>
<summary>記憶體數字包含的內容</summary>

我們在 Chrome 的 128 MiB Linux WebVM 中，使用 Kilo 的 `kilo-auto/free` 模型執行 nxa v0.5.2-beta.0。在九個簡短的算術提示詞與一項檔案讀取任務之後，`/proc/<pid>/smaps_rollup` 回報 TUI 的 PSS 為 1,794 KiB，其 Headless 子處理程序為 1,634 KiB。合計比剛選完模型時多了 **230 KiB**。

PSS 會將共用頁面依比例分攤至各程序。加總 RSS 會重複計算共用頁面。這些是這兩個程序在執行結束時的讀數，並非尖峰用量，也不是 Chrome、模擬器或 Web 伺服器的記憶體成本。更長的歷史紀錄與更大的工具可能會使用更多記憶體。

[更多量測與方法論](../measurements.md)

</details>

## 手機與小型電腦

**手機與平板。** 在窄螢幕上，Web 用戶端會將側邊欄收進抽屜，並讓你可從訊息輸入區切換專案。若要連線到執行於另一台機器上的 nxa，你需要建立通往該主機的安全通道。[本機伺服器](#在本機執行-web-用戶端)僅監聽迴路位址。

**Raspberry Pi。** 我們已在 **Raspberry Pi Zero W v1.1** 與 **Raspberry Pi 3 B+** 上測試 nxa。目前的發行版本不包含 Raspberry Pi 二進位檔。

在我們的 [Pi 3 B+ 測試](../measurements.md#raspberry-pi-3-compatibility-probe)中，以 v0.3.0-alpha 的自訂 ARMv7 建置版本，在配備 927 MiB RAM 的板子上完成了一次 11 回合、13 次工具呼叫的執行。Pi 負責執行代理程式與工具，而遠端供應商負責執行模型。伺服器閒置時使用 **3.58 MiB RSS**。

在 Raspberry Pi Zero W 上，兩次真實工作階段建置並在地化了 [Microcosm](https://github.com/immane/microcosm)：一款受 WorldBox 啟發的文明模擬遊戲，具備零第三方相依的 C++17 引擎與 Canvas/Web 用戶端。最初的 [201 回合即時編碼工作階段](../measurements.md#raspberry-pi-zero-w-live-coding-session-2026-12-26)耗時 6h15m（供應商逾時後手動恢復一次，工作階段總牆鐘 6h47m），TUI 記憶體約 10.6 MiB RSS，遊戲服務約 4.9 MiB。

<details>
<summary>第二次 i18n 後續工作階段 · 指標、發現與示範影片</summary>

第二次 [i18n 後續工作階段](../measurements.md#i18n-follow-up-2026-12-26)以 2h32m52s（289 回合，外加一次 2m57s 的重啟跟進使其上線）加入預設英文、可切換中文的介面，使專案達到約 1.13 萬行 C++ 與 Web 原始碼，兩次工作階段按標價估算的供應商總費用約 $1.10。測量記錄還包括裝置端編譯帶來的 swap 壓力、無頭瀏覽器檢查，以及這些執行暴露的 harness 問題：600 秒逾時且不自動重試、i18n 執行後線上服務未更新、以及假 DOM smoke 測試卡住約 32 分鐘。

https://github.com/user-attachments/assets/5bc2164f-d3b6-4c6c-95a8-061459f012ad

<p align="center">
  <sub><strong>Microcosm</strong> — 由 nxa 在 Raspberry Pi Zero W 上建置並在地化 · <a href="https://github.com/immane/microcosm">原始碼</a> · <a href="https://github.com/immane/microcosm/blob/main/media/microcosm-intro-16x9.mp4">1080p MP4（48.8 秒）</a></sub>
</p>

</details>

## 你可以做什麼

- **審查變更。** 搜尋專案、跨檔案追蹤呼叫，並透過所選權限模式執行檢查：沙箱化的 Development（預設）、Strict，或在由外部虛擬機提供隔離的環境中由操作員選擇的 Unrestricted。在編輯前請 nxa 解釋差異。
- **選擇你的模型。** 使用 Free、連接 DeepSeek、OpenAI、Anthropic 或 OpenRouter 等供應商，或在[本機執行 Ollama](../../QUICKSTART.md#test-a-real-llm-local-ollama-end-to-end)。
- **在代理程式執行期間繼續作業。** 在 Web 與桌面端中，可以將後續提示排入佇列、引導下一個回合，或提出獨立的 `/btw` 問題。在受支援的本機專案上，Helpers 可以平行探索或編輯各自獨立的檔案。
- **檢查背景命令。** 在 macOS 或 Linux 上新建的本機開發工作階段中，可在 Web 或封裝的 TUI 中使用 `/tasks` 查看最近的輸出或停止命令。v0.6.1-beta 系列修正了一個在多個命令同時產生輸出時可能遺失位元組的錯誤。
- **從上次中斷處繼續。** 在 macOS 上，關閉 App 中的對話後，可在 TUI 中繼續。在 Windows 上，桌面、TUI、Headless 與 CLI 工作階段共享一個私有的 revision-6 檢出儲存。還原工作階段絕不會重播工具呼叫。
- **連接應用程式或獨立用戶端。** [Python、Rust 與 TypeScript SDK](../../extensions/README.md)使用限定範圍的授權、觀察與回執，但不會取得操作員 Bearer 權杖或核准通道；Task 26 的 peer-v2 契約與參考主機仍屬實驗性，直到 Task 27 的正式主機完成。參見[擴充功能](#擴充功能)。
- **自動化任務。** 使用 `nxa run "Explain HTTP 429"` 傳送[無需工具的提示詞](../../QUICKSTART.md#run-one-prompt-from-the-command-line)，或從 [Python](../../extensions/sdk/python/README.md)、[Rust](../../extensions/sdk/rust/README.md) 或 [TypeScript](../../extensions/sdk/typescript/README.md) 驅動 Headless 工作階段。

## 開始使用

**升級？** 請閱讀 [v0.7.0-beta.0 發行說明](../releases/v0.7.0-beta.0.md)了解 0.7 Beta，並閱讀 [v0.6.1-beta 說明](../releases/v0.6.1-beta.md)了解 GitHub Latest 頻道。來自 v0.6.0-beta 的現有 revision-6 工作階段、設定與外掛授權仍保持相容；舊的、混合的或帶有 `.migration.json` 標記的工作階段儲存會被拒絕且不作修改：[備份舊儲存並重新開始](../contracts/04-session-store.md#clean-cut-reset-downgrade-and-deletion)。目前的儲存系統不會匯入或轉換舊快照，拒絕時舊檔案保持不變。0.7 Beta 系列仍為預發行版本；其提取、相容性與遷移紀錄見 [26M 發佈紀錄](../tasks/evidence/26m-release.md)和[能力矩陣](../tasks/evidence/26m-capability-matrix.md)。

**終端機 · macOS Apple Silicon / Linux x86_64**

```sh
curl -fsSL https://raw.githubusercontent.com/immane/nxa/main/scripts/get.sh | sh
```

**Windows x64 · PowerShell**

```powershell
irm https://raw.githubusercontent.com/immane/nxa/main/scripts/get.ps1 | iex
```

安裝程式會從 GitHub Latest 取得最新的非預發行終端機資產（目前為 `v0.6.1-beta`）並驗證其 SHA-256 校驗和。由於 `v0.7.0-beta.0` 被標記為預發行版本，請從發行頁面明確下載其終端機資產，或透過 Homebrew 安裝。在 macOS 與 Linux 上，安裝程式會將 `nxa` 放入 `~/.local/bin`。啟動 TUI 之前，請在伺服器的專案目錄中註冊你的專案資料夾，或[在 `tui.json` 中對應預設工作區](../../QUICKSTART.md#tui-shared-and-local-saved-sessions)。TUI 需要這項對應才能開啟共用歷史紀錄。

在專案中執行 `nxa`，選擇 **Free (Auto)** 或連接供應商，然後嘗試：*「追蹤這個專案如何啟動，並告訴我可以在哪裡加入測試。」* 使用 `:connect` 或 `/connect` 新增供應商，並使用 `:model` 切換模型。`nxa sessions list` 會顯示已儲存的工作階段（在 Windows 上使用 `.\nxa-cli.exe sessions list --project <checkout> --json`）。在 Windows 上，TUI 與桌面使用私有的 revision-6 檢出儲存；舊的、混合的或不受支援的快照版面配置會被拒絕且不作修改，並可備份後重設。

[安裝程式詳細資訊與 Beta 備援方案](../../QUICKSTART.md#install-the-terminal) ·
[從原始碼建置](../../QUICKSTART.md#start-from-source)

### 套件與手動下載

`0.7` Beta 套件矩陣將完整的桌面 App、server+web+tui 終端機/瀏覽器套件以及最小化的 CLI/headless/Server API 套件區分開來。只有 macOS Full DMG 受嚴格的 `< 1,474,560` 位元組軟碟門檻限制；minimal 與 server+web+tui 則在不套用該門檻的情況下量測。`0.7.0-beta.0` 產物已發佈在[發行頁面](https://github.com/immane/nxa/releases/tag/v0.7.0-beta.0)上，Homebrew 配方已發佈在 `immane/tap` 中；由於 0.7 是預發行版本，GitHub Latest 仍為 `v0.6.1-beta`。

| 平台 | 套件 | 內容 | 啟動 |
| --- | --- | --- | --- |
| macOS，Apple Silicon | **Full** `.dmg` | App、內嵌 Web、Server、TUI、CLI 與 Headless | 將 `nxa.app` 拖移至「應用程式」資料夾。若要使用終端機，請執行 `/Applications/nxa.app/Contents/Resources/nxa tui`。 |
| macOS，Apple Silicon | **server+web+tui** `.tar.gz` / Homebrew `nxa` | CLI、Headless、Server、內嵌 Web 與 TUI；不含桌面 App | 解壓縮並執行 `python3 install.py "$HOME/.local/bin"`。從 [tap](https://github.com/immane/homebrew-tap)：`brew install immane/tap/nxa`。 |
| macOS，Apple Silicon | **minimal** `.tar.gz` / Homebrew `nxa-runtime` | CLI、`headless --stdio` 與 Server API；TUI/Web/App 已停用 | 解壓縮並執行 `python3 install.py "$HOME/.local/bin"`。從 [tap](https://github.com/immane/homebrew-tap)：`brew install immane/tap/nxa-runtime`。 |
| Linux，x86_64 | **minimal** / **server+web+tui** `.tar.gz` | 相同的 minimal 與 server+web+tui 拆分，但不含桌面 App | 解壓縮並執行 `python3 install.py "$HOME/.local/bin"`；執行 `nxa` 以啟動終端機或 Server。 |
| Windows 11，x64 | **minimal** `.tar.gz` | CLI、Headless 與 Server API（`nxa-cli.exe`） | 解壓縮並執行 `.\nxa-cli.exe` 以使用 CLI/Headless/Server；TUI/Web/App 已停用。 |
| Windows 11，x64 | **Full** `.zip` | 桌面 App（`nxa.exe`）與具備 WebView2/MXC 的主控台/後端（`nxa-cli.exe`） | 解壓縮 ZIP 並執行 `.\nxa-cli.exe tui`，或開啟 `nxa.exe` 以使用桌面 Beta 版。 |
| i686 WebVM | `nxa-i686-linux-musl` | 瀏覽器客體二進位檔；Task 26 未變更 | 供 [Playground](#試用-playground) 使用；無原生安裝。 |

Homebrew 配方 `nxa` 與 `nxa-runtime` 都會安裝可執行檔 `nxa` 並宣告衝突，因此只能安裝其中一個。Windows Beta 桌面啟動器需要 WebView2 以及另行發佈的固定版本 [MXC 元件](../../packaging/windows/README.md)（`mxc-component-v1.1.0`）；終端機無須 MXC 即可執行。macOS Beta 套件採用 ad-hoc 簽章：透過 Homebrew 與 `curl` 下載的檔案不會被隔離，執行時不會出現 Gatekeeper 提示；而透過瀏覽器下載的 DMG 或 `.tar.gz` 會被隔離，可能需要明確選擇「仍要開啟」（Open Anyway）；Developer ID 簽章與公證仍是未來穩定版本的工作。

### 在本機執行 Web 用戶端

執行 `nxa server`（Windows ZIP 中為 `.\nxa-cli.exe server`），並開啟 [http://127.0.0.1:8471/](http://127.0.0.1:8471/) 探索介面。伺服器包含 Web 用戶端。依預設，工作區工具與專案目錄為關閉狀態（`--tools none`）；已移除的 `--tools fake` 會被拒絕，並引導改用 `--tools none`。在 macOS 與 Linux 上，使用 `--tools real` 時，本機工具預設為 Development，並接受 `--permission-mode strict|development|unrestricted`；只有操作員可以選取 Unrestricted，且缺少沙箱時絕不會從 Strict 或 Development 退回原生執行。在 Linux 與 macOS 上，獨立啟動的 `nxa server` 若使用 `--tools real` 及其所需的驗證權杖，在未選取工具根目錄時會建立或重複使用 `~/nxa-workspace` 作為預設工作區，而不是使用目前目錄。明確的 `--tools-root` 會覆寫 `defaults.launch.tools_root`，而無法使用的明確根目錄會啟動失敗且不會退回；需要目前目錄的呼叫端必須傳入 `--tools-root "$PWD"`。TUI/Headless、WebVM、容器明確授權以及獨立 Windows Beta 維持其現有約束；桌面應用程式會重複使用其選定的啟動目錄。此預設工作區行為屬於已發佈的 `0.7.0-beta.0` Beta 版本。

若要聊天，包括使用 **Free (Auto)**，請將 `NXA_SERVER_TOKEN` 設為長度為 64 個字元的隨機十六進位權杖。啟動 `nxa server --auth-token-env NXA_SERVER_TOKEN`，並在**設定**中輸入相同的權杖。這會向本機伺服器驗證你的瀏覽器，而非向模型供應商驗證。設定模型後，用戶端會直接開啟真實工作區；未設定模型時，它會開啟供應商設定，同時仍可使用受同意確認約束的 Free (Auto)，且絕不會啟動模擬對話。專案工具與權限請參閱 [Web 設定](../design/14-web-client.md)。

## 架構

封裝的終端機會透過 stdio 與私有的 Headless 子處理程序通訊。瀏覽器與桌面應用程式使用迴路 HTTP/SSE 伺服器。兩條路徑都使用 `nxa-bootstrap` 組裝相同的執行環境，由該執行環境負責執行、准入、權限、人工核准、憑證、工作區隔離、預算、取消以及持久一致性。它所看到的是經過驗證的對等端與限定範圍的請求，而不是擴充功能登錄表；外部對等端絕不會取得操作員 Bearer 權杖、人工核准通道或無限制的私有管道。[傳輸如何共用同一個引擎](../tasks/17-shared-engine-bootstrap.md) · [Task 26 擴充功能邊界](../tasks/26-final-core-boundary-and-freeze.md)

```mermaid
flowchart TB
    TUI["TUI<br/>終端機呈現"]
    Web["Web / 桌面應用程式<br/>瀏覽器或系統 webview"]
    CLI["CLI / 單次執行"]

    subgraph Transports["傳輸轉接器"]
        Headless["Headless stdio 轉接器<br/>私有管道 + nxa-wire 訊框"]
        Server["Server HTTP/SSE 轉接器<br/>迴路、驗證、靜態 Web 資源"]
    end

    Bootstrap["nxa-bootstrap<br/>設定、憑證、工具、原則、儲存"]
    Core["領域核心<br/>型別、轉換、契約"]
    Runtime["代理程式執行環境<br/>准入、執行、預算、取消"]
    Modes["執行原則<br/>Development 沙箱 · Strict 核准<br/>僅操作員可選的 Unrestricted（外部虛擬機）"]
    Context["上下文引擎：nxa-context<br/>估算、安全縮減、記憶投影"]
    Provider["供應商轉接器<br/>通訊協定與直接/中繼路由"]
    Tools["工具執行轉接器"]
    Container["容器環境 crate<br/>顯式特性建置<br/>0.7 Beta 預設套件中省略"]
    Store["nxa-session<br/>TUI 預設；伺服器需選擇性啟用"]
    Builtin["內建 Rust 程式碼工具"]
    Bridge["指令外掛轉接器<br/>資訊清單 + 沙箱化執行環境"]
    Plugins["使用者安裝的本機指令<br/>檢查、LSP、MCP 橋接"]
    Client["SDK / 獨立用戶端 / 參考對等端<br/>Python · Rust · TypeScript · 測試主機"]
    Boundary["nxa-extensions 邊界<br/>限定範圍授權、觀察、回呼、回執<br/>無 Bearer 權杖、核准通道或無限制管道"]

    TUI <-->|指令 / 事件| Headless
    CLI -->|單次| Bootstrap
    TUI -. "程序內開發後端" .-> Bootstrap
    Web <-->|HTTP + SSE| Server
    Headless --> Bootstrap
    Server --> Bootstrap
    Bootstrap -->|工作階段組裝| Runtime
    Bootstrap -. "明確容器組合" .-> Container
    Bootstrap -->|"開啟所選的儲存"| Store
    Core --- Runtime
    Runtime --> Context
    Context --> Core
    Runtime --> Modes
    Modes --> Tools
    Runtime <-->|供應商連接埠| Provider
    Runtime <-->|"工具連接埠 + 分派/交付檢查"| Tools
    Container -. "檔案與指令執行器" .-> Tools
    Runtime <-->|儲存連接埠| Store
    Tools -->|直接呼叫| Builtin
    Tools --> Bridge
    Bridge -->|"有界 argv 或 stdin"| Plugins
    Client -. "私有 stdio 子處理程序 + SDK" .-> Headless
    Client -. "限定範圍的 HTTP/SSE（選擇性啟用）" .-> Server
    Client -. "peer-v2 Unix 傳輸檢查" .-> Boundary
    Server -. "主機安裝的轉接器<br/>預設停用" .-> Boundary
    Boundary -. "限定範圍的主機操作<br/>在分派/交付時重新檢查" .-> Runtime
```

<details>
<summary>容器拓撲</summary>

本機執行是預設方式。預設 `0.7` Beta 套件省略 Container 特性；顯式原始碼建置仍可啟用 `container`，其受支援的發行版本預計在 Task 29 下恢復。下圖展示這條整合的顯式建置路徑。[實驗性配套程式](../../extensions/apps/container/README.md#local-container-backend-companion)需要相符的主機建置與明確的後端路徑。若該後端無法使用，nxa 會停止，而不會在本機執行命令。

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
    participant Peer as 選用對等端 / 擴充功能
    participant Store as 工作階段儲存

    UI->>Runtime: 提交任務
    Runtime->>Runtime: 解析生效的權限模式與設定檔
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
                Runtime->>Runtime: 驗證模式、範圍、權限並分派
                opt 已設定外部決策供應商
                    Runtime-->>Peer: 限定範圍的請求或觀察
                    Peer-->>Runtime: 具型別的回覆、拒絕或回絕
                end
                opt 需要核准
                    Runtime-->>UI: ApprovalRequired
                    UI->>Runtime: 核准此次確切呼叫
                end
                opt 持久化且具副作用的呼叫
                    Runtime->>Store: 記錄操作意圖
                    Store-->>Runtime: 持續性已確認
                end
                Runtime->>Runtime: 在交付時重新檢查權限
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

- **為 nxa 新增工具。** 在 Web 或桌面端的**設定 → 外掛**中匯入本機指令資訊清單。[選用外掛](../../plugins/README.md)新增 Git 審查、專案檢查、文件查詢、LSP 導覽，以及針對所選 stdio MCP 工具的橋接。每次呼叫都受生效權限模式與精確到單次呼叫的核准原則約束。[外掛指南](../design/04-tool-plugins.md)
- **圍繞 nxa 建置應用程式。** [Python、Rust 與 TypeScript SDK](../../extensions/README.md)使用共用的[通訊協定](../../extensions/protocol/)，用於私有 Headless 子處理程序工作階段與選擇性啟用的[限定範圍 HTTP/SSE 控制](../contracts/07-extension-control.md)。受信任主機會套用限定範圍的授權、觀察、回呼與回執；它保有操作員 Bearer 權杖、憑證、權限與人工核准通道。Task 26 新增 peer-v2 協商契約（[契約](../contracts/08-peer-negotiation.md)、[結構描述](../../extensions/protocol/peer-v2.schema.json)）以及實驗性的 Unix 傳輸檢查（`nxa headless --peer-stdio` / `nxa server --peer-runtime`），由最小化的程序外[參考主機](../../extensions/reference-host/README.md)驗證。它是測試主機，而非 Task 27 的正式主機。核心看到的是經過驗證的限定範圍對等端，而不是擴充功能登錄表，且絕不會暴露無限制的私有管道。
- **試用獨立應用程式。** [Goal](../../extensions/apps/goal/README.md)會要求模型選擇測試，並驗證所選測試涵蓋你的標籤。它不會執行測試。你可以獨立於 nxa 安裝或回滾實驗性的 [Goal 1.0.0 套件](../../extensions/apps/goal/README.md#independent-local-distribution-experimental)。在 macOS 或 Linux 上需要 Node.js 22.18.0 或更新版本。

應用程式層級的擴充功能控制仍屬實驗性且需選擇性啟用。預設 `0.7` Beta 套件省略 Container，且不附帶正式環境的擴充功能主機；[Task 27](../tasks/27-external-extension-host-and-ecosystem.md) 提供正式主機與套件，[Task 29](../tasks/29-external-feature-parity.md) 恢復外部化的第一方功能。

## 安全與信任

伺服器繫結至迴路位址。已設定的供應商與實際工具需要驗證。本機指令遵循所選權限模式：Development 使用強制性的作業系統沙箱（macOS 上為 `sandbox-exec`，Linux 上為 `bwrap`），並在存取範圍外的檔案前詢問；Strict 額外為變更與指令加入逐次確認；Unrestricted 是僅限操作員的原生執行，適用於由外部虛擬機提供隔離的環境。缺少沙箱支援或模式無法使用時會故障關閉，且絕不會將受限模式降級為 Unrestricted。工具網路功能預設開啟，並可獨立於供應商存取而停用。取消不會復原變更。外部對等端與擴充功能經過驗證、限定範圍並需選擇性啟用；它們絕不會取得操作員 Bearer 權杖、核准通道或無限制的私有管道。預設 `0.7` Beta 套件省略 Container；明確的 Container 建置仍屬實驗性。[安全性](../../SECURITY.md) · [安全性設計](../design/06-security.md)

## 專案狀態

**v0.7.0-beta.0 已發佈（Task 26 Beta/預發行版本）。** Task 26 已完成至 26M；`0.7` 系列仍為 Beta/預發行版本，目前不打算發佈穩定 `0.7.0`。該系列凍結了本機權限模型（Strict、Development 與由操作員選擇的 Unrestricted）、核心/擴充功能邊界及具參考主機的 peer-v2 契約，以及 0.7 Beta 套件矩陣（macOS Full DMG，加上 minimal/server+web+tui 套件以及在 `immane/tap` 提供的 Homebrew 配方，Linux minimal/server+web+tui `.tar.gz`，Windows minimal `.tar.gz` 加上 Full 可攜式 ZIP，以及維持不變的 i686 WebVM；Container 在 Task 29 之前從預設套件中省略）。GitHub Latest 仍為 `v0.6.1-beta`（非預發行版本），供預設安裝程式使用；`v0.7.0-beta.0` 是明確下載的預發行版本，也可透過 Homebrew 安裝。應用程式層級的擴充功能控制仍屬實驗性且需選擇性啟用；正式主機與第一方套件屬於 Task 27 及後續任務，Windows 功能對等已移交給 Task 26W。請參閱 [Task 26 狀態](../tasks/26-final-core-boundary-and-freeze.md)、[26M 發佈紀錄](../tasks/evidence/26m-release.md)、[能力矩陣](../tasks/evidence/26m-capability-matrix.md)、[最新已發佈版本的發行說明](../releases/v0.7.0-beta.0.md)與[參與貢獻指南](../../CONTRIBUTING.md)。

### 測試與證據

[測試指南](../testing.md) · [效能量測](../measurements.md) ·
[SWE-bench 執行歷史](../research/agent-benchmarks.md) ·
[16K 上下文實驗](../tasks/10-small-context-optimization.md#2-evidence-and-limits-of-the-existing-experiments)

### 願景

保持執行核心精簡，並為模型提供其所需的證據，而無須重播不斷成長的對話紀錄。上下文估算與壓縮已實作；[語意 IR 與受編譯器啟發的記憶機制](../research/task-context-compiler.md)仍屬研究範疇。

## 授權條款

[MIT](../../LICENSE) · 著作權所有 (c) 2026 Lam K.

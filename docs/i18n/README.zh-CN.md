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
  <strong>随处运行智能体。</strong><br />
  从小型计算机到浏览器。
</p>

<p align="center">
  <strong><a href="https://nxa.lam.wiki/#demo">体验 Playground</a></strong> ·
  <a href="https://github.com/immane/nxa/releases">下载</a> ·
  <a href="#开始使用">安装 CLI</a> ·
  <a href="../index.md">文档</a>
</p>

<p align="center">
  <img src="../icons/nxa-floppy.svg" alt="标有 1.44 MB 的 nxa 软盘" width="216" /><br />
  <strong>一张软盘就能装下的编码智能体。</strong><br />
  一份 1.37 MiB 的 Mac 磁盘映像。五种运行方式。<br />
  <sub>应用 · Web · 服务器 · CLI · TUI</sub>
</p>

<p align="center">
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg" alt="许可证：MIT" /></a>
  <a href="../tasks/26-final-core-boundary-and-freeze.md"><img src="https://img.shields.io/badge/Stage-0.7.0--beta.0-orange.svg" alt="阶段：Beta" /></a>
  <a href="https://github.com/immane/nxa/actions/workflows/ci.yml"><img src="https://github.com/immane/nxa/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
</p>

<p align="center">
  <a href="../../README.md">English</a> · <strong>简体中文</strong> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.de.md">Deutsch</a> · <a href="README.fr.md">Français</a> · <a href="README.es.md">Español</a> · <a href="README.ru.md">Русский</a> · <a href="README.pt-BR.md">Português (Brasil)</a>
</p>

# nxa

让 nxa 追踪缺陷、解释代码库，或做出修改并运行检查。在终端中，按 **Tab** 可在 **Plan** 和 **Build** 之间切换。在 Web 客户端中，选择 **Read only** 即可在不编辑文件或执行命令的情况下进行调查。同一个 Rust 运行时同时驱动这两种界面和桌面应用。

**[v0.7.0-beta.0 是已发布的 Task 26 Beta/预发行版本](https://github.com/immane/nxa/releases/tag/v0.7.0-beta.0)**。它引入了冻结的核心与扩展边界、三种本地权限模式（Strict、Development 以及由操作员选择的 Unrestricted），以及 0.7 Beta 软件包矩阵；目前不计划发布稳定版 `0.7.0`。GitHub Latest 仍为 `v0.6.1-beta`（非预发行版本），因此默认的 curl/PowerShell 安装程序会继续获取 `v0.6.1-beta`；请从其发布页面下载 `v0.7.0-beta.0`，或通过 Homebrew 安装。在 macOS 和 Linux 上，无需安装 Docker、插件或 SDK，就能浏览项目、跨文件修改代码、运行检查并修复失败。从 v0.6.0-beta 升级时，现有配置、已保存的 revision-6 会话和插件授权都会保留。请参阅 [v0.7.0-beta.0 发布说明](../releases/v0.7.0-beta.0.md)。

> **Windows Beta：** 原生 Windows x64 目前仍是受限 Beta：TUI 和 Headless 会话只能读取和列出文件；桌面/Windows Beta Server 增加了有界搜索、新建文件以及固定形态的 MXC PowerShell；尚不支持 `host_patch`、覆盖写、Skills、Helpers、插件、后台任务、container、peer runtime 或 Development/Unrestricted 模式。桌面启动器还依赖 WebView2 和单独分发的固定版本 MXC 组件。原生 Windows 与 macOS/Linux 的功能对等属于冻结后的平台工作，也是原地处理 NTFS checkout 时获得完整功能的路径。Windows Beta 可在 NTFS 上原地使用上述受限工具集。当前如需完整功能，请使用 macOS/Linux 包；WSL2 可以对存放在 WSL ext4 文件系统的仓库运行 Linux x86_64 包，但 `/mnt/c` 上的 NTFS checkout 并不是经过验证的完整功能路径。详见 [Windows 包说明](../../packaging/windows/README.md)。

## 实际效果

<p align="center">
  <img src="../images/demo.gif" alt="nxa 终端演示" width="45%" /> &nbsp; <img src="../images/tui.png" alt="nxa 终端工作区" width="45%" />
  <br />
  <strong>终端</strong> — 键盘优先的工作区，用于编码和审查变更。
</p>

<p align="center">
  <img src="../images/web.png" alt="nxa 内嵌 Web 客户端" width="45%" /> &nbsp; <img src="../images/appearance.png" alt="nxa 外观设置" width="45%" />
  <br />
  <strong>Web 与桌面</strong> — 面向项目、对话和设置的可视化工作区。
</p>

## 体验 Playground

**[打开 Playground →](https://nxa.lam.wiki/#demo)** · 无需安装。

一个 Linux 虚拟机会在浏览器标签页中启动。**App**、**Terminal**、**Files**、**Shell** 和 **Preview** 共享同一个工作区。在 App 或 Terminal 中选择 **Free (Auto)**，无需 API 密钥即可开始，然后粘贴以下提示词：

> 在 `site/index.html` 中构建一个专注计时器，包含 25 分钟倒计时、
> 开始、暂停和重置按钮，以及一个进度环。请使用单个 HTML 文件。

打开 **Preview** 试用计时器，在 **Files** 中查看代码，然后让 nxa 添加一个五分钟的休息时间。若需要服务端示例，可以让它使用 [QuickJS `.qjs` 端点](../../website/README.md)保存已完成的会话。使用 Playground 工具栏中的 **Save** 即可在当前浏览器中保留一个检查点。

代码在浏览器虚拟机中运行。模型请求会发送到你选择的提供商。[Free (Auto)](../../QUICKSTART.md#free-auto) 会将对话上下文、代码和工具结果发送给 Kilo 或 Vireonix，它们可能会记录这些内容或将其用于训练。

<details>
<summary>Playground 架构 · 你的浏览器中运行着什么？</summary>

```mermaid
flowchart TB
    subgraph Browser["浏览器标签页"]
        Views["App · 终端 · 文件 · Shell · 预览"]
        Worker["WebVM Worker · v86"]
        Storage[("本地检查点<br/>OPFS + IndexedDB")]
        Bridge["提供商桥接"]

        subgraph Linux["Linux 客户机"]
            Agent["nxa-webvm-agent"]
            NXA["nxa server · TUI + Headless"]
            Shell["Shell"]
            Site["预览服务器 · QuickJS"]
            Files[("共享文件 · /workspace")]

            Agent <--> NXA
            Agent <--> Shell
            Agent <--> Site
            NXA <--> Files
            Shell <--> Files
            Site <--> Files
        end

        Views <-->|"UI 请求与终端 I/O"| Worker
        Worker <-->|"保存与恢复"| Storage
        Worker <-->|"虚拟控制台通道"| Agent
        Worker <-->|"模型请求与响应"| Bridge
    end

    Bridge <-->|"HTTPS · 流式传输"| Provider["选定的模型提供商"]
```

[探索 WebVM 通道与运行时边界](../../website/README.md#runtime-boundaries)

</details>

## 快速且小巧

| 测量项目 | 结果 |
| --- | --- |
| [Task 26 Full DMG Beta 验证](../tasks/evidence/26m-release.md) | **1,436,998 字节**——App、Web 客户端、服务器、CLI 和 TUI 都能装在一张 1.44 MB 的软盘里，比严格门槛低 37,562 字节。只有 Full DMG 受大小限制。 |
| [本地服务器，0.6.0-beta 候选版本测量](../measurements.md#task-25-combined-macos-builds) | 未配置模型提供商时，七次启动到首次通过健康检查的耗时中位数为 **18.5 ms**，空闲时的 RSS 中位数为 **7.53 MiB**。 |
| [终端热启动，M0 参考构建](../tasks/04-m0-gates.md) | Linux x86_64 上 **12.4 ms** · macOS arm64 上 **32.3 ms**。每个主机 30 次启动中首次输入响应的中位数时间，不包含模型延迟。 |
| 本地 Playground 虚拟机中 10 轮后的 TUI + Headless | **3.35 MiB** 比例集大小（PSS）· **7.63 MiB** 合计常驻集大小（RSS）。 |

<details>
<summary>内存数据包含哪些内容</summary>

我们在 Chrome 中的一个 128 MiB Linux WebVM 里运行了 nxa v0.5.2-beta.0，使用 Kilo 的 `kilo-auto/free` 模型。在九条简短算术提示和一项文件读取任务之后，`/proc/<pid>/smaps_rollup` 报告 TUI 的 PSS 为 1,794 KiB，其 Headless 子进程为 1,634 KiB。与刚完成模型选择时相比，总计**多出 230 KiB**。

PSS 会将共享页在进程间分摊。对 RSS 求和会重复计算共享页。这些是上述两个进程在运行结束时的读数，并非峰值占用，也不包含 Chrome、模拟器或 Web 服务器的内存开销。更长的历史记录和更大的工具可能会占用更多内存。

[更多测量数据与方法](../measurements.md)

</details>

## 手机与小型计算机

**手机和平板。** 在窄屏上，Web 客户端会将侧边栏收进抽屉，并允许你从消息输入框切换项目。要访问运行在另一台机器上的 nxa，你需要建立到该主机的安全隧道。[本地服务器](#在本地运行-web-客户端)仅监听回环地址。

**树莓派。** 我们已在 **Raspberry Pi Zero W v1.1** 和 **Raspberry Pi 3 B+** 上测试了 nxa。当前版本不包含树莓派二进制文件。

在我们的[树莓派 3 B+ 测试](../measurements.md#raspberry-pi-3-compatibility-probe)中，使用自定义 ARMv7 构建的 v0.3.0-alpha 在配备 927 MiB RAM 的板子上完成了一次 11 轮、13 次工具调用的运行。树莓派负责运行智能体和工具，远程提供商负责运行模型。服务器空闲时使用 **3.58 MiB RSS**。

在 Raspberry Pi Zero W 上，两次真实会话构建并本地化了 [Microcosm](https://github.com/immane/microcosm)：一款受 WorldBox 启发的文明模拟游戏，拥有零第三方依赖的 C++17 引擎与 Canvas/Web 客户端。最初的 [201 轮实时编程会话](../measurements.md#raspberry-pi-zero-w-live-coding-session-2026-12-26)耗时 6h15m（在提供商超时后手动恢复一次，session 总墙钟 6h47m），TUI 内存约 10.6 MiB RSS，游戏服务约 4.9 MiB。

<details>
<summary>第二次 i18n 后续会话 · 指标、发现与演示视频</summary>

第二次 [i18n 后续会话](../measurements.md#i18n-follow-up-2026-12-26)用 2h32m52s（289 轮，外加一次 2m57s 的重启跟进使其上线）加入了默认英语、可切换中文的界面，使项目达到约 1.13 万行 C++ 与 Web 源码，两次会话按标价估算的提供商总费用约 $1.10。测量还记录了设备端编译带来的 swap 压力、无头浏览器检查，以及这些运行暴露的 harness 问题：600 秒超时且不自动重试、i18n 运行后线上服务未更新、以及假 DOM smoke 测试卡住约 32 分钟。

https://github.com/user-attachments/assets/5bc2164f-d3b6-4c6c-95a8-061459f012ad

<p align="center">
  <sub><strong>Microcosm</strong> — 由 nxa 在 Raspberry Pi Zero W 上构建并本地化 · <a href="https://github.com/immane/microcosm">源码</a> · <a href="https://github.com/immane/microcosm/blob/main/media/microcosm-intro-16x9.mp4">1080p MP4（48.8 秒）</a></sub>
</p>

</details>

## 你可以做什么

- **审查变更。** 搜索项目，跨文件追踪调用，并通过所选权限模式运行检查：沙箱化的 Development（默认）、Strict，或在由外部虚拟机提供隔离的环境中由操作员选择的 Unrestricted。在编辑前让 nxa 解释差异。
- **选择你的模型。** 使用 Free，连接 DeepSeek、OpenAI、Anthropic 或 OpenRouter 等提供商，或在本地运行 [Ollama](../../QUICKSTART.md#test-a-real-llm-local-ollama-end-to-end)。
- **在运行期间继续工作。** 在 Web 和桌面端，可以排队后续消息、引导下一轮，或提出独立的 `/btw` 问题。在受支持的本地项目中，Helpers 可以并行探索或编辑不同的文件。
- **检查后台命令。** 在 macOS 或 Linux 上新建的本地开发会话中，可在 Web 或打包的 TUI 中使用 `/tasks` 查看最近的输出或停止命令。v0.6.1-beta 系列修复了一个在多个命令同时产生输出时可能丢失字节的缺陷。
- **从上次中断处继续。** 在 macOS 上，可以在 App 中关闭对话，再到 TUI 中继续。在 Windows 上，桌面端、TUI、Headless 和 CLI 会话共享一个私有的 revision-6 检出存储。恢复会话绝不会重放工具调用。
- **连接应用程序或独立客户端。** [Python、Rust 和 TypeScript SDK](../../extensions/README.md)使用限定范围的授权、观察与回执，但不会获得操作员 Bearer 令牌或审批通道；Task 26 的 peer-v2 契约与参考宿主仍属实验性，直到 Task 27 的生产宿主完成。参见[扩展](#扩展)。
- **自动化任务。** 使用 `nxa run "Explain HTTP 429"` 发送[无工具的提示词](../../QUICKSTART.md#run-one-prompt-from-the-command-line)，或从 [Python](../../extensions/sdk/python/README.md)、[Rust](../../extensions/sdk/rust/README.md) 或 [TypeScript](../../extensions/sdk/typescript/README.md) 驱动 Headless 会话。

## 开始使用

**升级？** 请阅读 [v0.7.0-beta.0 发布说明](../releases/v0.7.0-beta.0.md)了解 0.7 Beta，并阅读 [v0.6.1-beta 说明](../releases/v0.6.1-beta.md)了解 GitHub Latest 渠道。来自 v0.6.0-beta 的现有 revision-6 会话、配置和插件授权仍然兼容；旧的、混合的或带有 `.migration.json` 标记的会话存储会被拒绝且不作修改：[备份旧存储并重新开始](../contracts/04-session-store.md#clean-cut-reset-downgrade-and-deletion)。当前存储不会导入或转换旧快照，拒绝时旧文件保持不变。0.7 Beta 系列仍为预发行版本；其提取、兼容性与迁移记录见 [26M 发布记录](../tasks/evidence/26m-release.md)和[能力矩阵](../tasks/evidence/26m-capability-matrix.md)。

**终端 · macOS Apple Silicon / Linux x86_64**

```sh
curl -fsSL https://raw.githubusercontent.com/immane/nxa/main/scripts/get.sh | sh
```

**Windows x64 · PowerShell**

```powershell
irm https://raw.githubusercontent.com/immane/nxa/main/scripts/get.ps1 | iex
```

安装程序会从 GitHub Latest 获取最新的非预发行终端资源（当前为 `v0.6.1-beta`）并验证其 SHA-256 校验和。由于 `v0.7.0-beta.0` 被标记为预发行版本，请从发布页面显式下载其终端资源，或通过 Homebrew 安装。在 macOS 和 Linux 上，安装程序会将 `nxa` 放入 `~/.local/bin`。启动 TUI 前，请先在服务器的项目目录中注册你的项目文件夹，或[在 `tui.json` 中映射默认工作区](../../QUICKSTART.md#tui-shared-and-local-saved-sessions)。TUI 需要此映射才能打开共享历史记录。

在项目中运行 `nxa`，选择 **Free (Auto)** 或连接提供商，然后试试：*“追踪这个项目的启动流程，并告诉我应该在哪里添加测试。”* 使用 `:connect` 或 `/connect` 添加提供商，使用 `:model` 切换模型。`nxa sessions list` 会显示已保存的会话（在 Windows 上使用 `.\nxa-cli.exe sessions list --project <checkout> --json`）。在 Windows 上，TUI 和桌面端使用私有的 revision-6 检出存储；旧的、混合的或不受支持的快照布局会被拒绝且不作修改，可以备份后重置。

[安装程序详情与 Beta 回退方案](../../QUICKSTART.md#install-the-terminal) ·
[从源码构建](../../QUICKSTART.md#start-from-source)

### 软件包与手动下载

`0.7` Beta 软件包矩阵将完整的桌面 App、server+web+tui 终端/浏览器包以及最小化的 CLI/headless/Server API 包区分开来。只有 macOS Full DMG 受严格的 `< 1,474,560` 字节软盘门槛限制；minimal 和 server+web+tui 则在不套用该门槛的情况下计量。`0.7.0-beta.0` 产物已发布在[发布页面](https://github.com/immane/nxa/releases/tag/v0.7.0-beta.0)上，Homebrew 公式已发布在 `immane/tap` 中；由于 0.7 是预发行版本，GitHub Latest 仍为 `v0.6.1-beta`。

| 平台 | 软件包 | 内容 | 启动 |
| --- | --- | --- | --- |
| macOS，Apple Silicon | **Full** `.dmg` | App、内嵌 Web、Server、TUI、CLI 和 Headless | 将 `nxa.app` 拖到“应用程序”文件夹。要使用终端，请运行 `/Applications/nxa.app/Contents/Resources/nxa tui`。 |
| macOS，Apple Silicon | **server+web+tui** `.tar.gz` / Homebrew `nxa` | CLI、Headless、Server、内嵌 Web 和 TUI；不含桌面 App | 解压并运行 `python3 install.py "$HOME/.local/bin"`。从 [tap](https://github.com/immane/homebrew-tap)：`brew install immane/tap/nxa`。 |
| macOS，Apple Silicon | **minimal** `.tar.gz` / Homebrew `nxa-runtime` | CLI、`headless --stdio` 和 Server API；TUI/Web/App 已禁用 | 解压并运行 `python3 install.py "$HOME/.local/bin"`。从 [tap](https://github.com/immane/homebrew-tap)：`brew install immane/tap/nxa-runtime`。 |
| Linux，x86_64 | **minimal** / **server+web+tui** `.tar.gz` | 相同的 minimal 与 server+web+tui 拆分，但不含桌面 App | 解压并运行 `python3 install.py "$HOME/.local/bin"`；运行 `nxa` 以启动终端或 Server。 |
| Windows 11，x64 | **minimal** `.tar.gz` | CLI、Headless 和 Server API（`nxa-cli.exe`） | 解压并运行 `.\nxa-cli.exe` 以使用 CLI/Headless/Server；TUI/Web/App 已禁用。 |
| Windows 11，x64 | **Full** `.zip` | 桌面 App（`nxa.exe`）和带 WebView2/MXC 的控制台/后端（`nxa-cli.exe`） | 解压 ZIP 并运行 `.\nxa-cli.exe tui`，或打开 `nxa.exe` 以使用桌面 Beta 版。 |
| i686 WebVM | `nxa-i686-linux-musl` | 浏览器客户机二进制文件；Task 26 未作更改 | 供 [Playground](#体验-playground) 使用；无原生安装。 |

Homebrew 公式 `nxa` 和 `nxa-runtime` 都会安装可执行文件 `nxa` 并声明冲突，因此只能安装其中一个。Windows Beta 桌面启动器需要 WebView2 以及单独发布的固定版本 [MXC 组件](../../packaging/windows/README.md)（`mxc-component-v1.1.0`）；终端无需 MXC 即可运行。macOS Beta 软件包采用 ad-hoc 签名：通过 Homebrew 和 `curl` 下载的文件不会被隔离，运行时不会出现 Gatekeeper 提示；而通过浏览器下载的 DMG 或 `.tar.gz` 会被隔离，可能需要显式选择“仍要打开”（Open Anyway）；Developer ID 签名和公证仍属于未来稳定版本的工作。

### 在本地运行 Web 客户端

运行 `nxa server`（在 Windows ZIP 中为 `.\nxa-cli.exe server`），然后打开 [http://127.0.0.1:8471/](http://127.0.0.1:8471/) 浏览界面。服务器已包含 Web 客户端。默认情况下，工作区工具和项目目录处于关闭状态（`--tools none`）；已移除的 `--tools fake` 会被拒绝，并提示改用 `--tools none`。在 macOS 和 Linux 上，使用 `--tools real` 时，本地工具默认采用 Development，并接受 `--permission-mode strict|development|unrestricted`；只有操作员可以选择 Unrestricted，而且缺少沙箱时绝不会从 Strict 或 Development 回退到原生执行。在 Linux 和 macOS 上，单独启动的 `nxa server` 若使用 `--tools real` 及其所需的身份验证令牌，在未选择工具根目录时会将 `~/nxa-workspace` 创建或复用为默认工作区，而不是使用当前目录。显式 `--tools-root` 会覆盖 `defaults.launch.tools_root`，而不可用的显式根目录会使启动失败且不会回退；需要当前目录的调用方必须传入 `--tools-root "$PWD"`。TUI/Headless、WebVM、容器显式授权以及独立的 Windows Beta 保持其现有约束；桌面应用会复用其选定的启动目录。此默认工作区行为属于已发布的 `0.7.0-beta.0` Beta 版本。

若要聊天，包括使用 **Free (Auto)**，请将 `NXA_SERVER_TOKEN` 设置为一个随机的 64 字符十六进制令牌。启动 `nxa server --auth-token-env NXA_SERVER_TOKEN`，并在**设置**中输入相同的令牌。这只会验证你的浏览器与本地服务器之间的身份，而不会验证模型提供商。配置模型后，客户端会直接打开真实工作区；未配置模型时，它会打开提供商设置，同时仍可使用受同意确认约束的 Free (Auto)，并且绝不会启动模拟对话。有关项目工具和权限，请参阅 [Web 设置](../design/14-web-client.md)。

## 架构

打包的终端通过 stdio 与私有的 Headless 子进程通信。浏览器和桌面应用使用回环 HTTP/SSE 服务器。两条路径都通过 `nxa-bootstrap` 组装同一个运行时，由该运行时负责执行、准入、权限、人工审批、凭据、工作区隔离、预算、取消以及持久一致性。它看到的是经过身份验证的对等端和限定范围的请求，而不是扩展注册表；外部对等端绝不会获得操作员 Bearer 令牌、人工审批通道或无限制的私有管道。[传输如何共享同一个引擎](../tasks/17-shared-engine-bootstrap.md) · [Task 26 扩展边界](../tasks/26-final-core-boundary-and-freeze.md)

```mermaid
flowchart TB
    TUI["TUI<br/>终端呈现"]
    Web["Web / 桌面应用<br/>浏览器或系统 webview"]
    CLI["CLI / 一次性执行"]

    subgraph Transports["传输适配器"]
        Headless["Headless stdio 适配器<br/>私有管道 + nxa-wire 帧"]
        Server["Server HTTP/SSE 适配器<br/>回环、身份验证、静态 Web 资源"]
    end

    Bootstrap["nxa-bootstrap<br/>配置、凭据、工具、策略、存储"]
    Core["领域核心<br/>类型、转换、契约"]
    Runtime["智能体运行时<br/>准入、运行、预算、取消"]
    Modes["执行策略<br/>Development 沙箱 · Strict 审批<br/>仅操作员可选的 Unrestricted（外部虚拟机）"]
    Context["上下文引擎：nxa-context<br/>估算、安全缩减、记忆投影"]
    Provider["提供商适配器<br/>协议与直接/中继路由"]
    Tools["工具执行适配器"]
    Container["容器环境 crate<br/>显式特性构建<br/>0.7 Beta 默认软件包中省略"]
    Store["nxa-session<br/>TUI 默认；服务器需显式启用"]
    Builtin["内置 Rust 编码工具"]
    Bridge["命令插件适配器<br/>清单 + 沙箱化运行时"]
    Plugins["用户安装的本地命令<br/>检查、LSP、MCP 桥接"]
    Client["SDK / 独立客户端 / 参考对等端<br/>Python · Rust · TypeScript · 测试宿主"]
    Boundary["nxa-extensions 边界<br/>限定范围授权、观察、回调、回执<br/>无 Bearer 令牌、审批通道或无限制管道"]

    TUI <-->|命令 / 事件| Headless
    CLI -->|一次性| Bootstrap
    TUI -. "进程内开发后端" .-> Bootstrap
    Web <-->|HTTP + SSE| Server
    Headless --> Bootstrap
    Server --> Bootstrap
    Bootstrap -->|会话组装| Runtime
    Bootstrap -. "显式容器组合" .-> Container
    Bootstrap -->|"打开选定的存储"| Store
    Core --- Runtime
    Runtime --> Context
    Context --> Core
    Runtime --> Modes
    Modes --> Tools
    Runtime <-->|提供商端口| Provider
    Runtime <-->|"工具端口 + 分派/交付检查"| Tools
    Container -. "文件与命令执行器" .-> Tools
    Runtime <-->|存储端口| Store
    Tools -->|直接调用| Builtin
    Tools --> Bridge
    Bridge -->|"有界 argv 或 stdin"| Plugins
    Client -. "私有 stdio 子进程 + SDK" .-> Headless
    Client -. "限定范围的 HTTP/SSE（需显式启用）" .-> Server
    Client -. "peer-v2 Unix 传输检查" .-> Boundary
    Server -. "宿主安装的适配器<br/>默认禁用" .-> Boundary
    Boundary -. "限定范围的宿主操作<br/>在分派/交付时重新检查" .-> Runtime
```

<details>
<summary>容器拓扑</summary>

本地执行是默认方式。默认 `0.7` Beta 软件包省略 Container 特性；显式源码构建仍可启用 `container`，其受支持的发行版本计划在 Task 29 下恢复。下图展示了这条集成的显式构建路径。[实验性配套程序](../../extensions/apps/container/README.md#local-container-backend-companion)需要匹配的宿主构建和显式后端路径。如果该后端不可用，nxa 会停止执行，而不是在本地运行命令。

```mermaid
flowchart LR
    Runtime["Bootstrap / 运行时<br/>本地或需显式启用的容器工具"]
    ContainerTools["由特性开关控制的容器适配器<br/>文件工具 + host_exec"]
    Session["一次性或受管分配<br/>运行租约、Plan / Build、隔离区"]
    Transport["有界 Docker CLI 传输"]
    Owner["仅属主可访问的状态记录<br/>有残留时故障关闭"]
    Daemon["本地 Docker Engine<br/>或 Docker Desktop 虚拟机"]
    Gateway["网关容器<br/>nftables + DNS"]
    Workload["Build 或 Plan 工作负载容器<br/>keeper + worker"]
    Workspace["选定的宿主机项目<br/>主项目 + 显式额外挂载"]

    Runtime -->|"显式容器选择"| ContainerTools
    ContainerTools <--> Session
    Session --> Transport
    Session --> Owner
    Transport <--> Daemon
    Daemon --> Gateway
    Daemon --> Workload
    Workload -. "共享网络命名空间" .-> Gateway
    Workspace -->|"只读或读写绑定"| Workload
```

</details>

<details>
<summary>智能体执行时序</summary>

该时序展示启用持久化的情况；最终检查点并不意味着执行可在崩溃后恢复。

```mermaid
sequenceDiagram
    autonumber
    participant UI as 前端
    participant Runtime
    participant Provider
    participant Tool
    participant Peer as 可选对等端 / 扩展
    participant Store as 会话存储

    UI->>Runtime: 提交任务
    Runtime->>Runtime: 解析生效的权限模式与配置档案
    Runtime-->>UI: RunStarted

    loop 限制范围内的模型/工具循环
        Runtime->>Provider: 请求有界轮次
        loop 流式片段
            Provider-->>Runtime: 归一化增量
            Runtime-->>UI: 批量文本 / 预览
        end
        Provider-->>Runtime: 完成轮次

        opt 完整轮次请求工具
            loop 按声明顺序的每次调用
                Runtime->>Runtime: 校验模式、范围、权限并分派
                opt 已配置外部决策提供商
                    Runtime-->>Peer: 限定范围的请求或观察
                    Peer-->>Runtime: 类型化回复、拒绝或回绝
                end
                opt 需要审批
                    Runtime-->>UI: ApprovalRequired
                    UI->>Runtime: 批准此次确切调用
                end
                opt 持久化且有副作用的调用
                    Runtime->>Store: 记录操作意图
                    Store-->>Runtime: 持久性已确认
                end
                Runtime->>Runtime: 在交付时重新检查权限
                Runtime->>Tool: 执行限定范围的调用
                Tool-->>Runtime: 结果与效果状态
                Runtime->>Store: 记录轮次与结果
                Runtime-->>UI: ToolFinished
            end
        end
    end

    Runtime->>Store: 保存最终检查点
    Store-->>Runtime: 持久化状态
    Runtime-->>UI: RunFinished
```

</details>

### 扩展

- **为 nxa 添加工具。** 在 Web 或桌面端的**设置 → 插件**中导入本地命令清单。[可选插件](../../plugins/README.md)添加 Git 审查、项目检查、文档获取、LSP 导航，以及针对选定 stdio MCP 工具的桥接。每次调用都受生效权限模式与精确到单次调用的审批策略约束。[插件指南](../design/04-tool-plugins.md)
- **围绕 nxa 构建应用程序。** [Python、Rust 和 TypeScript SDK](../../extensions/README.md)使用共享的[协议](../../extensions/protocol/)，用于私有 Headless 子进程会话和需显式启用的[限定范围 HTTP/SSE 控制](../contracts/07-extension-control.md)。受信任宿主会应用限定范围的授权、观察、回调和回执；它保留操作员 Bearer 令牌、凭据、权限和人工审批通道。Task 26 新增了 peer-v2 协商契约（[契约](../contracts/08-peer-negotiation.md)、[结构定义](../../extensions/protocol/peer-v2.schema.json)）以及一个实验性的 Unix 传输检查（`nxa headless --peer-stdio` / `nxa server --peer-runtime`），由最小化的进程外[参考宿主](../../extensions/reference-host/README.md)进行验证。它是一个测试宿主，而不是 Task 27 的生产宿主。核心看到的是经过身份验证的限定范围对等端，而不是扩展注册表，并且绝不会暴露无限制的私有管道。
- **试用独立应用。** [Goal](../../extensions/apps/goal/README.md)会要求模型选择测试，并验证所选测试覆盖你的标签。它不会运行测试。可以独立于 nxa 安装或回滚实验性的 [Goal 1.0.0 包](../../extensions/apps/goal/README.md#independent-local-distribution-experimental)。在 macOS 或 Linux 上需要 Node.js 22.18.0 或更高版本。

应用级扩展控制仍属实验性且需显式启用。默认 `0.7` Beta 软件包省略 Container，且不附带生产扩展宿主；[Task 27](../tasks/27-external-extension-host-and-ecosystem.md) 提供生产宿主和软件包，[Task 29](../tasks/29-external-feature-parity.md) 恢复外部化的第一方功能。

## 安全与信任

服务器绑定到回环地址。已配置的提供商和真实工具需要身份验证。本地命令遵循所选权限模式：Development 使用强制性的操作系统沙箱（macOS 上为 `sandbox-exec`，Linux 上为 `bwrap`），并在访问范围外的文件前询问；Strict 额外为变更和命令增加逐次确认；Unrestricted 是仅限操作员的原生执行，适用于由外部虚拟机提供隔离的环境。缺少沙箱支持或模式不可用时会故障关闭，且绝不会把受限模式降级为 Unrestricted。工具网络访问默认开启，并可独立于提供商访问而禁用。取消不会撤销更改。外部对等端和扩展经过身份验证、限定范围并需显式启用；它们绝不会获得操作员 Bearer 令牌、审批通道或无限制的私有管道。默认 `0.7` Beta 软件包省略 Container；显式 Container 构建仍属实验性。[安全](../../SECURITY.md) · [安全设计](../design/06-security.md)

## 项目状态

**v0.7.0-beta.0 已发布（Task 26 Beta/预发行版本）。** Task 26 已完成至 26M；`0.7` 系列仍为 Beta/预发行版本，目前不计划发布稳定版 `0.7.0`。该系列冻结了本地权限模型（Strict、Development 和由操作员选择的 Unrestricted）、核心/扩展边界及带参考宿主的 peer-v2 契约，以及 0.7 Beta 软件包矩阵（macOS Full DMG，加上 minimal/server+web+tui 软件包以及 `immane/tap` 的 Homebrew 公式，Linux minimal/server+web+tui `.tar.gz`，Windows minimal `.tar.gz` 加上 Full 便携 ZIP，以及保持不变的 i686 WebVM；Container 在 Task 29 之前从默认软件包中省略）。GitHub Latest 仍为 `v0.6.1-beta`（非预发行版本），供默认安装程序使用；`v0.7.0-beta.0` 是显式下载的预发行版本，也可通过 Homebrew 安装。应用级扩展控制仍属实验性且需显式启用；生产宿主和第一方软件包属于 Task 27 及后续任务，Windows 功能对等已移交给 Task 26W。参见 [Task 26 状态](../tasks/26-final-core-boundary-and-freeze.md)、[26M 发布记录](../tasks/evidence/26m-release.md)、[能力矩阵](../tasks/evidence/26m-capability-matrix.md)、[最新已发布版本的发布说明](../releases/v0.7.0-beta.0.md)以及[参与贡献指南](../../CONTRIBUTING.md)。

### 测试与证据

[测试指南](../testing.md) · [性能测量](../measurements.md) ·
[SWE-bench 运行历史](../research/agent-benchmarks.md) ·
[16K 上下文实验](../tasks/10-small-context-optimization.md#2-evidence-and-limits-of-the-existing-experiments)

### 愿景

保持执行核心小巧，并为模型提供其所需的证据，而无需重放不断增长的对话记录。上下文估算与压缩已实现；[语义 IR 与受编译器启发的记忆机制](../research/task-context-compiler.md)仍属研究范畴。

## 许可证

[MIT](../../LICENSE) · 版权所有 (c) 2026 Lam K.

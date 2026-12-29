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
  一份 1.39 MiB 的 Mac 磁盘映像。五种运行方式。<br />
  <sub>应用 · Web · 服务器 · CLI · TUI</sub>
</p>

<p align="center">
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg" alt="许可证：MIT" /></a>
  <a href="../releases/v0.6.0-beta.md"><img src="https://img.shields.io/badge/Stage-0.7.0--beta.0-orange.svg" alt="阶段：Beta" /></a>
  <a href="https://github.com/immane/nxa/actions/workflows/ci.yml"><img src="https://github.com/immane/nxa/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
</p>

<p align="center">
  <a href="../../README.md">English</a> · <strong>简体中文</strong> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.de.md">Deutsch</a> · <a href="README.fr.md">Français</a> · <a href="README.es.md">Español</a> · <a href="README.ru.md">Русский</a> · <a href="README.pt-BR.md">Português (Brasil)</a>
</p>

# nxa

让 nxa 追踪缺陷、解释代码库，或做出修改并运行检查。在终端中，按 **Tab** 可在 **Plan** 和 **Build** 之间切换。在 Web 客户端中，选择 **Read only** 即可在不编辑文件或执行命令的情况下进行调查。同一个 Rust 运行时同时驱动这两种界面和桌面应用。

**[v0.6.0-beta 已发布](https://github.com/immane/nxa/releases/tag/v0.6.0-beta)**：在 macOS 和 Linux 上，无需安装 Docker、插件或 SDK，就能浏览项目、跨文件修改代码、运行检查并修复发现的问题。从 v0.5.4-beta.1 升级时，现有配置、已保存的会话和插件授权都会保留。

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
| [Apple Silicon DMG，已发布的 v0.6.0-beta](https://github.com/immane/nxa/releases/tag/v0.6.0-beta) | **1,453,034 字节**——App、Web 客户端、服务器、CLI 和 TUI 都能装在一张 1.44 MB 的软盘里。 |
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

- **审查变更。** 搜索项目，跨文件追踪调用，并用沙箱化命令运行检查。在编辑前让 nxa 解释差异。
- **选择你的模型。** 使用 Free，连接 DeepSeek、OpenAI、Anthropic 或 OpenRouter 等提供商，或在本地运行 [Ollama](../../QUICKSTART.md#test-a-real-llm-local-ollama-end-to-end)。
- **在运行期间继续工作。** 在 Web 和桌面端，可以排队后续消息、引导下一轮，或提出独立的 `/btw` 问题。在受支持的本地项目中，Helpers 可以并行探索或编辑不同的文件。
- **检查后台命令。** 在 macOS 或 Linux 上新建的本地开发会话中，可在 Web 或打包的 TUI 中使用 `/tasks` 查看最近的输出或停止命令。本版本修复了一个在多个命令同时产生输出时可能丢失字节的缺陷。
- **从上次中断处继续。** 在 macOS 上，可以在 App 中关闭对话，再到 TUI 中继续。恢复会话绝不会重放工具调用。
- **自动化任务。** 使用 `nxa run "Explain HTTP 429"` 发送[无工具的提示词](../../QUICKSTART.md#run-one-prompt-from-the-command-line)，或从 [Python](../../extensions/sdk/python/README.md)、[Rust](../../extensions/sdk/rust/README.md) 或 [TypeScript](../../extensions/sdk/typescript/README.md) 驱动 Headless 会话。

## 开始使用

**在 macOS 或 Linux 上升级？**请先阅读[发布说明](../releases/v0.6.0-beta.md)。下方的安装程序会获取 `v0.6.0-beta`，并保留你在 v0.5.4-beta.1 中的配置、已保存的 v6 会话和插件授权。如果你从 v0.5.2-beta.4 或更早版本升级，请先阅读[升级指南](../releases/v0.5.2-beta.1.md)。独立的迁移脚本仅适用于 macOS，现已移除。如果会话存储格式为 v5 或更早版本，请[备份旧存储后重新开始](../contracts/04-session-store.md#clean-cut-reset-downgrade-and-deletion)。当前存储不导入或转换旧快照。

**终端 · macOS Apple Silicon / Linux x86_64**

```sh
curl -fsSL https://raw.githubusercontent.com/immane/nxa/main/scripts/get.sh | sh
```

**Windows x64 · PowerShell**

```powershell
irm https://raw.githubusercontent.com/immane/nxa/main/scripts/get.ps1 | iex
```

在 macOS 和 Linux 上，安装程序会将 `nxa` 放入 `~/.local/bin`。启动 TUI 前，请先在服务器的项目目录中注册你的项目文件夹，或[在 `tui.json` 中映射默认工作区](../../QUICKSTART.md#tui-shared-and-local-saved-sessions)。TUI 需要此映射才能打开共享历史记录。

在项目中运行 `nxa`，选择 **Free (Auto)** 或连接提供商，然后试试：*“追踪这个项目的启动流程，并告诉我应该在哪里添加测试。”* 使用 `:connect` 或 `/connect` 添加提供商，使用 `:model` 切换模型。在 macOS 和 Linux 上，`nxa sessions list` 会显示已保存的会话。

[安装程序详情与 Beta 回退方案](../../QUICKSTART.md#install-the-terminal) ·
[从源码构建](../../QUICKSTART.md#start-from-source)

### 桌面端与手动下载

从 [GitHub Releases](https://github.com/immane/nxa/releases) 选择下方对应的软件包。每个软件包都包含终端、带有内嵌 Web 客户端的服务器，以及 Headless。

| 平台 | 下载 | 启动 |
| --- | --- | --- |
| macOS，Apple Silicon | `.dmg` | 将 `nxa.app` 拖到“应用程序”文件夹。要使用终端，请运行 `/Applications/nxa.app/Contents/Resources/nxa tui`。 |
| Linux，x86_64 | `.tar.gz` | 在解压后的 `nxa-…` 目录中运行 `python3 install.py "$HOME/.local/bin"`。从已映射的项目文件夹中启动 `nxa tui`。 |
| Windows 11，x64 | `.zip` | 解压整个 ZIP。在 PowerShell 中运行 `.\nxa-cli.exe tui`，或打开 `nxa.exe` 以使用桌面 Beta 版（需搭配 [WebView2 和 MXC](../../packaging/windows/README.md)）。 |

**Windows Beta 版：** 全新安装后请使用终端。桌面启动器需要 WebView2 和经过验证的 MXC 组件。固定版本的 MXC 下载尚未发布。终端无需 MXC 即可运行。

### 在本地运行 Web 客户端

运行 `nxa server`（在 Windows ZIP 中为 `.\nxa-cli.exe server`），然后打开 [http://127.0.0.1:8471/](http://127.0.0.1:8471/) 浏览界面。服务器已包含 Web 客户端。默认情况下，工作区工具处于关闭状态。

若要聊天（包括使用 **Free (Auto)**），请将 `NXA_SERVER_TOKEN` 设置为一个随机的 64 字符十六进制令牌。启动 `nxa server --auth-token-env NXA_SERVER_TOKEN`，并在**设置**中输入相同的令牌。这只会验证你的浏览器与本地服务器之间的身份，而不会验证模型提供商。有关项目工具和权限，请参阅 [Web 设置](../design/14-web-client.md)。

## 架构

打包的终端通过 stdio 与私有的 Headless 子进程通信。浏览器和桌面应用使用回环 HTTP/SSE 服务器。两条路径都通过 `nxa-bootstrap` 组装同一个运行时，由该运行时负责执行、策略和取消。[传输如何共享同一个引擎](../tasks/17-shared-engine-bootstrap.md)

```mermaid
flowchart TB
    TUI["TUI<br/>终端呈现"]
    Web["Web / 桌面应用<br/>浏览器或系统 webview"]

    subgraph Transports["传输适配器"]
        Headless["Headless stdio 适配器<br/>私有管道 + nxa-wire 帧"]
        Server["Server HTTP/SSE 适配器<br/>回环、身份验证、静态 Web 资源"]
    end

    Bootstrap["nxa-bootstrap<br/>配置、凭据、工具、策略、存储"]
    Core["领域核心<br/>类型、转换、契约"]
    Runtime["智能体运行时<br/>策略、生命周期、取消"]
    Context["上下文引擎：nxa-context<br/>估算、安全缩减、记忆投影"]
    Provider["提供商适配器<br/>协议与直接/中继路由"]
    Tools["工具执行适配器"]
    Container["容器环境 crate<br/>网关、工作进程、分配、生命周期"]
    Store["nxa-session<br/>TUI 默认；服务器需显式启用"]
    Builtin["内置 Rust 编码工具"]
    Bridge["命令插件适配器<br/>清单 + 沙箱化运行时"]
    Plugins["用户安装的本地命令<br/>检查、LSP、MCP 桥接"]
    App["可选应用宿主 / SDK<br/>Python · Rust · TypeScript"]
    Extension["nxa-extensions<br/>限定范围授权、回执、观察、协议"]

    TUI <-->|命令 / 事件| Headless
    TUI -. "进程内开发后端" .-> Bootstrap
    Web <-->|HTTP + SSE| Server
    Headless --> Bootstrap
    Server --> Bootstrap
    Bootstrap -->|会话组装| Runtime
    Bootstrap -. "需显式启用的容器组合" .-> Container
    Bootstrap -->|"打开选定的存储"| Store
    Core --- Runtime
    Runtime --> Context
    Context --> Core
    Runtime <-->|提供商端口| Provider
    Runtime <-->|工具端口| Tools
    Container -. "文件与命令执行器" .-> Tools
    Runtime <-->|存储端口| Store
    Tools -->|直接调用| Builtin
    Tools --> Bridge
    Bridge -->|"有界 argv 或 stdin"| Plugins
    App -. "私有 stdio 子进程 + SDK" .-> Headless
    App -. "限定范围的 HTTP/SSE" .-> Server
    Server -. "宿主安装的适配器<br/>默认禁用" .-> Extension
    Extension -.-> Core
```

<details>
<summary>容器拓扑</summary>

命令默认在本地执行。macOS 和 Linux 发行包内置了容器后端，只有为项目选择 Docker 后才会启用，如下图所示。若要试用[实验性独立后端](../../extensions/apps/container/README.md#local-container-backend-companion)，需要配套的宿主程序，并手动指定后端路径。后端不可用时，nxa 会停止执行，不会改在本地运行命令。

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
    participant Store as 会话存储

    UI->>Runtime: 提交任务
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
                Runtime->>Runtime: 校验并授权
                opt 需要审批
                    Runtime-->>UI: ApprovalRequired
                    UI->>Runtime: 批准此次确切调用
                end
                opt 持久化且有副作用的调用
                    Runtime->>Store: 记录操作意图
                    Store-->>Runtime: 持久性已确认
                end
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

- **为 nxa 添加工具。** 在 Web 或桌面端的**设置 → 插件**中导入本地命令清单。[可选插件](../../plugins/README.md)添加 Git 审查、项目检查、文档获取、LSP 导航，以及针对选定 stdio MCP 工具的桥接。[插件指南](../design/04-tool-plugins.md)
- **围绕 nxa 构建应用程序。** [Python、Rust 和 TypeScript SDK](../../extensions/README.md)使用相同的[协议](../../extensions/protocol/)。可以启动私有的 Headless 子进程，或连接到显式启用[限定范围的 HTTP/SSE 控制](../contracts/07-extension-control.md)的受信任宿主。宿主保留对凭据、权限和审批的控制权。
- **试用独立应用。** [Goal](../../extensions/apps/goal/README.md)会要求模型选择测试，并验证所选测试覆盖你的标签。它不会运行测试。可以独立于 nxa 安装或回滚实验性的 [Goal 1.0.0 包](../../extensions/apps/goal/README.md#independent-local-distribution-experimental)。在 macOS 或 Linux 上需要 Node.js 22.18.0 或更高版本。

## 安全与信任

服务器绑定到回环地址。已配置的提供商和真实工具需要身份验证。本地命令需要操作系统沙箱。使用 `--strict-tools` 确认变更和命令。工具网络访问默认开启，并可独立于提供商访问而禁用。取消不会撤销更改。容器执行属于实验性功能。[安全](../../SECURITY.md) ·
[安全设计](../design/06-security.md)

## 项目状态

**v0.7.0-beta.0.** `0.6.x` 系列专注于修复和兼容性。应用级扩展控制仍属实验性功能，需显式启用。请参阅[发布说明](../releases/v0.6.0-beta.md)、[平台检查和发布记录](../tasks/25-core-stabilization-and-modularization.md#25h--release-060-beta-and-freeze-criteria)以及[参与贡献指南](../../CONTRIBUTING.md)。

### 测试与证据

[测试指南](../testing.md) · [性能测量](../measurements.md) ·
[SWE-bench 运行历史](../research/agent-benchmarks.md) ·
[16K 上下文实验](../tasks/10-small-context-optimization.md#2-evidence-and-limits-of-the-existing-experiments)

### 愿景

保持执行核心小巧，并为模型提供其所需的证据，而无需重放不断增长的对话记录。上下文估算与压缩已实现；[语义 IR 与受编译器启发的记忆机制](../research/task-context-compiler.md)仍属研究范畴。

## 许可证

[MIT](../../LICENSE) · 版权所有 (c) 2026 Lam K.

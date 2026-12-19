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
  <em>小巧，源于设计。</em>
</p>

<p align="center">
  <img src="../icons/nxa-floppy.svg" alt="标有 1.44 MB 的 nxa 软盘" width="216" /><br />
  <strong>一次 Mac 下载。五种运行方式。</strong><br />
  <sub>应用 · Web · 服务器 · CLI · TUI</sub>
</p>

<p align="center">
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg" alt="许可证：MIT" /></a>
  <a href="../tasks/08-architecture-migration.md"><img src="https://img.shields.io/badge/Stage-0.5.1--beta.2-orange.svg" alt="阶段：Beta" /></a>
  <a href="https://github.com/immane/nxa/actions/workflows/ci.yml"><img src="https://github.com/immane/nxa/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
</p>

<p align="center">
  <a href="../../README.md">English</a> · <strong>简体中文</strong> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.de.md">Deutsch</a> · <a href="README.fr.md">Français</a> · <a href="README.es.md">Español</a> · <a href="README.ru.md">Русский</a> · <a href="README.pt-BR.md">Português (Brasil)</a>
</p>

# nxa

一个 Rust 运行时驱动原生终端、内嵌 Web 客户端，以及面向 macOS 和 Windows 的原生桌面启动器。流式传输模型响应，在本地项目中工作，并接续已保存的对话，无需单独构建前端。

[下载](https://github.com/immane/nxa/releases) · [快速开始](../../QUICKSTART.md) · [文档](../index.md) · [测试](../testing.md)

**终端 · macOS Apple Silicon / Linux x86_64**

```sh
curl -fsSL https://raw.githubusercontent.com/immane/nxa/main/scripts/get.sh | sh
```

**Windows x64 · PowerShell**

```powershell
irm https://raw.githubusercontent.com/immane/nxa/main/scripts/get.ps1 | iex
```

在项目中运行 `nxa`。选择 [Free (Auto)](../../QUICKSTART.md#free-auto) 即可免密钥使用在线模型。上下文会发送给 Vireonix 或 OVHcloud，Vireonix 可能将其用于训练。也可以选择自己的提供商，粘贴 API 密钥并按 Enter。本地 Ollama 无需密钥。使用 `/connect` 添加其他提供商，使用 `:model` 切换模型。[安装程序详情与 Beta 回退方案](../../QUICKSTART.md#install-the-terminal)。

> 可选的独立命令工具（用于 Git 审查、项目检查、文档获取、多语言代码导航和 MCP 桥接）位于 [`plugins/`](../../plugins/README.md)。实验性的应用级扩展支持、Goal 参考宿主以及 TypeScript/Python SDK 位于 [`extensions/`](../../extensions/README.md)。

## 实际效果

<p align="center">
  <img src="../images/demo.gif" alt="nxa 终端演示" width="45%" /> &nbsp; <img src="../images/tui.png" alt="nxa 终端演示" width="45%" />
  <br />
  <strong>终端</strong> — 键盘优先的工作区，用于编码和审查变更。
</p>

<p align="center">
  <img src="../images/web.png" alt="nxa 内嵌 Web 客户端" width="45%" /> &nbsp; <img src="../images/appearance.png" alt="nxa 内嵌 Web 客户端" width="45%" />
  <br />
  <strong>Web 与桌面</strong> — 面向项目、对话和设置的可视化工作区。
</p>

## 快速且小巧

| 测量项目 | 结果 |
| --- | --- |
| TUI 热启动到输入框响应输入的时间（中位数） | macOS arm64 上 **32.3 ms** · Linux x86_64 上 **12.4 ms** |
| 本地集成的 macOS arm64 构建 | **1,426,561 字节**（约 1.36 MiB）的 DMG，包含 APP / WEB / SERVER / CLI / TUI |

启动数据来自每个参考主机上的 30 次运行，不包含模型延迟。macOS 首次执行的安全扫描单独报告。DMG 大小是本地测量值，不保证每个发布构建都如此。
[启动证据](../tasks/04-m0-gates.md) · [包大小与兼容性测量](../measurements.md)

## 你可以做什么

- **连接模型。** 支持使用 Chat Completions、OpenAI Responses 或 Anthropic Messages 进行流式传输。Web 预设包括 OpenCode Go、DeepSeek、OpenAI、Ollama、Anthropic 和 OpenRouter。
- **在项目中工作。** 读取、搜索和编辑文件；运行沙箱化的本地命令。可切换到只读的 Plan 模式进行调查。
- **保留对话。** 在 TUI 中，或在启用服务器持久化的 Web/桌面端中恢复已保存的历史记录。恢复历史记录绝不会继续执行或重放工具调用。
- **在智能体运行期间继续工作。** 在 Web/桌面端，可排队提示词、在下一个安全的模型请求边界进行引导，或提出独立的 `/btw` 问题。符合条件的本地 Web/桌面 Build 会话可以委派只读探索，并默认委派 Edit Helpers，由其修补互不重叠的文件，归属关系由宿主强制执行；TUI 会显式收集只读辅助任务的结果。
- **使用本地工具扩展。** Web 和桌面端可在**设置 → 插件**下导入本地命令工具清单。已启用的工具在现有项目沙箱中运行；调用默认需要审批，基于会话的工具可针对单个任务或当前会话获得批准。
- **添加代码导航和 MCP 工具。** 可选的 Node.js 工具添加 Git 审查、项目检查、文档获取、多语言 LSP 导航，以及针对选定 stdio MCP 工具的桥接（一次性或基于会话）。它们不会随附提供，也不会自动加载。
- **将 nxa 嵌入受信任的应用程序。** 由宿主安装、需显式启用的扩展控制平面（`nxa-extensions` 加上需显式启用的 Server HTTP/SSE 适配器）提供不透明、绑定项目/模型的授权、有界回执、快照、排队/引导/取消、显式恢复和投影事件观察。它默认禁用，不是面向模型的工具，也不暴露审批界面。
- **在需要时使用容器。** 容器执行需显式启用且属于实验性功能。默认使用本地执行。

## 开始使用

手动安装时，请从 [GitHub Releases](https://github.com/immane/nxa/releases) 选择软件包。这三个包均包含终端、带有内嵌 Web 的 Server，以及 Headless。

| 平台 | 下载 | 启动 |
| --- | --- | --- |
| macOS，Apple Silicon | `.dmg` | 将 `nxa.app` 拖到“应用程序”文件夹。要使用终端，请运行 `/Applications/nxa.app/Contents/Resources/nxa tui`。 |
| Linux，x86_64 | `.tar.gz` | 解压后，运行 `python3 install.py "$HOME/.local/bin"`，然后运行 `nxa tui`。没有桌面启动器。 |
| Windows 11，x64 | `.zip` | 解压整个 ZIP。在 PowerShell 中运行 `.\nxa-cli.exe tui`，或打开 `nxa.exe` 以使用桌面 Beta 版（搭配 [WebView2 和 MXC](../../packaging/windows/README.md)）。 |

**Windows Beta 版：** 全新安装后请使用终端。桌面端固定版本的 MXC 下载尚未发布，因此桌面端启动要求该组件已有经过验证的安装。

源码归档和软件包的 SHA-256 哈希值列在发布页面上。有关源码构建和设置，请参阅[快速开始](../../QUICKSTART.md)。在 Unix 上，`nxa config` 会打开提供商和模型向导。要使用浏览器客户端，请运行 `nxa server`（Windows：`.\nxa-cli.exe server`），然后打开 `http://127.0.0.1:8471/`。真实的项目工具需要显式配置；请参阅 [Web 设置](../design/14-web-client.md)。

## 架构

一个引擎服务两种传输。`nxa-bootstrap` 解析配置、凭据、工具、策略和选定的会话存储，然后组装会话并返回其 `nxa-runtime` 句柄。回环 HTTP/SSE Server 适配器为浏览器和桌面应用提供服务。打包的 TUI 构建通过 `nxa-wire` 中的 stdio 协议驱动私有的 Headless 子进程；普通 Cargo 构建在开发时保留进程内后端。

核心定义类型与契约。运行时负责执行与策略；传输层、提供商、工具和存储通过窄接口连接。可选的 `nxa-extensions` crate 负责与传输无关的扩展领域：宿主签发的限定范围授权与回执、有界事件投影、核对，以及封闭的协议辅助函数。其 HTTP/SSE 适配器隔离在 Server 中，仅能通过显式的宿主 API 启用；`nxa-headless` 保留其独立的 v1 stdio 配置，且绝不安装该控制平面。当前的 multicall 发布版本提供现成可用、无需工具的 [`nxa run`](../../QUICKSTART.md#run-one-prompt-from-the-command-line)；较旧的软件包则不提供。较早的 `nxa headless TASK` 入口仍是一个脚本化测试运行器。[共享引擎任务](../tasks/17-shared-engine-bootstrap.md)记录了传输拆分和打包阶段。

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
    App["可选应用宿主 / SDK<br/>TypeScript 或 Python，私有子进程或限定范围的 HTTP"]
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

内置工具在进程内运行，或在选用容器执行时运行于工作负载内。Web 和桌面端可以在**设置 → 插件**下导入本地命令工具清单。v2 清单从 stdin 接收经 schema 校验的 JSON，插件在私有的 `TMPDIR` 和 `HOME` 下运行，且 macOS 可向 v2 插件授予一个只读运行时目录。基于会话的工具可以审批一次、针对任务审批，或针对当前会话审批。授权的范围限定为单个工具，且不会从历史记录中恢复。

[`plugins/`](../../plugins/README.md) 中的可选 Node.js 工具添加 Git 审查、项目检查、文档获取、多语言 LSP 导航，以及针对选定 stdio MCP 工具的桥接。核心不实现通用 MCP 支持，也不存在浏览器代码插件 API；浏览器自动化可通过选定的 MCP 服务使用。请参阅[插件指南](../design/04-tool-plugins.md)。

对于应用级控制，[`extensions/`](../../extensions/README.md) 将共享的语言无关协议与各语言的代码分离：

- [`extensions/protocol/`](../../extensions/protocol/) 包含带版本的 schema，以及一致性/线格式夹具。
- [`extensions/typescript/`](../../extensions/typescript/README.md) 包含 TypeScript SDK、参考 Goal 宿主与策略、确定性的编码证据/验证器辅助工具，以及 Node 测试。
- [`extensions/python/`](../../extensions/python/README.md) 包含无依赖的 `nxa_sdk` Python 包，用于私有 stdio 子会话和限定范围的 HTTP/SSE，并附带仅使用标准库的测试。

实验性的 `nxa-extensions` crate 是一个与传输无关的领域，用于宿主签发的、绑定项目/模型的授权，有界回执与可选的私有持久化账本，事件投影与核对，以及封闭的协议辅助函数。Server 仅拥有需显式启用的 HTTP/SSE 适配器，且只能通过显式的宿主 API 启用；它默认禁用，没有 CLI、配置或模型工具启用路径，也不暴露审批界面。`nxa-headless` 保留其独立的 v1 stdio 配置。授权和令牌仅保存在内存中；受信任的宿主可以选择性地打开一个私有持久化账本，用于有界回执和世代下限。已测试的操作涵盖会话创建/恢复、只读提交、排队/引导/取消、快照和投影观察。

Goal 示例作为受信任的本地前台代码运行，通过私有只读 Headless 子进程，并显式执行经审查的恢复和上下文轮换。它不是沙箱或捆绑组件，清单/证据辅助工具是有测试支撑的构建块，而不是自动的第三方加载器。请参阅[可扩展性设计](../design/17-extensibility.md)、[控制契约](../contracts/07-extension-control.md)和[任务记录](../tasks/20-extensibility.md)。

## 测试与证据

- **CI：** 在 macOS 和 Ubuntu 上运行工作区测试，以及格式、Clippy、文档和离线基准测试工具检查。
- **独立检查：** Web 回归测试、Node 命令插件与 TypeScript 扩展测试、Python SDK 测试、离线发布打包测试，以及 macOS 启动器冒烟测试。需要预置环境的 Docker 检查需显式启用。请参阅[测试指南](../testing.md)。
- **测量的工作负载：** [M0 参考证据](../tasks/04-m0-gates.md)、[SWE-bench 运行历史](../research/agent-benchmarks.md)以及 [16K 上下文实验](../tasks/10-small-context-optimization.md#2-evidence-and-limits-of-the-existing-experiments)。这些是限定范围内的结果，而非整体成功率。

## 安全与信任

服务器绑定到回环地址。已配置的提供商和真实工具需要身份验证；本地命令执行需要操作系统沙箱。开发模式允许项目/临时操作，并在访问外部资源前询问；`--strict-tools` 还会要求确认变更和命令。插件的任务与会话审批保存在内存中，限定于单个工具，且绝不会从历史记录中恢复。应用级扩展控制由宿主安装且需显式启用：授权是不透明的、绑定项目/模型的、会过期的，并在派发和交付前重新检查；事件、模型文本和观察结果不能安装或提升扩展，且不存在扩展审批界面。Goal 宿主是受信任的操作者端代码，而不是恶意代码沙箱。工具网络访问默认开启，并可独立于提供商访问而禁用。取消不是回滚，实验性容器执行也不是获批的隔离边界。请参阅[安全](../../SECURITY.md)和[安全设计](../design/06-security.md)。

## 项目状态

**0.5.1-beta.2。** 限定范围的 M0–M4 关卡已在其记录的参考环境中完成。按需求驱动的 M5 可扩展性切片仍属实验性且需显式启用：由宿主安装的限定范围扩展控制、协议/SDK 夹具、TypeScript Goal 试点与 Python SDK 均已实现并在本地验证，但不是第三方扩展市场，也不构成隔离保证。不宣称已具备生产与安全就绪状态。
[迁移状态](../tasks/08-architecture-migration.md) · [参与贡献](../../CONTRIBUTING.md)

### 愿景

保持执行核心小巧，并为模型提供其所需的证据，而无需重放不断增长的对话记录。上下文估算与压缩已实现；[语义 IR 与受编译器启发的记忆机制](../research/task-context-compiler.md)仍属研究范畴。

## 许可证

[MIT](../../LICENSE) · 版权所有 (c) 2026 Lam K.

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
  <strong>エージェントをどこでも実行。</strong><br />
  小型コンピューターからブラウザーまで。
</p>

<p align="center">
  <strong><a href="https://nxa.lam.wiki/#demo">Playground を試す</a></strong> ·
  <a href="https://github.com/immane/nxa/releases">ダウンロード</a> ·
  <a href="#はじめに">CLI をインストール</a> ·
  <a href="../index.md">ドキュメント</a>
</p>

<p align="center">
  <img src="../icons/nxa-floppy.svg" alt="1.44 MB と書かれた nxa のフロッピーディスク" width="216" /><br />
  <strong>フロッピーディスクに収まるコーディングエージェント。</strong><br />
  1.39 MiB の Mac 向けディスクイメージ 1 つで、実行方法は 5 通り。<br />
  <sub>App · Web · Server · CLI · TUI</sub>
</p>

<p align="center">
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg" alt="ライセンス: MIT" /></a>
  <a href="../releases/v0.6.0-beta.md"><img src="https://img.shields.io/badge/Stage-0.7.0--beta.0-orange.svg" alt="ステージ: ベータ" /></a>
  <a href="https://github.com/immane/nxa/actions/workflows/ci.yml"><img src="https://github.com/immane/nxa/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
</p>

<p align="center">
  <a href="../../README.md">English</a> ·
  <a href="README.zh-CN.md">简体中文</a> ·
  <a href="README.zh-TW.md">繁體中文</a> ·
  <strong>日本語</strong> ·
  <a href="README.ko.md">한국어</a> ·
  <a href="README.de.md">Deutsch</a> ·
  <a href="README.fr.md">Français</a> ·
  <a href="README.es.md">Español</a> ·
  <a href="README.ru.md">Русский</a> ·
  <a href="README.pt-BR.md">Português (Brasil)</a>
</p>

# nxa

バグの追跡、コードベースの説明、変更の実施とチェックの実行を nxa に依頼できます。ターミナルでは **Tab** を押して **Plan** と **Build** を切り替えます。Web クライアントでは **Read only** を選ぶと、編集やコマンドなしで調査できます。同じ Rust ランタイムが両方のインターフェースとデスクトップアプリを駆動します。

**[v0.6.0-beta をリリースしました](https://github.com/immane/nxa/releases/tag/v0.6.0-beta)。** macOS と Linux では、Docker、プラグイン、SDK をインストールしなくても、プロジェクトを調査し、複数のファイルを編集し、チェックを実行して失敗を修正できます。v0.5.4-beta.1 からアップグレードしても、設定、保存済みセッション、プラグインの許可は維持されます。

## 実際の動作

<p align="center">
  <img src="../images/demo.gif" alt="nxa ターミナルのデモ" width="45%" /> &nbsp; <img src="../images/tui.png" alt="nxa ターミナルワークスペース" width="45%" />
  <br />
  <strong>ターミナル</strong> — コーディングと変更レビューのためのキーボードファーストなワークスペース。
</p>

<p align="center">
  <img src="../images/web.png" alt="nxa 組み込み Web クライアント" width="45%" /> &nbsp; <img src="../images/appearance.png" alt="nxa 外観設定" width="45%" />
  <br />
  <strong>Web &amp; デスクトップ</strong> — プロジェクト、会話、設定のためのビジュアルワークスペース。
</p>

## Playground を試す

**[Playground を開く →](https://nxa.lam.wiki/#demo)** · インストール不要。

Linux VM がブラウザータブ内で起動します。**App**、**Terminal**、**Files**、**Shell**、**Preview** が 1 つのワークスペースを共有します。App または Terminal で **Free (Auto)** を選ぶと API キーなしで開始できるので、次のプロンプトを貼り付けてください:

> `site/index.html` に、25 分のカウントダウン、開始・一時停止・リセットボタン、進捗リングを備えたフォーカスタイマーを 1 つの HTML ファイルで作ってください。

**Preview** を開いてタイマーを試し、**Files** でコードを確認してから、5 分の休憩を追加するよう nxa に依頼してください。サーバー側の例としては、完了したセッションを [QuickJS `.qjs` エンドポイント](../../website/README.md)で保存するよう依頼できます。Playground ツールバーの **Save** を使うと、このブラウザーにチェックポイントを保持できます。

コードはブラウザー VM 内で実行されます。モデルリクエストは選択したプロバイダーに送信されます。[Free (Auto)](../../QUICKSTART.md#free-auto) は会話コンテキスト、コード、ツールの結果を Kilo または Vireonix に送信し、両社はそれらを記録したり学習に利用したりする場合があります。

<details>
<summary>Playground のアーキテクチャ · ブラウザー内で何が動くのか？</summary>

```mermaid
flowchart TB
    subgraph Browser["ブラウザータブ"]
        Views["App · Terminal · Files · Shell · Preview"]
        Worker["WebVM Worker · v86"]
        Storage[("ローカルチェックポイント<br/>OPFS + IndexedDB")]
        Bridge["プロバイダーブリッジ"]

        subgraph Linux["Linux ゲスト"]
            Agent["nxa-webvm-agent"]
            NXA["nxa サーバー · TUI + Headless"]
            Shell["シェル"]
            Site["プレビューサーバー · QuickJS"]
            Files[("共有ファイル · /workspace")]

            Agent <--> NXA
            Agent <--> Shell
            Agent <--> Site
            NXA <--> Files
            Shell <--> Files
            Site <--> Files
        end

        Views <-->|"UI リクエストとターミナル I/O"| Worker
        Worker <-->|"保存と復元"| Storage
        Worker <-->|"仮想コンソールチャネル"| Agent
        Worker <-->|"モデルリクエストとレスポンス"| Bridge
    end

    Bridge <-->|"HTTPS · ストリーミング"| Provider["選択したモデルプロバイダー"]
```

[WebVM のチャネルとランタイム境界を確認する](../../website/README.md#runtime-boundaries)

</details>

## 高速で軽量

| 計測項目 | 結果 |
| --- | --- |
| [Apple Silicon DMG、公開済みの v0.6.0-beta](https://github.com/immane/nxa/releases/tag/v0.6.0-beta) | **1,453,034 バイト** — App、Web クライアント、サーバー、CLI、TUI が 1.44 MB のフロッピーディスクに収まります。 |
| [ローカルサーバー、0.6.0-beta 候補バージョンの計測](../measurements.md#task-25-combined-macos-builds) | 7 回の起動で、起動から最初のヘルスチェック成功までの中央値が **18.5 ms** · アイドル時 RSS の中央値が **7.53 MiB**。モデルプロバイダーは設定されていませんでした。 |
| [ウォームターミナル起動、M0 リファレンスビルド](../tasks/04-m0-gates.md) | Linux x86_64 で **12.4 ms** · macOS arm64 で **32.3 ms**。各ホスト 30 回の起動における最初の入力応答までの中央値で、モデルのレイテンシは含みません。 |
| ローカル Playground VM で 10 ターン後の TUI + Headless | **3.35 MiB** の比例セットサイズ (PSS) · **7.63 MiB** の合算常駐セットサイズ (RSS)。 |

<details>
<summary>メモリの数値に含まれるもの</summary>

私たちは nxa v0.5.2-beta.0 を、Chrome 内の 128 MiB Linux WebVM で Kilo の `kilo-auto/free` モデルを使って実行しました。短い算術プロンプト 9 回とファイル読み取りタスク 1 回の後、`/proc/<pid>/smaps_rollup` は TUI で 1,794 KiB PSS、その Headless 子プロセスで 1,634 KiB を報告しました。これはモデル選択直後と比べて合計で **230 KiB 多い**値です。

PSS は共有ページをプロセス間で按分します。RSS を合算すると共有ページが重複して数えられます。これらは該当する 2 プロセスの実行終了時の測定値であり、ピーク使用量や、Chrome、エミュレーター、Web サーバーのメモリコストではありません。履歴が長くなったりツールが大きくなったりすると、より多くのメモリを使用する場合があります。

[その他の計測と方法](../measurements.md)

</details>

## スマートフォンと小型コンピューター

**スマートフォンとタブレット。** 画面が狭い場合、Web クライアントはサイドバーをドロワーに収め、メッセージコンポーザーからプロジェクトを切り替えられるようにします。別のマシンで実行中の nxa にアクセスするには、そのホストへの安全なトンネルが必要です。[ローカルサーバー](#web-クライアントをローカルで実行)はループバックのみでリッスンします。

**Raspberry Pi。** **Raspberry Pi Zero W v1.1** と **Raspberry Pi 3 B+** の両方で nxa をテストしました。現在のリリースには Raspberry Pi 向けバイナリは含まれていません。

[Pi 3 B+ のテスト](../measurements.md#raspberry-pi-3-compatibility-probe)では、v0.3.0-alpha のカスタム ARMv7 ビルドが、927 MiB の RAM を搭載したボード上で 13 回のツール呼び出しを含む 11 ターンの実行を完了しました。Pi がエージェントとツールを実行し、リモートプロバイダーがモデルを実行しました。サーバーはアイドル時に **3.58 MiB RSS** を使用しました。

Raspberry Pi Zero W では、2 回のライブセッションが [Microcosm](https://github.com/immane/microcosm) を構築しローカライズしました。WorldBox に着想を得た文明シミュレーションで、外部依存のない C++17 エンジンと Canvas/Web クライアントを備えています。[元の 201 ターンのライブコーディングセッション](../measurements.md#raspberry-pi-zero-w-live-coding-session-2026-12-26)は 6h15m（プロバイダーのタイムアウト後に 1 回手動で再開し、セッションの合計実時間は 6h47m）で完了し、TUI は約 10.6 MiB RSS、ゲームサービスは 4.9 MiB でした。

<details>
<summary>2 回目の i18n フォローアップ · 指標、知見、デモ動画</summary>

2 回目の [i18n フォローアップ](../measurements.md#i18n-follow-up-2026-12-26)では、2h32m52s（289 ターン、さらに公開するための 2m57s の再起動フォローアップを含む）で英語デフォルト・中国語切り替え可能な UI を追加しました。これによりプロジェクトは C++ と Web のソースコード約 11.3k 行になり、2 セッション合計のプロバイダー費用は定価ベースで約 $1.10 と推定されています。計測には、オンデバイスでのコンパイルによるスワップ圧迫、ヘッドレスブラウザーでの確認、およびこれらの実行で明らかになったハーネスの問題も記録されています。600 秒のタイムアウト後に自動再試行しないこと、i18n 実行後にライブサービスが古いままだったこと、偽 DOM のスモークテストが約 32 分間ハングしたことです。

https://github.com/user-attachments/assets/5bc2164f-d3b6-4c6c-95a8-061459f012ad

<p align="center">
  <sub><strong>Microcosm</strong> — nxa が Raspberry Pi Zero W 上で構築・ローカライズ · <a href="https://github.com/immane/microcosm">ソース</a> · <a href="https://github.com/immane/microcosm/blob/main/media/microcosm-intro-16x9.mp4">1080p MP4（48.8 秒）</a></sub>
</p>

</details>

## できること

- **変更をレビュー。** プロジェクトを検索し、ファイルをまたいで呼び出しを追跡し、サンドボックス化されたコマンドでチェックを実行します。編集前に差分を説明するよう nxa に依頼できます。
- **モデルを選択。** Free を使用するか、DeepSeek、OpenAI、Anthropic、OpenRouter などのプロバイダーに接続するか、[Ollama をローカルで実行](../../QUICKSTART.md#test-a-real-llm-local-ollama-end-to-end)できます。
- **実行中も作業を継続。** Web とデスクトップでは、フォローアップをキューに入れたり、次のターンをステアリングしたり、独立した `/btw` 質問をしたりできます。対応するローカルプロジェクトでは、Helpers が並行して探索したり、別々のファイルを編集したりできます。
- **バックグラウンドコマンドを確認。** macOS または Linux の新しいローカル開発セッションでは、Web またはパッケージ版 TUI で `/tasks` を使い、直近の出力を読んだりコマンドを停止したりできます。このリリースでは、複数のコマンドが同時に出力を生成したときにバイトが欠落する可能性があるバグを修正しました。
- **続きから再開。** macOS では、App で会話を閉じて TUI で続行できます。セッションを復元しても、ツール呼び出しが再生されることはありません。
- **タスクを自動化。** `nxa run "Explain HTTP 429"` で[ツールなしのプロンプト](../../QUICKSTART.md#run-one-prompt-from-the-command-line)を送信するか、[Python](../../extensions/sdk/python/README.md)、[Rust](../../extensions/sdk/rust/README.md) または [TypeScript](../../extensions/sdk/typescript/README.md) から Headless セッションを操作します。

## はじめに

**macOS または Linux でアップグレードする場合:** まず[リリースノート](../releases/v0.6.0-beta.md)をお読みください。下記のインストーラーは `v0.6.0-beta` を取得し、v0.5.4-beta.1 の設定、保存済みセッション、プラグインの許可を維持します。v0.5.2-beta.4 以前からアップグレードする場合は、まず[アップグレードガイド](../releases/v0.5.2-beta.1.md)をお読みください。スタンドアロンの移行スクリプトは macOS 専用でしたが、削除されました。保存形式がリビジョン 5 以前の場合は、[バックアップを取ってから新しく始めてください](../contracts/04-session-store.md#clean-cut-reset-downgrade-and-deletion)。古いスナップショットのインポートや変換には対応していません。

**ターミナル · macOS Apple Silicon / Linux x86_64**

```sh
curl -fsSL https://raw.githubusercontent.com/immane/nxa/main/scripts/get.sh | sh
```

**Windows x64 · PowerShell**

```powershell
irm https://raw.githubusercontent.com/immane/nxa/main/scripts/get.ps1 | iex
```

macOS と Linux では、インストーラーは `nxa` を `~/.local/bin` に配置します。TUI を開始する前に、サーバーのプロジェクトカタログにプロジェクトフォルダーを登録するか、[`tui.json` でデフォルトワークスペースをマッピング](../../QUICKSTART.md#tui-shared-and-local-saved-sessions)してください。TUI は共有履歴を開くためにこのマッピングを必要とします。

プロジェクトで `nxa` を実行し、**Free (Auto)** を選択するかプロバイダーに接続してから、次を試してください: *「このプロジェクトがどう起動するかを追跡し、テストを追加すべき場所を教えてください。」* `:connect` または `/connect` でプロバイダーを追加し、`:model` でモデルを切り替えます。macOS と Linux では、`nxa sessions list` で保存済みセッションを表示できます。

[インストーラーの詳細とベータ版のフォールバック](../../QUICKSTART.md#install-the-terminal) · [ソースからビルド](../../QUICKSTART.md#start-from-source)

### デスクトップ版と手動ダウンロード

[GitHub Releases](https://github.com/immane/nxa/releases) から以下のパッケージを選択してください。各パッケージには、ターミナル、組み込み Web クライアントを含むサーバー、および Headless が含まれます。

| プラットフォーム | ダウンロード | 開始方法 |
| --- | --- | --- |
| macOS、Apple Silicon | `.dmg` | `nxa.app` を Applications にドラッグします。ターミナルで使うには `/Applications/nxa.app/Contents/Resources/nxa tui` を実行します。 |
| Linux、x86_64 | `.tar.gz` | 展開した `nxa-…` ディレクトリで `python3 install.py "$HOME/.local/bin"` を実行します。マッピング済みのプロジェクトフォルダーから `nxa tui` を開始します。 |
| Windows 11、x64 | `.zip` | ZIP 全体を展開します。PowerShell で `.\nxa-cli.exe tui` を実行するか、[WebView2 と MXC](../../packaging/windows/README.md) を備えたデスクトップベータ版として `nxa.exe` を開きます。 |

**Windows ベータ版:** 新規インストールではターミナルを使用してください。デスクトップランチャーには WebView2 と検証済みの MXC コンポーネントが必要です。固定バージョンの MXC のダウンロードはまだ公開されていません。ターミナルは MXC なしで動作します。

### Web クライアントをローカルで実行

`nxa server`（Windows ZIP では `.\nxa-cli.exe server`）を実行し、[http://127.0.0.1:8471/](http://127.0.0.1:8471/) を開くとインターフェースを試せます。サーバーには Web クライアントが含まれています。デフォルトではワークスペースツールは無効です。

チャットするには、**Free (Auto)** の場合も含め、`NXA_SERVER_TOKEN` にランダムな 64 文字の 16 進トークンを設定します。`nxa server --auth-token-env NXA_SERVER_TOKEN` を開始し、**Settings** に同じトークンを入力してください。これはブラウザーをローカルサーバーに対して認証するもので、モデルプロバイダーに対する認証ではありません。プロジェクトツールと権限については [Web セットアップ](../design/14-web-client.md)を参照してください。

## アーキテクチャ

パッケージ化されたターミナルは、プライベートな Headless 子プロセスと stdio を介して通信します。ブラウザーとデスクトップアプリはループバック HTTP/SSE サーバーを使用します。どちらの経路も `nxa-bootstrap` を使用して同じランタイムを組み立て、そのランタイムが実行、ポリシー、キャンセルを担います。[トランスポートが 1 つのエンジンを共有する仕組み](../tasks/17-shared-engine-bootstrap.md)

```mermaid
flowchart TB
    TUI["TUI<br/>ターミナル表示"]
    Web["Web / デスクトップアプリ<br/>ブラウザーまたはシステム WebView"]

    subgraph Transports["トランスポートアダプター"]
        Headless["Headless stdio アダプター<br/>プライベートパイプ + nxa-wire フレーム"]
        Server["Server HTTP/SSE アダプター<br/>ループバック、認証、静的 Web アセット"]
    end

    Bootstrap["nxa-bootstrap<br/>設定、認証情報、ツール、ポリシー、ストア"]
    Core["ドメインコア<br/>型、遷移、契約"]
    Runtime["エージェントランタイム<br/>ポリシー、ライフサイクル、キャンセル"]
    Context["コンテキストエンジン: nxa-context<br/>推定、安全な縮小、メモリ投影"]
    Provider["プロバイダーアダプター<br/>プロトコルおよび直接/リレールーティング"]
    Tools["ツール実行アダプター"]
    Container["コンテナ環境クレート<br/>ゲートウェイ、ワーカー、割り当て、ライフサイクル"]
    Store["nxa-session<br/>TUI デフォルト、サーバーはオプトイン"]
    Builtin["組み込み Rust コーディングツール"]
    Bridge["コマンドプラグインアダプター<br/>マニフェスト + サンドボックス化ランタイム"]
    Plugins["ユーザーインストールのローカルコマンド<br/>チェック、LSP、MCP ブリッジ"]
    App["オプションのアプリケーションホスト / SDK<br/>Python · Rust · TypeScript"]
    Extension["nxa-extensions<br/>スコープ付きグラント、レシート、観測、プロトコル"]

    TUI <-->|コマンド / イベント| Headless
    TUI -. "インプロセス開発バックエンド" .-> Bootstrap
    Web <-->|HTTP + SSE| Server
    Headless --> Bootstrap
    Server --> Bootstrap
    Bootstrap -->|セッションアセンブリ| Runtime
    Bootstrap -. "オプトインのコンテナ構成" .-> Container
    Bootstrap -->|"選択されたストアを開く"| Store
    Core --- Runtime
    Runtime --> Context
    Context --> Core
    Runtime <-->|プロバイダーポート| Provider
    Runtime <-->|ツールポート| Tools
    Container -. "ファイルおよびコマンドエグゼキューター" .-> Tools
    Runtime <-->|ストアポート| Store
    Tools -->|直接呼び出し| Builtin
    Tools --> Bridge
    Bridge -->|"有界な argv または stdin"| Plugins
    App -. "プライベート stdio 子プロセス + SDK" .-> Headless
    App -. "スコープ付き HTTP/SSE" .-> Server
    Server -. "ホストインストールアダプター<br/>デフォルトで無効" .-> Extension
    Extension -.-> Core
```

<details>
<summary>コンテナのトポロジー</summary>

ローカル実行がデフォルトです。macOS と Linux のパッケージには、Docker を明示的に選択するプロジェクト向けのコンテナバックエンドが含まれています。図はこの統合経路を示しています。[実験的なコンパニオン](../../extensions/apps/container/README.md#local-container-backend-companion)には、一致するホストビルドと明示的なバックエンドパスが必要です。そのバックエンドが利用できない場合、nxa はコマンドをローカルで実行せずに停止します。

```mermaid
flowchart LR
    Runtime["Bootstrap / ランタイム<br/>ローカルまたはオプトインのコンテナツール"]
    ContainerTools["機能ゲート付きコンテナアダプター<br/>ファイルツール + host_exec"]
    Session["使い捨てまたは管理された割り当て<br/>実行リース、Plan / Build、隔離"]
    Transport["有界な Docker CLI トランスポート"]
    Owner["オーナー専用の状態記録<br/>残存物でフェイルクローズ"]
    Daemon["ローカル Docker Engine<br/>または Docker Desktop VM"]
    Gateway["ゲートウェイコンテナ<br/>nftables + DNS"]
    Workload["Build または Plan ワークロードコンテナ<br/>キーパー + ワーカー"]
    Workspace["選択されたホストプロジェクト<br/>プライマリ + 明示的な追加マウント"]

    Runtime -->|"明示的なコンテナ選択"| ContainerTools
    ContainerTools <--> Session
    Session --> Transport
    Session --> Owner
    Transport <--> Daemon
    Daemon --> Gateway
    Daemon --> Workload
    Workload -. "ネットワーク名前空間を共有" .-> Gateway
    Workspace -->|"読み取り専用または読み書きバインド"| Workload
```

</details>

<details>
<summary>エージェント実行シーケンス</summary>

このシーケンスは永続化が有効な場合を示しています。最終チェックポイントは、クラッシュ後の再開可能な実行を意味するものではありません。

```mermaid
sequenceDiagram
    autonumber
    participant UI as フロントエンド
    participant Runtime
    participant Provider
    participant Tool
    participant Store as セッションストア

    UI->>Runtime: タスクを送信
    Runtime-->>UI: RunStarted

    loop 制限内のモデル/ツールサイクル
        Runtime->>Provider: 有界なターンをリクエスト
        loop ストリームフラグメント
            Provider-->>Runtime: 正規化されたデルタ
            Runtime-->>UI: バッチ化されたテキスト / プレビュー
        end
        Provider-->>Runtime: ターン完了

        opt ターン完了がツールを要求
            loop 各呼び出しを宣言順に処理
                Runtime->>Runtime: 検証と認可
                opt 承認が必要
                    Runtime-->>UI: ApprovalRequired
                    UI->>Runtime: 正確な呼び出しを承認
                end
                opt 永続的な副作用呼び出し
                    Runtime->>Store: 操作インテントを記録
                    Store-->>Runtime: 永続化を確認
                end
                Runtime->>Tool: スコープ付き呼び出しを実行
                Tool-->>Runtime: 結果とエフェクト状態
                Runtime->>Store: ターンと結果を記録
                Runtime-->>UI: ToolFinished
            end
        end
    end

    Runtime->>Store: 最終チェックポイントを保存
    Store-->>Runtime: 永続化ステータス
    Runtime-->>UI: RunFinished
```

</details>

### 拡張機能

- **nxa にツールを追加。** Web またはデスクトップの **Settings → Plugins** でローカルコマンドのマニフェストをインポートします。[オプションのプラグイン](../../plugins/README.md)は、Git レビュー、プロジェクトチェック、ドキュメント検索、LSP ナビゲーション、および選択した stdio MCP ツールへのブリッジを追加します。[プラグインガイド](../design/04-tool-plugins.md)
- **nxa を中心にアプリケーションを構築。** [Python、Rust、TypeScript SDK](../../extensions/README.md)は同じ[プロトコル](../../extensions/protocol/)を使用します。プライベートな Headless 子プロセスを開始するか、[スコープ付き HTTP/SSE 制御](../contracts/07-extension-control.md)を明示的に有効にした信頼済みホストに接続します。ホストは認証情報、権限、承認の制御を保持します。
- **スタンドアロンアプリを試す。** [Goal](../../extensions/apps/goal/README.md)はモデルにテストを選択させ、その選択が指定したラベルを網羅していることを検証します。テストは実行しません。実験的な [Goal 1.0.0 パッケージ](../../extensions/apps/goal/README.md#independent-local-distribution-experimental)は、nxa とは独立してインストールまたはロールバックできます。macOS または Linux で Node.js 22.18.0 以降が必要です。

## 安全性と信頼

サーバーはループバックにバインドします。設定済みのプロバイダーと実際のツールには認証が必要です。ローカルコマンドには OS サンドボックスが必要です。変更とコマンドを確認するには `--strict-tools` を使用します。ツールのネットワーク接続はデフォルトで有効で、プロバイダーアクセスとは独立して無効にできます。キャンセルは変更を元に戻しません。コンテナ実行は実験的です。[セキュリティ](../../SECURITY.md) · [セキュリティ設計](../design/06-security.md)

## プロジェクトの状態

**v0.7.0-beta.0.** `0.6.x` 系列は修正と互換性に重点を置いています。アプリケーションレベルの拡張制御は引き続き実験的でオプトインです。[リリースノート](../releases/v0.6.0-beta.md)、[プラットフォームチェックとリリース記録](../tasks/25-core-stabilization-and-modularization.md#25h--release-060-beta-and-freeze-criteria)、[コントリビュートガイド](../../CONTRIBUTING.md)を参照してください。

### テストとエビデンス

[テストガイド](../testing.md) · [パフォーマンス計測](../measurements.md) · [SWE-bench の実行履歴](../research/agent-benchmarks.md) · [16K コンテキスト実験](../tasks/10-small-context-optimization.md#2-evidence-and-limits-of-the-existing-experiments)

### ビジョン

実行コアを小さく保ち、拡大し続けるトランスクリプトを再生することなく、モデルに必要なエビデンスを提供します。コンテキストの推定と圧縮は実装済みです。[Semantic IR とコンパイラに着想を得たメモリ](../research/task-context-compiler.md)は研究段階にとどまります。

## ライセンス

[MIT](../../LICENSE) · Copyright (c) 2026 Lam K.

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
  <em>設計からして小さい。</em>
</p>

<p align="center">
  <img src="../icons/nxa-floppy.svg" alt="1.44 MB と書かれた nxa のフロッピーディスク" width="216" /><br />
  <strong>Mac 向けダウンロードは 1 つ、実行方法は 5 通り。</strong><br />
  <sub>App · Web · Server · CLI · TUI</sub>
</p>

<p align="center">
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg" alt="ライセンス: MIT" /></a>
  <a href="../tasks/08-architecture-migration.md"><img src="https://img.shields.io/badge/Stage-0.5.1--beta.2-orange.svg" alt="ステージ: ベータ" /></a>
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

単一の Rust ランタイムが、ネイティブターミナル、組み込み Web クライアント、そして macOS と Windows 向けのネイティブデスクトップランチャーを駆動します。モデルの応答をストリーミングし、ローカルプロジェクトで作業し、別途フロントエンドをビルドすることなく保存済みの会話を再開できます。

[ダウンロード](https://github.com/immane/nxa/releases) · [クイックスタート](../../QUICKSTART.md) · [ドキュメント](../index.md) · [テスト](../testing.md)

**ターミナル · macOS Apple Silicon / Linux x86_64**

```sh
curl -fsSL https://raw.githubusercontent.com/immane/nxa/main/scripts/get.sh | sh
```

**Windows x64 · PowerShell**

```powershell
irm https://raw.githubusercontent.com/immane/nxa/main/scripts/get.ps1 | iex
```

プロジェクトで `nxa` を実行します。[Free (Auto)](../../QUICKSTART.md#free-auto) では API キーなしでオンラインモデルを使えます。コンテキストは Vireonix または OVHcloud に送信され、Vireonix が学習に利用する場合があります。独自のプロバイダーを選ぶ場合は API キーを貼り付けて Enter を押してください。ローカルの Ollama ではキーは不要です。別のプロバイダーを追加するには `/connect`、モデルを切り替えるには `:model` を使います。[インストーラーの詳細とベータ版のフォールバック](../../QUICKSTART.md#install-the-terminal)。

> Git レビュー、プロジェクトチェック、ドキュメント取得、多言語コードナビゲーション、MCP ブリッジ用のオプションのスタンドアロンコマンドツールは [`plugins/`](../../plugins/README.md) にあります。実験的なアプリケーションレベルの拡張機能サポート、Goal リファレンスホスト、TypeScript/Python SDK は [`extensions/`](../../extensions/README.md) にあります。

## 実際の動作

<p align="center">
  <img src="../images/demo.gif" alt="nxa ターミナルのデモ" width="45%" /> &nbsp; <img src="../images/tui.png" alt="nxa ターミナルのデモ" width="45%" />
  <br />
  <strong>ターミナル</strong> — コーディングと変更レビューのためのキーボードファーストなワークスペース。
</p>

<p align="center">
  <img src="../images/web.png" alt="nxa 組み込み Web クライアント" width="45%" /> &nbsp; <img src="../images/appearance.png" alt="nxa 組み込み Web クライアント" width="45%" />
  <br />
  <strong>Web &amp; デスクトップ</strong> — プロジェクト、会話、設定のためのビジュアルワークスペース。
</p>

## 高速で軽量

| 計測項目 | 結果 |
| --- | --- |
| ウォーム起動から TUI のコンポーザー入力応答までの中央値 | macOS arm64 で **32.3 ms** · Linux x86_64 で **12.4 ms** |
| ローカルで統合ビルドした macOS arm64 パッケージ | APP / WEB / SERVER / CLI / TUI を含む **1,426,561 バイト**（約 1.36 MiB）の DMG |

起動の数値は各参照ホストで 30 回ずつ実行した結果で、モデルのレイテンシは含みません。macOS の初回実行セキュリティスキャンは別途報告されています。DMG サイズはローカルでの実測値であり、すべてのリリースビルドを保証するものではありません。
[起動の証拠](../tasks/04-m0-gates.md) · [パッケージサイズと互換性の計測](../measurements.md)

## できること

- **モデルに接続。** Chat Completions、OpenAI Responses、Anthropic Messages でストリーミングできます。Web のプリセットには OpenCode Go、DeepSeek、OpenAI、Ollama、Anthropic、OpenRouter が含まれます。
- **プロジェクトで作業。** ファイルの読み取り、検索、編集を行い、サンドボックス化されたローカルコマンドを実行します。調査には読み取り専用の Plan モードに切り替えられます。
- **会話を保持。** TUI や、サーバー永続化を有効にした Web/デスクトップで保存済みの履歴を復元できます。履歴を復元しても実行が再開されたり、ツール呼び出しが再生されたりすることはありません。
- **エージェントの実行中も作業を継続。** Web/デスクトップでは、プロンプトをキューに入れ、次の安全なモデルリクエスト境界で方向を調整し（ステアリング）、独立した `/btw` 質問をすることができます。対象となるローカルの Web/デスクトップ Build セッションは、読み取り専用の探索と、デフォルトではホストが所有権を強制する形で互いに素なファイルにパッチを当てる Edit Helpers に処理を委任できます。TUI は読み取り専用ヘルパーの結果を明示的に収集します。
- **ローカルツールで拡張。** Web とデスクトップでは、Settings → Plugins からローカルコマンドの JSON マニフェストをインポートできます。有効化したツールは既存のプロジェクトサンドボックス内で実行されます。呼び出しはデフォルトで承認が必要で、セッションベースのツールは 1 つのタスクまたは現在のセッションに対して承認できます。
- **コードナビゲーションと MCP ツールを追加。** オプションの Node.js ツールにより、Git レビュー、プロジェクトチェック、ドキュメント取得、多言語 LSP ナビゲーション、および選択した stdio MCP ツール向けのブリッジ（単発またはセッションベース）が追加されます。これらは同梱されておらず、自動的にも読み込まれません。
- **信頼できるアプリケーションに nxa を組み込む。** ホストがインストールするオプトインの拡張制御プレーン（`nxa-extensions` とオプトインの Server HTTP/SSE アダプター）は、不透明なプロジェクト/モデル紐付けのグラント、有界なレシート、スナップショット、queue/steer/cancel、明示的な復元、投影されたイベント観測を提供します。デフォルトでは無効で、モデル向けツールではなく、承認サーフェスも公開しません。
- **必要に応じてコンテナを使用。** コンテナ実行はオプトインかつ実験的です。ローカル実行がデフォルトです。

## はじめに

手動インストールでは、[GitHub Releases](https://github.com/immane/nxa/releases) からパッケージを選びます。
3 つすべてにターミナル、Web 組み込みの Server、Headless が含まれます。

| プラットフォーム | ダウンロード | 開始方法 |
| --- | --- | --- |
| macOS、Apple Silicon | `.dmg` | `nxa.app` を Applications にドラッグします。ターミナルで使うには `/Applications/nxa.app/Contents/Resources/nxa tui` を実行します。 |
| Linux、x86_64 | `.tar.gz` | 展開して `python3 install.py "$HOME/.local/bin"` を実行し、続けて `nxa tui` を実行します。デスクトップランチャーはありません。 |
| Windows 11、x64 | `.zip` | ZIP 全体を展開します。PowerShell で `.\nxa-cli.exe tui` を実行するか、[WebView2 と MXC](../../packaging/windows/README.md) を使うデスクトップベータ版として `nxa.exe` を開きます。 |

**Windows ベータ版:** 新規インストールではターミナルを使用してください。デスクトップに固定された MXC のダウンロードはまだ公開されていないため、デスクトップの起動には、そのコンポーネントの検証済みインストールがすでに存在する必要があります。

ソースアーカイブとパッケージの SHA-256 ハッシュはリリースページに掲載されています。
ソースからのビルドとセットアップについては[クイックスタート](../../QUICKSTART.md)を参照してください。Unix では `nxa config` でプロバイダーとモデルのウィザードが開きます。ブラウザークライアントを使うには、`nxa server`（Windows: `.\nxa-cli.exe server`）を実行し、`http://127.0.0.1:8471/` を開きます。実際のプロジェクトツールには明示的な設定が必要です。[Web のセットアップ](../design/14-web-client.md)を参照してください。

## アーキテクチャ

1 つのエンジンが 2 つのトランスポートにサービスを提供します。`nxa-bootstrap` は設定、認証情報、ツール、ポリシー、選択されたセッションストアを解決し、その後セッションを組み立ててその `nxa-runtime` ハンドルを返します。ループバック HTTP/SSE Server アダプターがブラウザーとデスクトップアプリにサービスを提供します。パッケージ化された TUI ビルドは `nxa-wire` の stdio プロトコルを介してプライベートな Headless 子プロセスを駆動します。通常の Cargo ビルドでは開発用にインプロセスバックエンドを維持します。

コアは型と契約を定義します。ランタイムは実行とポリシーを所有し、トランスポート、プロバイダー、ツール、ストレージは狭いインターフェースを通じて接続されます。オプションの `nxa-extensions` クレートはトランスポート中立な拡張ドメインを所有します。ホストが発行するスコープ付きグラントとレシート、有界なイベント投影、照合（リコンシリエーション）、閉じたプロトコルヘルパーです。その HTTP/SSE アダプターは Server 内に分離されており、明示的なホスト API を通じてのみ有効になります。`nxa-headless` は独自の v1 stdio プロファイルを維持し、その制御プレーンをインストールすることはありません。現在のマルチコールリリースは、ライブでツールを使わない [`nxa run`](../../QUICKSTART.md#run-one-prompt-from-the-command-line) を公開していますが、古いパッケージは公開していません。以前の `nxa headless TASK` エントリーはスクリプト化されたテストランナーとして残っています。[共有エンジンのタスク](../tasks/17-shared-engine-bootstrap.md)にトランスポート分割とパッケージ化の段階が記録されています。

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
    App["オプションのアプリケーションホスト / SDK<br/>TypeScript または Python、プライベート子プロセスまたはスコープ付き HTTP"]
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

組み込みツールはインプロセスで、またはコンテナ実行が選択されている場合はワークロード内で実行されます。Web とデスクトップは **Settings → Plugins** からローカルコマンドツールのマニフェストをインポートできます。v2 マニフェストはスキーマ検証済みの JSON を標準入力で受け取り、プラグインはプライベートな `TMPDIR` と `HOME` で実行され、macOS では v2 プラグインに読み取り専用のランタイムディレクトリを 1 つ付与できます。セッションベースのツールは、一度だけ、このタスクに対して、または現在のセッションに対して承認できます。グラントは 1 つのツールにスコープされ、履歴から復元されることはありません。

[`plugins/`](../../plugins/README.md) 内のオプションの Node.js ツールは、Git レビュー、プロジェクトチェック、ドキュメント取得、多言語 LSP ナビゲーション、選択した stdio MCP ツール向けのブリッジを追加します。コアは一般的な MCP サポートを実装しておらず、ブラウザーコードのプラグイン API もありません。ブラウザー自動化は選択した MCP サービスを通じて利用できます。[プラグインガイド](../design/04-tool-plugins.md)を参照してください。

アプリケーションレベルの制御については、[`extensions/`](../../extensions/README.md) が共有の言語中立プロトコルを言語ごとのコードから分離しています:

- [`extensions/protocol/`](../../extensions/protocol/) はリビジョン付きスキーマと適合性/ワイヤーのフィクスチャを保持します。
- [`extensions/typescript/`](../../extensions/typescript/README.md) は TypeScript SDK、リファレンス Goal ホストとポリシー、決定論的なコーディングエビデンス/検証ヘルパー、Node テストを保持します。
- [`extensions/python/`](../../extensions/python/README.md) は、プライベートな stdio 子セッションとスコープ付き HTTP/SSE のための依存関係のない `nxa_sdk` Python パッケージを保持し、標準ライブラリのみのテストを備えています。

実験的な `nxa-extensions` クレートは、ホストが発行するプロジェクト/モデル紐付けグラント、有界なレシートとオプションのプライベート永続レジャー、イベント投影と照合、閉じたプロトコルヘルパーのためのトランスポート中立なドメインです。Server はオプトインの HTTP/SSE アダプターのみを所有し、明示的なホスト API を通じて有効になります。デフォルトでは無効で、CLI、設定、モデルツールからの有効化経路はなく、承認サーフェスも公開しません。`nxa-headless` は独自の v1 stdio プロファイルを維持します。グラントとトークンはメモリ内のみにとどまります。信頼できるホストは、有界なレシートとジェネレーションフロアのためにプライベートな永続レジャーをオプションで開けます。テスト済みの操作は、セッションの作成/復元、読み取り専用送信、queue/steer/cancel、スナップショット、投影された観測をカバーします。

Goal の例は、明示的にレビューされた復旧とコンテキストローテーションを備えた、プライベートな読み取り専用の Headless 子プロセス上で、信頼できるローカルのフォアグラウンドコードとして実行されます。これはサンドボックスでも同梱コンポーネントでもなく、マニフェスト/エビデンスヘルパーは自動的なサードパーティローダーではなく、テストに裏付けられたビルディングブロックです。[拡張性設計](../design/17-extensibility.md)、[制御契約](../contracts/07-extension-control.md)、[タスク記録](../tasks/20-extensibility.md)を参照してください。

## テストとエビデンス

- **CI:** macOS と Ubuntu でのワークスペーステストに加え、フォーマット、Clippy、ドキュメント、オフラインベンチマークツールのチェック。
- **個別チェック:** Web リグレッションテスト、Node コマンドプラグインと TypeScript 拡張機能のテスト、Python SDK テスト、オフラインリリースパッケージングテスト、macOS ランチャーのスモークテスト。プロビジョニング済み環境を必要とする Docker チェックはオプトインです。[テストガイド](../testing.md)を参照してください。
- **計測済みワークロード:** [M0 リファレンスエビデンス](../tasks/04-m0-gates.md)、[SWE-bench の実行履歴](../research/agent-benchmarks.md)、[16K コンテキスト実験](../tasks/10-small-context-optimization.md#2-evidence-and-limits-of-the-existing-experiments)。これらは範囲を限定した結果であり、全体的な成功率ではありません。

## 安全性と信頼

サーバーはループバックにバインドします。設定されたプロバイダーと実際のツールには認証が必要です。ローカルコマンド実行には OS サンドボックスが必要です。開発モードではプロジェクト/一時領域の操作が許可され、外部アクセスの前には確認を求めます。`--strict-tools` はさらに変更とコマンドを確認します。プラグインのタスク承認とセッション承認はメモリ内にあり、1 つのツールにスコープされ、履歴から復元されることはありません。アプリケーションレベルの拡張制御はホストがインストールするオプトイン方式です。グラントは不透明でプロジェクト/モデルに紐付けられ、期限付きで、ディスパッチと配信の前に再確認されます。イベント、モデルテキスト、観測は拡張機能をインストールしたり権限を昇格させたりできず、拡張機能の承認サーフェスもありません。Goal ホストは信頼できるオペレーター側のコードであり、敵対的コードのサンドボックスではありません。ツールのネットワーク接続はデフォルトで有効で、プロバイダーアクセスとは独立して無効にできます。キャンセルはロールバックではなく、実験的なコンテナ実行は承認された分離境界ではありません。[セキュリティ](../../SECURITY.md)と[セキュリティ設計](../design/06-security.md)を参照してください。

## プロジェクトの状態

**0.5.1-beta.2.** スコープされた M0–M4 ゲートは、記録された参照環境において完了しています。需要主導の M5 拡張スライスは実験的かつオプトインです。ホストがインストールするスコープ付き拡張制御、プロトコル/SDK フィクスチャ、TypeScript Goal パイロット、Python SDK は実装済みでローカルに検証されていますが、サードパーティ拡張マーケットプレイスや分離保証ではありません。本番環境とセキュリティへの準備完了は主張していません。
[移行状況](../tasks/08-architecture-migration.md) · [コントリビュート](../../CONTRIBUTING.md)

### ビジョン

実行コアを小さく保ち、拡大し続けるトランスクリプトを再生することなく、モデルに必要なエビデンスを提供します。コンテキストの推定と圧縮は実装済みです。[Semantic IR とコンパイラに着想を得たメモリ](../research/task-context-compiler.md)は研究段階にとどまります。

## ライセンス

[MIT](../../LICENSE) · Copyright (c) 2026 Lam K.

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
  1.38 MiB の Mac 向けディスクイメージ 1 つで、実行方法は 5 通り。<br />
  <sub>App · Web · Server · CLI · TUI</sub>
</p>

<p align="center">
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg" alt="ライセンス: MIT" /></a>
  <a href="../tasks/26-final-core-boundary-and-freeze.md"><img src="https://img.shields.io/badge/Stage-0.7.0--beta.0-orange.svg" alt="ステージ: ベータ" /></a>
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

**[v0.7.0-beta.0 は公開済みの Task 26 ベータ版/プレリリースです](https://github.com/immane/nxa/releases/tag/v0.7.0-beta.0)。** 凍結されたコアと拡張機能の境界、3 つのローカル権限モード（Strict、Development、オペレーターが選択する Unrestricted）、および 0.7 ベータのパッケージマトリックスを追加します。安定版の `0.7.0` リリースは予定されていません。GitHub Latest は `v0.6.1-beta`（非プレリリース）のままなので、デフォルトの curl/PowerShell インストーラーは引き続き `v0.6.1-beta` を取得します。`v0.7.0-beta.0` はリリースページからダウンロードするか、Homebrew でインストールしてください。macOS と Linux では、Docker、プラグイン、SDK をインストールしなくても、プロジェクトを調査し、複数のファイルを編集し、チェックを実行して失敗を修正できます。v0.6.0-beta からアップグレードしても、設定、保存済みのリビジョン 6 セッション、プラグインの許可は維持されます。[v0.7.0-beta.0 リリースノート](../releases/v0.7.0-beta.0.md)を参照してください。

> **Windows Beta：** ネイティブ Windows x64 は依然として制限付きの Beta です。TUI と Headless のセッションは読み取りと一覧表示のみで、デスクトップ/Windows Beta サーバーは範囲を制限した検索、新規ファイル作成、固定形式の MXC PowerShell を追加します。`host_patch`、上書き、Skills、Helpers、プラグイン、バックグラウンドタスク、コンテナー、ピアランタイム、Development/Unrestricted モードはありません。デスクトップランチャーには WebView2 と別途配布される固定バージョンの MXC コンポーネントも必要です。macOS/Linux とのネイティブ Windows の同等性はフリーズ後のプラットフォーム作業であり、NTFS チェックアウトをその場で扱う場合の全機能への道筋です。Windows Beta は上記の制限されたツールセットで NTFS 上でそのまま動作します。現時点で全機能を使うには macOS/Linux パッケージを使用してください。WSL2 では WSL の ext4 ファイルシステムに置いたリポジトリに対して Linux x86_64 パッケージを実行できますが、`/mnt/c` 上の NTFS チェックアウトは検証済みの全機能パスではありません。詳細は [Windows パッケージの詳細](../../packaging/windows/README.md) を参照してください。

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
| [Task 26 Full DMG ベータ検証](../tasks/evidence/26m-release.md) | **1,436,998 バイト** — App、Web クライアント、サーバー、CLI、TUI が 1.44 MB のフロッピーディスクに収まり、厳格なゲートを 37,562 バイト下回ります。サイズゲートの対象は Full DMG のみです。 |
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

- **変更をレビュー。** プロジェクトを検索し、ファイルをまたいで呼び出しを追跡し、選択した権限モード（デフォルトのサンドボックス化された Development、Strict、または外部 VM が分離を提供する環境向けにオペレーターが選択する Unrestricted）でチェックを実行します。編集前に差分を説明するよう nxa に依頼できます。
- **モデルを選択。** Free を使用するか、DeepSeek、OpenAI、Anthropic、OpenRouter などのプロバイダーに接続するか、[Ollama をローカルで実行](../../QUICKSTART.md#test-a-real-llm-local-ollama-end-to-end)できます。
- **実行中も作業を継続。** Web とデスクトップでは、フォローアップをキューに入れたり、次のターンをステアリングしたり、独立した `/btw` 質問をしたりできます。対応するローカルプロジェクトでは、Helpers が並行して探索したり、別々のファイルを編集したりできます。
- **バックグラウンドコマンドを確認。** macOS または Linux の新しいローカル開発セッションでは、Web またはパッケージ版 TUI で `/tasks` を使い、直近の出力を読んだりコマンドを停止したりできます。v0.6.1-beta 系列では、複数のコマンドが同時に出力を生成したときにバイトが欠落する可能性があるバグを修正しました。
- **続きから再開。** macOS では、App で会話を閉じて TUI で続行できます。Windows では、デスクトップ、TUI、Headless、CLI のセッションが非公開のリビジョン 6 チェックアウトストアを共有します。セッションを復元しても、ツール呼び出しが再生されることはありません。
- **アプリケーションや独立したクライアントを接続。** [Python、Rust、TypeScript SDK](../../extensions/README.md)は、オペレーターのベアラーや承認チャネルを受け取らずに、スコープ付きグラント、観測、レシートを使用します。Task 26 の peer-v2 契約とリファレンスホストは、Task 27 のプロダクションホストまで実験的のままです。[拡張機能](#拡張機能)を参照してください。
- **タスクを自動化。** `nxa run "Explain HTTP 429"` で[ツールなしのプロンプト](../../QUICKSTART.md#run-one-prompt-from-the-command-line)を送信するか、[Python](../../extensions/sdk/python/README.md)、[Rust](../../extensions/sdk/rust/README.md) または [TypeScript](../../extensions/sdk/typescript/README.md) から Headless セッションを操作します。

## はじめに

**アップグレードする場合:** 0.7 ベータについては [v0.7.0-beta.0 リリースノート](../releases/v0.7.0-beta.0.md)を、GitHub Latest チャネルについては [v0.6.1-beta リリースノート](../releases/v0.6.1-beta.md)をお読みください。既存のリビジョン 6 セッション、設定、プラグインの許可は v0.6.0-beta から互換性が維持されています。古い、混在した、または `.migration.json` でマークされたセッションストアは変更せずに拒否されます。[古いストアをバックアップしてから新しく始めてください](../contracts/04-session-store.md#clean-cut-reset-downgrade-and-deletion)。現在のストアは古いスナップショットのインポートや変換を行わず、拒否しても古いファイルはそのまま保持されます。0.7 ベータ系列はプレリリースのままで、その抽出、互換性、移行の記録は [26M リリース記録](../tasks/evidence/26m-release.md)と[ケイパビリティマトリックス](../tasks/evidence/26m-capability-matrix.md)にあります。

**ターミナル · macOS Apple Silicon / Linux x86_64**

```sh
curl -fsSL https://raw.githubusercontent.com/immane/nxa/main/scripts/get.sh | sh
```

**Windows x64 · PowerShell**

```powershell
irm https://raw.githubusercontent.com/immane/nxa/main/scripts/get.ps1 | iex
```

インストーラーは GitHub Latest から最新の非プレリリースのターミナルアセット（現在は `v0.6.1-beta`）を取得し、SHA-256 チェックサムを検証します。`v0.7.0-beta.0` はプレリリースとしてマークされているため、そのターミナルアセットはリリースページから明示的にダウンロードするか、Homebrew でインストールしてください。macOS と Linux では、インストーラーは `nxa` を `~/.local/bin` に配置します。TUI を開始する前に、サーバーのプロジェクトカタログにプロジェクトフォルダーを登録するか、[`tui.json` でデフォルトワークスペースをマッピング](../../QUICKSTART.md#tui-shared-and-local-saved-sessions)してください。TUI は共有履歴を開くためにこのマッピングを必要とします。

プロジェクトで `nxa` を実行し、**Free (Auto)** を選択するかプロバイダーに接続してから、次を試してください: *「このプロジェクトがどう起動するかを追跡し、テストを追加すべき場所を教えてください。」* `:connect` または `/connect` でプロバイダーを追加し、`:model` でモデルを切り替えます。`nxa sessions list` で保存済みセッションを表示できます（Windows では `.\nxa-cli.exe sessions list --project <checkout> --json` を使用します）。Windows では、TUI とデスクトップが非公開のリビジョン 6 チェックアウトストアを使用します。古い、混在した、または未対応のスナップショットレイアウトは変更せずに拒否され、バックアップしてリセットできます。

[インストーラーの詳細とベータ版のフォールバック](../../QUICKSTART.md#install-the-terminal) · [ソースからビルド](../../QUICKSTART.md#start-from-source)

### パッケージと手動ダウンロード

`0.7` ベータのパッケージマトリックスは、フルデスクトップ App、server+web+tui のターミナル/ブラウザーパッケージ、minimal の CLI/headless/Server API パッケージを分けています。厳格な `< 1,474,560` バイトのフロッピーゲートの対象は macOS の Full DMG のみで、minimal と server+web+tui はゲートなしで計測されます。`0.7.0-beta.0` の成果物は[リリースページ](https://github.com/immane/nxa/releases/tag/v0.7.0-beta.0)で公開され、Homebrew formula は `immane/tap` で公開されています。0.7 リリースはプレリリースのため、GitHub Latest は `v0.6.1-beta` のままです。

| プラットフォーム | パッケージ | 内容 | 開始方法 |
| --- | --- | --- | --- |
| macOS、Apple Silicon | **Full** `.dmg` | App、組み込み Web、Server、TUI、CLI、Headless | `nxa.app` を Applications にドラッグします。ターミナルで使うには `/Applications/nxa.app/Contents/Resources/nxa tui` を実行します。 |
| macOS、Apple Silicon | **server+web+tui** `.tar.gz` / Homebrew `nxa` | CLI、Headless、Server、組み込み Web、TUI。デスクトップ App なし | 展開して `python3 install.py "$HOME/.local/bin"` を実行します。[tap](https://github.com/immane/homebrew-tap) から: `brew install immane/tap/nxa`。 |
| macOS、Apple Silicon | **minimal** `.tar.gz` / Homebrew `nxa-runtime` | CLI、`headless --stdio`、Server API。TUI/Web/App は無効 | 展開して `python3 install.py "$HOME/.local/bin"` を実行します。[tap](https://github.com/immane/homebrew-tap) から: `brew install immane/tap/nxa-runtime`。 |
| Linux、x86_64 | **minimal** / **server+web+tui** `.tar.gz` | デスクトップ App なしの同じ minimal と server+web+tui の分割 | 展開して `python3 install.py "$HOME/.local/bin"` を実行し、ターミナルまたは Server 用に `nxa` を起動します。 |
| Windows 11、x64 | **minimal** `.tar.gz` | CLI、Headless、Server API (`nxa-cli.exe`) | 展開して CLI/Headless/Server 用に `.\nxa-cli.exe` を実行します。TUI/Web/App は無効です。 |
| Windows 11、x64 | **Full** `.zip` | デスクトップ App (`nxa.exe`) と WebView2/MXC を備えたコンソール/バックエンド (`nxa-cli.exe`) | ZIP を展開して `.\nxa-cli.exe tui` を実行するか、デスクトップベータ版として `nxa.exe` を開きます。 |
| i686 WebVM | `nxa-i686-linux-musl` | ブラウザーゲストバイナリ。Task 26 による変更なし | [Playground](#playground-を試す) で使用。ネイティブインストールはありません。 |

Homebrew formula の `nxa` と `nxa-runtime` はどちらも実行ファイル `nxa` をインストールし衝突を宣言するため、どちらか一方のみをインストールしてください。Windows ベータ版のデスクトップランチャーには WebView2 と、別途公開された固定バージョンの [MXC コンポーネント](../../packaging/windows/README.md)（`mxc-component-v1.1.0`）が必要です。ターミナルは MXC なしで動作します。macOS ベータパッケージはアドホック署名されています。Homebrew と `curl` のダウンロードは隔離されず、Gatekeeper のプロンプトなしで実行されます。一方、ブラウザーでダウンロードした DMG や `.tar.gz` は隔離され、「このまま開く」の明示的な操作が必要になる場合があります。Developer ID 署名と公証は将来の安定版リリース作業として残ります。

### Web クライアントをローカルで実行

`nxa server`（Windows ZIP では `.\nxa-cli.exe server`）を実行し、[http://127.0.0.1:8471/](http://127.0.0.1:8471/) を開くとインターフェースを試せます。サーバーには Web クライアントが含まれています。デフォルトではワークスペースツールとプロジェクトカタログは無効です（`--tools none`）。削除された `--tools fake` は、`--tools none` を使用するよう案内するエラーで拒否されます。macOS と Linux では、`--tools real` を指定するとローカルツールはデフォルトで Development になり、`--permission-mode strict|development|unrestricted` を受け付けます。Unrestricted を選択できるのはオペレーターのみで、サンドボックスが存在しない場合に Strict または Development からネイティブ実行へフォールバックすることはありません。Linux と macOS では、`--tools real` と必須の認証トークンを指定して単独で起動した `nxa server` は、ツールルートが選択されていない場合、カレントディレクトリではなく `~/nxa-workspace` をデフォルトワークスペースとして作成または再利用します。明示的な `--tools-root` は `defaults.launch.tools_root` を上書きし、利用できない明示的ルートはフォールバックせずに起動を失敗させます。カレントディレクトリを必要とする呼び出し元は `--tools-root "$PWD"` を渡す必要があります。TUI/Headless、WebVM、コンテナの明示的認可、および単独の Windows ベータ版は既存の制約を維持します。デスクトップアプリは選択した起動ディレクトリを再利用します。このデフォルトワークスペースの動作は、公開済みの `0.7.0-beta.0` ベータの一部です。

チャットするには、**Free (Auto)** の場合も含め、`NXA_SERVER_TOKEN` にランダムな 64 文字の 16 進トークンを設定します。`nxa server --auth-token-env NXA_SERVER_TOKEN` を開始し、**Settings** に同じトークンを入力してください。これはブラウザーをローカルサーバーに対して認証するもので、モデルプロバイダーに対する認証ではありません。モデルが設定されている場合、クライアントは実際のワークスペースを直接開きます。モデルが設定されていない場合は、同意ゲート付きの Free (Auto) を利用可能なままプロバイダー設定を開き、シミュレートされた会話を開始することはありません。プロジェクトツールと権限については [Web セットアップ](../design/14-web-client.md)を参照してください。

## アーキテクチャ

パッケージ化されたターミナルは、プライベートな Headless 子プロセスと stdio を介して通信します。ブラウザーとデスクトップアプリはループバック HTTP/SSE サーバーを使用します。どちらの経路も `nxa-bootstrap` を使用して同じランタイムを組み立て、そのランタイムが実行、アドミッション、権限、人間の承認、認証情報、ワークスペース分離、予算、キャンセル、永続的な一貫性を担います。ランタイムは拡張機能のレジストリではなく、認証済みピアとスコープ付きリクエストを認識し、外部ピアがオペレーターのベアラー、人間の承認チャネル、無制限のプライベートパイプを受け取ることは決してありません。[トランスポートが 1 つのエンジンを共有する仕組み](../tasks/17-shared-engine-bootstrap.md) · [Task 26 拡張境界](../tasks/26-final-core-boundary-and-freeze.md)

```mermaid
flowchart TB
    TUI["TUI<br/>ターミナル表示"]
    Web["Web / デスクトップアプリ<br/>ブラウザーまたはシステム WebView"]
    CLI["CLI / ワンショット"]

    subgraph Transports["トランスポートアダプター"]
        Headless["Headless stdio アダプター<br/>プライベートパイプ + nxa-wire フレーム"]
        Server["Server HTTP/SSE アダプター<br/>ループバック、認証、静的 Web アセット"]
    end

    Bootstrap["nxa-bootstrap<br/>設定、認証情報、ツール、ポリシー、ストア"]
    Core["ドメインコア<br/>型、遷移、契約"]
    Runtime["エージェントランタイム<br/>アドミッション、実行、予算、キャンセル"]
    Modes["実行ポリシー<br/>Development サンドボックス · Strict 承認<br/>オペレーター専用 Unrestricted（外部 VM）"]
    Context["コンテキストエンジン: nxa-context<br/>推定、安全な縮小、メモリ投影"]
    Provider["プロバイダーアダプター<br/>プロトコルおよび直接/リレールーティング"]
    Tools["ツール実行アダプター"]
    Container["コンテナ環境クレート<br/>明示的フィーチャービルド<br/>0.7 ベータのデフォルトパッケージには含まれない"]
    Store["nxa-session<br/>TUI デフォルト、サーバーはオプトイン"]
    Builtin["組み込み Rust コーディングツール"]
    Bridge["コマンドプラグインアダプター<br/>マニフェスト + サンドボックス化ランタイム"]
    Plugins["ユーザーインストールのローカルコマンド<br/>チェック、LSP、MCP ブリッジ"]
    Client["SDK / 独立クライアント / リファレンスピア<br/>Python · Rust · TypeScript · テストホスト"]
    Boundary["nxa-extensions 境界<br/>スコープ付きグラント、観測、コールバック、レシート<br/>ベアラー、承認チャネル、無制限パイプなし"]

    TUI <-->|コマンド / イベント| Headless
    CLI -->|ワンショット| Bootstrap
    TUI -. "インプロセス開発バックエンド" .-> Bootstrap
    Web <-->|HTTP + SSE| Server
    Headless --> Bootstrap
    Server --> Bootstrap
    Bootstrap -->|セッションアセンブリ| Runtime
    Bootstrap -. "明示的なコンテナ構成" .-> Container
    Bootstrap -->|"選択されたストアを開く"| Store
    Core --- Runtime
    Runtime --> Context
    Context --> Core
    Runtime --> Modes
    Modes --> Tools
    Runtime <-->|プロバイダーポート| Provider
    Runtime <-->|"ツールポート + ディスパッチ/配信チェック"| Tools
    Container -. "ファイルおよびコマンドエグゼキューター" .-> Tools
    Runtime <-->|ストアポート| Store
    Tools -->|直接呼び出し| Builtin
    Tools --> Bridge
    Bridge -->|"有界な argv または stdin"| Plugins
    Client -. "プライベート stdio 子プロセス + SDK" .-> Headless
    Client -. "スコープ付き HTTP/SSE（オプトイン）" .-> Server
    Client -. "peer-v2 Unix トランスポートチェック" .-> Boundary
    Server -. "ホストインストールアダプター<br/>デフォルトで無効" .-> Boundary
    Boundary -. "スコープ付きホスト操作<br/>ディスパッチ/配信時に再チェック" .-> Runtime
```

<details>
<summary>コンテナのトポロジー</summary>

ローカル実行がデフォルトです。デフォルトの `0.7` ベータパッケージは Container フィーチャーを省略しています。明示的なソースビルドでは引き続き `container` を有効にでき、そのサポートされる配布は Task 29 での復元が予定されています。図はこの統合された明示的ビルド経路を示しています。[実験的なコンパニオン](../../extensions/apps/container/README.md#local-container-backend-companion)には、一致するホストビルドと明示的なバックエンドパスが必要です。そのバックエンドが利用できない場合、nxa はコマンドをローカルで実行せずに停止します。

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
    participant Peer as オプションのピア / 拡張機能
    participant Store as セッションストア

    UI->>Runtime: タスクを送信
    Runtime->>Runtime: 実効権限モードとプロファイルを解決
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
                Runtime->>Runtime: モード、スコープ、権限、ディスパッチを検証
                opt 外部の判断プロバイダーが構成されている場合
                    Runtime-->>Peer: スコープ付きリクエストまたは観測
                    Peer-->>Runtime: 型付き応答、拒否、または辞退
                end
                opt 承認が必要
                    Runtime-->>UI: ApprovalRequired
                    UI->>Runtime: 正確な呼び出しを承認
                end
                opt 永続的な副作用呼び出し
                    Runtime->>Store: 操作インテントを記録
                    Store-->>Runtime: 永続化を確認
                end
                Runtime->>Runtime: 配信時に権限を再チェック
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

- **nxa にツールを追加。** Web またはデスクトップの **Settings → Plugins** でローカルコマンドのマニフェストをインポートします。[オプションのプラグイン](../../plugins/README.md)は、Git レビュー、プロジェクトチェック、ドキュメント検索、LSP ナビゲーション、および選択した stdio MCP ツールへのブリッジを追加します。各呼び出しは実効権限モードと正確な呼び出しの承認ポリシーに従います。[プラグインガイド](../design/04-tool-plugins.md)
- **nxa を中心にアプリケーションを構築。** [Python、Rust、TypeScript SDK](../../extensions/README.md)は、プライベートな Headless 子プロセスセッションとオプトインの[スコープ付き HTTP/SSE 制御](../contracts/07-extension-control.md)に共通の[プロトコル](../../extensions/protocol/)を使用します。信頼されたホストがスコープ付きグラント、観測、コールバック、レシートを適用し、オペレーターのベアラー、認証情報、権限、人間の承認チャネルを保持します。Task 26 は peer-v2 ネゴシエーション契約（[契約](../contracts/08-peer-negotiation.md)、[スキーマ](../../extensions/protocol/peer-v2.schema.json)）と、最小限のアウトオブプロセスの[リファレンスホスト](../../extensions/reference-host/README.md)で実行される実験的な Unix トランスポートチェック（`nxa headless --peer-stdio` / `nxa server --peer-runtime`）を追加します。これはテストホストであり、Task 27 のプロダクションホストではありません。コアは拡張機能のレジストリではなく認証済みのスコープ付きピアを認識し、無制限のプライベートパイプを公開することは決してありません。
- **スタンドアロンアプリを試す。** [Goal](../../extensions/apps/goal/README.md)はモデルにテストを選択させ、その選択が指定したラベルを網羅していることを検証します。テストは実行しません。実験的な [Goal 1.0.0 パッケージ](../../extensions/apps/goal/README.md#independent-local-distribution-experimental)は、nxa とは独立してインストールまたはロールバックできます。macOS または Linux で Node.js 22.18.0 以降が必要です。

アプリケーションレベルの拡張制御は引き続き実験的でオプトインです。デフォルトの `0.7` ベータパッケージは Container を省略し、プロダクションの Extension Host を同梱しません。[Task 27](../tasks/27-external-extension-host-and-ecosystem.md)がプロダクションホストとパッケージを提供し、[Task 29](../tasks/29-external-feature-parity.md)が外部化されたファーストパーティ機能を復元します。

## 安全性と信頼

サーバーはループバックにバインドします。設定済みのプロバイダーと実際のツールには認証が必要です。ローカルコマンドは選択した権限モードに従います。Development は必須の OS サンドボックス（macOS では `sandbox-exec`、Linux では `bwrap`）を使用し、スコープ外のファイルアクセス前に確認します。Strict は変更とコマンドに呼び出しごとの確認を追加します。Unrestricted は、外部 VM が分離を提供する環境向けのオペレーター専用のネイティブ実行です。サンドボックスのサポートがない場合やモードが利用できない場合はフェイルクローズし、制約されたモードを Unrestricted にダウングレードすることは決してありません。ツールのネットワーク接続はデフォルトで有効で、プロバイダーアクセスとは独立して無効にできます。キャンセルは変更を元に戻しません。外部ピアと拡張機能は認証され、スコープ付きでオプトインであり、オペレーターのベアラー、承認チャネル、無制限のプライベートパイプを受け取ることは決してありません。デフォルトの `0.7` ベータパッケージは Container を省略し、明示的な Container ビルドは実験的なままです。[セキュリティ](../../SECURITY.md) · [セキュリティ設計](../design/06-security.md)

## プロジェクトの状態

**v0.7.0-beta.0 公開済み（Task 26 ベータ版/プレリリース）。** Task 26 は 26M まで完了しています。`0.7` 系列はベータ版/プレリリースのままで、安定版の `0.7.0` リリースは予定されていません。この系列は、ローカル権限モデル（Strict、Development、オペレーターが選択する Unrestricted）、コア/拡張境界とリファレンスホストを備えた peer-v2 契約、および 0.7 ベータのパッケージマトリックス（macOS の Full DMG と Homebrew formula 付きの minimal/server+web+tui パッケージ（`immane/tap`）、Linux の minimal/server+web+tui `.tar.gz`、Windows の minimal `.tar.gz` と Full ポータブル ZIP、変更なしの i686 WebVM。Container は Task 29 までデフォルトパッケージから省略）を凍結します。GitHub Latest はデフォルトインストーラー用に `v0.6.1-beta`（非プレリリース）のままで、`v0.7.0-beta.0` は明示的なプレリリースダウンロードおよび Homebrew インストールです。アプリケーションレベルの拡張制御は引き続き実験的でオプトインです。プロダクションホストとファーストパーティパッケージは Task 27 以降に属し、Windows の同等性は Task 26W に引き継がれます。[Task 26 の状態](../tasks/26-final-core-boundary-and-freeze.md)、[26M リリース記録](../tasks/evidence/26m-release.md)、[ケイパビリティマトリックス](../tasks/evidence/26m-capability-matrix.md)、[最新の公開リリースノート](../releases/v0.7.0-beta.0.md)、[コントリビュートガイド](../../CONTRIBUTING.md)を参照してください。

### テストとエビデンス

[テストガイド](../testing.md) · [パフォーマンス計測](../measurements.md) · [SWE-bench の実行履歴](../research/agent-benchmarks.md) · [16K コンテキスト実験](../tasks/10-small-context-optimization.md#2-evidence-and-limits-of-the-existing-experiments)

### ビジョン

実行コアを小さく保ち、拡大し続けるトランスクリプトを再生することなく、モデルに必要なエビデンスを提供します。コンテキストの推定と圧縮は実装済みです。[Semantic IR とコンパイラに着想を得たメモリ](../research/task-context-compiler.md)は研究段階にとどまります。

## ライセンス

[MIT](../../LICENSE) · Copyright (c) 2026 Lam K.

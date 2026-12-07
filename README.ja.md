<p align="center"><img src="crates/app/assets/brand/iris-96.png" width="96" alt="Iris ロゴ"></p>

<h1 align="center">Iris</h1>

<p align="center"><b>高速で高効率、エレガントな Windows ファイルマネージャー。</b><br>
Rust と GPUI で構築され、ネイティブのグローバルランチャー、カスタマイズ可能なジェスチャー、高機能な一括リネーム、サンドボックス化されたプラグインシステムを 1 つのコンパクトな実行ファイルに統合しています。<br>
<sub><a href="https://github.com/Koimsurai/Arke">Arke</a>、<a href="https://www.voidtools.com/">Everything</a>、<a href="https://github.com/Flow-Launcher/Flow.Launcher">Flow Launcher</a> に着想を得て開発されました。</sub></p>

<p align="center">
  <a href="https://github.com/Nyapurasu/Iris/releases"><img src="https://img.shields.io/github/v/release/Nyapurasu/Iris?label=download" alt="最新リリース"></a>
  <a href="https://github.com/Nyapurasu/Iris/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Nyapurasu/Iris/ci.yml?label=CI" alt="CI"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4" alt="Windows 10 および 11">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue" alt="AGPL-3.0"></a>
</p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <b>日本語</b> · <a href="README.de.md">Deutsch</a> · <a href="README.es.md">Español</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.fr.md">Français</a> · <a href="README.ru.md">Русский</a></p>

<p align="center"><img src=".github/assets/icons-light.png" alt="Mica サイドバー、鮮明なサムネイルグリッド、右側のプレビューペインを備えた Iris のライトテーマ"></p>

## Iris が選ばれる理由

**一貫したデスクトップワークフロー。** ファイルブラウジング、ネイティブの `Alt+Space` グローバルランチャー、2 ペイン比較、API v1 プラグインホストが 1 つのネイティブアプリケーションに統合されており、別々の常駐ユーティリティや統一感のないウィンドウを切り替える必要がありません。

**パワーユーザーと多言語環境向けの高速検索。** Iris は NTFS ファイル名インデックス（オプションのバックグラウンド MFT + USN 変更ジャーナル更新対応）を保持し、中国語ピンイン・双拼（Shuangpin）マッチング、`+` / `-` / `"完全一致"` / 正規表現スタイルの検索構文、そしてランチャー内のライブプレビューペインを備えています。

**軽快なナビゲーションとジェスチャー操作。** 右ドラッグのマウスジェスチャー（軌跡を表示するビジュアル HUD やカスタマイズ可能なフォルダー移動に対応）、高精度タッチパッドの 2 本指スワイプ（方向反転可能）、未選択アイテムからのエクスプローラー互換マーキー選択、垂直固定タブ、右下にフォルダー比較トーストを表示する分割ペインで快適に操作できます。

**日々のファイル作業を高速化し、整理を明快に。** 検索と置換、元のファイル名に依存しない純粋な連番、ISO 8601 日時トークン、写真の EXIF メタデータを使って一括で名前をきれいに変更できます。よく使う場所は、グループごとにカスタムのフォルダーカラーを設定できる Chrome スタイルのお気に入りグループで整理できます。

**洗練されたネイティブ体験とプライバシーへの配慮。** ハードウェアアクセラレーション対応の GPUI レンダリングに、ライト / ダーク / ディムテーマ、半透明の Mica / Acrylic マテリアル、起動時キャッシュによる Windows「新規作成」コンテキストメニュー、9 つの UI 言語、オプションのポータブルモード（`portable.txt`）、テレメトリー一切なし、そして Minisign 署名検証付きの自動アップデートを組み合わせています。

Iris がお役に立ちましたら、GitHub で ⭐ を付けていただけると他の方にも見つけてもらいやすくなります。

## 主な機能

<table>
  <tr>
    <td width="50%"><img src=".github/assets/launcher-application.png" alt="Alt+1 から Alt+8 のクイックショートカットでアプリケーションを検索する Iris ネイティブ グローバルランチャー"></td>
    <td width="50%"><img src=".github/assets/launcher-file.png" alt="ライブのメディアプレビューとメタデータ付きでインデックス済みファイルを検索する Iris ネイティブ グローバルランチャー"></td>
  </tr>
  <tr>
    <td><b>ネイティブ グローバルランチャー — アプリケーション (`Alt+Space`):</b> `Alt+1`–`Alt+8` のクイックショートカット、キーボードナビゲーション、大きなアイコンプレビューでインストール済みアプリを瞬時に起動します。プラグイン不要の標準機能です。</td>
    <td><b>ネイティブ グローバルランチャー — インスタント ファイル＆メディアプレビュー:</b> ドライブ全体のインデックス済みファイルを検索し、更新日時やファイルサイズとともに動画・画像・ドキュメントの豊富なプレビューをその場で確認できます。</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/batch%20rename.png" alt="検索と置換、連番モード、日時形式、EXIF トークン、変更前後のリアルタイムプレビューを表示する Iris の一括リネームダイアログ"></td>
    <td width="50%"><img src=".github/assets/%E6%94%B6%E8%97%8F%E5%88%86%E7%BB%84.png" alt="色分けされたカスタムお気に入りグループとドライブカードを表示する Iris ホーム画面"></td>
  </tr>
  <tr>
    <td><b>高機能な一括リネーム (`F2`):</b> 「検索と置換」と「連番」をシームレスに切り替え、ISO 8601 日時や写真の EXIF カメラ・レンズ・解像度トークンをリアルタイムプレビュー付きで挿入できます。</td>
    <td><b>カスタムカラーのお気に入りグループ:</b> ホーム画面とサイドバーでフォルダーを Chrome スタイルのブックマークグループに整理し、グループごとのカスタムフォルダー色設定や JSON のインポート / エクスポートが行えます。</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/context-menu.png" alt="複数選択の統計情報と鮮明なコンテキストメニューを備えた Iris ダークテーマの詳細表示"></td>
    <td width="50%"><img src=".github/assets/icons-light.png" alt="すりガラス調の Mica サイドバーと右側のプレビューペインを備えた Iris ライトテーマのアイコン表示"></td>
  </tr>
  <tr>
    <td><b>高速コンテキストメニュー＆ダークテーマ:</b> クイックアクションバー（切り取り・コピー・一括リネーム・削除）、起動時キャッシュによる Windows「新規作成」サブメニュー、複数選択時の種類・サイズ集計ペインを備えています。</td>
    <td><b>すりガラス調ライトテーマ＆プレビューペイン:</b> 高 DPI 対応の鮮明なサムネイルと、画像の解像度やタイムスタンプ全体を表示できる調整可能なプレビューペイン（分割表示モードでも表示可能）を提供します。</td>
  </tr>
</table>

### インタラクティブ検索・ジェスチャーのデモ

<p align="center"><b>高速ファイル＆インデックス検索</b></p>
<p align="center"><img src=".github/assets/Search.gif" alt="Iris の高速ファイル検索、フィルタリング、結果ナビゲーションのデモ"></p>

<p align="center"><b>マウス右ボタンジェスチャー＆ビジュアル HUD</b></p>
<p align="center"><img src=".github/assets/%E9%BC%A0%E6%A0%87%E6%89%8B%E5%8A%BF.gif" alt="Iris のマウス右ボタンジェスチャーの軌跡とビジュアル HUD アクション表示のデモ"></p>

**ブラウジング、マーキー選択、ジェスチャー**
- 3 種類の表示モード：詳細（インラインのフォルダー展開、複数列ソート、列の並び替え、リンク先の表示、折りたたみ可能なグループ化）、アイコン（`Ctrl+ホイール` で最大 256 px まで拡大縮小可能）、カラム（幅の調整可能）。各フォルダーは独自のレイアウトと並び順を記憶します。
- エクスプローラー互換のマーキー選択：未選択アイテム上で左ドラッグすると、アイテムを誤ってドラッグすることなく範囲選択ボックスを開始します。右ドラッグはマウスジェスチャー有効時はジェスチャーを実行し、無効時は右ボタンのマーキー選択ボックスを開きます。
- 統合された **設定 → ジェスチャー**：**マウス右ボタンジェスチャー**（ビジュアル HUD フィードバックと、戻る・進む・上へ・更新・指定のお気に入りフォルダーへの直接ジャンプなどカスタマイズ可能なアクション）と **高精度タッチパッドの 2 本指スワイプ**（方向反転トグル付き）を一元設定できます。
- 垂直固定タブ、保存済みワークスペース、左右分割表示（プレビューペインの完全サポートと右下のフォルダー比較通知付き）、折りたたみ可能なサイドバー（`Ctrl+B`）、`80%`–`150%` の UI ズーム、コマンドパレット（`Ctrl+Shift+P`）を搭載。

**ネイティブ グローバルランチャー (`Alt+Space`)**
- Iris 本体に直接統合されており、アニメーション付きのセットアップガイドでも紹介されます。Iris がバックグラウンドトレイで動作している間はいつでも呼び出せ、**設定 → ランチャー** からホットキー、結果ソース、検索範囲を設定できます。

**検索、ピンイン、双拼（Shuangpin）**
- 現在のフォルダー、サブフォルダー、または PC 全体を対象としたインクリメンタル検索。あいまい一致、PDF / Office 文書内のテキスト検索、`+` / `-` / `"完全一致"` / 正規表現スタイルのクエリフィルタリングに対応しています。
- 中国語ファイル名のフルピンインおよび頭文字インデックスに標準対応し、**設定 → 検索とインデックス → ピンイン入力** から双拼配列を選択できます。

**ファイルエンジン、プロパティ、お気に入り**
- 進捗カード、一時停止 / 再開、元に戻す / やり直し、コピー検証、「新しいフォルダーへ移動」を備えたディスク単位の非同期ファイルキュー。さらにフォルダー容量の内訳を高速表示し SHA-256 ハッシュ検証も行えるカスタムプロパティ（`Alt+Enter`）を搭載しています。
- Chrome スタイルの **設定 → お気に入り** マネージャーで、検索、並び替え、名前変更、ユーザー作成グループごとのカスタムカラー割り当て、JSON バックアップのインポート / エクスポートが可能です。

**Windows ネイティブ統合**
- 起動時キャッシュによる Windows エクスプローラーの **「新規作成」** コンテキストメニュー項目、拡張 ISO 8601 および Windows 地域の短い / 長い日時形式、オプションの **サイズを常に KB で表示**、分離されたサードパーティ製シェル拡張、ナレーター / NVDA 向けの完全な UI Automation サポート、および **9 つの UI 言語**（English、简体中文、繁體中文、日本語、Deutsch、Español、Português (Brasil)、Français、Русский）に対応しています。

## インストールとポータブルモード

[Releases](https://github.com/Nyapurasu/Iris/releases) からダウンロードできます。ポータブル版とインストーラー版の機能は完全に同一で、設定は `%APPDATA%\Iris` に、キャッシュ・インデックス・プラグインは `%LOCALAPPDATA%\Iris` に保存されます。

- **ポータブル単一実行ファイル** `iris-<version>.exe`（ARM64 版は `iris-<version>-arm64.exe`）：インストール不要でどこでも実行できます。`iris.exe` と同じフォルダーに空の `portable.txt` を配置すると、すべての設定・インデックス・プラグインが隣接する `data\` フォルダーに保存されます。
- **インストーラー** `iris-<version>-setup.exe`（ARM64 版は `iris-<version>-arm64-setup.exe`）：既定ではユーザー単位のインストール（UAC 不要）を行い、全ユーザー向けに `Program Files` へインストールしてスタートメニューや Windows の「設定 › アプリ」と統合することもできます。
- **アプリ内アップデート**：リリースビルドは [Nyapurasu/Iris](https://github.com/Nyapurasu/Iris/releases) を確認し、ダウンロードしたすべてのバイナリと変更履歴を Iris 組み込みの Minisign 公開鍵（`update_sig.rs`）で検証します。

<details>
<summary><b>オプションのバックグラウンド検索サービス</b></summary>

**設定 → 検索とインデックス → ライブ更新** から、軽量な Windows サービスをインストールできます（管理者承認が必要）。このサービスは NTFS マスターファイルテーブル（MFT）と USN 変更ジャーナルのみを読み取り、ファイルの内容には一切アクセスしません。同じスイッチからいつでも無効化および削除できます。

</details>

## 検索構文

`Ctrl+F`（サブフォルダー検索は `Ctrl+Shift+F`、PC 全体は `Ctrl+K`）を押します。`+`、`-`、`"完全一致"`、正規表現スタイルの語句、ピンイン / 双拼と以下のフィルターをクエリ内で直接組み合わせられます。

| フィルター | 例 | 意味 |
| --- | --- | --- |
| `type:` | `type:image;video`, `type:folder` | カテゴリ：folder、document、image、audio、video、archive、code、executable |
| `ext:` または `*.` | `ext:pdf;docx`, `*.png` | ファイル拡張子 |
| `size:` | `size:>10mb`, `size:1mb..10mb`, `size:large` | サイズ（`empty`、`tiny`、`small`、`medium`、`large`、`huge`、`gigantic`） |
| `dm:` | `dm:today`, `dm:7d`, `dm:2026-12` | 更新日のキーワード、相対範囲、または ISO 日付 |
| `file:` / `folder:` | `folder: photos` | ファイルのみ、またはフォルダーのみに一致 |
| `folder\name` | `docs\report` | `docs` に一致するフォルダー内の名前に一致 |
| `content:` | `content:"deadline"` | PDF や Office ファイルを含むファイル内テキスト検索（現在のフォルダーとサブフォルダー） |

## 連携 API (JSON v1)

ランチャー、ダイアログジャンプ支援ツール、自動化スクリプト（ALTRun、Listary、AutoHotkey、PowerShell など）は、**ローカル限定・非破壊**の JSON v1 インターフェースを通じて、開いているペインや選択項目の取得、フォルダー移動、UI コマンドの実行が行えます（`delete`、`paste`、`copy_to_peer`、`undo` などファイルを変更するコマンドは許可されません）。完全な仕様は [docs/integration.md](docs/integration.md) を参照してください。

### 2 つのチャネル

1. **コマンドライン (`iris.exe --api`)**:
   ```powershell
   [Console]::OutputEncoding = [Text.Encoding]::UTF8
   # Read windows, tabs, panes, and selection (use "selection":false for fast location-only polling)
   $state = .\iris.exe --api '{"v":1,"cmd":"state"}' | ConvertFrom-Json
   $state.windows.tabs.panes.location | Where-Object kind -eq 'folder' | Select-Object -ExpandProperty path

   # Read JSON request from stdin via "--api -"
   '{"v":1,"cmd":"open","path":"D:\\Work","new_tab":true,"select":["report.docx"]}' | .\iris.exe --api -
   ```
   直接指定できる CLI ヘルパー：`iris.exe "D:\Folder"` および `iris.exe --search "keyword"`。

2. **`WM_COPYDATA` (ホットキーやダイアログ支援向けの低遅延 IPC)**:
   - 対象ウィンドウクラス：`ArkeWindow`（Z オーダー最前面が直近で使用されたウィンドウ、ポップアップは `ArkeWindow.Popup`）。
   - `wParam = caller_hwnd`、`dwData = 0x454B5241`（`"ARKE"`）、および UTF-8 JSON バイト列を指定して `WM_COPYDATA`（`0x004A`、`SendMessageTimeoutW` + `SMTO_ABORTIFHUNG` 推奨）を送信します。Iris は `dwData = 0x454B5241` を伴う `WM_COPYDATA` 応答を同期的に返します。
   ```ahk
   ArkeAsk(hwnd, req) {
       global Reply := ""
       sz := StrPut(req, "UTF-8") - 1, buf := Buffer(sz + 1), StrPut(req, buf, "UTF-8")
       cds := Buffer(A_PtrSize * 3, 0)
       NumPut("UPtr", 0x454B5241, cds, 0), NumPut("UInt", sz, cds, A_PtrSize), NumPut("Ptr", buf.Ptr, cds, A_PtrSize * 2)
       OnMessage(0x4A, OnReply)
       DllCall("SendMessageTimeoutW", "Ptr", hwnd, "UInt", 0x4A, "Ptr", A_ScriptHwnd, "Ptr", cds.Ptr, "UInt", 0x2, "UInt", 5000, "Ptr*", &r := 0)
       OnMessage(0x4A, OnReply, 0)
       return Reply
   }
   ```

| `cmd` | パラメーター | 動作 |
| --- | --- | --- |
| `state` | `selection`（bool、既定値 `true`） | Z オーダー順のウィンドウ、タブ、ペイン、`location`（`folder`/`remote`/`search`/`home`/`recycle_bin`/`other`）、および `selection` を返します。 |
| `open` | `path`（必須）、`new_tab`（bool）、`select`（名前配列） | `path` を開く（または親フォルダー内でファイルを選択）し、ウィンドウにフォーカスします。 |
| `run` | `id`（コマンドパレット ID） | アクティブペインで許可されたコマンドを実行し、`{"v":1,"ok":true}` を返します。 |
| `commands` | *（なし）* | `run` で受け付けられるローカライズ済みの `{ "id", "name" }` ペア一覧を返します。 |

## プラグインシステム (API v1)

Iris は既定でサンドボックス化された **API v1** プラグインホストを有効にしています（**設定 → プラグイン**）。プロトコルの完全なリファレンスは [docs/plugins.md](docs/plugins.md) と SDK クレート [crates/plugin-api](crates/plugin-api) を参照してください。

- **2 種類のサンドボックスランタイム**:
  - **ネイティブ (`runtime: "native"`)**: Windows の **AppContainer** とジョブオブジェクト制限（コミット済みメモリ 128 MiB、CPU 20%、イベント処理期限 5 秒）内に隔離された静的 `.exe`（`x86_64`/`aarch64`）。`iris_plugin_api::process`（`u32` リトルエンディアン長プレフィックス付き stdin/stdout フレーム）で通信します。
  - **WebAssembly (`runtime: "wasm"`)**: `wasm32-unknown-unknown` 形式の `.wasm` モジュール（バイナリ上限 1 MiB、リニアメモリ 8 MiB、fuel 計量付き Wasmi）。`memory`、`arke_plugin_alloc_v1`、`arke_plugin_event_v1`、`arke_plugin_free_v1` をエクスポートし、`arke.request` をインポートします。
- **パッケージングとセキュリティ**: `plugin.json` とエントリーファイルを暗号化されていない `.zip` アーカイブのルートに配置し、**設定 → プラグイン → インストール** から導入します（`%LOCALAPPDATA%\Iris\plugins\<id>` に展開されます）。要求される権限（`selection`、`workspace_state`、`search`、`file_media`、`file_rename`/`copy`/`move`、`file_read`/`export` 変換、`open_view`、`open_popup`、`global_shortcut`、`show_confirmation`、`prompt_text`、`show_notification`、`get_state`/`set_state`）は初回に確認され、SHA-256 リビジョンハッシュによって固定されます。更新とロールバックにも対応しています。

## キーボードショートカット

<details>
<summary>主なショートカット（設定 → キーボード ショートカット でカスタマイズ可能）</summary>

| キー | 操作 |
| --- | --- |
| `Alt+Space` | ネイティブ グローバルランチャーを開く |
| `Ctrl+T` | フォルダーへ移動（Omnibox：最近の場所、開いているタブ、パス） |
| `Ctrl+Shift+P` | コマンドパレット（名前で任意のコマンドを実行） |
| `Ctrl+N` / `Ctrl+W` / `Ctrl+Shift+T` | 新しいウィンドウ / タブまたはペインを閉じる / 閉じたタブを再度開く |
| `Ctrl+Shift+S` / `Ctrl+Shift+D` | 分割ペイン：同期ブラウジング / フォルダー比較 |
| `Tab` / `Alt+C` / `Alt+M` | 分割ペインの切り替え / 選択項目をもう一方のペインへコピー / 移動 |
| `Ctrl+F` / `Ctrl+Shift+F` / `Ctrl+K` | 現在のフォルダー / サブフォルダー / PC を検索 |
| `Space` | クイックルック |
| `F2` | 名前の変更 / 一括で名前の変更（複数項目を選択時） |
| `Alt+Enter` | プロパティ（フォルダー容量の内訳と SHA-256 検証付き） |
| `Ctrl+Shift+N` | 新しいフォルダー |
| `Ctrl+Z` / `Ctrl+Y` | ファイル操作の元に戻す / やり直し |
| `Ctrl+H` / `Ctrl+,` | 隠しファイルの表示切り替え / 設定を開く |

</details>

完全な一覧は [docs/keyboard.md](docs/keyboard.md) を参照してください。

## よくある質問 (FAQ)

<details>
<summary><b>AGPL-3.0 は個人利用や職場での利用に影響しますか？</b></summary>

いいえ。義務が発生するのは、Iris の改変ビルドを配布する場合、またはネットワークサービスとしてホストする場合のみです。通常の個人利用や社内での内部利用には配布義務は発生しません。

</details>

<details>
<summary><b>完全にアンインストールするにはどうすればよいですか？</b></summary>

**設定 → バージョン情報 → このコンピューターから Iris を削除** を開くか、`iris.exe --uninstall`（オプションで `--keep-settings` または `--quiet` を指定可能）を実行してください。インストール版は Windows の「設定 › アプリ」からも削除できます。

</details>

<details>
<summary><b>初回起動時に Windows SmartScreen の警告が表示されるのはなぜですか？</b></summary>

リリースバイナリには有償の Authenticode 証明書をまだ付与していないため、公開されたばかりの実行ファイルでは十分な評価が蓄積されるまで SmartScreen が表示されることがあります。すべてのアセットには `.sha256` チェックサムと、アプリ内アップデート時に検証される `.minisig` 署名が付属しており、ソースから直接ビルドすることも可能です。

</details>

<details>
<summary><b>Linux 版や macOS 版の予定はありますか？</b></summary>

現時点ではありません。`crates/core` は大部分がプラットフォーム非依存ですが、NTFS インデックス、シェル統合、および AppContainer プラグインサンドボックスは Windows API に依存しています。

</details>

## ソースからのビルド

Windows 10 または 11、Visual Studio（**C++ によるデスクトップ開発** (Desktop development with C++) + Windows SDK、必要に応じて `GPUI_FXC_PATH` に `fxc.exe` を設定）、および [rust-toolchain.toml](rust-toolchain.toml) で固定された Rust（`1.100.0`）が必要です。

```powershell
cargo build --locked --profile release-fast -p iris-app
.\target\release-fast\iris.exe
```

- フル LTO リリースバイナリ：`cargo build --locked --profile release -p iris-app --bin iris`
- プラグインホストなし（エクスプローラー＋ネイティブランチャーのみ）：`--no-default-features` を追加
- テストの実行：`cargo nextest run --locked --workspace`（または `cargo test --locked --workspace`）

| クレート | 用途 |
| --- | --- |
| `crates/core` | プラットフォーム非依存の一覧取得、ソート、フィルタリング、検索、ピンイン、NTFS インデックスエンジン |
| `crates/formats` | Office、Markdown、EXIF、PDF、文字エンコーディング、シンタックスハイライトのパーサー |
| `crates/app` | GPUI UI、ネイティブ グローバルランチャー、プラグインホストランタイム、設定、Windows ビュー |
| `crates/platform` | OS レイヤー：ファイル操作、Windows シェルのコンテキストメニュー、ドライブ、高速ごみ箱 |
| `crates/ui` | デザインシステムと GPUI コンポーネント（テーマ、アイコン、アニメーション、入力欄、ポップアップ） |
| `crates/indexd` | NTFS MFT および USN 変更ジャーナルを読み取るオプションのバックグラウンド Windows サービス |
| `crates/plugin-api` | 共有 API v1 型定義およびサブプロセス通信ヘルパー（`iris-plugin-api`） |
| `crates/remote` | ネットワーク共有、SFTP、WebDAV サポート |
| `crates/notes` | 「新着情報」と `xtask` で共有されるチェンジセット・変更履歴パーサー |
| `tools/xtask` | リリースパッケージ作成、ライセンス生成、Minisign 署名、`app.yml` の i18n ツール |

## プライバシー・クレジット・ライセンス

Iris は**テレメトリーを一切送信しません**。ネットワーク接続が発生するのは、ユーザーが設定したネットワーク共有 / SFTP / WebDAV の場所を開くとき、または GitHub Releases の更新を確認するとき（有効時は 1 時間ごと、または **設定 → バージョン情報 → 更新** で設定した任意のカスタムミラー / プロキシ経由。すべて Minisign 署名検証によって厳格に保護されています）のみです。

**クレジット**: [Arke](https://github.com/Koimsurai/Arke) をベースに開発されており、感謝いたします。

**ライセンス**: **[AGPL-3.0](LICENSE)**。サードパーティの通知およびクレートのライセンスについては、[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) および [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md) を参照してください。

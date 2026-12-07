<p align="center"><img src="crates/app/assets/brand/iris-96.png" width="96" alt="Iris ロゴ"></p>

<h1 align="center">Iris</h1>

<p align="center"><b>フリーズしない Windows ファイルエクスプローラー。</b><br>
Rust 製・GPU 描画。ネイティブのグローバルランチャー、サンドボックス化されたプラグイン、高速なローカル API を 1 つのコンパクトな実行ファイルに凝縮。</p>

<p align="center">
  <a href="https://github.com/Nyapurasu/Iris/releases"><img src="https://img.shields.io/github/v/release/Nyapurasu/Iris?label=download" alt="最新リリース"></a>
  <a href="https://github.com/Nyapurasu/Iris/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Nyapurasu/Iris/ci.yml?label=CI" alt="CI"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4" alt="Windows 10 および 11">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue" alt="AGPL-3.0"></a>
</p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <b>日本語</b> · <a href="README.de.md">Deutsch</a> · <a href="README.es.md">Español</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.fr.md">Français</a> · <a href="README.ru.md">Русский</a></p>

<p align="center"><img src=".github/assets/preview.png" alt="プレビューペインを開いた状態でフォルダーを表示している Iris"></p>

## Iris が選ばれる理由

**フリーズしません。** 一覧表示、並べ替え、サムネイル生成、フォルダーサイズ計算、検索、ファイル操作のすべてが UI スレッド外で実行されます。応答しないネットワーク共有や 100,000 ファイルを含むフォルダーを開いても、スクロール、入力、タブ切り替えが止まることはありません。

**あらゆるファイルを即座に検索。** Iris は中国語ピンインおよび双拼（Shuangpin）入力に対応したドライブ全体のファイル名インデックスを保持します。オプションのバックグラウンド検索サービスを有効にすると、NTFS マスターファイルテーブル（MFT）を直接読み取って数百万ファイルを数秒でインデックス化し、変更ジャーナルを追跡して起動時にもインデックスを最新の状態に保ちます。

**ネイティブ組み込みグローバルランチャー（`Alt+Space`）。** 外部ツールやプラグインを必要とせず、Iris 本体に統合されています。バックグラウンドのタスクトレイに常駐しているときでもどこからでも呼び出せ、アプリケーション、インデックス済みファイル、Windows ツールを即座に検索できます。

**ファイル操作で待たされません。** 20,000 ファイルのフォルダーをごみ箱へ移動する処理が、Windows エクスプローラーの 47 秒に対してわずか 0.2 秒で完了し、復元も従来通り機能します。コピーや移動は進捗表示、ドライブ単位のキュー制御、一時停止、元に戻す操作に対応しています。

**多数のフォルダーも快適に操作。** タブは縦型サイドバーに配置され、ピン留めやワークスペースとしての保存が可能です。どのタブも左右に分割表示でき、プレビューペインを併用したまま、右下のトースト通知でフォルダー比較結果をわかりやすく確認できます。

**システムを汚しません。** テレメトリーは一切ありません。オプションの検索サービスを除き、Iris がレジストリを変更するのは「フォルダーを Iris で開く」を有効にした場合のみです（`HKEY_CURRENT_USER\Software\Classes` 内に限定され、オフに戻すと自動的に復元されます）。サードパーティ製のコンテキストメニュー用シェル拡張機能は別プロセスで実行されるため、不具合のある拡張機能が Iris 本体をクラッシュさせることはありません。

Iris がお役に立ちましたら、GitHub で ⭐ を付けていただけると、他のユーザーにも見つけてもらいやすくなります。

## 主な機能

<table>
  <tr>
    <td width="50%"><img src=".github/assets/split-view.png" alt="左側に詳細ビュー、右側にアイコンビューを表示した 2 ペイン分割タブ"></td>
    <td width="50%"><img src=".github/assets/context-menu.png" alt="Iris のコンテキストメニュー"></td>
  </tr>
  <tr>
    <td>任意のタブを左右に分割して 2 つの場所を同時にブラウズ可能。プレビューペインの完全サポートと、画面右下のフォルダー比較通知も備えています。</td>
    <td>起動時にキャッシュされる Windows の「新規作成」サブメニューを備えた高速なネイティブコンテキストメニュー。完全な Windows シェルメニューもワンクリックで開けます。</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/quick-look.png" alt="Markdown ファイルを表示している Quick Look"></td>
    <td width="50%"><img src=".github/assets/properties.png" alt="Iris のフォルダープロパティウィンドウ"></td>
  </tr>
  <tr>
    <td>Quick Look（Space）は、GitHub スタイルの Markdown、画像、PDF、Office ファイル、シンタックスハイライト付きコードなどを描画します。</td>
    <td>カスタムプロパティウィンドウ（Alt+Enter）では、フォルダー容量の内訳、SHA-256 チェックサム、ゾーン識別子（Zone）のブロック解除を行えます。</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/icons-light.png" alt="ライトテーマのアイコンビュー"></td>
    <td width="50%"><img src=".github/assets/themes.png" alt="テーマとアクセントカラーの設定"></td>
  </tr>
  <tr>
    <td>「詳細」「アイコン」「カラム」の 3 つの表示モードを用意。ほとんどのファイル形式はサイズ調整可能なプレビューペイン内で直接プレビューできます。</td>
    <td>ライト、ダーク、ディムの 3 テーマに加え、カスタマイズ可能なアクセントカラー、半透明の背景マテリアル、背景ティント、壁紙画像に対応しています。</td>
  </tr>
</table>

**ブラウジングとジェスチャー**
- 3 種類の表示モード：詳細（インラインのフォルダー展開、複数列ソート、列の並び替え、リンク先表示、折りたたみ可能なグループ化）、アイコン（`Ctrl+ホイール` で最大 256 px まで拡大縮小可能）、カラム（列幅の調整可能）。各フォルダーごとにレイアウトと並び順が記憶されます。
- エクスプローラー互換の範囲選択（マーキー選択）：未選択項目上での左ドラッグでは誤ってファイルドラッグを開始することなく綺麗に範囲選択が始まり、右ドラッグではマウスジェスチャー有効時は視覚的なジェスチャー、無効時は範囲選択として動作します。
- 統合された **設定 → ジェスチャー** ページで、**右ボタンマウスジェスチャー**（ライブジェスチャー HUD、指定フォルダーへのジャンプを含むカスタマイズ可能なアクション）と **高精度タッチパッドの 2 本指スワイプ**（スワイプ方向反転オプション付き）の両方を設定できます。
- 縦型ピン留めタブ、保存可能なワークスペース、分割ビュー（プレビューペインおよび比較用トースト通知対応）、タブ・お気に入り・パスバーの各セグメントへのドラッグ＆ドロップに対応。
- 折りたたみ可能なサイドバー（`Ctrl+B`、ホバー展開ドロワーのオプション付き）、調整可能な UI ズーム（`80%`–`150%`）、ショートカットをカスタマイズできるコマンドパレット（`Ctrl+Shift+P`）。

**ネイティブグローバルランチャー（`Alt+Space`）**
- Iris 本体に直接組み込まれており（プラグイン不要）、初回起動時のアニメーション付きセットアップガイドで紹介されます。
- インストール済みアプリケーション、インデックス済みファイル／フォルダー、Windows システムツールを検索します。グローバルショートカット、検索対象ソース、表示動作は **設定 → ランチャー** から構成できます。

**プレビューと Quick Look**
- サイズ調整可能なプレビューペイン（分割ビューでも維持）および Quick Look（`Space`）は、画像（SVG 含む）、PDF、Word／Excel／PowerPoint ドキュメント、シンタックスハイライト付きテキスト＆コード、Markdown、アーカイブ、`.gz` ファイル、フォルダーに対応。QuickLook などの外部プレビューアーとの連携オプションも備えています。

**検索とピンイン / 双拼（Shuangpin）**
- 現在のフォルダー、サブフォルダー、または PC 全体を対象としたインクリメンタル検索。あいまい一致、コンテンツ検索（PDF や Office ドキュメント内のテキストを含む）、`+` / `-` / `"完全一致フレーズ"` / 正規表現風のクエリ構文に対応しています。
- 標準で中国語ピンインおよび頭文字によるファイル名インデックスに対応し、**設定 → 検索 → ピンイン入力** から双拼（Shuangpin）配列を選択できます。

**一括リネームとファイル操作**
- 組み込みの **一括リネーム** は、テキスト検索／置換、元のファイル名に依存しない純粋な連番付与、選択可能な日時・EXIF 写真メタデータトークンに対応しています。
- ドライブ単位でキュー制御されるファイルエンジンにより、進捗表示、一時停止／再開、元に戻す／やり直し、コピー検証、外部コピーツールへの引き継ぎ（TeraCopy など）、「新しいフォルダーへ移動」、右ドラッグでの移動／コピー／ショートカット作成メニューを利用できます。
- 組み込みのプロパティ（`Alt+Enter`）では、インデックスまたは NTFS MFT を用いてドライブ全体のサイズを数秒で算出し、SHA-256 ハッシュ計算やダウンロードファイルのブロック解除を実行できます。

**Chrome 風お気に入りマネージャー**
- **設定 → お気に入り** では、ブックマークマネージャー風のレイアウトですべてのお気に入りを検索し、タイル・ピン留めリスト・カスタムグループ間でアイテムを移動したり、並び替え・名前変更・ユーザー作成グループごとのカスタムフォルダー色指定、JSON バックアップのインポート／エクスポートを行えます。

**場所・アーカイブ・Windows 統合**
- ネットワーク共有（到達不能時のキャッシュ済みオフライン表示、`\\server` の共有一覧表示）、カスタムエイリアス付きの実験的 SFTP & WebDAV 対応、プレースホルダーのダウンロードを強制しない OneDrive／クラウド同期バッジ表示、PC 配下の USB MTP デバイス表示に対応。
- `.zip`、`.7z`（暗号化アーカイブ含む）、`.tar`（`.gz`、`.xz`、`.bz2`、`.zst`）、`.rar` のアーカイブプレビューおよび展開、ならびに `.zip` 作成に対応。
- 起動時キャッシュされる Windows エクスプローラーの **「新規作成」** コンテキストメニュー項目、拡張 ISO 8601 および Windows 地域の短い／長い日付・時刻形式、オプションの **サイズを常に KB で表示**、分離されたサードパーティ製シェル拡張、完全な UI Automation スクリーンリーダー対応（ナレーター／NVDA）、**9 言語の UI**（English、简体中文、繁體中文、日本語、Deutsch、Español、Português (Brasil)、Français、Русский）をサポートしています。

## パフォーマンス

<p align="center"><img src=".github/assets/responsive.gif" alt="100,000 ファイルのフォルダーを開き、即座にスクロール・ソート・フィルタリングする Iris"></p>

<p align="center"><img src=".github/assets/search-compare.gif" alt="ファイルエクスプローラー、Files、Iris での C:\ 検索の 3 倍速比較"></p>

<p align="center"><img src=".github/assets/delete-compare.gif" alt="20,000 ファイル（2.48 GB）をごみ箱へ移動する比較：Iris は 0.2 秒、エクスプローラーは 47.3 秒"></p>

| | Iris (Arke Engine) | ベースライン |
| --- | --- | --- |
| ドライブ全体のインデックス（約 400 万ファイル）をゼロから構築 | 約 10 秒、安定時メモリ約 130 MB | Everything 1.4.1: 21 秒、約 400 MB |
| `C:\` 上の任意ファイルを検索 | 入力と同時に結果を表示 | Files 4.3: 約 26 秒 · エクスプローラー: 30 秒経過後も結果なし\* |
| 100,000 ファイルのフォルダーを開く | 約 0.7 秒、128 MB | File Pilot 0.8.5: 1.0–1.4 秒、563 MB · エクスプローラー: 2–3 秒 |
| 20,000 ファイル（2.48 GB）をごみ箱へ移動 | 0.2 秒 | エクスプローラー: 47.3 秒 |

\* 対象ファイルが Windows Search のインデックス対象外フォルダーに配置されていたため。インデックス対象パス内ではエクスプローラーの方が高速です。

<details>
<summary>計測方法（上流 Arke エンジンのベンチマーク）</summary>

Intel i9-13900、64 GB RAM、Samsung 990 PRO NVMe、Windows 11（build 26200）環境で、リアルタイムウイルス対策有効・ファイルシステムキャッシュがウォームな状態にて計測しました。お使いの環境でインデックス速度をローカル計測するには `iris.exe --bench index` を実行してください。計測結果は `%LOCALAPPDATA%\Iris\iris.log` に出力されます。

</details>

## インストールとポータブルモード

[Releases](https://github.com/Nyapurasu/Iris/releases) からダウンロードしてください。ポータブル版とインストーラー版は同一の Iris バイナリを含み、設定を `%APPDATA%\Iris` に保存します（キャッシュ／インデックス／プラグインは `%LOCALAPPDATA%\Iris` に保存されます）。

- **ポータブル単体実行ファイル** `iris-<version>.exe`（ARM64 版は `iris-<version>-arm64.exe`）：インストール不要でどこからでも実行できます。`iris.exe` と同じ場所に空の `portable.txt` を作成すると、すべてのデータを隣接する `data\` フォルダーに保存する厳格なポータブルモードに切り替わります。
- **インストーラー** `iris-<version>-setup.exe`（ARM64 版は `iris-<version>-arm64-setup.exe`）：既定ではユーザー単位インストール（管理者権限プロンプト不要）、または全ユーザー向けに `Program Files` へインストールし、スタートメニューショートカットと Windows の「設定 › アプリ」からのアンインストールを登録します。
- **アプリ内アップデート**：リリースビルドは [Nyapurasu/Iris](https://github.com/Nyapurasu/Iris/releases) を確認し、ダウンロードされたすべての実行ファイルと変更履歴を Iris 組み込みの Minisign 公開鍵（`update_sig.rs`）で検証します。

<details>
<summary><b>オプションのバックグラウンド検索サービス</b></summary>

**設定 → 検索 → ライブ更新** から、NTFS マスターファイルテーブル（MFT）と USN 変更ジャーナルのみを読み取る軽量な Windows サービスをインストールできます（UAC 承認が必要）。ファイルの内容には一切アクセスせず、同じトグルからいつでもクリーンに削除できます。

</details>

## 検索構文

`Ctrl+F`（サブフォルダー検索は `Ctrl+Shift+F`、PC 全体は `Ctrl+K`）を押します。`+`、`-`、`"完全一致フレーズ"`、正規表現風のルール、中国語ピンイン／双拼に加え、クエリ内で以下のフィルターを直接組み合わせられます。

| フィルター | 使用例 | 意味 |
| --- | --- | --- |
| `type:` | `type:image;video`, `type:folder` | 種別：`folder`、`document`、`image`、`audio`、`video`、`archive`、`code`、`executable` |
| `ext:` または `*.` | `ext:pdf;docx`, `*.png` | ファイル拡張子 |
| `size:` | `size:>10mb`, `size:1mb..10mb`, `size:large` | サイズ（`empty`、`tiny`、`small`、`medium`、`large`、`huge`、`gigantic`） |
| `dm:` | `dm:today`, `dm:7d`, `dm:2026-12` | 更新日時キーワード、相対期間、または ISO 日付 |
| `file:` / `folder:` | `folder: photos` | ファイルのみ、またはフォルダーのみに一致 |
| `folder\name` | `docs\report` | `docs` に一致するフォルダー内の名前に一致 |
| `content:` | `content:"deadline"` | PDF や Office ファイルを含むテキスト内容検索（現在のフォルダーおよびサブフォルダー） |

## 連携 API（JSON v1）

ランチャー、ダイアログジャンプ支援ツール、自動化スクリプト（ALTRun、Listary、AutoHotkey、PowerShell など）は、**ローカル専用・非破壊的** な単一の JSON v1 インターフェースを通じて、開いているペインや選択状態の読み取り、フォルダー移動、UI コマンドの実行を行えます（`delete`、`paste`、`move_to_peer`、`undo` などのファイル変更系コマンドは許可されません）。完全な仕様は [docs/integration.md](docs/integration.md) を参照してください。

### 2 つのチャンネル

1. **コマンドライン（`iris.exe --api`）**:
   ```powershell
   [Console]::OutputEncoding = [Text.Encoding]::UTF8
   # ウィンドウ、タブ、ペイン、選択状態を取得（場所のみの高速ポーリングには "selection":false を指定）
   $state = .\iris.exe --api '{"v":1,"cmd":"state"}' | ConvertFrom-Json
   $state.windows.tabs.panes.location | Where-Object kind -eq 'folder' | Select-Object -ExpandProperty path

   # "--api -" により標準入力から JSON リクエストを読み取る
   '{"v":1,"cmd":"open","path":"D:\\Work","new_tab":true,"select":["report.docx"]}' | .\iris.exe --api -
   ```
   直接指定用ヘルパー：`iris.exe "D:\Folder"` および `iris.exe --search "keyword"`。

2. **`WM_COPYDATA`（ホットキー・ダイアログ支援ツール向け高速 IPC）**:
   - 対象ウィンドウクラス：`ArkeWindow`（Z オーダー最前面が直近使用ウィンドウ；ポップアップは `ArkeWindow.Popup` を使用）。
   - `wParam = caller_hwnd`、`dwData = 0x454B5241`（`"ARKE"`）、および UTF-8 JSON バイト列を指定して `WM_COPYDATA`（`0x004A`、`SendMessageTimeoutW` + `SMTO_ABORTIFHUNG` 推奨）を送信します。Iris は `dwData = 0x454B5241` の `WM_COPYDATA` で同期的に応答を返します。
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
| `open` | `path`（必須）、`new_tab`（bool）、`select`（名前配列） | `path` を開き（または親フォルダー内でファイルを選択し）、ウィンドウにフォーカスします。 |
| `run` | `id`（コマンドパレット ID） | アクティブペインで許可されたコマンドを実行し、`{"v":1,"ok":true}` を返します。 |
| `commands` | *(なし)* | `run` で受け付けられるローカライズ済み `{ "id", "name" }` ペア一覧を返します。 |

## プラグインシステム（API v1）

Iris は既定でサンドボックス化された **API v1** プラグインホストを有効にしています（**設定 → プラグイン**）。完全なプロトコルリファレンスは [docs/plugins.md](docs/plugins.md) および SDK クレート [crates/plugin-api](crates/plugin-api) を参照してください。

- **2 種類のサンドボックスランタイム**:
  - **ネイティブ（`runtime: "native"`）**: Windows **AppContainer** および Job 制限（コミットメモリ上限 128 MiB、CPU 20%、イベント処理期限 5 秒）内に閉じ込められた静的 `.exe`（`x86_64`/`aarch64`）。`iris_plugin_api::process`（`u32` リトルエンディアン長プレフィックス付き stdin/stdout フレーム）経由で通信します。
  - **WebAssembly（`runtime: "wasm"`）**: `wasm32-unknown-unknown` `.wasm` モジュール（バイナリ上限 1 MiB、線形メモリ 8 MiB、燃料計測付き Wasmi）。`memory`、`arke_plugin_alloc_v1`、`arke_plugin_event_v1`、`arke_plugin_free_v1` をエクスポートし、`arke.request` をインポートします。
- **パッケージングとセキュリティ**: `plugin.json` とエントリーファイルを無暗号化 `.zip` のルートにまとめて **設定 → プラグイン → インストール** から導入します（`%LOCALAPPDATA%\Iris\plugins\<id>` にコピーされます）。権限（`selection`、`workspace_state`、`search`、`file_media`、`file_rename`/`copy`/`move`、`file_read`/`export` 変換、`open_view`、`open_popup`、`global_shortcut`、`show_confirmation`、`prompt_text`、`show_notification`、`get_state`/`set_state`）は SHA-256 リビジョンハッシュ単位で承認され、アップデートおよびロールバックに対応しています。
- **開発者向けサンプル（`examples/`）**: [examples/batch-rename](examples/batch-rename/README.md)（Wasm ライブプレビューフォーム）および [examples/launcher](examples/launcher/README.md)（ネイティブ AppContainer ランチャー SDK サンプル — 日常利用向けには組み込みのネイティブランチャーと一括リネームが標準搭載されています）。

## キーボードショートカット

<details>
<summary>主なショートカット（設定 → キーボードショートカット からカスタマイズ可能）</summary>

| キー | 操作 |
| --- | --- |
| `Alt+Space` | 組み込みのネイティブグローバルランチャーを開く |
| `Ctrl+T` | フォルダーへ移動（オムニボックス：最近の場所、開いているタブ、パス） |
| `Ctrl+Shift+P` | コマンドパレット（名前で任意のコマンドを実行） |
| `Ctrl+N` / `Ctrl+W` / `Ctrl+Shift+T` | 新しいウィンドウ / タブまたはペインを閉じる / 閉じたタブを再度開く |
| `Ctrl+Shift+S` / `Ctrl+Shift+D` | ペイン分割：同期ブラウズ / フォルダー比較 |
| `Tab` / `Alt+C` / `Alt+M` | 分割ペインの切り替え / 選択項目をもう一方のペインへコピー / 移動 |
| `Ctrl+F` / `Ctrl+Shift+F` / `Ctrl+K` | 現在のフォルダー / サブフォルダー / PC 全体を検索 |
| `Space` | Quick Look |
| `F2` | 名前の変更 / 一括リネーム（複数項目選択時） |
| `Alt+Enter` | プロパティ（容量内訳と SHA-256 を含む） |
| `Ctrl+Shift+N` | 新しいフォルダー |
| `Ctrl+Z` / `Ctrl+Y` | ファイル操作の元に戻す / やり直し |
| `Ctrl+H` / `Ctrl+,` | 隠し項目の表示切り替え / 設定を開く |

</details>

完全な一覧は [docs/keyboard.md](docs/keyboard.md) を参照してください。

## よくある質問（FAQ）

<details>
<summary><b>AGPL-3.0 は個人利用や企業内利用に影響しますか？</b></summary>

いいえ。義務が発生するのは、改変した Iris のビルドを配布する場合、またはネットワークサービスとしてホストする場合のみです。通常の個人利用や社内業務での利用には配布義務は生じません。

</details>

<details>
<summary><b>完全にアンインストールするにはどうすればよいですか？</b></summary>

**設定 → バージョン情報 → このコンピューターから Iris を削除** を開くか、`iris.exe --uninstall`（オプションで `--keep-settings` または `--quiet` を指定可能）を実行してください。インストーラー版は Windows の「設定 › アプリ」からもアンインストールできます。

</details>

<details>
<summary><b>初回起動時に Windows SmartScreen の警告が表示されるのはなぜですか？</b></summary>

リリースバイナリは現在、有償の Authenticode 証明書なしでコミュニティビルドされているため、評価が蓄積されるまで新しいバージョンで SmartScreen が警告を表示する場合があります。すべてのアセットにはアプリ内アップデート時に検証される `.sha256` チェックサムと `.minisig` 署名が含まれており、ソースコードから直接ビルドすることも可能です。

</details>

<details>
<summary><b>Linux 版や macOS 版の予定はありますか？</b></summary>

現時点ではありません。`crates/core` は大部分がプラットフォーム非依存ですが、高速な NTFS インデックス、MFT サービス、シェル統合、AppContainer プラグインサンドボックスは Windows API に大きく依存しています。

</details>

## ソースからのビルド

Windows 10 または 11、Visual Studio（**C++ によるデスクトップ開発** + Windows SDK；必要に応じて `GPUI_FXC_PATH` に `fxc.exe` を設定）、および [rust-toolchain.toml](rust-toolchain.toml) で固定された Rust（`1.100.0`）が必要です。

```powershell
cargo build --locked --profile release-fast -p iris-app
.\target\release-fast\iris.exe
```

- フル LTO 配布用バイナリ：`cargo build --locked --profile release -p iris-app --bin iris`
- プラグインホストなし（エクスプローラー + ネイティブランチャーのみ）：`--no-default-features` を追加
- テスト実行：`cargo nextest run --locked --workspace`（または `cargo test --locked --workspace`）

| クレート | 用途 |
| --- | --- |
| `crates/core` | プラットフォーム非依存の一覧取得、ソート、フィルタリング、検索、ピンイン、NTFS インデックスエンジン |
| `crates/formats` | Office、Markdown、EXIF、PDF、文字エンコーディング、シンタックスハイライトのパーサー |
| `crates/app` | GPUI ベース UI、組み込みグローバルランチャー、プラグインホストランタイム、設定、Windows ビュー |
| `crates/platform` | OS レイヤー：ファイル操作、Windows シェルコンテキストメニュー、ドライブ、高速なごみ箱処理 |
| `crates/ui` | デザインシステムと GPUI コンポーネント（テーマ、アイコン、アニメーション、入力欄、ポップアップ） |
| `crates/indexd` | NTFS MFT および USN 変更ジャーナルを読み取るオプションのバックグラウンド Windows サービス |
| `crates/plugin-api` | 共有 API v1 型定義およびサブプロセス通信ヘルパー（`iris-plugin-api`） |
| `crates/remote` | ネットワーク共有、SFTP、WebDAV サポート |
| `crates/notes` | 「新着情報」と `xtask` で共有されるチェンジセット／変更履歴パーサー |
| `tools/xtask` | リリースパッケージング、ライセンス生成、Minisign 署名、`app.yml` i18n ツール |

## プライバシー・クレジット・ライセンス

Iris は **テレメトリーを一切送信しません**。ネットワーク通信が発生するのは、設定済みのネットワーク共有／SFTP／WebDAV を開く場合、または GitHub Releases を確認する場合のみです（有効時は 1 時間ごと、または **設定 → バージョン情報 → アップデート** で指定した任意のカスタムミラー／プロキシ経由で行われ、Minisign 署名検証によって厳格に保護されています）。

**クレジット**：[Koimsurai/Arke](https://github.com/Koimsurai/Arke)、[Nyapurasu/Arke-Plugin-Host](https://github.com/Nyapurasu/Arke-Plugin-Host/tree/source/upstream-main)、および [Arke launcher branch](https://github.com/Nyapurasu/Arke/tree/b452b238141b8e242d93280a5df9a1b45b246a71) を基盤とし、Zed の [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui) によって駆動されています。

**ライセンス**：**[AGPL-3.0](LICENSE)**。帰属表示およびクレートライセンスについては [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) および [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md) をご覧ください。

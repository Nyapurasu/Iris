<p align="center"><img src="crates/app/assets/brand/iris-96.png" width="96" alt="Iris 標誌"></p>

<h1 align="center">Iris</h1>

<p align="center"><b>快速、高效、優雅的 Windows 檔案總管。</b><br>
以 Rust 與 GPUI 打造，將原生全域啟動器、可自訂手勢、智慧批次重新命名與沙箱化外掛系統整合於單一輕巧執行檔中。<br>
<sub>靈感來自 <a href="https://github.com/Koimsurai/Arke">Arke</a>、<a href="https://www.voidtools.com/">Everything</a> 與 <a href="https://github.com/Flow-Launcher/Flow.Launcher">Flow Launcher</a>。</sub></p>

<p align="center">
  <a href="https://github.com/Nyapurasu/Iris/releases"><img src="https://img.shields.io/github/v/release/Nyapurasu/Iris?label=download" alt="最新版本"></a>
  <a href="https://github.com/Nyapurasu/Iris/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Nyapurasu/Iris/ci.yml?label=CI" alt="CI"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4" alt="Windows 10 與 11">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue" alt="AGPL-3.0"></a>
</p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <b>繁體中文</b> · <a href="README.ja.md">日本語</a> · <a href="README.de.md">Deutsch</a> · <a href="README.es.md">Español</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.fr.md">Français</a> · <a href="README.ru.md">Русский</a></p>

<p align="center"><img src=".github/assets/icons-light.png" alt="Iris 檔案總管淺色主題搭配 Mica 側邊欄、清晰縮圖格線與右側預覽窗格"></p>

## 為什麼選擇 Iris

**一致整合的桌面工作流程。** 檔案瀏覽、原生 `Alt+Space` 全域啟動器、雙欄比對與 API v1 外掛宿主全數內建於單一原生應用程式中，無須在多個背景工具之間切換，也沒有風格割裂的視窗體驗。

**專為進階使用者與多語系工作流程打造的即時搜尋。** Iris 維護本地 NTFS 檔名索引（可選用背景 MFT + USN 變更日誌更新），結合中文拼音與雙拼比對、`+` / `-` / `"exact phrase"` / 正規表示式風格查詢語法，並在啟動器內直接提供即時預覽窗格。

**流暢直覺的瀏覽與手勢操作。** 支援按住滑鼠右鍵滑動手勢（附帶即時視覺軌跡 HUD 與可自訂資料夾跳轉）、精確式觸控板雙指滑動（支援反轉方向）、相容於 Windows 檔案總管的未選取項目框選操作、垂直釘選分頁，以及附帶右下角資料夾比對通知的分割窗格。

**更快速的日常檔案處理與條理分明的整理體驗。** 使用「尋找與取代」、不依賴原檔名的純序號編號、ISO 8601 日期時間權杖與相片 EXIF 中繼資料進行乾淨俐落的批次重新命名。透過自訂的「我的最愛」群組整理常用位置，並為各群組自訂專屬資料夾顏色。

**優雅、原生且尊重隱私。** 硬體加速的 GPUI 算繪結合淺色／深色／深灰主題與半透明 Mica／Acrylic 材質，啟動時快取 Windows「新增」右鍵選單項目，支援 9 種介面語言、可選可攜模式（`portable.txt`）、零遙測資料收集，以及經 Minisign 簽章驗證的自動更新。

如果 Iris 對您有所幫助，歡迎在 GitHub 點顆 ⭐，讓更多人看見它。

## 功能亮點

<table>
  <tr>
    <td width="50%"><img src=".github/assets/launcher-application.png" alt="Iris 原生全域啟動器搜尋應用程式並支援 Alt+1 至 Alt+8 快速啟動"></td>
    <td width="50%"><img src=".github/assets/launcher-file.png" alt="Iris 原生全域啟動器搜尋已索引檔案並提供即時媒體預覽與中繼資料"></td>
  </tr>
  <tr>
    <td><b>原生全域啟動器 — 應用程式（`Alt+Space`）：</b> 內建搜尋已安裝應用程式的功能，無須外掛即可支援 `Alt+1`–`Alt+8` 快速鍵秒開、鍵盤導覽與大圖示預覽。</td>
    <td><b>原生全域啟動器 — 即時檔案與媒體預覽：</b> 跨磁碟搜尋已索引檔案，並直接內嵌檢視豐富的影片／圖片／文件預覽與時間戳記、檔案大小資訊。</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/batch%20rename.png" alt="Iris 批次重新命名對話方塊展示尋找與取代、序號模式、日期時間格式、EXIF 權杖與即時前後對照預覽"></td>
    <td width="50%"><img src=".github/assets/%E6%94%B6%E8%97%8F%E5%88%86%E7%BB%84.png" alt="Iris 首頁展示自訂彩色我的最愛群組與磁碟機資訊卡片"></td>
  </tr>
  <tr>
    <td><b>增強型批次重新命名（`F2`）：</b> 在「尋找與取代」與「序號編號」之間無縫切換；插入 ISO 8601 日期或相片 EXIF 相機／鏡頭／解析度權杖並提供即時預覽。</td>
    <td><b>自訂彩色我的最愛群組：</b> 在首頁與側邊欄以自訂書籤群組整理資料夾，支援各群組自訂資料夾顏色及 JSON 匯入／匯出。</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/context-menu.png" alt="Iris 深色主題詳細資料檢視搭配多選統計摘要與俐落右鍵選單"></td>
    <td width="50%"><img src=".github/assets/quick%20look.png" alt="Iris Quick Look 浮動預覽視窗，顯示高畫質圖片、右側同目錄檔案清單與縮放比例"></td>
  </tr>
  <tr>
    <td><b>快速右鍵選單與深色主題：</b> 整合剪下／複製／批次重新命名／刪除快速操作列、啟動時快取 Windows「新增」子選單項目，以及多選檔案類型與大小摘要窗格。</td>
    <td><b>即時 Quick Look（`Space`）：</b> 浮動顯示圖片、PDF、Office 文件與程式碼的完整解析度預覽，右側附帶同級檔案清單，支援 `↑`/`↓` 切換與 `Enter` 開啟。</td>
  </tr>
</table>

### 互動搜尋與手勢示範

<p align="center"><b>即時檔案與索引搜尋</b></p>

https://github.com/user-attachments/assets/a4744555-c2d2-426f-826d-1d9b57bd9532

<p align="center"><b>滑鼠右鍵手勢與視覺化 HUD</b></p>

https://github.com/user-attachments/assets/ef24acb2-3e97-4a6d-99d9-11655f9df045

**瀏覽、框選與手勢控制**
- 三種檢視模式：詳細資料（支援資料夾就地展開、多欄排序、調整欄位順序、連結目標顯示與可收合分組）、圖示（支援 `Ctrl+滾輪` 縮放至最高 256 px）與直欄（可調整欄寬）。每個資料夾皆會獨立記住各自的版面配置與排序方式。
- **相容於檔案總管的框選體驗**：在未選取的項目上按住左鍵拖曳即可乾淨俐落地拉出選取框，而不會誤觸拖放項目；啟用滑鼠手勢時按住右鍵拖曳可觸發手勢，停用滑鼠手勢時則可進行右鍵框選。
- 整合式 **設定 → 手勢**：於同一頁面統一設定**右鍵滑鼠手勢**（附帶視覺 HUD 回饋，並可自訂返回、前進、上一層、重新整理或直接跳轉至我的最愛資料夾等動作）以及**精確式觸控板雙指滑動**（支援切換反轉滑動方向）。
- 垂直釘選分頁、已儲存工作區、並排分割檢視（完整支援預覽窗格與右下角資料夾比對通知）、可收合側邊欄（`Ctrl+B`）、`80%`–`150%` 介面縮放與命令選擇區（`Ctrl+Shift+P`）。

**原生全域啟動器（`Alt+Space`）**
- 直接內建於 Iris 主程式中，並於動畫設定引導中重點介紹。當 Iris 在背景系統匣執行時仍可隨時呼叫，並可在 **設定 → 啟動器** 中自訂快速鍵、結果來源與搜尋範圍。

**搜尋、拼音與雙拼**
- 即打即搜目前資料夾、子資料夾或本機，支援模糊比對、PDF／Office 文件內容搜尋，以及 `+` / `-` / `"exact phrase"` / 正規表示式風格的查詢篩選。
- 開箱即用完整中文全拼與首字母檔名索引，並可在 **設定 → 搜尋 → 拼音輸入** 中選擇偏好的雙拼配置。

**檔案引擎、內容視窗與我的最愛**
- 非同步分磁碟檔案佇列搭配進度卡片、暫停／繼續、復原／重做、複製驗證、「移至新資料夾」，以及自訂內容視窗（`Alt+Enter`）支援快速資料夾空間分析與 SHA-256 驗證。
- 專屬 **設定 → 我的最愛** 管理介面，可搜尋、重新排序、重新命名、為使用者建立的群組指派自訂顏色，以及匯入／匯出 JSON 備份。

**原生 Windows 整合**
- 啟動時快取 Windows 檔案總管 **「新增」** 右鍵選單項目、擴充 ISO 8601 與 Windows 地區長／短日期時間格式、可選 **一律以 KB 顯示檔案大小**、隔離式第三方 Shell 擴充功能、完整 Narrator／NVDA UI Automation 支援，以及 **9 種介面語言**（English、简体中文、繁體中文、日本語、Deutsch、Español、Português (Brasil)、Français、Русский）。

## 安裝與可攜模式

請至 [Releases](https://github.com/Nyapurasu/Iris/releases) 下載。可攜版與安裝版具備完全相同的功能，並預設將設定儲存於 `%APPDATA%\Iris`（快取、索引與外掛則儲存於 `%LOCALAPPDATA%\Iris`）：

- **可攜單一執行檔** `iris-<version>.exe`（ARM64 請選用 `iris-<version>-arm64.exe`）：免安裝即可隨處執行。在 `iris.exe` 同層目錄放置一個空的 `portable.txt`，即可將所有設定、索引與外掛儲存於相鄰的 `data\` 資料夾中。
- **安裝程式** `iris-<version>-setup.exe`（ARM64 為 `iris-<version>-arm64-setup.exe`）：預設為目前使用者安裝（無須 UAC 權限），亦可選擇為所有使用者安裝至 `Program Files`，並整合至「開始」功能表與 Windows「設定 › 應用程式」。
- **應用程式內更新**：正式發行版本會檢查 [Nyapurasu/Iris](https://github.com/Nyapurasu/Iris/releases)，並使用 Iris 內建的 Minisign 公鑰（`update_sig.rs`）驗證每一個下載的執行檔與更新日誌。

<details>
<summary><b>可選背景搜尋服務</b></summary>

在 **設定 → 搜尋 → 即時更新** 中，您可安裝輕量級 Windows 服務（需系統管理員授權），該服務僅讀取 NTFS 主檔案表（MFT）與 USN 變更日誌——絕不讀取檔案內容——並可隨時透過同一個開關停用與移除。

</details>

## 搜尋語法

按下 `Ctrl+F`（`Ctrl+Shift+F` 搜尋含子資料夾、`Ctrl+K` 搜尋本機）。可直接在查詢中結合 `+`、`-`、`"exact phrase"`、正規表示式風格條件、拼音／雙拼與下列篩選器：

| 篩選器 | 範例 | 說明 |
| --- | --- | --- |
| `type:` | `type:image;video`、`type:folder` | 類別：資料夾、文件、圖片、音訊、影片、壓縮檔、程式碼、執行檔 |
| `ext:` 或 `*.` | `ext:pdf;docx`、`*.png` | 副檔名 |
| `size:` | `size:>10mb`、`size:1mb..10mb`、`size:large` | 檔案大小（`empty`、`tiny`、`small`、`medium`、`large`、`huge`、`gigantic`） |
| `dm:` | `dm:today`、`dm:7d`、`dm:2026-12` | 修改日期關鍵字、相對天數範圍或 ISO 日期 |
| `file:` / `folder:` | `folder: photos` | 僅比對檔案或僅比對資料夾 |
| `folder\name` | `docs\report` | 比對位於名稱符合 `docs` 的資料夾內的檔案名稱 |
| `content:` | `content:"deadline"` | 檔案文字內容搜尋，支援 PDF 與 Office 文件（目前資料夾與子資料夾） |

## 整合 API（JSON v1）

啟動器、對話方塊跳轉輔助工具與自動化腳本（ALTRun、Listary、AutoHotkey、PowerShell 等）可透過單一 **僅限本機、非破壞性** 的 JSON v1 介面讀取已開啟的窗格／選取項目、導覽資料夾或觸發介面指令（如 `delete`、`paste`、`copy_to_peer`、`undo` 等會變更檔案的指令一律禁止）。完整規格請參閱 [docs/integration.md](docs/integration.md)。

### 兩種通訊通道

1. **命令列（`iris.exe --api`）**：
   ```powershell
   [Console]::OutputEncoding = [Text.Encoding]::UTF8
   # 讀取視窗、分頁、窗格與選取狀態（僅需輪詢位置時可設定 "selection":false 以加速）
   $state = .\iris.exe --api '{"v":1,"cmd":"state"}' | ConvertFrom-Json
   $state.windows.tabs.panes.location | Where-Object kind -eq 'folder' | Select-Object -ExpandProperty path

   # 透過 "--api -" 從標準輸入讀取 JSON 請求
   '{"v":1,"cmd":"open","path":"D:\\Work","new_tab":true,"select":["report.docx"]}' | .\iris.exe --api -
   ```
   直接 CLI 輔助指令：`iris.exe "D:\Folder"` 與 `iris.exe --search "keyword"`。

2. **`WM_COPYDATA`（適用於快速鍵與對話方塊輔助工具的低延遲 IPC）**：
   - 目標視窗類別：`ArkeWindow`（Z 軸順序最前端者為最近使用視窗；彈出視窗使用 `ArkeWindow.Popup`）。
   - 傳送 `WM_COPYDATA`（`0x004A`，建議搭配 `SendMessageTimeoutW` 與 `SMTO_ABORTIFHUNG`），設定 `wParam = caller_hwnd`、`dwData = 0x454B5241`（`"ARKE"`）與 UTF-8 JSON 位元組。Iris 會同步回傳帶有 `dwData = 0x454B5241` 的 `WM_COPYDATA` 回應。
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

| `cmd` | 參數 | 行為說明 |
| --- | --- | --- |
| `state` | `selection`（布林值，預設 `true`） | 依 Z 軸順序回傳視窗、分頁、窗格、`location`（`folder`/`remote`/`search`/`home`/`recycle_bin`/`other`）與 `selection`。 |
| `open` | `path`（必填）、`new_tab`（布林值）、`select`（名稱陣列） | 開啟 `path`（若為檔案路徑則於其上層資料夾中選取該檔案）並將視窗置前取得焦點。 |
| `run` | `id`（命令選擇區指令 ID） | 於作用中窗格執行允許的指令並回覆 `{"v":1,"ok":true}`。 |
| `commands` | *（無）* | 列出 `run` 可接受的本地化 `{ "id", "name" }` 配對清單。 |

## 外掛系統（API v1）

Iris 預設啟用沙箱化的 **API v1** 外掛宿主（**設定 → 外掛**）。完整協定參考文件見 [docs/plugins.md](docs/plugins.md)，SDK crate 見 [crates/plugin-api](crates/plugin-api)。

- **雙沙箱執行環境**：
  - **原生（`runtime: "native"`）**：靜態 `.exe`（`x86_64`/`aarch64`）受限於 Windows **AppContainer** 與工作物件資源限制（128 MiB 認可記憶體、20% CPU、5 秒事件逾時）。透過 `iris_plugin_api::process`（`u32` 小端序長度前綴的 stdin/stdout 訊框）通訊。
  - **WebAssembly（`runtime: "wasm"`）**：`wasm32-unknown-unknown` `.wasm` 模組（1 MiB 執行檔上限、8 MiB 線性記憶體、基於 Wasmi 的燃料計量）。匯出 `memory`、`arke_plugin_alloc_v1`、`arke_plugin_event_v1`、`arke_plugin_free_v1` 並匯入 `arke.request`。
- **封裝與安全性**：將 `plugin.json` 與進入點檔案置於未加密 `.zip` 壓縮檔的根目錄，並透過 **設定 → 外掛 → 安裝** 進行安裝（部署至 `%LOCALAPPDATA%\Iris\plugins\<id>`）。外掛請求的權限（`selection`、`workspace_state`、`search`、`file_media`、`file_rename`/`copy`/`move`、`file_read`/`export` 轉換、`open_view`、`open_popup`、`global_shortcut`、`show_confirmation`、`prompt_text`、`show_notification`、`get_state`/`set_state`）皆經過一次性審查並與 SHA-256 修訂雜湊值綁定，同時支援更新與版本復原。

## 常用快速鍵

<details>
<summary>核心快速鍵（可於 設定 → 鍵盤快速鍵 自訂）</summary>

| 按鍵 | 功能 |
| --- | --- |
| `Alt+Space` | 開啟原生全域啟動器 |
| `Ctrl+T` | 前往資料夾（多功能列：最近位置、已開啟分頁與路徑） |
| `Ctrl+Shift+P` | 命令選擇區（依名稱執行任意指令） |
| `Ctrl+N` / `Ctrl+W` / `Ctrl+Shift+T` | 開啟新視窗／關閉分頁或窗格／重新開啟已關閉的分頁 |
| `Ctrl+Shift+S` / `Ctrl+Shift+D` | 分割窗格：同步瀏覽／比對資料夾 |
| `Tab` / `Alt+C` / `Alt+M` | 切換分割窗格／複製／移動選取項目至另一側窗格 |
| `Ctrl+F` / `Ctrl+Shift+F` / `Ctrl+K` | 搜尋目前資料夾／子資料夾／本機 |
| `Space` | 快速預覽 |
| `F2` | 重新命名／批次重新命名（選取多個項目時） |
| `Alt+Enter` | 內容（含資料夾空間分析與 SHA-256） |
| `Ctrl+Shift+N` | 新增資料夾 |
| `Ctrl+Z` / `Ctrl+Y` | 復原／重做檔案操作 |
| `Ctrl+H` / `Ctrl+,` | 切換顯示隱藏項目／開啟設定 |

</details>

完整清單請參閱 [docs/keyboard.md](docs/keyboard.md)。

## 常見問題

<details>
<summary><b>AGPL-3.0 授權條款會影響個人或公司內部使用嗎？</b></summary>

不會。相關義務僅適用於您對外散布修改後的 Iris 版本或將其作為網路服務對外提供時；一般個人使用或公司內部使用不附帶任何散布義務。

</details>

<details>
<summary><b>如何完整解除安裝？</b></summary>

請開啟 **設定 → 關於 → 從這台電腦移除 Iris**（或執行 `iris.exe --uninstall`，可搭配 `--keep-settings` 或 `--quiet` 參數）。透過安裝程式安裝的版本亦可從 Windows「設定 › 應用程式」中移除。

</details>

<details>
<summary><b>為什麼首次啟動時 Windows SmartScreen 可能會跳出警告？</b></summary>

由於正式發行執行檔尚未購買付費的 Authenticode 憑證，新發行的執行檔在累積信譽前可能會觸發 SmartScreen 警告。每個發行版本皆隨附 `.sha256` 檢查碼與 `.minisig` 簽章並於應用程式內更新時驗證，您也可以直接從原始碼建置。

</details>

<details>
<summary><b>未來會有 Linux 或 macOS 版本嗎？</b></summary>

目前尚無計畫。雖然 `crates/core` 大部分具備跨平台特性，但 NTFS 索引、Shell 整合與 AppContainer 外掛沙箱皆仰賴 Windows API。

</details>

## 從原始碼建置

需要 Windows 10 或 11、Visual Studio（**使用 C++ 的桌面開發** + Windows SDK；必要時請將 `GPUI_FXC_PATH` 指向 `fxc.exe`），以及鎖定於 [rust-toolchain.toml](rust-toolchain.toml) 的 Rust 版本（`1.100.0`）。

```powershell
cargo build --locked --profile release-fast -p iris-app
.\target\release-fast\iris.exe
```

- 完整 LTO 發行版執行檔：`cargo build --locked --profile release -p iris-app --bin iris`
- 不含外掛宿主（僅檔案總管與原生啟動器）：加上 `--no-default-features`
- 執行測試：`cargo nextest run --locked --workspace`（或 `cargo test --locked --workspace`）

| Crate | 用途 |
| --- | --- |
| `crates/core` | 跨平台的清單列舉、排序、篩選、搜尋、拼音與 NTFS 索引引擎 |
| `crates/formats` | Office、Markdown、EXIF、PDF、編碼偵測與語法突顯解析器 |
| `crates/app` | GPUI 介面、原生全域啟動器、外掛宿主執行環境、設定與 Windows 檢視 |
| `crates/platform` | 作業系統層：檔案操作、Windows Shell 右鍵選單、磁碟機、高速資源回收筒 |
| `crates/ui` | 設計系統與 GPUI 元件（主題、圖示、動畫、輸入框、彈出視窗） |
| `crates/indexd` | 可選的背景 Windows 服務，讀取 NTFS MFT 與 USN 變更日誌 |
| `crates/plugin-api` | 共用 API v1 型別與子程序傳輸輔助工具（`iris-plugin-api`） |
| `crates/remote` | 網路共用、SFTP 與 WebDAV 支援 |
| `crates/notes` | 變更集與更新日誌解析器，供「最新消息」與 `xtask` 共用 |
| `tools/xtask` | 發行封裝、授權產生、Minisign 簽章與 `app.yml` 多語系工具 |

## 隱私、致謝與授權條款

Iris **不傳送任何遙測資料**。僅在開啟您所設定的網路共用／SFTP／WebDAV 位置，或檢查 GitHub Releases 更新時（啟用後每小時檢查一次，或透過您在 **設定 → 關於 → 更新** 中設定的可選自訂鏡像／Proxy 路徑，且嚴格受限於 Minisign 簽章驗證）才會建立網路連線。

**名稱由來**：Iris 源自希臘神話——她是 Arke 的雙胞胎姊妹，兩人皆為長著翅膀的信使。

**致謝**：本專案基於並感謝 [Arke](https://github.com/Koimsurai/Arke)。

**授權條款**：**[AGPL-3.0](LICENSE)**。第三方聲明與各 crate 授權條款請參閱 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) 與 [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md)。

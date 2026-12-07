<p align="center"><img src="crates/app/assets/brand/iris-96.png" width="96" alt="Iris 標誌"></p>

<h1 align="center">Iris</h1>

<p align="center"><b>永不卡頓的 Windows 檔案總管。</b><br>
以 Rust 打造、GPU 加速繪製，內建原生全域啟動台、沙箱化外掛與高速本地 API —— 全部濃縮在一個精巧的執行檔中。</p>

<p align="center">
  <a href="https://github.com/Nyapurasu/Iris/releases"><img src="https://img.shields.io/github/v/release/Nyapurasu/Iris?label=download" alt="最新版本"></a>
  <a href="https://github.com/Nyapurasu/Iris/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Nyapurasu/Iris/ci.yml?label=CI" alt="CI"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4" alt="Windows 10 與 11">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue" alt="AGPL-3.0"></a>
</p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <b>繁體中文</b> · <a href="README.ja.md">日本語</a> · <a href="README.de.md">Deutsch</a> · <a href="README.es.md">Español</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.fr.md">Français</a> · <a href="README.ru.md">Русский</a></p>

<p align="center"><img src=".github/assets/preview.png" alt="Iris 開啟預覽窗格瀏覽資料夾"></p>

## 為什麼選擇 Iris

**永不卡頓。** 列出目錄、排序、縮圖、資料夾大小計算、搜尋與檔案操作全數在 UI 執行緒之外非同步執行。無論是斷線的網路共用資料夾，還是包含 10 萬個檔案的目錄，都不會阻礙你捲動、輸入或切換分頁。

**即時找到一切。** Iris 會為你的磁碟維護檔案名稱索引，並支援中文拼音與雙拼。搭配可選的背景搜尋服務，它能直接讀取 NTFS 主檔案表（MFT）——在數秒內完成數百萬個檔案的索引——並追蹤變更日誌，讓索引在每次啟動時都保持最新狀態。

**原生內建全域啟動台（`Alt+Space`）。** 直接整合於 Iris 中，無需任何外部工具或外掛。隨時隨地皆可呼叫——即使 Iris 縮到背景系統匣也一樣——快速搜尋應用程式、已索引的檔案以及 Windows 系統工具。

**檔案操作不必乾等。** 將包含 20,000 個檔案的資料夾移至資源回收筒只需 0.2 秒，而在 Windows 檔案總管中需要 47 秒，且還原功能完全不受影響。複製與移動作業會顯示進度、依磁碟排程佇列，並支援暫停與復原。

**從容穿梭於大量資料夾之間。** 分頁位於垂直側邊欄，可釘選並儲存為工作區。任何分頁都能左右分割檢視，同時保留預覽窗格，並透過右下角通知清爽地比較資料夾差異。

**乾淨單純，不打擾系統。** 零遙測資料。除了可選的搜尋服務外，Iris 只有在你啟用「用 Iris 開啟資料夾」時才會寫入登錄檔（範圍僅限 `HKEY_CURRENT_USER\Software\Classes`，關閉選項即自動還原）。第三方右鍵選單 Shell 擴充功能會在獨立處理程序中執行，即使發生錯誤也不會導致 Iris 當機。

如果 Iris 對你有幫助，歡迎在 GitHub 上點一顆 ⭐，讓更多人看見它。

## 功能特色

<table>
  <tr>
    <td width="50%"><img src=".github/assets/split-view.png" alt="單一分頁分割為左右兩側窗格，左側為詳細資料檢視，右側為圖示檢視"></td>
    <td width="50%"><img src=".github/assets/context-menu.png" alt="Iris 的右鍵選單"></td>
  </tr>
  <tr>
    <td>將任一分頁左右分割以同時瀏覽兩個位置，完整支援預覽窗格與右下角資料夾比較通知。</td>
    <td>反應迅速的原生右鍵選單，啟動時快取 Windows「新增」子選單項目；完整 Windows 系統選單也只需按一下即可開啟。</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/quick-look.png" alt="使用快速預覽檢視 Markdown 檔案"></td>
    <td width="50%"><img src=".github/assets/properties.png" alt="Iris 的資料夾內容視窗"></td>
  </tr>
  <tr>
    <td>快速預覽（Space）支援繪製 GitHub 風格 Markdown、圖片、PDF、Office 檔案與語法高亮程式碼。</td>
    <td>自訂內容視窗（Alt+Enter），顯示資料夾空間分布、SHA-256 雜湊值與下載封鎖解除功能。</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/icons-light.png" alt="淺色主題下的圖示檢視"></td>
    <td width="50%"><img src=".github/assets/themes.png" alt="主題與強調色設定"></td>
  </tr>
  <tr>
    <td>提供詳細資料、圖示與分欄三種檢視模式——大多數檔案類型都能直接在可調式預覽窗格中檢視。</td>
    <td>內建淺色、深色與柔和深色主題，可自訂強調色、半透明背景材質、背景色調或桌布圖片。</td>
  </tr>
</table>

**瀏覽與手勢**
- 三種檢視模式：詳細資料（支援原地展開資料夾、多欄排序、調整欄位順序、顯示連結目標與可摺疊分組）、圖示（可用 `Ctrl+滾輪` 縮放至 256 px）與分欄（可自由調整欄寬）。每個資料夾都會各自記住自己的版面配置與排序方式。
- 相容檔案總管的框選邏輯：在未選取的項目上按住左鍵拖曳即可乾淨地拉出選取框，不會誤觸檔案拖曳；當啟用滑鼠手勢時按住右鍵拖曳可顯示視覺化手勢，關閉滑鼠手勢時則可使用右鍵框選。
- 統一的 **設定 → 手勢** 頁面，可同時設定**滑鼠右鍵手勢**（附帶即時手勢 HUD 與可自訂動作，包含直接跳轉至指定資料夾）與**精確式觸控板雙指滑動**（支援反轉滑動方向）。
- 垂直釘選分頁、已儲存的工作區、分割檢視（支援預覽窗格與比較通知），以及將項目拖放至分頁、最愛項目或路徑列區段。
- 可收合側邊欄（`Ctrl+B`）搭配可選的滑鼠懸停展開抽屜、可調式介面縮放（`80%`–`150%`），以及可自訂快速鍵的命令面板（`Ctrl+Shift+P`）。

**原生內建全域啟動台（`Alt+Space`）**
- 直接內建於 Iris 主程式中（無需安裝任何外掛），並在帶有動畫效果的首次啟動「設定導覽」中介紹其用法。
- 可搜尋已安裝的應用程式、已索引的檔案／資料夾以及 Windows 系統工具。可至 **設定 → 啟動台** 自訂全域快速鍵、結果來源與顯示行為。

**預覽與快速預覽**
- 可調寬度的預覽窗格（分割檢視下依然保留）與快速預覽（`Space`），支援圖片（含 SVG）、PDF、Word／Excel／PowerPoint 文件、語法高亮純文字與程式碼、Markdown、壓縮檔、`.gz` 檔案及資料夾；亦支援搭配外部預覽程式（如 QuickLook）。

**搜尋與拼音／雙拼**
- 即打即搜，範圍可切換為目前資料夾、子資料夾或整台電腦，並支援模糊比對、內容全文搜尋（包含 PDF 與 Office 文件內的文字），以及 `+` / `-` / `"exact phrase"` / 類正規表示式查詢語法。
- 開箱即支援完整中文全拼與聲母首字母檔名索引，並可在 **設定 → 搜尋 → 拼音方案** 選擇偏好的雙拼鍵位配置。

**批次重新命名與檔案操作**
- 內建**批次重新命名**支援文字尋找與取代、不依賴原檔名的純連續編號，以及可選取的日期時間與照片 EXIF 中繼資料標記。
- 依磁碟佇列執行的檔案引擎，提供進度顯示、暫停／繼續、復原／重做、複製驗證、可選的外部複製工具交接（如 TeraCopy）、「移到新資料夾」，以及右鍵拖曳的移動／複製／建立捷徑選單。
- 內建內容視窗（`Alt+Enter`）可透過索引或 NTFS MFT 在數秒內算出整顆磁碟或資料夾大小、計算 SHA-256 雜湊值，並解除已下載檔案的封鎖狀態。

**Chrome 風格收藏管理**
- **設定 → 收藏管理** 提供類似瀏覽器書籤管理員的介面，可搜尋所有最愛項目、在磚塊、釘選清單與自訂群組間移動項目、重新排序／重新命名、為使用者建立的群組指派自訂資料夾顏色，並支援匯入／匯出 JSON 備份。

**網路位置、壓縮檔與 Windows 整合**
- 網路共用資料夾（無法連線時顯示離線快取檢視、支援 `\\server` 自動列出共用項目）、實驗性 SFTP 與 WebDAV（支援自訂別名）、不強制下載預留位置檔案的 OneDrive／雲端同步狀態圖示，以及「此電腦」底下的 USB MTP 裝置瀏覽。
- 支援 `.zip`、`.7z`（含加密壓縮檔）、`.tar`（`.gz`、`.xz`、`.bz2`、`.zst`）與 `.rar` 的預覽及解壓縮，並支援建立 `.zip` 壓縮檔。
- 啟動時自動快取 Windows 檔案總管右鍵「**新增**」選單項目、延伸的 ISO 8601 與 Windows 地區短／長日期時間格式、可選**一律以 KB 顯示檔案大小**、隔離式第三方 Shell 擴充功能、完整的 UI Automation 螢幕報讀軟體支援（朗讀程式／NVDA），以及 **9 種介面語言**（English、简体中文、繁體中文、日本語、Deutsch、Español、Português (Brasil)、Français、Русский）。

## 效能表現

<p align="center"><img src=".github/assets/responsive.gif" alt="Iris 開啟 10 萬個檔案的資料夾並即時捲動、排序與篩選"></p>

<p align="center"><img src=".github/assets/search-compare.gif" alt="以 3 倍速對比檔案總管、Files 與 Iris 搜尋 C:\ 的表現"></p>

<p align="center"><img src=".github/assets/delete-compare.gif" alt="將 20,000 個檔案（2.48 GB）移至資源回收筒：Iris 僅需 0.2 秒，檔案總管則需 47.3 秒"></p>

| | Iris（Arke 引擎） | 對照基準 |
| --- | --- | --- |
| 從零建立全磁碟索引（約 400 萬個檔案） | 約 10 秒，穩定佔用約 130 MB 記憶體 | Everything 1.4.1：21 秒，約 400 MB |
| 在 `C:\` 全磁碟尋找檔案 | 隨輸入即時顯示結果 | Files 4.3：約 26 秒 · 檔案總管：30 秒後仍無結果\* |
| 開啟 100,000 個檔案的資料夾 | 約 0.7 秒，128 MB | File Pilot 0.8.5：1.0–1.4 秒，563 MB · 檔案總管：2–3 秒 |
| 將 20,000 個檔案（2.48 GB）移至資源回收筒 | 0.2 秒 | 檔案總管：47.3 秒 |

\* 目標檔案位於 Windows Search 未建立索引的資料夾之外；在已索引的路徑內，檔案總管的速度會較快。

<details>
<summary>測試方式說明（來自上游 Arke 引擎實測基準）</summary>

測試環境為 Intel i9-13900、64 GB RAM、Samsung 990 PRO NVMe、Windows 11（build 26200），在啟用即時防毒掃描且檔案系統處於暖快取狀態下測得。你也可以在自己的電腦上執行 `iris.exe --bench index` 來實測本地索引速度，計時結果會寫入 `%LOCALAPPDATA%\Iris\iris.log`。

</details>

## 安裝與可攜模式

請前往 [Releases](https://github.com/Nyapurasu/Iris/releases) 下載。可攜版與安裝版包含完全相同的 Iris 執行檔，預設會將設定儲存在 `%APPDATA%\Iris`（快取／索引／外掛則位於 `%LOCALAPPDATA%\Iris`）：

- **免安裝單一執行檔** `iris-<version>.exe`（ARM64 架構請用 `iris-<version>-arm64.exe`）：無需安裝即可隨處執行。只要在 `iris.exe` 旁建立一個空白的 `portable.txt` 檔案，即可將 Iris 切換為嚴格可攜模式，將所有資料儲存在同目錄下的 `data\` 資料夾中。
- **安裝程式** `iris-<version>-setup.exe`（ARM64 為 `iris-<version>-arm64-setup.exe`）：預設為目前使用者安裝（不會跳出系統管理員權限提示），也可選擇為所有使用者安裝至 `Program Files`，並自動建立開始功能表捷徑與 Windows「設定 › 應用程式」解除安裝項目。
- **應用程式內更新**：Release 發行版本會自動檢查 [Nyapurasu/Iris](https://github.com/Nyapurasu/Iris/releases) 的更新，並使用 Iris 內建的 Minisign 公鑰（`update_sig.rs`）驗證每一個下載的執行檔與更新日誌。

<details>
<summary><b>可選的背景搜尋服務</b></summary>

在 **設定 → 搜尋 → 即時更新（背景服務）** 中，你可以安裝一個輕量級 Windows 服務（需 UAC 授權）。該服務僅讀取 NTFS 主檔案表（MFT）與 USN 變更日誌——絕不讀取檔案內容——且隨時可透過同一個開關乾淨移除。

</details>

## 搜尋語法

按下 `Ctrl+F`（搜尋子資料夾為 `Ctrl+Shift+F`，搜尋整台電腦為 `Ctrl+K`）。除了 `+`、`-`、`"exact phrase"`、類正規表示式規則與中文拼音／雙拼之外，也能直接在查詢中組合下列篩選器：

| 篩選器 | 範例 | 說明 |
| --- | --- | --- |
| `type:` | `type:image;video`、`type:folder` | 類別：資料夾、文件、圖片、音訊、影片、壓縮檔、程式碼、執行檔 |
| `ext:` 或 `*.` | `ext:pdf;docx`、`*.png` | 副檔名 |
| `size:` | `size:>10mb`、`size:1mb..10mb`、`size:large` | 檔案大小（`empty`、`tiny`、`small`、`medium`、`large`、`huge`、`gigantic`） |
| `dm:` | `dm:today`、`dm:7d`、`dm:2026-12` | 修改日期關鍵字、相對天數範圍或 ISO 日期 |
| `file:` / `folder:` | `folder: photos` | 僅比對檔案或僅比對資料夾 |
| `folder\name` | `docs\report` | 在符合 `docs` 的資料夾下比對檔名 |
| `content:` | `content:"deadline"` | 搜尋檔案內容文字，支援 PDF 與 Office 檔案（目前資料夾及子資料夾） |

## 整合 API（JSON v1）

啟動器、對話框跳轉輔助工具與自動化腳本（如 ALTRun、Listary、AutoHotkey、PowerShell 等）可透過統一的**僅限本機、非破壞性** JSON v1 介面，讀取目前開啟的窗格／選取項目、切換資料夾或觸發 UI 命令（如 `delete`、`paste`、`move_to_peer`、`undo` 等會變動檔案的命令一律禁止）。完整規格請見 [docs/integration.md](docs/integration.md)。

### 兩個通訊通道

1. **命令列（`iris.exe --api`）**：
   ```powershell
   [Console]::OutputEncoding = [Text.Encoding]::UTF8
   # 讀取視窗、分頁、窗格與選取項目（若只需快速輪詢位置，可設定 "selection":false）
   $state = .\iris.exe --api '{"v":1,"cmd":"state"}' | ConvertFrom-Json
   $state.windows.tabs.panes.location | Where-Object kind -eq 'folder' | Select-Object -ExpandProperty path

   # 透過 "--api -" 從標準輸入讀取 JSON 請求
   '{"v":1,"cmd":"open","path":"D:\\Work","new_tab":true,"select":["report.docx"]}' | .\iris.exe --api -
   ```
   直接呼叫輔助命令：`iris.exe "D:\Folder"` 與 `iris.exe --search "keyword"`。

2. **`WM_COPYDATA`（供快速鍵與對話框輔助工具使用的低延遲 IPC）**：
   - 目標視窗類別為 `ArkeWindow`（Z-order 最前方者為最近使用的視窗；彈出視窗則使用 `ArkeWindow.Popup`）。
   - 傳送 `WM_COPYDATA`（`0x004A`，建議搭配 `SendMessageTimeoutW` + `SMTO_ABORTIFHUNG`），設定 `wParam = caller_hwnd`、`dwData = 0x454B5241`（`"ARKE"`）以及 UTF-8 JSON 位元組資料。Iris 會同步回傳帶有 `dwData = 0x454B5241` 的 `WM_COPYDATA` 回覆。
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
| `state` | `selection`（布林值，預設為 `true`） | 回傳依 Z-order 排序的視窗、分頁、窗格、`location`（`folder`/`remote`/`search`/`home`/`recycle_bin`/`other`）與 `selection`。 |
| `open` | `path`（必填）、`new_tab`（布林值）、`select`（檔名陣列） | 開啟 `path`（若為檔案則在其父資料夾中選取該檔案）並將視窗帶到最前。 |
| `run` | `id`（命令面板命令 ID） | 在作用中窗格執行允許的命令並回覆 `{"v":1,"ok":true}`。 |
| `commands` | *（無）* | 列出目前介面語言下可供 `run` 接受的 `{ "id", "name" }` 配對清單。 |

## 外掛系統（API v1）

Iris 預設啟用沙箱化的 **API v1** 外掛宿主（**設定 → 外掛**）。完整協定參考文件請見 [docs/plugins.md](docs/plugins.md)，SDK crate 請見 [crates/plugin-api](crates/plugin-api)。

- **雙沙箱執行環境**：
  - **原生外掛（`runtime: "native"`）**：靜態編譯的 `.exe`（`x86_64`／`aarch64`），受限於 Windows **AppContainer** 與 Job 資源限制（128 MiB 認可記憶體、20% CPU、5 秒事件逾時）。透過 `iris_plugin_api::process`（`u32` 小端序長度前綴的 stdin／stdout 訊框）進行通訊。
  - **WebAssembly（`runtime: "wasm"`）**：`wasm32-unknown-unknown` `.wasm` 模組（二進位大小上限 1 MiB、線性記憶體上限 8 MiB、由 Wasmi 進行指令計量）。匯出 `memory`、`arke_plugin_alloc_v1`、`arke_plugin_event_v1`、`arke_plugin_free_v1` 並匯入 `arke.request`。
- **封裝與安全性**：將 `plugin.json` 與進入點檔案打包於未加密 `.zip` 壓縮檔的根目錄，並透過 **設定 → 外掛 → 安裝** 進行安裝（檔案會複製到 `%LOCALAPPDATA%\Iris\plugins\<id>`）。各項權限（`selection`、`workspace_state`、`search`、`file_media`、`file_rename`/`copy`/`move`、`file_read`/`export` 轉換、`open_view`、`open_popup`、`global_shortcut`、`show_confirmation`、`prompt_text`、`show_notification`、`get_state`/`set_state`）皆依 SHA-256 修訂雜湊值進行核准，並支援版本更新與回溯。
- **開發者範例（`examples/`）**：[examples/batch-rename](examples/batch-rename/README.md)（Wasm 即時預覽表單）與 [examples/launcher](examples/launcher/README.md)（原生 AppContainer 啟動器 SDK 範例 —— 日常使用 Iris 時已內建原生啟動台與批次重新命名功能）。

## 鍵盤快速鍵

<details>
<summary>核心快速鍵（可在 設定 → 鍵盤快速鍵 中自訂）</summary>

| 快速鍵 | 動作 |
| --- | --- |
| `Alt+Space` | 開啟內建原生全域啟動台 |
| `Ctrl+T` | 前往資料夾（多功能列：最近位置、已開分頁與路徑） |
| `Ctrl+Shift+P` | 命令面板（依名稱執行任一命令） |
| `Ctrl+N` / `Ctrl+W` / `Ctrl+Shift+T` | 開新視窗／關閉分頁或窗格／重新開啟剛關閉的分頁 |
| `Ctrl+Shift+S` / `Ctrl+Shift+D` | 分割窗格：同步瀏覽／比較資料夾 |
| `Tab` / `Alt+C` / `Alt+M` | 切換分割窗格／複製／移動選取項目至另一側窗格 |
| `Ctrl+F` / `Ctrl+Shift+F` / `Ctrl+K` | 搜尋目前資料夾／子資料夾／整台電腦 |
| `Space` | 快速預覽 |
| `F2` | 重新命名／批次重新命名（當選取多個項目時） |
| `Alt+Enter` | 內容（含大小分布與 SHA-256） |
| `Ctrl+Shift+N` | 新增資料夾 |
| `Ctrl+Z` / `Ctrl+Y` | 復原／重做檔案操作 |
| `Ctrl+H` / `Ctrl+,` | 顯示或隱藏隱藏項目／開啟設定 |

</details>

完整清單請參閱 [docs/keyboard.md](docs/keyboard.md)。

## 常見問題

<details>
<summary><b>AGPL-3.0 授權是否會影響個人或公司內部使用？</b></summary>

不會。相關義務僅在你散布修改後的 Iris 建置版本，或將其作為網路服務對外架設時才適用；一般個人使用或企業內部使用不附帶任何散布義務。

</details>

<details>
<summary><b>如何完整解除安裝？</b></summary>

前往 **設定 → 關於 → 從這台電腦移除 Iris**（或執行 `iris.exe --uninstall`，可搭配 `--keep-settings` 或 `--quiet` 參數）。透過安裝程式安裝的版本也可從 Windows「設定 › 應用程式」解除安裝。

</details>

<details>
<summary><b>為什麼首次啟動時 Windows SmartScreen 可能會跳出警告？</b></summary>

目前的發行版二進位檔案由社群建置且尚未購買付費的 Authenticode 憑證，因此新版本在累積足夠信譽度前可能會觸發 SmartScreen 警告。每個發行資產皆附帶 `.sha256` 雜湊檢查碼與 `.minisig` 簽章，並會在應用程式內更新時進行驗證；你也可以直接從原始碼自行建置。

</details>

<details>
<summary><b>未來會有 Linux 或 macOS 版本嗎？</b></summary>

目前尚無計畫。雖然 `crates/core` 大部分具備跨平台能力，但高速 NTFS 索引、MFT 服務、Shell 整合與 AppContainer 外掛沙箱皆高度依賴 Windows API。

</details>

## 從原始碼建置

需要 Windows 10 或 11、Visual Studio（**使用 C++ 的桌面開發** 與 Windows SDK；如有需要可將 `GPUI_FXC_PATH` 設為 `fxc.exe` 路徑），以及於 [rust-toolchain.toml](rust-toolchain.toml) 中指定的 Rust 版本（`1.100.0`）。

```powershell
cargo build --locked --profile release-fast -p iris-app
.\target\release-fast\iris.exe
```

- 建置完整 LTO 發行版二進位檔：`cargo build --locked --profile release -p iris-app --bin iris`
- 不含外掛宿主（僅建置檔案總管與原生啟動台）：附加 `--no-default-features`
- 執行測試：`cargo nextest run --locked --workspace`（或 `cargo test --locked --workspace`）

| Crate | 用途 |
| --- | --- |
| `crates/core` | 跨平台的目錄列出、排序、篩選、搜尋、拼音與 NTFS 索引引擎 |
| `crates/formats` | Office、Markdown、EXIF、PDF、編碼偵測與語法高亮剖析器 |
| `crates/app` | GPUI 介面、內建全域啟動台、外掛宿主執行環境、設定與 Windows 檢視 |
| `crates/platform` | 作業系統層：檔案操作、Windows Shell 右鍵選單、磁碟機與高速資源回收筒 |
| `crates/ui` | 設計系統與 GPUI 元件（主題、圖示、動畫、輸入框與彈出視窗） |
| `crates/indexd` | 讀取 NTFS MFT 與 USN 變更日誌的可選背景 Windows 服務 |
| `crates/plugin-api` | 共用 API v1 型別與子處理程序傳輸輔助工具（`iris-plugin-api`） |
| `crates/remote` | 網路共用、SFTP 與 WebDAV 支援 |
| `crates/notes` | 供「最新動態」與 `xtask` 共用的變更集與更新日誌剖析器 |
| `tools/xtask` | 發行版打包、授權資訊產生、Minisign 簽章與 `app.yml` 多語系工具 |

## 隱私權、致謝與授權

Iris **不傳送任何遙測資料**。只有在開啟你設定的網路共用／SFTP／WebDAV 位置，或檢查 GitHub Releases 更新時才會進行網路連線（啟用時每小時檢查一次，或透過你在 **設定 → 關於 → 更新** 中設定的自訂鏡像站／代理路由，且一律嚴格透過 Minisign 簽章驗證）。

**致謝**：本專案建基於 [Koimsurai/Arke](https://github.com/Koimsurai/Arke)、[Nyapurasu/Arke-Plugin-Host](https://github.com/Nyapurasu/Arke-Plugin-Host/tree/source/upstream-main) 與 [Arke launcher 分支](https://github.com/Nyapurasu/Arke/tree/b452b238141b8e242d93280a5df9a1b45b246a71)，並由 Zed 的 [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui) 提供圖形引擎支援。

**授權**：**[AGPL-3.0](LICENSE)**。第三方聲明與各 crate 授權條款請參閱 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) 與 [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md)。

<p align="center"><img src="crates/app/assets/brand/iris-96.png" width="96" alt="Iris 标志"></p>

<h1 align="center">Iris</h1>

<p align="center"><b>永远不卡的 Windows 文件管理器。</b><br>
基于 Rust 与 GPUI 硬件加速渲染，原生内置全局启动台、沙箱化插件宿主与本地自动化接口，单个可执行文件即可运行。</p>

<p align="center">
  <a href="https://github.com/Nyapurasu/Iris/releases"><img src="https://img.shields.io/github/v/release/Nyapurasu/Iris?label=download" alt="最新版本"></a>
  <a href="https://github.com/Nyapurasu/Iris/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Nyapurasu/Iris/ci.yml?label=CI" alt="CI"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4" alt="Windows 10 与 11">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue" alt="AGPL-3.0"></a>
</p>

<p align="center"><a href="README.md">English</a> · <b>简体中文</b> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.de.md">Deutsch</a> · <a href="README.es.md">Español</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.fr.md">Français</a> · <a href="README.ru.md">Русский</a></p>

<p align="center"><img src=".github/assets/preview.png" alt="Iris 打开预览窗格浏览文件夹"></p>

## 为什么选择 Iris

**绝不卡顿。** 列目录、排序、缩略图解码、文件夹大小统计、搜索与文件操作全部在后台线程异步执行。即使打开十万级文件的目录或无响应的网络共享，也不会卡住滚动、输入或标签切换。

**全盘毫秒搜索，懂中文拼音。** 本地维护轻量文件名索引，内置中文全拼、首字母与多种双拼方案匹配；安装可选后台搜索服务后可直接读取 NTFS 主檔案表（MFT），数秒完成数百万文件建库并随 USN 变更记录实时保持最新。

**原生内置全局启动台（`Alt+Space`）。** 无需任何外部工具或插件，随时随地一键呼出——关闭主窗口常驻后台托盘时同样可用——快速搜索应用、已索引文件及 Windows 系统工具。

**文件操作不必干等。** 两万个文件的文件夹移入回收站只需 0.2 秒（资源管理器约 47 秒），且还原逻辑完全不变。复制与移动按磁盘队列调度，支持进度展示、暂停、撤销与重做。

**多目录分栏与手势一样顺手。** 竖向侧边栏标签支持固定与工作区保存；任意标签可左右分栏并保留预览窗格，文件夹对比结果通过右下角通知轻量提示；统一提供鼠标右键手势与精确触控板双指手势，以及 Chrome 风格的分组收藏夹管理。

**干净克制，零遥测。** 不收集任何个人或文件数据。除可选的搜索服务外，仅当您主动启用「在 Iris 中打开文件夹」时才会修改当前用户的 `HKEY_CURRENT_USER\Software\Classes` 注册表项，关闭设置即自动还原。第三方右键菜单扩展在独立进程中运行，崩溃绝不影响 Iris 主窗口。

如果 Iris 对你有帮助，欢迎到 GitHub 点个 ⭐，让更多人看到它。

## 功能亮点

<table>
  <tr>
    <td width="50%"><img src=".github/assets/split-view.png" alt="左右分栏浏览，左侧详细信息、右侧图标视图"></td>
    <td width="50%"><img src=".github/assets/context-menu.png" alt="Iris 右键菜单"></td>
  </tr>
  <tr>
    <td>任意标签页可拆分为左右双栏同步浏览，分栏时完整保留预览窗格，文件夹对比以右下角通知呈现。</td>
    <td>响应迅捷的原生右键菜单，启动时自动缓存 Windows「新建」子菜单条目；完整系统扩展菜单一键直达。</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/quick-look.png" alt="空格键快速预览 Markdown 文件"></td>
    <td width="50%"><img src=".github/assets/properties.png" alt="Iris 文件夹属性窗口"></td>
  </tr>
  <tr>
    <td>空格键快速预览（Quick Look）支持 GitHub 风格 Markdown、图片、PDF、Office 文档与代码高亮。</td>
    <td>增强型属性窗口（Alt+Enter）可查看子文件夹空间占用、计算 SHA-256 校验值与一键解除下载锁定。</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/icons-light.png" alt="浅色主题下的图标视图"></td>
    <td width="50%"><img src=".github/assets/themes.png" alt="主题、材质与强调色设置"></td>
  </tr>
  <tr>
    <td>支持详细信息、图标与分栏视图，绝大多数常见文件可在右侧预览窗格直接查看。</td>
    <td>内置浅色、深色、深灰主题，支持自定义强调色、Mica/Acrylic 窗口材质与背景图片。</td>
  </tr>
</table>

**浏览、框选与手势**
- 提供详细信息（支持就地展开、多列排序、调整列序、显示链接目标与分组折叠）、图标（`Ctrl+滚轮` 自由缩放至 256 px）与分栏三种视图，每个文件夹独立记忆布局与排序方式。
- **贴合 Windows 资源管理器的框选逻辑**：左键点击**未选中**文件并拖动可直接拉出框选框，点击**已选中**文件再拖动则触发文件拖拽；关闭鼠标手势时支持在空白处按右键拖动框选，开启鼠标手势时右键滑动仅触发手势。
- **鼠标与触控板手势统一设置（设置 → 手势）**：同时管理按住右键滑动的鼠标手势（带屏幕手势指示 HUD，支持前进/后退/刷新/跳转到自定义文件夹等操作）与精确式触控板双指滑动手势及方向反转。
- 竖向固定标签与工作区管理，支持拖拽文件到标签页、收藏项或路径栏任意层级；可收折侧边栏（`Ctrl+B`）与可选悬停浮层展开；支持 `80%`–`150%` 界面缩放与命令面板（`Ctrl+Shift+P`）。

**原生内置全局启动台（`Alt+Space`）**
- 直接内置于主程序，**无需安装任何插件**；在带切换动画的首次启动引导中会详细介绍启用方式与快捷操作。
- 随时呼出并搜索已安装应用、已索引文件及 Windows 系统工具，可在 **设置 → 启动台** 自定义快捷键、显示位置与搜索范围。

**预览与快速预览**
- 可调节宽度的预览窗格（分栏模式下照常显示）与 `Space` 快速预览：支持主流图片与 SVG、PDF、Word/Excel/PowerPoint、语法高亮代码、Markdown、常见压缩包、`.gz` 与文件夹，亦可接入外部预览工具（如 QuickLook）。

**搜索与中文拼音 / 双拼**
- 输入即搜，可在当前目录、子目录或全盘之间即时切换；支持内容全文检索（含 PDF 与 Office 文本）及 `+`、`-`、`""` 等正则/精确过滤规则。
- 内置中文全拼与首字母索引，并在 **设置 → 搜索 → 拼音方案** 提供多种常用双拼布局切换。

**增强型批量重命名与文件引擎**
- 内置**批量重命名**支持文本查找替换、忽略原文件名的纯序号按序重命名，以及添加日期时间与照片 EXIF 元数据并选择多种格式。
- 自研异步文件队列，支持进度卡片、暂停/继续、撤销与重做、复制后校验、外部复制器对接（如 TeraCopy）、移至新文件夹以及右键拖放菜单。
- 自带属性窗口（`Alt+Enter`）依托索引或 MFT 秒算目录与整盘空间占用，支持 SHA-256 校验与解除文件封锁。

**Chrome 风格收藏夹管理**
- **设置 → 收藏** 参考浏览器书签管理器设计：支持全局筛选收藏项、在平铺/固定/自定义分组间自由移动、排序与重命名、按**用户自定义分组**设置文件夹颜色（默认收藏夹保持系统风格），以及 JSON 一键导入与导出。

**网络位置、压缩包与原生 Windows 集成**
- 支持网络共享（断网保留上次缓存视图、`\\服务器` 自动列共享）、SFTP 与 WebDAV（支持别名）、OneDrive 同步角标与零下载预检、MTP 手机设备只读浏览。
- 支持 `.zip`、加密 `.7z`、`.tar`（`.gz`/`.xz`/`.bz2`/`.zst`）及 `.rar` 预览解压，以及 `.zip` 创建。
- **更多贴心细节**：启动时自动缓存 Windows 资源管理器右键「新建」菜单项；根据系统区域与 ISO 8601 扩展短/长日期时间显示；可选始终以 KB 显示文件大小；完整支持 Narrator/NVDA 屏幕阅读器；提供 **9 种界面语言**（简体中文、繁體中文、English、日本語、Deutsch、Español、Português (Brasil)、Français、Русский）。

## 性能对比

<p align="center"><img src=".github/assets/responsive.gif" alt="Iris 打开十万级文件夹并流畅滚动排序"></p>

<p align="center"><img src=".github/assets/search-compare.gif" alt="在资源管理器、Files 与 Iris 中全盘搜索对比（3 倍速）"></p>

<p align="center"><img src=".github/assets/delete-compare.gif" alt="两万个文件（2.48 GB）移入回收站耗时对比：Iris 0.2 秒 vs 资源管理器 47.3 秒"></p>

| 测试项 | Iris（Arke 引擎） | 对照基准 |
| --- | --- | --- |
| 从零建立全盘索引（约 400 万文件） | 约 10 秒，常驻约 130 MB 内存 | Everything 1.4.1：21 秒，约 400 MB |
| 全盘 `C:\` 搜索单个文件 | 边输边出结果 | Files 4.3：约 26 秒 · 资源管理器：30 秒无结果\* |
| 打开 10 万文件目录 | 约 0.7 秒，128 MB | File Pilot 0.8.5：1.0–1.4 秒，563 MB · 资源管理器：2–3 秒 |
| 将 2 万文件（2.48 GB）移入回收站 | 0.2 秒 | Windows 资源管理器：47.3 秒 |

\* 测试文件位于 Windows Search 未建立索引的路径；若位于已索引目录内，资源管理器会快很多。

<details>
<summary>测试环境说明（来自上游 Arke 引擎实测基准）</summary>

测试平台：Intel i9-13900、64 GB 内存、Samsung 990 PRO NVMe、Windows 11（build 26200），开启实时杀毒且处于热缓存状态。可在本地运行 `iris.exe --bench index` 实测索引性能，计时日志写入 `%LOCALAPPDATA%\Iris\iris.log`。

</details>

## 安装与便携模式

前往 [Releases](https://github.com/Nyapurasu/Iris/releases) 下载（便携版与安装版主程序完全一致；标准模式配置位于 `%APPDATA%\Iris`，缓存与插件位于 `%LOCALAPPDATA%\Iris`）：

- **便携单文件版** `iris-<版本>.exe`（ARM64 请下载 `iris-<版本>-arm64.exe`）：开箱即用。在 `iris.exe` 同目录放置一个空的 `portable.txt`，即可启用严格便携模式并将所有数据写入同目录 `data\` 文件夹。
- **安装版** `iris-<版本>-setup.exe`（ARM64 为 `iris-<版本>-arm64-setup.exe`）：默认仅安装给当前用户（无需管理员权限），也支持安装到所有用户的 `Program Files` 并注册开始菜单与系统卸载入口。
- **应用内自动更新**：Release 构建默认从 [Nyapurasu/Iris](https://github.com/Nyapurasu/Iris/releases) 检查新版，并严格使用内置 Minisign 公钥（`update_sig.rs`）验签安装包与更新日志。

<details>
<summary><b>可选后台搜索服务</b></summary>

在 **设置 → 搜索 → 实时更新（后台服务）** 中可按需安装轻量 Windows 服务（需 UAC 授权）。该服务仅读取 NTFS 主文件表（MFT）与 USN 变更日志，绝不读取文件内容，可随时在同一开关关闭并卸载。

</details>

## 搜索语法

按下 `Ctrl+F`（当前目录）、`Ctrl+Shift+F`（含子目录）或 `Ctrl+K`（整台电脑）打开搜索，支持 `+`、`-`、`""` 等正则/精确语法、中文全拼/双拼以及下列筛选前缀：

| 筛选前缀 | 示例 | 说明 |
| --- | --- | --- |
| `type:` | `type:image;video`、`type:folder` | 按类别筛选：文件夹、文档、图片、音频、视频、压缩包、代码、应用 |
| `ext:` 或 `*.` | `ext:pdf;docx`、`*.png` | 按扩展名筛选 |
| `size:` | `size:>10mb`、`size:1mb..10mb`、`size:large` | 按体积筛选（支持 `empty`、`tiny`、`small`、`medium`、`large`、`huge`、`gigantic`） |
| `dm:` | `dm:今天`、`dm:7d`、`dm:2026-12` | 按修改日期关键词、相对天数或 ISO 日期筛选 |
| `file:` / `folder:` | `folder: 照片` | 仅匹配文件或仅匹配文件夹 |
| `目录\文件名` | `docs\report` | 在名称匹配 `docs` 的文件夹下查找 |
| `content:` | `content:"截止日期"` | 搜索文件内容，支持 PDF 与 Office 文档（当前目录与子目录） |

## 外部集成接口（Integration API v1）

ALTRun、Listary、AutoHotkey 与 PowerShell 等外部工具可通过统一的 **本机只读安全** JSON v1 接口读取 Iris 当前视图并触发导航或界面命令（修改/删除文件的操作如 `delete`、`paste`、`copy_to_peer`、`undo` 一律禁止并返回 `not_allowed`）。完整规范见 [docs/integration.md](docs/integration.md)。

### 两条调用通道

1. **命令行与标准输入（`iris.exe --api`）**：
   ```powershell
   [Console]::OutputEncoding = [Text.Encoding]::UTF8
   # 查询所有窗口、标签、分栏及选中项（仅需目录路径时可传 "selection":false）
   $state = .\iris.exe --api '{"v":1,"cmd":"state"}' | ConvertFrom-Json
   $state.windows.tabs.panes.location | Where-Object kind -eq 'folder' | Select-Object -ExpandProperty path

   # 通过标准输入传入（避免引号转义问题）
   '{"v":1,"cmd":"open","path":"D:\\Work","new_tab":true,"select":["report.docx"]}' | .\iris.exe --api -
   ```
   常规命令行亦支持 `iris.exe "D:\Folder"` 与 `iris.exe --search "关键词"`。

2. **`WM_COPYDATA` 窗口消息（毫秒级低延迟响应）**：
   - 目标窗口类名为 `ArkeWindow`（兼容现有 Arke 生态；弹窗使用 `ArkeWindow.Popup`），按 Windows Z-order 排列，最前方的即最近使用窗口。
   - 使用 `SendMessageTimeoutW`（建议搭配 `SMTO_ABORTIFHUNG`）发送 `WM_COPYDATA`（`0x004A`），其中 `wParam = 调用方窗口句柄`、`dwData = 0x454B5241`（`"ARKE"`）、数据为 UTF-8 JSON；Iris 处理时会同步向 `wParam` 回传 `WM_COPYDATA` 回复。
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

| `cmd` | 参数 | 行为说明 |
| --- | --- | --- |
| `state` | `selection`（布尔，默认 `true`） | 返回窗口、标签、分栏、`location`（`folder`/`remote`/`search`/`home`/`recycle_bin`/`other`）及选中项。 |
| `open` | `path`（必填）、`new_tab`、`select`（数组） | 在活动分栏或新标签打开目录（若传文件路径则定位该文件）并置前窗口。 |
| `run` | `id`（命令面板命令 ID） | 在活动分栏执行允许的界面命令，接受时返回 `{"v":1,"ok":true}`。 |
| `commands` | 无 | 返回当前界面语言下可供 `run` 调用的 `{ "id", "name" }` 列表。 |

## 插件系统（API v1）

Iris 默认启用沙箱化 **API v1 插件宿主**（**设置 → 插件**），支持原生可执行文件与 WebAssembly 两种运行时，提供基于 SHA-256 修订绑定的一次性权限审阅、版本升级、一键回滚与卸载。协议详情见 [docs/plugins.md](docs/plugins.md) 与 SDK [crates/plugin-api](crates/plugin-api)。

- **双沙箱运行时**：
  - **原生插件（`runtime: "native"`）**：静态链接 `.exe`（`x86_64` / `aarch64`），强制运行于受限 Windows **AppContainer** 与作业配额内（128 MiB 内存、20% CPU、单事件 5 秒超时），使用 `iris_plugin_api::process` 通过 `stdin`/`stdout` 小端 `u32` 长度帧通信。
  - **WebAssembly（`runtime: "wasm"`）**：`wasm32-unknown-unknown` `.wasm` 模块（上限 1 MiB，8 MiB 线性内存，Wasmi 指令计量），导出 `memory`、`arke_plugin_alloc_v1`、`arke_plugin_event_v1`、`arke_plugin_free_v1` 并导入 `arke.request`。
- **打包安装与开发者示例**：将 `plugin.json` 与入口文件放入无密码 `.zip` 根目录即可通过 **设置 → 插件 → 安装** 部署到 `%LOCALAPPDATA%\Iris\plugins\<id>`。仓库内的 [examples/batch-rename](examples/batch-rename/README.md)（Wasm 实时预览表单）与 [examples/launcher](examples/launcher/README.md)（原生启动器 SDK 示例）可供插件开发者参考（**日常使用无需安装——Iris 主程序已原生内置批量重命名与全局启动台**）。

## 常用快捷键

<details>
<summary>核心快捷键列表（均可在 设置 → 键盘快捷键 中自定义）</summary>

| 快捷键 | 功能 |
| --- | --- |
| `Alt+Space` | 呼出原生内置全局启动台 |
| `Ctrl+T` | 转到文件夹（Omnibox：最近访问、已开标签与路径直达） |
| `Ctrl+Shift+P` | 命令面板（检索并执行任意命令） |
| `Ctrl+N` / `Ctrl+W` / `Ctrl+Shift+T` | 新建窗口 / 关闭标签或当前分栏 / 恢复关闭的标签 |
| `Ctrl+Shift+S` / `Ctrl+Shift+D` | 双栏同步浏览 / 比较此文件夹 |
| `Tab` / `Alt+C` / `Alt+M` | 切换分栏 / 复制到另一侧 / 移动到另一侧 |
| `Ctrl+F` / `Ctrl+Shift+F` / `Ctrl+K` | 搜索当前目录 / 含子目录 / 整台电脑 |
| `Space` | 快速预览（Quick Look） |
| `F2` | 重命名 / 多选批量重命名 |
| `Alt+Enter` | 属性窗口（目录占用统计与 SHA-256） |
| `Ctrl+Shift+N` | 新建文件夹 |
| `Ctrl+Z` / `Ctrl+Y` | 撤销 / 重做文件操作 |
| `Ctrl+H` / `Ctrl+,` | 显示隐藏文件 / 打开设置 |

</details>

完整键位列表见 [docs/keyboard.md](docs/keyboard.md)。

## 常见问题

<details>
<summary><b>AGPL-3.0 协议会影响日常家用或公司内部使用吗？</b></summary>

不会。仅当你对外分发修改后的 Iris 或通过网络服务向他人提供时才需要遵循开源义务；个人使用与企业内部部署均无额外要求。

</details>

<details>
<summary><b>如何彻底卸载？</b></summary>

前往 **设置 → 关于 → 从此电脑移除 Iris**（或在命令行运行 `iris.exe --uninstall`，支持 `--keep-settings`、`--quiet`），会自动清理注册表项、搜索服务、缓存并可选保留配置文件；安装版也可直接在 Windows「设置 › 应用」中卸载。

</details>

<details>
<summary><b>为什么首次打开时 Windows SmartScreen 可能会弹出提示？</b></summary>

由于个人开源发布暂未购买商业代码签名证书，新构建的二进制文件需要积累信誉度。每个版本均提供 `.sha256` 校验码与 Minisign `.minisig` 签名（应用内自动更新会强制验签），您也可以随时根据下文指南从源码自行编译。

</details>

<details>
<summary><b>会支持 Linux 或 macOS 吗？</b></summary>

暂未规划。虽然 `crates/core` 大体保持跨平台，但 Iris 的高速 NTFS 索引、Windows Shell 集成与 AppContainer 插件沙箱高度依赖 Windows 原生 API。

</details>

## 从源码构建

需要 Windows 10 或 11、Visual Studio（**使用 C++ 的桌面开发** 与 Windows SDK；如找不到 `fxc.exe` 可设置 `GPUI_FXC_PATH`）以及 [rust-toolchain.toml](rust-toolchain.toml) 指定的 Rust `1.100.0` 工具链：

```powershell
cargo build --locked --profile release-fast -p iris-app
.\target\release-fast\iris.exe
```

- 构建完整 LTO 优化发行版：`cargo build --locked --profile release -p iris-app --bin iris`
- 仅构建文件管理器与原生启动台（不含插件宿主）：追加 `--no-default-features`
- 运行测试套件：`cargo nextest run --locked --workspace`（或 `cargo test --locked --workspace`）

| Crate | 职责说明 |
| --- | --- |
| `crates/core` | 与平台无关的列目录、排序、筛选、搜索、拼音与索引核心引擎 |
| `crates/formats` | Office、Markdown、EXIF、PDF、编码识别与语法高亮解析 |
| `crates/app` | GPUI 界面、内置全局启动台、插件宿主运行时与设置中心 |
| `crates/platform` | 系统适配层：文件队列、Windows Shell 菜单、磁盘管理与极速回收站 |
| `crates/ui` | 主题系统与 GPUI 基础 UI 组件库 |
| `crates/indexd` | 可选后台索引服务（直读 NTFS MFT 与 USN 变更日志） |
| `crates/plugin-api` | 插件 API v1 类型定义与子进程传输 SDK（`iris-plugin-api`） |
| `crates/remote` | 网络共享、SFTP 与 WebDAV 客户端 |
| `crates/notes` | 变更集与更新日志解析器（供「新功能」页与 `xtask` 共用） |
| `tools/xtask` | 发版构建、许可证生成、Minisign 签名与 `app.yml` 多语言工具 |

## 隐私、致谢与开源协议

Iris **绝不收集或上传遥测数据**。程序仅在打开用户主动访问的网络共享/SFTP/WebDAV，或向 GitHub Releases 检查更新（可在 **设置 → 关于 → 更新** 关闭或配置自定义镜像/代理线路，且强制经过 Minisign 公钥验签）时发生网络通信。

**致谢**：本项目基于 [Koimsurai/Arke](https://github.com/Koimsurai/Arke)、[Nyapurasu/Arke-Plugin-Host](https://github.com/Nyapurasu/Arke-Plugin-Host/tree/source/upstream-main) 与 [Arke 启动台分支](https://github.com/Nyapurasu/Arke/tree/b452b238141b8e242d93280a5df9a1b45b246a71) 开发与整合，图形底座采用 Zed 的 [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui)。

**开源协议**：**[AGPL-3.0](LICENSE)**。第三方声明与依赖许可详见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) 与 [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md)。

<p align="center"><img src="crates/app/assets/brand/iris-96.png" width="96" alt="Iris 标志"></p>

<h1 align="center">Iris</h1>

<p align="center"><b>开源的 Windows 文件管理器。</b><br>
鼠标悬停在标签上就能看文件列表，选中文件按空格即可预览，也能在地址栏按文件类型筛选搜索结果。基于 Rust 与 GPUI 构建。<br>
<sub>本项目受到 <a href="https://github.com/Koimsurai/Arke">Arke</a>、<a href="https://www.voidtools.com/">Everything</a> 与 <a href="https://github.com/Flow-Launcher/Flow.Launcher">Flow Launcher</a> 的启发。</sub></p>

<p align="center">
  <a href="https://github.com/Nyapurasu/Iris/releases/latest"><img src="https://img.shields.io/github/v/release/Nyapurasu/Iris?label=download" alt="最新版本"></a>
  <a href="https://github.com/Nyapurasu/Iris/actions/workflows/ci.yml"><img src="https://github.com/Nyapurasu/Iris/actions/workflows/ci.yml/badge.svg?branch=main&amp;event=push" alt="CI"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4" alt="Windows 10 与 11">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue" alt="AGPL-3.0"></a>
</p>

<p align="center"><a href="README.md">English</a> · <b>简体中文</b> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.de.md">Deutsch</a> · <a href="README.es.md">Español</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.fr.md">Français</a> · <a href="README.ru.md">Русский</a></p>

<p align="center"><a href="https://github.com/Nyapurasu/Iris/releases/latest"><strong>下载便携版或安装版</strong></a> · 支持 x64 和 ARM64</p>

<p align="center"><img src=".github/assets/icons-light.png" alt="Iris 浅色主题图标视图与磨砂透明侧边栏及右侧预览窗格"></p>

## 为什么选择 Iris

**一体化桌面效率体验。** 将高频文件浏览、原生 `Alt+Space` 全局启动台、双栏对比与沙箱化 API v1 插件宿主无缝融合在同一款轻量化原生应用中，无需东拼西凑多个后台工具，界面与快捷键浑然一体。

**专为高效搜索与中文工作流打造。** 依托本地 NTFS 索引（可选后台读取 MFT 与 USN 变更日志），原生提供中文全拼/首字母及双拼方案搜索，支持 `+`、`-`、`""` 等常见正则/精确规则，并在启动台右侧直接提供视频、图片与文档实时预览。

**顺手的手势、框选与多标签交互。** 同一设置页统一管理按住鼠标右键滑动手势（支持轨迹指示 HUD 与跳转到指定文件夹等动作）和精确触控板双指滑动；左键点击未选中文件直接拉出框选框，搭配竖向固定标签与双栏分栏（支持预览窗格与右下角对比结果通知）。

**更强的批量改名与书签整理。** 增强型批量重命名同时支持查找替换与忽略原文件名的纯序号按序重命名，提供丰富的 ISO 8601 日期时间格式与照片 EXIF 元数据占位符；收藏夹管理页与主页支持自定义分组，并可为每个用户分组设置专属文件夹颜色。

**优雅原生，干净克制。** 借助 Rust 与 GPUI 硬件加速实现流畅动效，提供浅色/深色/深灰主题与 Mica 透明材质，启动时缓存 Windows 系统「新建」菜单项，支持 9 国界面语言、零遥测、`portable.txt` 便携模式与 Minisign 签名验证的自动更新。

如果 Iris 对你有帮助，欢迎到 GitHub 点个 ⭐，让更多人看到它。

## 功能亮点

<table>
  <tr>
    <td width="50%"><img src=".github/assets/launcher-application.png" alt="Iris 原生全局启动台搜索应用程序并支持 Alt+1 到 Alt+8 快捷启动"></td>
    <td width="50%"><img src=".github/assets/launcher-file.png" alt="Iris 原生全局启动台搜索磁盘文件并即时预览视频媒体与详情"></td>
  </tr>
  <tr>
    <td colspan="2"><b>原生内置全局启动台（`Alt+Space`）：</b> 无需安装任何插件，随时毫秒级检索已安装应用与本地已索引文件；支持 `Alt+1`–`Alt+8` 快捷键秒开、方向键切换，并可在右侧直接实时预览视频、图片与文档及文件体积和时间戳。</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/batch%20rename.png" alt="Iris 批量重命名窗口：查找替换/纯序号模式、日期时间、EXIF 元数据与前后对比预览"></td>
    <td width="50%"><img src=".github/assets/%E6%94%B6%E8%97%8F%E5%88%86%E7%BB%84.png" alt="Iris 主页展示自定义彩色收藏夹分组与磁盘信息卡片"></td>
  </tr>
  <tr>
    <td><b>增强型批量重命名（`F2`）：</b> 兼顾查找替换与忽略原名纯序号重命名，一键插入 ISO 8601 日期时间、相机/镜头/分辨率等照片 EXIF 元数据，实时预览重命名结果。</td>
    <td><b>自定义收藏夹与分组配色：</b> 主页与侧边栏同步展示自定义收藏分组，每个用户分组可指定专属文件夹颜色，并支持在设置页自由排序、重命名与 JSON 导入导出。</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/context-menu.png" alt="Iris 深色主题详细信息视图、多选汇总窗格与快捷右键菜单"></td>
    <td width="50%"><img src=".github/assets/quick%20look.png" alt="Iris Quick Look 快速预览悬浮窗口：高分辨率图像预览、右侧同目录文件列表与缩放指示"></td>
  </tr>
  <tr>
    <td><b>快捷右键菜单与多选统计 · 深色主题：</b> 顶部集成剪切/复制/批量重命名/删除快捷栏，启动时自动整合 Windows「新建」菜单项，右侧窗格汇总选中文件夹大小与文件类型。</td>
    <td><b>空格即开 Quick Look 快速预览：</b> 按 `Space` 悬浮高清预览图片、PDF、Office 文档与代码，右侧附同级文件列表支持 `↑`/`↓` 切换、缩放查看与 `Enter` 直接打开。</td>
  </tr>
</table>

### 动态交互演示

<p align="center"><b>即时检索与实时预览</b></p>

https://github.com/user-attachments/assets/a4744555-c2d2-426f-826d-1d9b57bd9532

<p align="center"><b>鼠标右键手势与可视化指示 HUD</b></p>

https://github.com/user-attachments/assets/ef24acb2-3e97-4a6d-99d9-11655f9df045

**浏览、框选与手势交互**
- 提供详细信息（支持就地展开目录、多列排序、调整列序、显示链接目标与分组折叠）、图标（`Ctrl+滚轮` 自由缩放至 256 px）与分栏三种视图，每个文件夹独立记住自己的布局和排序。
- **贴合 Windows 资源管理器的框选体验**：左键按下**未选中**项直接拖动即可拉出选择框，按下**已选中**项再拖动触发文件拖拽；关闭鼠标手势时支持按住右键拖动框选，开启手势时右键滑动专注于触发手势动作。
- **设置 → 手势 统一管理**：在同一设置页自定义**按住右键滑动的鼠标手势**（带屏幕视觉标记 HUD，支持后退、前进、上层、刷新以及跳转到指定文件夹等自定义操作）与**触控板双指滑动手势**（支持反转滑动方向）。
- 竖向固定标签页与工作区保存，支持分栏浏览（保留预览窗格，文件夹对比结果通过右下角通知展示）、折叠侧边栏（`Ctrl+B`）、`80%`–`150%` 界面缩放与命令面板（`Ctrl+Shift+P`）。

**原生全局启动台（`Alt+Space`）**
- 原生集成于 Iris 主程序内（无需额外插件），关闭文件窗口常驻后台托盘时依然可呼出，在带动画的新手引导中亦会引导配置使用方式；可在 **设置 → 启动台** 自定义快捷键、显示位置与检索范围。

**搜索、拼音与双拼索引**
- 即打即搜当前文件夹、子目录或整台电脑，支持模糊匹配、PDF/Office 文件文本搜索，以及 `+`、`-`、`""` 等正则/精确匹配规则。
- 内置中文全拼与首字母索引，可在 **设置 → 搜索 → 拼音方案** 切换常用双拼布局。

**高效文件引擎、属性与 Windows 集成**
- 异步磁盘操作队列支持进度卡片、暂停/继续、撤销/重做、复制后校验与「移至新文件夹」；自带属性窗口（`Alt+Enter`）支持目录空间分布统计与 SHA-256 校验。
- 启动时缓存 Windows 资源管理器右键「新建」子菜单项；根据系统区域设置自动适配短/长日期与扩展 ISO 8601 格式；支持可选始终以 KB 显示文件大小；第三方右键菜单扩展隔离于独立进程运行，完整支持 Narrator / NVDA 读屏，提供 **9 种界面语言**（简体中文、繁體中文、English、日本語、Deutsch、Español、Português (Brasil)、Français、Русский）。

## 安装与便携模式

前往 [Releases](https://github.com/Nyapurasu/Iris/releases/latest) 下载（便携版与安装版功能完全一致；标准模式配置保存在 `%APPDATA%\Iris`，缓存、索引与插件保存在 `%LOCALAPPDATA%\Iris`）：

- **便携单文件版** `iris-<版本>.exe`（ARM64 请选 `iris-<版本>-arm64.exe`）：无需安装，随处可运行。在 `iris.exe` 同级目录放置空的 `portable.txt` 即可启用严格便携模式，所有数据保存在同目录 `data\` 文件夹中。
- **安装版** `iris-<版本>-setup.exe`（ARM64 为 `iris-<版本>-arm64-setup.exe`）：默认安装至当前用户（无需管理员权限），也支持安装到所有用户的 `Program Files` 并注册开始菜单与系统卸载入口。
- **应用内自动更新**：Release 构建默认从 [Nyapurasu/Iris](https://github.com/Nyapurasu/Iris/releases) 检查新版，并严格使用内置 Minisign 公钥（`update_sig.rs`）验签安装包与更新日志。

<details>
<summary><b>可选后台搜索服务</b></summary>

在 **设置 → 搜索 → 实时更新（后台服务）** 中可按需安装轻量 Windows 服务（需管理员授权）。该服务仅读取 NTFS 主文件表（MFT）与 USN 变更日志，绝不读取文件内容，可随时在同一开关关闭并卸载。

</details>

## 搜索语法

按下 `Ctrl+F`（当前目录）、`Ctrl+Shift+F`（含子目录）或 `Ctrl+K`（整台电脑）开始搜索，支持 `+`、`-`、`""` 等正则/精确匹配语法、中文全拼/双拼及以下前缀过滤：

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

ALTRun、Listary、AutoHotkey 与 PowerShell 等外部工具可通过统一的 **本机只读安全** JSON v1 接口读取 Iris 当前视图并触发导航或界面命令（修改或删除文件的命令如 `delete`、`paste`、`copy_to_peer`、`undo` 一律禁止并返回 `not_allowed`）。完整规范详见 [docs/integration.md](docs/integration.md)。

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

2. **`WM_COPYDATA` 窗口消息（低延迟进程间通信）**：
   - 目标窗口类名为 `ArkeWindow`（最前方的窗口即最近使用窗口；弹窗使用 `ArkeWindow.Popup`）。
   - 使用 `SendMessageTimeoutW`（建议搭配 `SMTO_ABORTIFHUNG`）发送 `WM_COPYDATA`（`0x004A`），`wParam = 调用方窗口句柄`、`dwData = 0x454B5241`（`"ARKE"`）、内容为 UTF-8 JSON；Iris 会同步向 `wParam` 回传 `WM_COPYDATA` 响应。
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

Iris 默认启用沙箱化 **API v1 插件宿主**（**设置 → 插件**），支持原生可执行文件与 WebAssembly 两种隔离运行时，提供基于 SHA-256 修订绑定的一次性权限审核、升级与回滚。完整协议与开发者 SDK 见 [docs/plugins.md](docs/plugins.md) 与 [crates/plugin-api](crates/plugin-api)。

- **双沙箱运行时**：
  - **原生插件（`runtime: "native"`）**：静态 `.exe`（`x86_64` / `aarch64`），强制运行于受限 Windows **AppContainer** 与作业限额内（128 MiB 提交内存、20% CPU、单事件 5 秒超时），通过 `iris_plugin_api::process` 使用 `stdin`/`stdout` 小端 `u32` 长度帧通信。
  - **WebAssembly（`runtime: "wasm"`）**：`wasm32-unknown-unknown` `.wasm` 模块（上限 1 MiB，8 MiB 线性内存，Wasmi 指令计量），导出 `memory`、`arke_plugin_alloc_v1`、`arke_plugin_event_v1`、`arke_plugin_free_v1` 并导入 `arke.request`。
- **打包安装与权限控制**：将 `plugin.json` 与入口文件置于无密码 `.zip` 根目录后可在 **设置 → 插件 → 安装** 部署至 `%LOCALAPPDATA%\Iris\plugins\<id>`。所有权限（`selection`、`workspace_state`、`search`、`file_media`、`file_rename`/`copy`/`move`、`file_read`/`export`、`open_view`、`open_popup`、`global_shortcut`、`show_confirmation`、`prompt_text`、`show_notification`、`get_state`/`set_state`）均经用户一次性授权并与版本哈希绑定。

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
| `crates/app` | GPUI 界面、原生全局启动台、插件宿主运行时与设置中心 |
| `crates/platform` | 系统适配层：文件队列、Windows Shell 菜单、磁盘管理与极速回收站 |
| `crates/ui` | 主题系统与 GPUI 基础 UI 组件库 |
| `crates/indexd` | 可选后台索引服务（直读 NTFS MFT 与 USN 变更日志） |
| `crates/plugin-api` | 插件 API v1 类型定义与子进程传输 SDK（`iris-plugin-api`） |
| `crates/remote` | 网络共享、SFTP 与 WebDAV 客户端 |
| `crates/notes` | 变更集与更新日志解析器（供「新功能」页与 `xtask` 共用） |
| `tools/xtask` | 发版构建、许可证生成、Minisign 签名与 `app.yml` 多语言工具 |

## 隐私、致谢与开源协议

Iris **绝不收集或上传遥测数据**。程序仅在打开用户主动访问的网络共享/SFTP/WebDAV，或向 GitHub Releases 检查更新（启用自动更新时每次启动检查，可在 **设置 → 关于 → 更新** 关闭或配置自定义镜像/代理线路，且强制经过 Minisign 公钥验签）时发生网络通信。

**名字由来**：Iris 源自希腊神话——她是 Arke 的双胞胎姐妹，两人皆为长着翅膀的信使。

**致谢**：本项目基于并感谢开源项目 [Arke](https://github.com/Koimsurai/Arke)。

**开源协议**：**[AGPL-3.0](LICENSE)**。第三方声明与依赖许可详见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) 与 [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md)。

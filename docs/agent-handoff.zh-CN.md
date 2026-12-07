# Iris 开发交接

更新于 2026-12-06。最近改动包括竖向标签工具栏的预览和分屏点击、Iris 品牌图标及「关于」链接、收起态标签动效。此前已调整下拉菜单淡入淡出、横向标签等距排版和启动台亚克力。

## 工作区与交付物

- 工作区为 `C:\Iris project`，当前分支为 `main`，已提交的 HEAD 为 `377e1f2`。工作区保留了多轮未提交改动，也含未跟踪源码、补丁和 changeset。先检查 `git status --short --branch` 和目标文件的差异，再继续编辑。若另开 worktree，需先明确如何携带这批改动。
- 本轮 Windows Debug 交付目录为 `C:\Iris project\target\iris-brand-toolbar-debug\debug`，程序名为 `iris.exe`。常规 `target/debug/iris.exe` 被占用时，使用独立目标目录重编译。仓库固定 Rust `1.100.0` 和 Windows MSVC 工具链，应用包为 `iris-app`。
- Git 远端 `upstream` 指向 [Koimsurai/Arke](https://github.com/Koimsurai/Arke)。此前讨论过 0.11.2 的合并候选。本轮交付以当前 Iris 工作区为基准，涉及上游移植时先核对已有实现和当前改动。
- 用户可见品牌为 Iris，配置常规入口为 `%APPDATA%\Iris\settings.json`。旧键兼容集中在 [settings.rs](../crates/app/src/settings.rs)。调整设置时同步检查 [设置行和分组](../crates/app/src/workspace/settings_panel/rows.rs)。当前语言为 `en`、`zh-CN`、`zh-TW`、`ja`、`de`、`es`、`pt-BR`，应用文案位于 [app.yml](../crates/app/locales/app.yml)。用户可见改动随 changeset 提交。

## 最近改动

| 模块 | 当前实现与入口 |
| --- | --- |
| 竖向工具栏与品牌 | [Toggle](../crates/ui/src/components/toggle.rs) 为可用的预览、分屏等开关声明客户区命中，点击可穿过顶栏的拖窗兜底。新 [品牌源图](../crates/app/assets/brand/iris-source.png) 来自用户附件，`cargo +1.100.0 run --offline -p genicon` 可重建 EXE、关于和安装器资源。[About](../crates/app/src/workspace/settings_panel/about.rs) 的源代码及星标入口使用 [Iris 仓库地址常量](../crates/app/src/build_info.rs)，仍在授权行注明基于 Arke。 |
| 下拉菜单 | 用户先后反馈展开动画卡顿、背景先出现而文字后出现。最终方案是约 120 ms 淡入淡出，配合约 4 个逻辑像素的垂直位移，方向随弹窗位置改变。原生设置下拉和面包屑菜单由 [popup.rs](../crates/ui/src/popup.rs) 管理，先在隐藏窗口中完成定位、绘制和首帧提交，再显示窗口。Windows 后端在 [directx_renderer.rs](../third_party/gpui-pre-windows/src/directx_renderer.rs) 调整已绘制画面的透明度和位移，动画期间只请求必要的帧。应用内筛选、视图和排序弹层复用 [motion.rs](../crates/ui/src/motion.rs) 的 `dropdown_enter` 和 `dropdown_exit`。点位锚定的右键菜单沿用自己的动画。 |
| 原生亚克力下拉 | DWM 的模糊层在 DirectComposition 场景后方。当前实现在淡入完成时恢复原生模糊，淡出开始时清除模糊，避免单独露出背景。稳定态继续显示真实亚克力。关闭 Iris 动画后直接显示最终态。相关 GPUI 补丁是 [首帧提交](../third_party/patches/gpui-pre/0019-present-prepared-popup.patch) 和 [弹窗画面动效](../third_party/patches/gpui-pre-windows/0018-popup-fade-visual.patch)。更新 vendored GPUI 时同步核对补丁，入口见 [第三方说明](../third_party/README.md)。 |
| 横向标签与顶栏 | [render.rs](../crates/app/src/workspace/render.rs) 和 [theme.rs](../crates/ui/src/theme.rs) 共用 `horizontal_caption_inset()`。在 100% 界面比例下，普通标签上缘距窗口顶端 6 个逻辑像素，标签下缘距地址栏上缘也是 6 个。横向普通、固定和分屏标签共用高度。新标签按钮、工作区入口、侧栏开关和窗口控制图标沿标签中心线排列。[窗控按钮](../crates/app/src/explorer/view/buttons.rs) 保留整行矩形点击区和原生命中。横向模式地址栏所在行禁止拖窗，竖向模式继续允许拖动顶行空白及禁用按钮区域。 |
| 全高侧栏 | [sidebar.rs](../crates/app/src/workspace/sidebar.rs)、[rail.rs](../crates/app/src/workspace/rail.rs)、[home_page.rs](../crates/app/src/workspace/home_page.rs)、[fusion.rs](../crates/app/src/workspace/sidebar/fusion.rs)。固定与悬停浮层复用完整侧栏。横向模式下，展开态的主页行与收起态的主页图标都按地址栏中心线对齐。竖向标签列表的「+」紧跟最后一个标签，工作区入口固定在底部。手动展开、收起和悬停转停靠沿用宽度过渡。 |
| 启动台 | 默认 `Alt+Space`，入口位于 [launcher.rs](../crates/app/src/launcher.rs)。启动台及应用排除选择器通过 [look.rs](../crates/app/src/workspace/look.rs) 应用外观设置。亚克力借助弹窗模糊与主题前景、底色显示，启动台原有预览仍在 [launcher/view.rs](../crates/app/src/launcher/view.rs) 和 [launcher/visuals.rs](../crates/app/src/launcher/visuals.rs)。 |
| Windows 图标 | [media.rs](../crates/app/src/media.rs) 管理按扩展名、物理尺寸档位和 DPI 的类型缓存，以及独立的路径缓存。后台请求绑定视口和缓存生命周期。文件、文件夹和磁盘优先取 Windows 资源，加载期间可显示占位，命令按钮继续使用应用的界面图标。旧 `icon_style` 字段加载时忽略。磁盘注册图标和 Google Drive 的处理位于 [platform/windows.rs](../crates/app/src/platform/windows.rs) 的 `custom_drive_icon`。驱动器图标资源缺失时回退到 Windows 图标。 |
| 标签与按钮动效 | [tabs.rs](../crates/app/src/workspace/tabs.rs)、[tab_lifecycle.rs](../crates/app/src/workspace/tab_lifecycle.rs) 用标签 ID 保留退出动画槽，关闭时立即提交真实标签和活动页，横向插值宽度，竖向列表和收起态图标列插值高度。[IconButton](../crates/ui/src/components/icon_button.rs) 复用 `InteractionInk` 的悬停及按压动画。Iris 动画默认开启，完全由外观设置中的开关控制。旧配置缺少动画字段或存为 null 时使用新默认值，显式关闭仍保留。 |

最近的用户可见记录见 [Windows 图标与启动台](../.changeset/launcher-material-dropdowns-system-icons.md)、[弹窗首帧与对齐](../.changeset/dropdown-first-frame-and-caption-alignment.md)、[淡入淡出与标签等距](../.changeset/dropdown-fade-and-even-tab-spacing.md) 和 [竖向工具栏与品牌图标](../.changeset/iris-brand-and-vertical-toolbar.md)。如果描述涉及同一功能，以最后一轮实现为准。

## 其他功能的接手入口

- **统一地址栏与搜索**：[path_bar.rs](../crates/app/src/explorer/path_bar.rs) 和 [address.rs](../crates/app/src/explorer/address.rs) 负责路径意图、收藏和回车提示。[search_draft.rs](../crates/app/src/explorer/search_draft.rs) 与 [search_dropdown.rs](../crates/app/src/explorer/search_dropdown.rs) 保留实时下拉与已提交文件区的独立状态。实时结果按当前目录、子文件夹、整台电脑排序去重，范围能否出结果取决于当前页和索引覆盖。无具体结果选中时回车提交完整查询，选中后空格调用 Quick Look。设置页使用 [设置搜索](../crates/app/src/workspace/settings_panel/search.rs)，其中有切换到文件搜索的入口。
- **文件名索引**：[设置页](../crates/app/src/workspace/settings_panel/search_page.rs)、[全局搜索](../crates/app/src/global_search.rs)、[索引服务](../crates/core/src/index_service.rs) 和 [调度](../crates/core/src/index_service/schedule.rs)。实时监视和定时扫描独立，默认实时开启并且每天 03:00 校准，错过计划补扫默认开启。固定间隔默认值 6 小时，分钟下限 5，小时下限 1。启用实时监视且手动打开自动屏蔽时才运行 [高频变更检测](../crates/core/src/index_service/hot_folders.rs)，以 10 秒分桶、阈值 256 个变更事件统计。手动解除自动屏蔽会加入允许名单。设置审查见 [设置页面审查与验收](acceptance/settings-page-audit.zh-CN.md)。
- **Quick Look 与视频**：[quick_look.rs](../crates/app/src/explorer/preview/quick_look.rs) 的右侧列表是独立浮层，采用虚拟列表，淡出时保留画面、释放交互。排查视频进度条或列表显隐时先核对该层与底部控制条的布局锚点。

## 验证与构建

在仓库根目录执行。当前环境的 Cargo 依赖已经缓存。

```powershell
cargo +1.100.0 build --offline
cargo +1.100.0 clippy --workspace --all-targets --offline -- -D warnings
cargo +1.100.0 test -p iris-ui --offline popup::tests
cargo +1.100.0 test -p iris-app --lib --offline horizontal_tabs_share_the_window_caption
cargo +1.100.0 test --workspace --offline --no-fail-fast
```

- 品牌和工具栏一轮的定向日志为 `target/iris-brand-toolbar-focused.log`，覆盖竖向工具栏客户区命中、预览及分屏切换、关于链接、横竖标签动效和退出槽清理。已核对附件 SHA-256、10 档 ICO、10 张安装器位图及 EXE 中的图标组。更早的下拉菜单一轮的日志以 `target/iris-dropdown-fade-` 开头。
- 本轮完整记录为 `target/iris-brand-toolbar-workspace-tests.log`，`iris-app` 失败 292 项、`iris-core` 4 项、`iris-indexd` 2 项、`iris-platform` 17 项。与上一份 `target/iris-launcher-material-final-workspace.log` 比较，315 项失败中有 301 项曾同名失败，另 14 项需要逐项复现和对照。本轮涉及应用、界面和图标工具的严格 Clippy 检查已通过。运行中的 Windows 测试 EXE 可能锁住链接目标，等对应进程结束或使用独立目标目录重编。

## 现场复测优先级

1. 在 Windows 11 分别打开设置的短、长下拉菜单，以及地址栏面包屑菜单。覆盖菜单向下和向上弹出、快速反复打开、Esc 和点外关闭。用浅色、深色、亚克力与动画开关交叉检查首帧文字、背景合成、动画平滑度和键盘焦点。自动测试覆盖布局及交互，实际 DWM 动效目前尚未现场目测。
2. 在 100%、125%、150% DPI 以及窄窗下检查横向标签上下留白。分别看普通标签、固定标签、分屏和多标签溢出。观察新标签、工作区、侧栏开关及右上角三枚窗控图标，确认窗口顶边依然可命中最大化和关闭，Windows 11 Snap Layouts 可用。在侧栏展开、收起和悬停时检查主页与地址栏对齐。
3. 登录并成功挂载 Google Drive 桌面版后，检查主页、侧栏和磁盘标签上的图标。此前环境能找到 Google 安装目录里的 `drive_fs.ico`，但挂载盘未就绪，实际渲染还没有确认。
4. 若需要复核交互本身，优先使用当前项目的 Debug 版和独立测试配置。完整主题、语言、高 DPI 和原生 Windows 表面的目测仍需按下一次交付范围执行。

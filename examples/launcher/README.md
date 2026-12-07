# Iris 启动台插件

启动台移植自 [Arke-with-launcher](https://github.com/Nyapurasu/Arke/tree/Arke-with-launcher)。插件包提供搜索来源、应用和系统命令匹配、结果排序、排除规则、常用度历史及设置定义。插件使用 Arke 的通用搜索弹窗、索引、应用目录、文件预览和快捷键接口。

文件和文件夹的全拼与首字母匹配由 Arke 索引完成。应用和系统项在插件进程中复用 Arke 的拼音词表和拼写生成器，自带可选的双拼匹配。开启「使用双拼」后可为应用和系统项选择方案。

默认按 `Ctrl+Alt+Space` 唤起，也可从插件的独立设置窗口打开。方向键浏览结果，Enter 打开，Shift+Enter 定位，Alt+数字打开可见项。结果菜单支持复制路径、定位和排除。电源和会话操作由宿主显示确认框。

## 构建和安装

从 Windows x64 的 Visual Studio Developer PowerShell 构建。

```powershell
cargo build --locked -p iris-app --features plugins
cargo build --locked --release -p iris-launcher-plugin
Compress-Archive -LiteralPath examples\launcher\plugin.json,target\release\iris-launcher.exe -DestinationPath target\Arke-Launcher.zip -Force
```

运行新版 `target\debug\iris.exe`，从「设置 → 插件」安装 ZIP。已有启动台时，先停用，再选择「更新插件包」。确认新版权限后选「立即重启」。设置窗口支持快捷键、主题材质、显示器、位置、时钟、预览、搜索来源和排除项。

0.3.2 需要支持分组和多语言插件清单的 Arke。0.2.0 的宿主专用设置和历史需要在新版中重新配置，手动排除的文件和文件夹设置沿用相同的键。选择「不设偏好上限」时，当前索引接口每次最多提供 1024 条候选。

## 验证

```powershell
cargo test --locked -p iris-launcher-plugin
$env:ARKE_FULL_LAUNCHER_PACKAGE = (Resolve-Path target\Arke-Launcher.zip).Path
cargo nextest run --locked -p iris-app --run-ignored ignored-only -E "test(sandboxed_launcher_supplies_popup_rows_from_hotkey)"
```

集成测试使用临时安装目录、真实 AppContainer 和模拟索引，经由快捷键的命令路径验证搜索结果、排除、预览和打开行为。

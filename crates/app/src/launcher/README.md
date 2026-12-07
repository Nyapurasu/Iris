# 内置启动器

默认按 `Alt+Space` 打开。在「设置 → 启动台」可以录制其他快捷键或恢复默认快捷键。快捷键在 Iris 运行期间生效，包括没有打开窗口的常驻状态。

- 输入应用名、文件名或 Windows 工具名进行搜索。文件结果来自「设置 → 搜索」配置的索引。
- 使用上下键选择，Enter 打开，Shift+Enter 定位，Esc 关闭。结果菜单提供复制路径和排除操作。电源和会话操作会先请求确认。
- 启动台设置支持预览、显示器、位置和搜索来源。文件名的全拼或双拼方案在「设置 → 搜索」选择。可以排除应用、文件和目录，或清除启动器的使用记录。

启动器随 Iris 编译。可用 `cargo test --locked -p iris-app launcher` 检查搜索、快捷键及设置。其源码来自 [Arke-with-launcher](https://github.com/Nyapurasu/Arke/tree/b452b238141b8e242d93280a5df9a1b45b246a71)。可安装的启动器插件使用 [独立的示例包](../../../../examples/launcher/README.md)。

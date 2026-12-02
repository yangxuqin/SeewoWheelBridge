# Changelog

## 0.1.0 - 2026-12-02

- 首次实现。
- 通过 WinEvent hook + 兜底定时器检测 `MainInkBoardWindow` 前台/焦点。
- 支持标题、类名、进程名组合匹配。
- 集成 AutoHotkey v2，常驻脚本按 `active.lock` 心跳启用/挂起滚轮热键。
- 普通滚轮映射为 `PgUp` / `PgDn`，`Ctrl/Shift/Alt + 滚轮` 放行。
- 托盘菜单：暂停、重载配置、重启 AHK、打开配置/日志、开机自启、退出。
- 单实例、日志轮转、`--diagnose` 诊断模式。
- Release 构建启用 LTO、单 codegen unit、strip。

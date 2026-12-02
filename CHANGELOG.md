# Changelog

## 0.1.2 - 2026-12-02

### 修复

- 修复退出希沃白板助手后滚轮仍被映射为 `PgUp`/`PgDn` 的问题：AHK 的 `LockFresh()` 把“锁文件不存在”当成 `-1` 秒，`age >= -4` 因此一直判定为有效。现在缺失的锁文件一律视为失效，AHK 会在 30ms 内挂起。
- `--diagnose` 在没有托盘实例时会在当前进程里启动完整桥接（AHK、锁文件、滚轮映射），所以诊断期间也能正常翻页；如果已有实例在运行，则只观察，不启动第二份 AHK。
- 新增 `bridge.pid`，诊断状态里可以直接看到主程序 PID 是否存活。

### 诊断

- `ahk.log` 的状态行改为 `activate/suspend lock=missing` 或 `lock=Ns`，能直接看出 AHK 为什么启用/挂起。

## 0.1.1 - 2026-12-02

- `--diagnose` 默认持续采样，按 Ctrl+C 结束；`--seconds N` 仍可用于定时采样。
- 诊断结束后，如果控制台是本程序新开的，会暂停等待 Enter，避免窗口一闪而过。
- 诊断输出新增锁文件心跳、bridge/AHK PID 存活状态、AHK/脚本文件年龄、匹配来源（focus-chain / visible-window）以及可见目标窗口的 owner 关系。
- AHK 脚本新增 `ahk.log`：记录 Suspend 切换、每次滚轮映射和 Send 异常。
- Rust 日志在激活/失活时记录匹配窗口、匹配来源、锁文件年龄和前台窗口。
- 修复墨迹板覆盖层只响应第一次滚轮的问题：当可见的匹配窗口与前台窗口存在 owner/父子关系时保持映射，不再因为翻页后前台切到 WPS/PPT 幻灯片窗口而挂起。诊断中匹配来源显示为 `related-visible`。

## 0.1.0 - 2026-12-02

- 首次实现。
- 通过 WinEvent hook + 兜底定时器检测 `MainInkBoardWindow` 前台/焦点。
- 支持标题、类名、进程名组合匹配。
- 集成 AutoHotkey v2，常驻脚本按 `active.lock` 心跳启用/挂起滚轮热键。
- 普通滚轮映射为 `PgUp` / `PgDn`，`Ctrl/Shift/Alt + 滚轮` 放行。
- 托盘菜单：暂停、重载配置、重启 AHK、打开配置/日志、开机自启、退出。
- 单实例、日志轮转、`--diagnose` 诊断模式。
- Release 构建启用 LTO、单 codegen unit、strip。

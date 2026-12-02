# 设计说明

## 目标

1. 当前台焦点位于希沃白板助手的 `MainInkBoardWindow` 时，把普通鼠标滚轮映射为 `PgUp` / `PgDn`。
2. 焦点离开后立即恢复普通滚轮行为，不残留全局鼠标钩子。
3. 尽量降低空闲 CPU、磁盘 I/O 和窗口切换延迟。
4. 使用 AutoHotkey v2 做按键注入，Rust 负责检测和生命周期管理。
5. 提供托盘操作、配置、日志和可诊断性。

## 非目标

- 不修改希沃白板本身，不注入 DLL，不读取白板内存。
- 不拦截 `Ctrl/Shift/Alt + 滚轮`，这些组合保持白板原生行为。
- 不保证在所有远程桌面、锁屏、session 0 或安全桌面下工作。

## 组件

```text
src/main.rs      启动参数、--diagnose、--help
src/app.rs       Win32 消息循环、托盘菜单、状态机
src/detect.rs    前台/焦点窗口识别
src/ahk.rs       AHK 进程、脚本生成、健康检查
src/tray.rs      Shell_NotifyIcon 封装
src/config.rs    配置解析、AppData 路径
src/autostart.rs HKCU Run 启动项
src/logger.rs    轻量文件日志
src/winutil.rs   Win32 小工具（窗口标题/类名/进程名/控制台/时间）
```

## 检测算法

### 为什么不能只看 `GetForegroundWindow`

WPF 的顶层窗口类名通常是自动生成的：

```text
HwndWrapper[SeewoIwbAssistant.exe;;xxxxxxxx-...]
```

而 `MainInkBoardWindow` 更可能是窗口标题（XAML `Title`）或 C# 类名，不是 Win32 类名。因此匹配必须同时考虑标题和类名。

另外，真正的键盘/鼠标焦点可能落在 WPF 的子 HWND 上，而不是顶层窗口。仅检查前台窗口会漏掉这种情况。

### 当前算法

每次重检：

1. 取 `GetForegroundWindow()`。
2. 取前台窗口线程 ID，调用 `GetGUIThreadInfo()` 得到 `hwndActive` 和 `hwndFocus`。
3. 把以下窗口作为种子：
   - 前台窗口
   - `hwndActive`
   - `hwndFocus`
4. 对每个种子加入：
   - 自身
   - `GetAncestor(GA_ROOT)`
   - `GetAncestor(GA_ROOTOWNER)`
   - `GetWindow(GW_OWNER)`
   - 通过 `GetParent()` 向上最多 12 层
5. 去重后逐个读取标题和类名。
6. 标题或类名包含配置的 `window_title` 时，再校验窗口进程名是否为 `process_name`。
7. 任一候选命中即视为目标激活。

匹配是大小写可配置的“包含”匹配，因此标题带额外后缀时也能命中。

可选后备 `match_visible_window = true`：如果严格前台/焦点检测失败，但存在一个可见、未最小化且标题/进程匹配的顶层窗口，也视为激活。用于“墨迹板覆盖层从不抢前台”的实现方式。默认关闭。

自动覆盖层后备：即使 `match_visible_window = false`，只要可见的匹配窗口与当前前台窗口存在 owner/父子关系（`GetWindow(GW_OWNER)`、`GetAncestor(GA_ROOTOWNER)`、`GetParent` 链，双向最多 24 层），也视为激活（`via=related-visible`）。希沃墨迹板通常覆盖在 WPS/PowerPoint 幻灯片上，翻页后前台窗口会切到幻灯片窗口，但墨迹板仍是它的 owner/子窗口；没有这条规则时映射会在一次翻页后被 Rust 挂起，表现为“只有第一次滚轮有效”。

### 事件驱动 + 兜底

- `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)`：前台窗口变化。
- `SetWinEventHook(EVENT_OBJECT_FOCUS)`：焦点控件变化，只接受 `OBJID_WINDOW` / `OBJID_CLIENT`。
- 两个 hook 都使用 `WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS`。
- hook 回调只做一件事：用一个 `AtomicBool` 合并事件，然后 `PostMessage(WM_APP_RECHECK)`。
- 主线程收到消息后执行完整检测。
- 1 秒 `WM_TIMER` 做兜底检测和 AHK 健康检查。

这样可以避免焦点事件风暴导致消息队列堆积，也避免在回调里做文件 I/O。

## 状态机

```text
                 焦点命中
   Inactive ─────────────────► Active
      ▲                          │
      │        焦点离开/暂停       │
      └──────────────────────────┘
```

- `Active`：写入/刷新 `active.lock`，AHK 取消挂起。
- `Inactive`：删除 `active.lock`，AHK 挂起。
- `Paused`：用户从托盘暂停；强制进入 `Inactive`，hook 回调直接忽略事件。
- `AHK error`：不改变检测状态，但托盘提示异常，并提供“重启 AutoHotkey”。

状态只在变化时写日志和更新托盘提示。

## AHK 协议

### 锁文件

```text
%LOCALAPPDATA%\SeewoWheelBridge\active.lock
```

- 目标激活时 Rust 创建文件，并每秒重写一次作为心跳。
- 目标失活、暂停、退出时删除。
- 内容为 Rust PID，便于人工排查；AHK 只关心存在性和修改时间。
- 文件不存在必须直接判定为失效。不能用一个 `-1` 之类的哨兵值参与“年龄是否在 4 秒内”的比较，否则删除锁文件后 AHK 会永远认为映射仍有效。

### 为什么用文件而不是每次启动 AHK

- AHK 启动需要几十到几百毫秒，频繁焦点切换会造成明显延迟和进程抖动。
- 常驻 AHK 通过 `Suspend` 开关热键，切换只需下一次 30ms 轮询。
- 文件轮询实现简单，跨 AHK v1/v2 兼容，且不需要命名管道/窗口消息协议。

### 脚本生命周期

Rust：

1. 启动时定位 AHK v2。
2. 生成 `wheel.ahk`，把锁路径、Rust PID、轮询间隔、SendMode 写入脚本。
3. 用 `CREATE_NO_WINDOW` 启动 AHK。
4. 每秒检查 AHK 子进程是否退出；异常退出时按 5 次/60 秒的预算重启。
5. 连续失败后停止自动重启，等待用户从托盘手动重启。

AHK：

```ahk
SetTimer(CheckBridge, 30)
Suspend(true)
```

- 每 30ms 检查 Rust PID 是否存活。
- 检查 `active.lock` 的修改时间是否在 4 秒内。
- 状态变化时调用 `Suspend(!activeNow)`。
- `#HotIf` 中再次检查 `BridgeActive()`，作为 `Suspend` 状态的第二道保险。
- `Ctrl/Shift/Alt` 任一按下时，`#HotIf` 为假，原始滚轮事件直接放行。
- 每次 `Suspend` 切换、滚轮映射（含 `A_EventInfo` 增量）和 `Send` 异常都追加到 `ahk.log`，用于区分“Rust 把映射关了”和“AHK 没收到滚轮”。

### 异常退出保护

| 情况 | 行为 |
| --- | --- |
| Rust 正常退出 | 删除锁文件，AHK 下一次轮询挂起；Rust 也会主动结束 AHK |
| Rust 崩溃 | 锁文件心跳停止，AHK 4 秒内挂起；PID 消失后 AHK 退出 |
| AHK 崩溃 | Rust 检测到子进程退出并重启 |
| AHK 连续崩溃 | 停止自动重启，托盘显示异常 |
| Explorer 重启 | 注册 `TaskbarCreated` 消息，重新添加托盘图标 |
| 系统注销 | 处理 `WM_QUERYENDSESSION` / `WM_ENDSESSION` 清理 |

## 消息循环

程序创建一个不可见的顶层窗口：

- 接收 `WM_APP` 自定义消息（重检、托盘回调）。
- 接收 `WM_TIMER`（1 秒维护）。
- 接收 `TaskbarCreated`。
- 作为 `Shell_NotifyIcon` 的通知窗口。
- 保存 `Box<App>` 指针在 `GWLP_USERDATA`，供 WndProc 访问。

程序是 GUI 子系统（`windows_subsystem = "windows"`），正常运行时没有控制台窗口。

## 配置与路径

- `LOCALAPPDATA\SeewoWheelBridge\config.ini`
- 首次运行写入默认配置。
- 配置解析是手写的 `key = value`，避免引入 serde/TOML，减少依赖和启动开销。
- 布尔值支持 `true/false/1/0/yes/no/on/off`。
- 数值有范围限制并在日志中提示。

## 性能分析

热路径只有两个：

1. 焦点事件 → `PostMessage`（O(1)，无文件 I/O）。
2. 1 秒定时器 → 检测 + AHK 健康检查。

检测内部的优化：

- 事件合并，队列里最多一个待处理重检消息。
- 先匹配标题/类名，命中后才 `OpenProcess` 查进程名。
- 标题/类名先做区分大小写的快速 `contains`，失败时才分配小写副本。
- 只在状态变化时创建/删除锁文件；激活时每秒一次心跳写。
- 托盘提示只在文本变化时 `NIM_MODIFY`。
- 日志只记录状态变化、错误和启动/退出。

AHK 侧：

- 常驻，不随焦点切换重启。
- 空闲时 30ms 一次 `ProcessExist` + `FileExist`，开销很低。
- 激活时额外每 30ms 读取文件时间；滚轮按下时再做一次安全检查。
- 热键被 `Suspend` 时不会进入映射逻辑。

## 权限与安全

- 只读取窗口标题、类名、进程名和前台/焦点状态。
- 不注入目标进程。
- 不联网。
- 生成的 AHK 脚本只包含窗口映射和锁文件检查。
- 目标程序以管理员运行时，本程序和 AHK 也需要管理员权限，否则 UIPI 会阻止 `SendInput`。
- 开机自启写入当前用户 HKCU，不需要管理员权限。

## 已知限制

- 如果墨迹板是 `WS_EX_NOACTIVATE` 覆盖层且从不成为前台窗口，当前方案无法判定“焦点在墨迹板”。可以开启 `match_visible_window = true`，但这样只要覆盖层可见就会启用映射。
- 如果目标应用使用 Raw Input 并忽略合成键盘输入，`SendMode` 也无法解决，需要改用 `PostMessage(WM_KEYDOWN/UP)` 或驱动级方案。
- 多个 AHK 脚本同时注册滚轮热键时，优先级由 AHK 的 hook 顺序决定，可能互相干扰。
- 远程桌面/锁屏/安全桌面下 hook 和托盘行为可能不同。

## 后续可扩展方向

- 用命名管道或 `WM_COPYDATA` 替代锁文件轮询，进一步降低延迟。
- 增加原生 `WH_MOUSE_LL` 模式，作为 AHK 未安装时的后备。
- 增加 GUI 配置编辑器。
- 增加按窗口标题/进程的多规则配置。

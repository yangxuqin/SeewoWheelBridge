# SeewoWheelBridge

在 Windows 上检测前台焦点是否位于希沃白板助手的 `MainInkBoardWindow`，如果是，就把鼠标滚轮映射为 `PgUp` / `PgDn`；离开该窗口后立即恢复普通滚轮行为。

- Rust 负责前台/焦点窗口检测、托盘、配置、日志和 AHK 生命周期。
- AutoHotkey v2 负责实际的滚轮热键和按键注入。
- 只使用一个常驻 AHK 进程，通过 `active.lock` 心跳文件启用/挂起热键，不会在每次焦点切换时反复启动 AHK。

## 环境要求

- Windows 10 / 11 x64
- [AutoHotkey v2](https://www.autohotkey.com/)（默认会自动查找 `C:\Program Files\AutoHotkey\v2\AutoHotkey64.exe`）
- 构建需要 Rust 1.85+；Windows 原生 MSVC 或 Linux/WSL 交叉编译均可

## 构建

### Windows 原生（MSVC）

```powershell
cargo build --release
.\scripts\build.ps1
```

产物：`dist\SeewoWheelBridge.exe`

### WSL / Linux 交叉编译（GNU）

需要 `x86_64-w64-mingw32-gcc` 和 Rust target：

```bash
rustup target add x86_64-pc-windows-gnu
./scripts/build.sh
```

产物：`dist/SeewoWheelBridge.exe`

## 安装与运行

1. 把 `SeewoWheelBridge.exe` 放到一个稳定目录，例如 `C:\Tools\SeewoWheelBridge\`。
2. 双击运行。程序没有主窗口，只在通知区域显示托盘图标。
3. 第一次运行会创建默认配置，并自动写入开机自启项：
   `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\SeewoWheelBridge`
4. 打开希沃白板助手的墨迹板窗口，托盘提示应变为“已激活”。
5. 普通滚轮上下翻页；`Ctrl/Shift/Alt + 滚轮` 保持原功能。

> 建议先把 exe 放到最终目录再第一次运行，否则开机自启会指向构建目录中的旧路径。如果之后移动了 exe，请从新位置手动运行一次，程序会刷新已有的自启路径。

## 托盘菜单

| 菜单项 | 说明 |
| --- | --- |
| 状态 | 显示“已激活 / 未激活 / 已暂停 / AHK 异常 / AHK 未运行 / 锁文件异常” |
| 暂停滚轮映射 | 临时关闭映射，不退出程序 |
| 重新加载配置 | 重新读取 `config.ini` 并重启 AHK |
| 重启 AutoHotkey | AHK 连续失败或被手动结束后强制重启 |
| 打开配置文件 | 用记事本打开 `config.ini` |
| 打开日志 | 用记事本打开 `bridge.log` |
| 开机自启 | 勾选/取消 HKCU Run 启动项 |
| 退出 | 删除锁文件、停止 AHK、移除托盘图标后退出 |

## 配置

配置文件：

```text
%LOCALAPPDATA%\SeewoWheelBridge\config.ini
```

默认内容：

```ini
window_title = MainInkBoardWindow
process_name = SeewoIwbAssistant.exe

match_title = true
match_class = true
case_insensitive = true
require_process = true
match_visible_window = false

ahk_path =
ahk_poll_ms = 30
send_mode = Input
fallback_poll_ms = 1000
```

| 键 | 说明 |
| --- | --- |
| `window_title` | 要匹配的窗口标题/类名子串 |
| `process_name` | 目标进程名；留空可关闭进程校验 |
| `match_title` | 是否匹配窗口标题 |
| `match_class` | 是否匹配 Win32 类名。WPF 类名通常是 `HwndWrapper[...]`，一般靠标题命中 |
| `case_insensitive` | 是否不区分大小写 |
| `require_process` | 是否强制校验目标进程，建议保持 `true` |
| `match_visible_window` | 可选后备：为 true 时，只要存在可见且未最小化的匹配窗口就启用映射，适合与前台窗口没有 owner/父子关系的覆盖层。默认 `false`；有 owner/父子关系的墨迹板覆盖层无需开启（见下） |
| `ahk_path` | AutoHotkey 可执行文件或安装目录；留空自动查找 |
| `ahk_poll_ms` | AHK 检查 `active.lock` 的间隔，10–1000ms |
| `send_mode` | AHK SendMode：`Input`、`Event`、`Play`、`InputThenPlay` |
| `fallback_poll_ms` | Rust 兜底检测间隔，100–10000ms |

修改配置后，右键托盘 → “重新加载配置”。

### 如果按键没有反应

- 先试 `send_mode = Event`。
- 确认希沃白板助手和本程序运行在同一权限级别。如果希沃以管理员运行，本程序和 AHK 也需要管理员权限，否则 Windows UIPI 会阻止按键注入。
- 用 `--diagnose` 确认窗口标题/进程是否匹配。

## 诊断

```powershell
SeewoWheelBridge.exe --diagnose            # 一直采样，按 Ctrl+C 结束
SeewoWheelBridge.exe --diagnose --seconds 30
```

如果当前没有正在运行的托盘实例，`--diagnose` 会在当前进程里同时启动完整的桥接功能（AHK、锁文件、滚轮映射），所以可以直接边诊断边翻页；如果托盘程序已经在运行，则只观察那个实例，不会启动第二份 AHK。

诊断模式会每 500ms 输出：

- 锁文件状态（是否存在、心跳年龄、记录的 bridge PID 是否存活）；
- AHK PID 是否存活、AHK 日志/脚本的最近更新时间；
- 前台窗口、焦点窗口、类名、标题、进程、祖先链和匹配结果；
- 目标进程/标题相关的顶层窗口，以及可见匹配窗口的 owner 关系。

全部输出同时写入：

```text
%LOCALAPPDATA%\SeewoWheelBridge\diagnose.log
```

AHK 侧也会写日志到 `ahk.log`，记录 `Suspend` 状态切换和每一次“滚轮 → PgUp/PgDn”的映射。把 `bridge.log`、`ahk.log`、`diagnose.log` 一起看，就能区分是 Rust 检测把映射关掉了，还是 AHK 没有收到滚轮事件。

建议先打开墨迹板并点击一下，再运行诊断。重点看：

- `target_active = true`
- `foreground` 或 `focus` 的 `title` 是否为 `MainInkBoardWindow`
- `process` 是否为 `SeewoIwbAssistant.exe`

如果标题不是预期值，修改 `config.ini` 的 `window_title`；如果进程名不同，修改 `process_name`。

如果诊断里 `process` 显示为 `?`，通常是权限不足。优先以管理员权限运行本程序；如果确认标题已经足够特殊，也可以设置 `require_process = false` 跳过进程校验。

如果诊断中能在 `candidate top-level windows` 里看到墨迹板，但 `target_active` 一直是 `false`，说明它可能是一个从不抢前台焦点的透明覆盖层。此时可以在配置中设置：

```ini
match_visible_window = true
```

这会让“存在可见且未最小化的匹配窗口”也视为激活。代价是只要墨迹板可见就会启用映射，即使焦点在别的程序上。

从 0.1.0 之后开始，还有一种更精确的自动判断：如果墨迹板可见，并且它和当前前台窗口存在 owner/父子关系（例如墨迹板覆盖在 WPS 幻灯片上，幻灯片窗口是墨迹板的 owner），也会保持映射。这样 `match_visible_window = false` 也能覆盖常见的“翻页后前台变成幻灯片窗口，滚轮立刻失效”的情况。诊断输出的 `visible matching windows and owners` 段会显示 `relation=related-to-foreground`。

## 工作方式

```text
┌──────────────────────────┐
│  Rust 托盘程序            │
│  SetWinEventHook          │
│  GetForegroundWindow      │
│  GetGUIThreadInfo         │
│  GetAncestor / GetParent  │
└────────────┬─────────────┘
             │ 焦点命中时写入 active.lock（每秒刷新心跳）
             ▼
┌──────────────────────────┐
│  AutoHotkey v2（常驻）    │
│  每 30ms 检查锁文件        │
│  Suspend(false/true)      │
│  WheelUp -> PgUp          │
│  WheelDown -> PgDn        │
└──────────────────────────┘
```

关键设计：

- 同时检查 `GetForegroundWindow()` 和 `GetGUIThreadInfo()` 的 `hwndFocus`，并向上遍历父窗口/根窗口，兼容 WPF 子窗口焦点。
- 同时匹配标题和类名，再校验进程名，降低误匹配。
- AHK 脚本默认 `Suspend(true)`；只有锁文件存在且心跳新鲜时才启用热键。
- `Ctrl/Shift/Alt + 滚轮` 由 `#HotIf` 放行，保留白板缩放/移动。
- AHK 每 30ms 检查 Rust 进程和锁文件；Rust 异常退出后，锁文件心跳会在 4 秒内过期，热键自动挂起。
- 更详细的设计见 [`docs/DESIGN.md`](docs/DESIGN.md)。

## 性能设计

- 前台/焦点变化由 WinEvent hook 驱动，事件先合并再处理，避免消息队列被刷爆。
- 只有标题或类名命中后才查询进程名。
- 1 秒兜底检测，平时不轮询前台窗口。
- 托盘提示、日志只在状态变化时更新。
- AHK 常驻，不随焦点切换重启。
- Release 构建启用 LTO、单 codegen unit、strip。

## 文件位置

```text
%LOCALAPPDATA%\SeewoWheelBridge\
├── config.ini          # 配置
├── bridge.log          # Rust 运行日志（超过 2MB 轮转）
├── ahk.log             # AHK 侧日志：Suspend 切换、滚轮映射、Send 错误
├── diagnose.log        # 诊断输出
├── wheel.ahk           # 自动生成的 AHK 脚本
├── bridge.pid          # 当前主程序 PID，退出时删除
├── ahk.pid             # 当前 AHK 进程 PID，退出时删除
└── active.lock         # 运行时锁/心跳文件，退出时删除
```

## 卸载

1. 托盘菜单 → “开机自启”取消勾选。
2. 托盘菜单 → “退出”。
3. 删除 exe 和 `%LOCALAPPDATA%\SeewoWheelBridge` 目录。

## 常见问题

**托盘没有图标？**
Explorer 重启后程序会自动重新添加；如果仍没有，查看 `bridge.log`。在 session 0/无桌面环境中 `Shell_NotifyIcon` 会失败，这是测试环境限制。

**第一次滚动丢了一格？**
焦点进入墨迹板后，AHK 最多需要 `ahk_poll_ms`（默认 30ms）才能取消挂起。可以在配置里降低到 10–20ms。

**Ctrl+滚轮不能缩放了？**
确认没有把 `Ctrl/Shift/Alt` 相关条件改掉；默认脚本会放行这些组合。

**程序检测到了，但白板不翻页？**
确认白板确实在监听 `PgUp/PgDn`；尝试 `send_mode = Event`；确认没有被其他 AHK 脚本抢占滚轮热键；必要时以管理员权限运行。

**AHK 被杀毒软件拦截？**
生成的脚本位于 `%LOCALAPPDATA%\SeewoWheelBridge\wheel.ahk`，可把该目录或 AutoHotkey 加入白名单。

**首次运行被 SmartScreen 拦截？**
exe 未做代码签名，Windows 可能提示“Windows 已保护你的电脑”。选择“更多信息”→“仍要运行”，或自行签名。

## 开发文档

- [设计说明](docs/DESIGN.md)
- [测试清单](docs/TESTING.md)
- [更新记录](CHANGELOG.md)

## License

MIT

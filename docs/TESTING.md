# 测试清单

## 1. 静态检查

在项目根目录：

```bash
cargo fmt --check
cargo clippy --target x86_64-pc-windows-gnu -- -D warnings
cargo build --release --target x86_64-pc-windows-gnu
cargo test --target x86_64-pc-windows-gnu --no-run   # 交叉编译测试
```

Windows 上可以直接运行测试：

```powershell
cargo test
```

Windows MSVC 构建：

```powershell
cargo fmt --check
cargo clippy -- -D warnings
cargo build --release
```

## 2. AHK 脚本语法检查

AHK 脚本由程序启动时生成。也可以手动验证模板语法：

1. 运行程序一次，确保生成 `%LOCALAPPDATA%\SeewoWheelBridge\wheel.ahk`。
2. 在 cmd 中执行：

```bat
"C:\Program Files\AutoHotkey\v2\AutoHotkey64.exe" /ErrorStdOut "%LOCALAPPDATA%\SeewoWheelBridge\wheel.ahk"
```

如果没有语法错误，AHK 会保持运行；按 Ctrl+C 或从任务管理器结束即可。

在无交互桌面的 session 0 中，AHK 注册鼠标热键可能阻塞，属于测试环境限制；在正常用户桌面中应能执行到 `SetTimer` / `Suspend`。

## 3. 功能测试

前置条件：

- 已安装 AutoHotkey v2。
- 已打开希沃白板助手并进入墨迹板。
- 程序从 `dist\SeewoWheelBridge.exe` 或稳定目录运行。
- 如果目标程序以管理员运行，测试程序也以管理员运行。

### 3.1 启动与单实例

- [ ] 双击 exe，托盘出现图标，提示“未激活”。
- [ ] 再次双击 exe，弹出“已经在运行”，不会出现第二个托盘图标。
- [ ] 查看 `%LOCALAPPDATA%\SeewoWheelBridge\bridge.log`，有启动和 AHK 启动记录。
- [ ] 第一次运行后，`HKCU\Software\Microsoft\Windows\CurrentVersion\Run\SeewoWheelBridge` 存在。

### 3.2 窗口识别

- [ ] 打开墨迹板并点击画布，托盘变为“已激活”。
- [ ] 运行 `SeewoWheelBridge.exe --diagnose --seconds 20`，输出中 `target_active = true`。
- [ ] 诊断输出中 `title` 为 `MainInkBoardWindow`，`process` 为 `SeewoIwbAssistant.exe`。
- [ ] 没有托盘实例时运行 `--diagnose`，输出的 `bridge:` 为 started in this process，诊断期间滚轮仍能翻页。
- [ ] 托盘实例已运行时再运行 `--diagnose`，输出提示 observing the existing instance，不会出现第二份 AHK。
- [ ] 切换到记事本/浏览器，`target_active = false`，托盘变回“未激活”。
- [ ] 关闭希沃白板助手后，`ahk.log` 在几十毫秒内出现 `suspend ... lock=missing`，滚轮恢复普通滚动。

如果第 2 项失败，记录诊断输出，调整 `config.ini` 的 `window_title` / `process_name` / `match_class`。

- [ ] 如需要，设置 `match_visible_window = true`，确认墨迹板可见但未聚焦时 `target_active` 仍为 `true`（此模式会放宽“仅前台焦点”的限制）。

### 3.3 滚轮映射

- [ ] 墨迹板中普通上滚 → 上一页（`PgUp`）。
- [ ] 墨迹板中普通下滚 → 下一页（`PgDn`）。
- [ ] 快速连续滚动不会漏掉大量事件。
- [ ] 离开墨迹板后，普通滚轮恢复滚动，不发送 `PgUp/PgDn`。

### 3.4 修饰键

- [ ] `Ctrl + 滚轮` 保持白板原有缩放/行为。
- [ ] `Shift + 滚轮` 保持原行为。
- [ ] `Alt + 滚轮` 保持原行为。
- [ ] 松开修饰键后，普通滚轮恢复翻页。

### 3.5 焦点切换与状态

- [ ] 从墨迹板切到桌面，再切回来，映射立即恢复。
- [ ] 在墨迹板内部点击不同控件，映射不中断。
- [ ] 最小化墨迹板后，映射停止。
- [ ] 关闭墨迹板后，映射停止。

### 3.6 托盘菜单

- [ ] “暂停滚轮映射”：墨迹板中滚轮不再翻页，托盘显示“已暂停”。
- [ ] “恢复滚轮映射”：映射恢复。
- [ ] “重新加载配置”：修改 `ahk_poll_ms` 或 `send_mode` 后能生效。
- [ ] “重启 AutoHotkey”：AHK 进程 PID 变化，映射恢复。
- [ ] “打开配置文件”能用记事本打开 `config.ini`。
- [ ] “打开日志”能用记事本打开 `bridge.log`。
- [ ] “开机自启”勾选状态与注册表一致；取消后注册表值被删除。
- [ ] “退出”：托盘图标消失，AHK 进程退出，`active.lock` 被删除。

### 3.7 异常与恢复

- [ ] 从任务管理器结束 AHK：1 秒内 Rust 日志记录退出，并自动重启 AHK。
- [ ] 连续结束 AHK 6 次：自动重启停止，托盘显示“AHK 异常”；点击“重启 AutoHotkey”恢复。
- [ ] 从任务管理器结束 Rust 主程序：约 4 秒后 AHK 挂起并退出，滚轮恢复普通行为。
- [ ] 删除 `active.lock`：下一次检测会重新创建（目标仍聚焦时）。
- [ ] 重启 Explorer：托盘图标自动重新出现，提示文本正确。

### 3.8 开机自启

- [ ] 勾选“开机自启”，注销/重启后程序自动运行且没有主窗口。
- [ ] 托盘菜单显示“未激活”，打开墨迹板后变为“已激活”。
- [ ] 取消“开机自启”后，重启不再自动运行。

### 3.9 权限

- [ ] 普通权限运行希沃和本程序：功能正常。
- [ ] 管理员权限运行希沃，普通权限运行本程序：映射可能无效（UIPI），日志/托盘应提示 AHK 问题或按键无效。
- [ ] 两者都以管理员运行：功能正常。

## 4. 诊断输出示例

```text
target_active = true
foreground = 
  hwnd=0x123456 pid=1234 visible=true process=SeewoIwbAssistant.exe
    title="MainInkBoardWindow" (match=true)
    class="HwndWrapper[...]" (match=false, process_match=true)
focus = 
  hwnd=0x234567 pid=1234 visible=true process=SeewoIwbAssistant.exe
    title="MainInkBoardWindow" (match=true)
    class="HwndWrapper[...]" (match=false, process_match=true)
foreground chain:
  ...
candidate top-level windows:
  hwnd=0x123456 pid=1234 visible=true process=SeewoIwbAssistant.exe
    title="MainInkBoardWindow" (match=true)
    class="HwndWrapper[...]" (match=false, process_match=true)
```

`target_active = true` 且标题/进程正确，说明匹配成功。

## 5. 验收标准

以下全部满足即可发布：

1. 墨迹板内普通滚轮稳定翻页。
2. 离开墨迹板后滚轮完全恢复正常。
3. Ctrl/Shift/Alt + 滚轮不被拦截。
4. 焦点切换在 100ms 内生效。
5. 空闲时 CPU 接近 0%，内存占用稳定。
6. Rust 或 AHK 异常退出后不会留下永久全局滚轮钩子。
7. 托盘、配置、日志、开机自启都能正常工作。
8. `cargo fmt --check`、`cargo clippy -D warnings`、release 构建通过。

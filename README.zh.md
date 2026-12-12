# MemCleaner — Windows 内存清理与监控

[English](README.md)

MemCleaner 是一个面向 Windows 11 x64 的托盘内存工具，使用 Rust 和 Win32 原生控件构建。面板显示整机物理内存使用情况和各进程的当前占用，支持手动和自动清理。

[下载 Windows 版 MemCleaner](https://github.com/badboiririi/memcleaner/releases/latest)

## 使用

- 双击下载的 EXE，确认 Windows 管理员授权后打开面板。再次双击或左键单击托盘图标可打开已有实例的面板。进程按内存占用排序，可以按进程名或 PID 搜索。
- 点击面板中的「清理」可在面板查看结果。从托盘菜单选择「清理」会在后台执行，不会打开面板或将其置顶。将鼠标悬停在托盘图标上可查看清理结果和整机可用内存的变化。
- 在面板右上角的「设置」中可切换语言。勾选「启用自动清理」后，即可编辑内存阈值与检查间隔。自动清理默认关闭，默认每 15 分钟检查一次，内存达到 90% 时在后台清理。授权在程序启动时完成。
- 勾选「开机自动启动」后，当前用户登录 Windows 时会收到管理员授权提示，确认后 MemCleaner 驻留托盘。将 `memfree.exe` 移到其他位置后，从新位置启动并在「设置」中重新保存该选项。
- 在面板右上角选择「帮助 → 关于」，可查看当前版本、GitHub 源码和作者邮箱。
- 选择「帮助 → 检查更新」，点「立即更新」后，MemCleaner 会在原位置安装新版并自动重启。从 0.1.0 或 0.1.1 升级时，先用下载的 EXE 手动换到支持自动更新的版本一次。
- 选中进程并点击「结束」，核对进程名和 PID 后确认。结束进程会关闭对应应用，请先保存该应用里的内容。
- 关闭面板会退出面板进程，托盘继续监控并保留清理结果。选择托盘菜单中的「退出」可结束程序。

系统清理会裁剪 Windows 文件缓存和进程工作集。应用继续运行时，可能会把用到的页面重新载入。Windows 已经把可回收的备用缓存计入可用内存，MemFree 保留这些缓存供应用复用。 [Windows 物理内存计数说明](https://learn.microsoft.com/en-us/windows/win32/api/psapi/ns-psapi-performance_information)

## 隐私

首次打开面板时会询问是否参与使用统计，默认选中「拒绝」。同意后，MemCleaner 会把当前 Windows 用户对应的随机编号发送给 Cloudflare。同一编号在重启或升级后只计一次，统计库只保存这个随机编号。Cloudflare 在提供连接时会处理 IP 地址等网络信息。

在「设置」里关闭统计即可停止后续上报。手动选择「检查更新」时，程序会单独访问 Cloudflare。数据相关问题可邮件联系 [Sumuzh3](mailto:sumuzh3@gmail.com)。

## 构建与运行

在 Windows x64 上安装 Rust 和 Visual Studio Build Tools。安装 Build Tools 时勾选「使用 C++ 的桌面开发」，包含 MSVC x64 工具链与 Windows SDK。 [Rust 安装指南](https://rust-lang.org/tools/install/) · [MSVC 构建工具](https://learn.microsoft.com/en-us/cpp/build/building-on-the-command-line)

在仓库根目录打开 PowerShell，构建 Release 版本。

```powershell
rustup toolchain install stable-x86_64-pc-windows-msvc
cargo +stable-x86_64-pc-windows-msvc build --release --locked
```

产物位于 `target\release\memfree.exe`。双击并确认管理员授权后会打开面板，关闭面板后程序继续驻留托盘。需要从 PowerShell 仅启动托盘时，可传入 `--tray`。

```powershell
.\target\release\memfree.exe --tray
```

MemCleaner 每个登录会话运行一个托盘实例，打开面板时按需启动一个面板进程。面板支持直接中文输入，打开时的内存占用随输入法变化。换用新构建前，先从托盘菜单退出正在运行的实例。

[Cloudflare 发版说明（英文）](cloudflare/README.md)

## 联系与许可

联系作者 [Sumuzh3](mailto:sumuzh3@gmail.com)。项目采用 [MIT 许可证](LICENSE)。

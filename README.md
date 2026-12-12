# MemCleaner — Windows Memory Cleaner and Monitor

[简体中文](README.zh.md)

MemCleaner is a lightweight, open-source tray utility for Windows 11 x64. It shows physical memory usage and per-process memory use, with manual and automatic cleanup. It uses Rust and native Win32 controls.

[Download MemCleaner for Windows](https://github.com/badboiririi/memcleaner/releases/latest)

## Use MemCleaner

- Open the downloaded EXE and approve the Windows administrator prompt. Click the tray icon to reopen the panel. Search the process list by name or PID.
- Choose **Clean** in the panel to see the result there. From the tray menu, **Clean** runs in the background without opening the panel or bringing it to the front. Hover over the tray icon to see the result, including the change in available memory if measured.
- Under **Settings**, you can change **Language**, enable **Auto cleanup**, or start MemCleaner when you sign in. Auto cleanup is off by default. When enabled with the defaults, it checks every 15 minutes and runs at 90% memory usage.
- To end a process, choose **End**, then verify its name and PID. Save any open work in that application before confirming.
- Closing the panel keeps MemCleaner in the tray. Choose **Exit** from the tray menu to quit.
- Choose **Help → Check for updates → Update now**. MemCleaner installs the verified update in the original location and restarts. If you are upgrading from 0.1.0 or 0.1.1, switch to the first version with automatic updates once using the downloaded EXE.

Cleanup trims the Windows file cache and process working sets. Windows can load those pages again when applications need them, so the effect varies with workload. [Windows memory counters](https://learn.microsoft.com/en-us/windows/win32/api/psapi/ns-psapi-performance_information)

## Privacy

The first time you open the panel, MemCleaner asks whether to share usage statistics. The choice defaults to Decline. If you allow it, MemCleaner sends one random ID for your Windows user profile to Cloudflare and counts it once across restarts and updates. The ID is the only field stored by the statistics service. Cloudflare processes connection information such as IP addresses when serving requests.

You can turn off sharing in **Settings** to stop future reporting. **Check for updates** contacts Cloudflare separately when you choose it. To ask about your data, contact [Sumuzh3](mailto:sumuzh3@gmail.com).

## Build

Install Rust and Visual Studio Build Tools with the **Desktop development with C++** workload, including the MSVC x64 toolchain and Windows SDK. [Rust installation](https://rust-lang.org/tools/install/) · [MSVC Build Tools](https://learn.microsoft.com/en-us/cpp/build/building-on-the-command-line)

```powershell
rustup toolchain install stable-x86_64-pc-windows-msvc
cargo +stable-x86_64-pc-windows-msvc build --release --locked
```

The executable is at `target\release\memfree.exe`. Add `--tray` to launch the tray without opening the panel. If you move the EXE and use start-at-sign-in, run it from the new location and save that setting again.

[Cloudflare release instructions](cloudflare/README.md)

## Contact and license

Open **Help → About** to find the version, source repository, and a link to email the author. You can also contact [Sumuzh3](mailto:sumuzh3@gmail.com).

Distributed under the [MIT License](LICENSE).

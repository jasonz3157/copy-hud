# copy-hud

copy-hud 是一款用 Rust 和 Win32 编写的 Windows 11 剪贴板提示工具。复制图片或文字后，屏幕底部中央会短暂显示内容预览，默认带有来源应用图标。弹窗不抢焦点，鼠标可以穿透。剪贴板内容只在内存中处理。

[使用](#使用) · [设置](#设置) · [隐私和边界](#隐私和边界) · [从源码构建](#从源码构建) · [更新日志](CHANGELOG.md)

| 复制图片 | 复制文本 |
| :---: | :---: |
| <img src="docs/screenshots/image-toast.png" width="380" alt="复制图片后的弹窗，显示来源应用图标和图片缩略图"> | <img src="docs/screenshots/text-toast.png" width="278" alt="复制文本后的弹窗，显示来源应用图标和日期文字"> |

## 使用

1. 把 `copy-hud.exe` 放到一个可写目录，双击运行。无需管理员权限。启动时不打开窗口，也不展示已有的剪贴板内容。
2. 复制一段文字或一张图片。提示出现在活动窗口所在的显示器上，连续复制时只显示最新一次。
3. 单击系统托盘里的蓝色双页图标打开设置。右键单击图标可以预览或退出。若已在程序里隐藏图标，再次双击 `copy-hud.exe` 即可打开设置。

提示跟随 Windows 的亮暗模式、显示缩放和字体平滑设置。文字和图片弹窗默认不透明，可以在设置中调整整个弹窗的透明度。程序不采集桌面背景。

长文本按实际宽度截断并附加 `...`，换行和连续空白合并为一个空格。图片保持比例缩放。复制文件路径或文件对象时，程序不会打开对应的图片文件。

升级时先退出旧版，再替换原目录中的 `copy-hud.exe`，保留 `copy-hud.toml`。

## 设置

在 **透明度** 中输入百分比数值，例如输入 `30` 表示 30% 透明。若只想看复制的内容，取消勾选 **显示来源应用图标**。点击 **预览** 可以查看效果，点击 **保存** 后立即生效。下图为 v0.1.6 的设置示例，当前版本的选项和默认值见下表。

<p align="center">
  <img src="docs/screenshots/settings.png" width="520" alt="copy-hud 设置界面，已开启开机启动、隐藏托盘图标和 WinShun 只提示新截图">
</p>

| 设置 | 默认值 | 说明 |
| --- | --- | --- |
| 最大宽度 | 420 逻辑像素 | 120–1600，含图标和内边距，跟随显示器缩放。短内容自动收窄 |
| 显示时长 | 1500 毫秒 | 500–10000，包含淡入和淡出。遵循系统动画设置 |
| 透明度 | 0% | 0–99 的整数。0% 完全不透明，99% 几乎透明。背景、文字、图片和来源图标一起变化 |
| 显示来源应用图标 | 开启 | 关闭后只显示文字或图片，图标和间距不再占用宽度。托盘图标不受影响 |
| 开机启动 | 关闭 | 勾选后在当前用户登录 Windows 时静默运行 |
| 隐藏托盘图标 | 关闭 | 开启后可再次运行 EXE 打开设置，程序保持单实例 |
| 忽略列表 | 空 | 每行一个可执行文件名，例如 `KeePassXC.exe`。可省略 `.exe`，忽略大小写 |
| WinShun 只提示新截图 | 关闭 | 保留带来源标记的新截图提示，跳过历史粘贴，无需再将 `winshun.exe` 加入忽略列表 |

设置窗口还会显示上次图片预览的耗时，从收到剪贴板通知开始，到首次显示弹窗结束。该数值只保留在内存中，重启后清空。

### 配置文件

除开机启动外，所有设置都保存在 EXE 同目录的 `copy-hud.toml` 中。可以将它和程序一起移动。直接编辑这个 UTF-8 文件后，重启程序生效。

<details>
<summary>查看默认配置</summary>

```toml
width = 420
duration_ms = 1500
transparency = 0
show_source_icon = true
hide_tray_icon = false
ignored = []
winshun_screenshots_only = false
```

</details>

如果配置文件不存在，程序会尝试导入旧版设置。若文件损坏或无法读取，程序会显示托盘图标并暂停提示，以免忽略列表失效。修复文件后重启，或在设置窗口重新配置并保存即可恢复。

## 隐私和边界

- 通过 `AddClipboardFormatListener` 接收系统通知，没有键盘钩子。只在内存中处理预览，提示结束后释放窗口和位图。程序不保存剪贴板历史、缓存文件或内容日志，不上传内容，也不修改系统剪贴板。
- Windows 自己的剪贴板历史记录和跨设备同步独立运行。需要时可在 Windows 的「设置 → 系统 → 剪贴板」里关闭。共享屏幕时其他人可能看见提示，建议把密码管理器等敏感应用加入忽略列表。
- 来源识别使用剪贴板所有者窗口所属进程。规则按进程文件名精确匹配，不支持通配符。粘贴完整路径时只取文件名。无法识别进程且忽略列表非空时，跳过这次预览。开启来源应用图标后，如果无法取得图标，则使用 copy-hud 图标。
- 跳过带有 `ExcludeClipboardContentFromMonitorProcessing` 或 `Clipboard Viewer Ignore` 标记的内容。读取普通 Unicode 文本、未压缩的常用 DIB / DIBV5 位图及 PNG。如果应用同时提供图片与文字，优先预览图片。文本最多处理开头 4096 个 UTF-16 代码单元。独立 PNG 限制为压缩后 32 MiB、解码缓冲区 64 MiB。
- 注册表写入仅限 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 下的 `copy-hud`。勾选开机启动并保存会写入带 `--startup` 参数的程序路径，取消勾选并保存会移除该值。移动程序后请在新位置重新保存启动设置。系统主题与旧版 `HKCU\Software\copy-hud` 项仅供读取。
- 卸载时先取消开机启动并保存，再退出程序，删除 EXE 和同目录下的 `copy-hud.toml`。

## 从源码构建

在 Windows x64 上安装稳定版 Rust MSVC 工具链和 Visual Studio Build Tools 的「使用 C++ 的桌面开发」工作负载，包含 Windows SDK 和资源编译器。进入仓库运行以下命令。

```powershell
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked --release
```

发布文件为 `target\release\copy-hud.exe`，图标、清单和设置窗口资源均已嵌入。程序运行不依赖 Rust 工具链。

在 Linux 上交叉构建 x64 发布版需安装 MinGW-w64 的 GCC、链接器和 windres。

```sh
rustup target add x86_64-pc-windows-gnu
cargo build --locked --release --target x86_64-pc-windows-gnu
```

输出为 `target/x86_64-pc-windows-gnu/release/copy-hud.exe`。直接在 Linux 运行 `cargo test --locked` 会测试平台无关的文本、配置和图像逻辑。Windows 目标还测试 DirectWrite 绘制、图标尺寸与缩放、DPI 布局和主题切换。

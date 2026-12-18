# copy-hud

Windows 11 的轻量剪贴板提示工具，使用 Rust 和 Win32 编写。复制文字或图片后，屏幕下方会短暂显示来源应用图标和内容预览。提示不会抢走键盘焦点，鼠标可以直接点击下方窗口。

## 0.1.6 · Windows ClearType

提示文字跟随 Windows 的字体平滑设置。启用 ClearType 后，程序优先使用 DirectWrite 和 Direct2D，读取目标显示器的校准参数并按实际像素绘制。若 DirectWrite 缺少可用的子像素参数或绘制失败，程序会尝试调用 GDI 的 ClearType。系统选择标准平滑或关闭平滑时，程序也会遵循相应设置。

文字提示框的底色改为不透明，浅色和深色各自绘制，保留系统为红、绿、蓝三个通道生成的像素值，移除了上一版的灰度锐化。圆角、阴影、鼠标穿透和图片预览保持不变。200% 缩放下的正文字号仍为 28 像素。

按 `Win + R`，输入 `cttune.exe`，可以检查或校准当前显示器的 ClearType。copy-hud 只读取系统设置。升级时先退出旧版，再替换原目录的 `copy-hud.exe`，保留 `copy-hud.toml`。

## 0.1.5 · 提高文字清晰度

提示文字沿用 Windows 11 正文字体和常规字重。字号仍为 14 个逻辑像素，在 200% 缩放下对应 28 像素。DirectWrite 使用按物理像素对齐的字距，文字测量和截断也采用相同的排版方式。部分文字的总宽度和截断位置可能略有变化。

浅色与深色主题都提高了文字与背景的对比度。0.1.5 曾对文字的灰度抗锯齿边缘做一次对比度调整。图片和图标保持原样。

## 0.1.4 · 隐藏托盘图标与便携配置

在设置中勾选 **隐藏托盘图标** 并保存，图标会立即消失，剪贴板提示照常工作。图标隐藏时，再次双击正在运行的 `copy-hud.exe` 即可打开设置。已打开的设置窗口会回到前台，未保存的输入会保留。取消勾选并保存即可恢复图标。需要结束后台进程时，点击设置左下角的 **退出程序**。

首次运行与登录启动都会静默进入后台。请把程序放在有写入权限的文件夹中。普通设置保存在 EXE 旁边的 `copy-hud.toml`，可与 EXE 一起移动。仅开机启动会写入注册表。

- 没有配置文件时，程序只读导入旧版的宽度、时长、忽略列表和 WinShun 选项，找不到旧版设置时使用默认值。原注册表项保持不变。配置文件存在时以文件为准。
- 直接编辑 UTF-8 配置文件后，重启程序生效。清空文件并保留空文件可以恢复默认偏好，开机启动单独管理。若配置损坏或无法读取，程序会显示托盘图标并暂停剪贴板提示，防止忽略列表失效。可修复文件后重启，或在设置中重新配置并保存。

```toml
width = 420
duration_ms = 1500
hide_tray_icon = false
ignored = []
winshun_screenshots_only = false
```

## 0.1.3 · 大图预览与 Windows 11 正文字体

复制 4K 截图后，打开托盘设置可查看「上次图片从剪贴板通知到显示用时」。计时从 copy-hud 收到系统通知开始，到首次显示提示窗口结束，不含截图软件写入前的准备时间和后续淡入动画。只在内存中保留最近一次成功显示图片的耗时，重启后清空。

- 优先使用剪贴板中排在前面的可用 DIB 位图，减少系统格式转换。按缩略图尺寸采样，复用各行采样位置。只提供 PNG 时，解码成功就直接显示，跳过可能需要额外等待的文本格式。
- [WinShun v0.99.0](https://github.com/LingCore/WinShun/blob/v0.99.0/src/app/Clipboard.cpp#L2265-L2356) 在更新剪贴板前先编码 PNG 并计算哈希，开启历史记录时还会处理历史条目。这一阶段 copy-hud 尚未收到通知。它[同时提供的两种位图](https://github.com/LingCore/WinShun/blob/v0.99.0/src/app/platform/ClipboardWatcher.cpp#L1591-L1627)中，24 位 DIB 排在 32 位 DIBV5 前面。优先读取前者可减少约四分之一的位图数据量，预览中的透明区域会按不透明像素显示，剪贴板原图不变。
- 提示文字改为 14 个逻辑像素、常规字重。英文和数字优先使用 Segoe UI Variable，简体中文优先使用 Microsoft YaHei UI。缺少字体时使用系统可用字体。在 200% 缩放下按 28 像素字号绘制，图标和文字提示框高度保持不变。在设置里点击「预览」即可查看中英文混排和截断效果。

## 0.1.2 · WinShun 截图提示

打开托盘设置，勾选 **WinShun 只提示新截图** 并保存。这个选项默认关闭。原来已将 `winshun.exe` 加入忽略列表的用户可以保留该条目。启用后，即使没有添加这条忽略规则，WinShun 也只显示带来源标记的新截图。关闭后恢复原有的进程过滤规则。

| 来自 WinShun.exe 的操作 | 开启选项后的表现 |
| --- | --- |
| 普通截图后复制 | 显示缩略图 |
| 从历史中粘贴文字或图片，包括之前的截图 | 不提示 |
| 滚动长截图、OCR 文字等没有截图标记的内容 | 不提示 |

copy-hud 只检查剪贴板中是否有 [WinShun.ImageOrigin 格式](https://github.com/LingCore/WinShun/blob/v0.99.0/src/app/ImageOrigin.h#L5-L8)，不读取该标记的内容，无需对比历史记录或监听粘贴按键。WinShun 的[普通截图](https://github.com/LingCore/WinShun/blob/v0.99.0/src/capture/Capture.cpp#L2037-L2048)和历史粘贴都可能带有 ClipboardEntry 格式，只有前者会额外写入[截图来源标记](https://github.com/LingCore/WinShun/blob/v0.99.0/src/app/platform/ClipboardWatcher.cpp#L1637-L1644)。[滚动长截图](https://github.com/LingCore/WinShun/blob/v0.99.0/src/capture/Capture.cpp#L2394)和不提供该标记的版本无法通过此规则识别。系统隐私标记和其他进程的忽略规则仍然生效。

## 0.1.1 高分屏更新

提示按显示器的实际 DPI 绘制。0.1.1 引入了 DirectWrite 排版和 Direct2D 灰度抗锯齿，保留 GDI 作为回退。来源应用图标优先使用足够大的窗口图标，否则尝试从程序中提取高清资源，再通过 Windows Imaging Component 缩放。图标清晰度仍取决于应用提供的资源。托盘按任务栏 DPI 选择图标，200% 时使用 32×32 像素。浅色与深色背景都提高了不透明度，以减少底层文字干扰。

## 使用

1. 把 `copy-hud.exe` 放到一个可写目录，双击运行。无需管理员权限。启动时不打开窗口，也不展示已有的剪贴板内容。
2. 复制一段文字或一张图片。提示出现在活动窗口所在显示器的工作区底部中央，连续复制时只显示最新一次。
3. 单击系统托盘里的蓝色双页图标打开设置。若图标在折叠菜单中，先展开任务栏右侧的隐藏图标。若已在程序里隐藏图标，在程序运行时再次双击 EXE。
4. 在设置里点 **预览**，用内置示例检查宽度和显示时长。点 **保存** 立即生效。右键托盘图标可预览或退出。

| 设置 | 默认值 | 说明 |
| --- | --- | --- |
| 最大宽度 | 420 逻辑像素 | 120–1600，含图标和内边距，跟随显示器缩放。短内容自动收窄 |
| 显示时长 | 1500 毫秒 | 500–10000，包含淡入和淡出。遵循系统动画设置 |
| 开机启动 | 关闭 | 勾选后在当前用户登录 Windows 时静默运行 |
| 隐藏托盘图标 | 关闭 | 开启后可再次运行 EXE 打开设置，程序保持单实例 |
| 忽略列表 | 空 | 每行一个可执行文件名，例如 `KeePassXC.exe`。可省略 `.exe`，忽略大小写 |
| WinShun 只提示新截图 | 关闭 | 保留带来源标记的新截图提示，跳过历史粘贴 |

外观跟随 Windows 的系统颜色模式。提示使用圆角和柔和阴影，文字提示使用纯色底，图片提示保留轻微透明度，不采集桌面背景。长文本按字体实际宽度截断并附加 `...`，换行和连续空白合并为一个空格。图片保持比例缩放。复制文件路径或文件对象本身不会触发读取图片文件。

## 隐私和边界

- 通过 `AddClipboardFormatListener` 接收系统通知，没有键盘钩子。只在内存中处理预览，提示结束后释放窗口和位图。程序不保存剪贴板历史、缓存文件或内容日志，不上传内容，也不修改系统剪贴板。
- Windows 自己的剪贴板历史记录和跨设备同步独立运行。需要时可在 Windows 的「设置 → 系统 → 剪贴板」里关闭。共享屏幕时其他人可能看见提示，建议把密码管理器等敏感应用加入忽略列表。
- 来源识别使用剪贴板所有者窗口所属进程。规则按进程文件名精确匹配，不支持通配符。粘贴完整路径时只取文件名。无法识别进程且忽略列表非空时，跳过这次预览。无法取得应用图标时使用 copy-hud 图标。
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

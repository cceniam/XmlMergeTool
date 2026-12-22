# XmlMergeTool

用 Rust 和 GPUI 开发的 Robot Framework XML 桌面合并工具。打开多轮测试结果，按套件确认要保留的轮次，一次生成 XML、离线日志、报告和冲突明细。
GUI 和命令行共用 [Rust 核心库](rust/core/src/lib.rs)。运行时无需安装 Qt、Python、Rebot 或 Node。

**快速开始**　macOS 解压后打开 `XmlMergeTool.app`，Windows 直接运行 `XmlMergeTool.exe`。把一个或多个 XML 拖入窗口，核对勾选项和左下角输出目录，再点「合并并生成报告」。默认输出到当前用户的下载目录。

- 勾选决定最终合并和 Excel 的内容。筛选只控制显示，隐藏的已勾选项仍然生效。
- 点击、Shift 多选或拖动框选只改变高亮范围。右键「合并高亮项为 XML」可单独导出一组套件。
- 按 `⌘O` / `Ctrl+O` 添加文件，`⌘F` / `Ctrl+F` 搜索，`⌘Enter` / `Ctrl+Enter` 合并，`⌘Shift+E` / `Ctrl+Shift+E` 导出 Excel。
- 报告设置、主题、输出目录、视图和各视图的列设置保存在用户配置目录的 `workspace.json`。GPUI 版使用独立偏好，首次启动使用默认值。

## 功能

- 打开或拖放多个 XML，支持平铺表格、路径树、搜索、状态/冲突/已勾选筛选、框选和右键操作。
- 按完整套件路径的各段分组。PASS/SKIP 同级优先，随后取最新时间。依次使用有效的套件结束时间、直接测试中最晚的有效结束时间、文件修改时间。用户可修改默认勾选。
- 合并保留选中套件的完整子树并重新编号，输出 `merged-*.xml`、`log-*.html`、`report-*.html` 和 `conflict_report-*.csv`。父子套件同时选中时维持旧版的子树复制行为。
- 双击生成单套件日志，右键可打开源文件所在目录、导出单套件 XML，或将当前高亮选中的多个套件合并为一个 XML 并导出到指定目录。该合并导出仅生成 `merged-*.xml`，不改变勾选状态或全局输出目录；遇到同名文件自动添加序号。树形视图中右键高亮分组只导出通过当前筛选的候选。
- Excel 导出包含全部勾选项，包括筛选隐藏项。状态和失败原因包含 Robot 套件清理对测试的影响。每个直接测试一行，耗时为可计算的数值，格式 `[h]:mm:ss.000`；保留冻结表头、筛选、交替底色和状态高亮。
- 全部原有高级选项：日志阈值/默认可见级别、标题、拆分日志、套件统计层级、报告背景、关键词裁剪和循环扁平化。
- 支持 RF 6.0/6.1 使用的 schema 3/4，以 Robot Framework 6.1.1 为报告语义基准。桌面逐文件隔离不支持的版本，允许未声明版本的旧输入。对损坏的 XML 尝试恢复并提示，恢复后请核对测试数量。独立报告 CLI 严格拒绝损坏输入。

### 结果与文件保护

- 原始 Robot 输出按各自的父子层级结算 Suite Teardown。清理影响会写入测试状态和消息，保留所选子树中的清理关键词，并更新生成器标记，以防再次执行 Rebot 时重复追加失败原因。
- 合并保留归属于已选子树的全局告警和错误链接。无法匹配到具体关键词的文件级消息会标注来源文件名。CSV 的 `suite_key` 通常用 ` / ` 分隔，名称含分隔符或以左方括号开头时用 JSON 字符串数组消除歧义。
- 合并、预览及导出会校验所选源文件的内容摘要。原路径重跑后若文件内容已变，请重新加载。不能把导出目标设为本批次的源 XML 或其软链接、硬链接。
- 自动生成的合并结果和单套件预览遇到重名时自动编号。保留旧预览和分片可让已打开的页面继续展开原始内容。使用结束后可按相同文件名前缀一起清理。

HTML 支持 `file://` 离线打开。拆分日志须与同名 `-N.js` 文件一起保留；外部附件保持原链接，不自动复制。各文件分别原子替换，不提供跨文件事务保证。

## 构建 GPUI 桌面版

从仓库根目录运行。仓库中的 `rust/Cargo.lock` 固定依赖版本，当前使用 GPUI Kit 1.1.0 和 GPUI 0.3.0。安装 Rust stable 和目标系统的原生编译工具。桌面应用和两个命令行程序可以独立运行。

### macOS · Apple Silicon

使用 Xcode 及配套 SDK。打包脚本以 macOS 15.0 为最低部署目标。

```sh
cargo test --manifest-path rust/Cargo.toml --workspace --locked
./scripts/build_gpui_macos.sh
open dist/gpui/XmlMergeTool.app
```

输出 `dist/gpui/XmlMergeTool.app` 和 `dist/gpui/XmlMergeTool-macos-arm64.zip`。脚本做本地 ad-hoc 签名和签名验证，未做 Apple 公证。

### Windows · x64

使用 `x86_64-pc-windows-msvc` Rust 工具链、Visual Studio 2022 C++ Build Tools 和 Windows SDK（包含 `rc.exe` 与 `fxc.exe`）。在 PowerShell 中运行以下命令。非标准 SDK 路径可用 `RC`、`GPUI_FXC_PATH` 指定对应程序。

```powershell
.\scripts\build_gpui_windows.ps1
.\dist\gpui\XmlMergeTool.exe
```

脚本默认先跑 Rust 测试，再静态链接 MSVC 运行库并复制单文件 EXE。图形界面需要登录的交互式 Windows 桌面。SSH 会话可直接编译、执行单元测试和命令行对照。

**请直接双击启动，保留资源管理器拖放功能。** 手动选择“以管理员身份运行”或在兼容性设置中强制提权，会让整个窗口以管理员权限启动，普通资源管理器可能无法向它拖放文件。

首次向本机受保护目录写入结果被拒绝时，程序通过 Windows 的 [`runas`](https://learn.microsoft.com/windows/win32/shell/launch) 请求授权。只使用系统 UAC，不另弹应用授权框。是否显示系统提示取决于 [Windows 的 UAC 策略](https://learn.microsoft.com/windows/security/application-security/application-control/user-account-control/settings-and-configuration)。取消授权会停止本次写入，保留列表和勾选。

授权后，同一个 EXE 启动的后台写入进程负责本次会话后续的本地结果写入，包括合并、预览、Excel 和 XML 导出。主窗口保持普通权限，退出应用时写入进程一同退出。命令行工具及 `--smoke-test` 不会自行提权。

### 开发和验证

```sh
cargo run --manifest-path rust/Cargo.toml --locked -p xml-merge-desktop -- input.xml rerun.xml
cargo build --manifest-path rust/Cargo.toml --locked --release -p xml-merge-core
rust/target/release/rf-report input.xml --outputdir out --loglevel TRACE:INFO --splitlog
rust/target/release/xml-merge-driver load input.xml rerun.xml
rust/target/release/xml-merge-driver merge out input.xml rerun.xml
```

独立报告命令 `rf-report --help` 列出支持的选项。生成成功时退出码为失败测试数，上限 250。输入或选项错误返回 252，文件写入等生成错误返回 255。`xml-merge-driver` 提供与原对照套件相同的 JSON 接口。Windows 打包脚本构建的两个命令位于 `rust\target\x86_64-pc-windows-msvc\release`，指定 `CARGO_TARGET_DIR` 后相应替换目标目录。

[验证说明与性能实测](rust/VALIDATION.md) 包含现有 Python 对照、浏览器、并发启动和大文件验收步骤。点击应用左上角图标可查看版本与[第三方说明](rust/NOTICE.txt)。HTML 样式和脚本在编译期从 `resources/robot/htmldata` 嵌入，保留 Robot Framework 6.1.1 的[许可证](cpp/ROBOT_FRAMEWORK_LICENSE.txt)。

## 旧版与对照基准

保留 `cpp/` 的 C++17 / Qt 6 桌面实现、`src/` 的 Python 实现及其原有测试。它们用于兼容性和性能对照。两套桌面打包脚本分别写入 `dist/gpui/` 和 `dist/native/`。

<details>
<summary>查看旧版 Qt 的构建、运行环境和测试说明</summary>

### macOS 构建与打包

需要 Apple Silicon Mac、Xcode Command Line Tools、CMake >= 3.24、Ninja 和 Qt >= 6.9。CI 固定 Qt 6.11.2；macOS 的 libxml2/zlib 来自 SDK。

```sh
brew install cmake ninja qtbase
cmake -S cpp --preset desktop
cmake --build build/desktop --parallel 4
ctest --test-dir build/desktop --output-on-failure
open build/desktop/XmlMergeTool.app

# 收集运行库、签名、打包
./scripts/build_macos.sh
```

使用非默认 Qt SDK 时设置 `QT_ROOT_DIR`（打包脚本）或 `CMAKE_PREFIX_PATH`（直接 CMake）。
新增依赖 libxlsxwriter 1.2.4 和 miniz 3.1.2 由 CMake 下载、校验 SHA256 并静态链接。

输出 `dist/native/XmlMergeTool.app` 和 `dist/native/XmlMergeTool-macos-arm64.zip`。
包内包含 Qt 和所需运行库，不依赖构建机的 Homebrew 路径。使用 ad-hoc 签名，未进行 Apple notarization。
macOS 日志写入 `~/Library/Logs/XmlMergeTool/debug.log`。

macOS 26+ 默认保留窗口 Accessibility 隔离，以规避已知 Qt 树视图原生崩溃；鼠标和键盘操作不受影响。
设置 `ROBOT_XML_MERGE_ENABLE_MACOS_ACCESSIBILITY=1` 可恢复 VoiceOver/Accessibility 自动化访问；该设置会重新开放原崩溃路径。

### Windows 单文件构建

需要 Visual Studio 2022 C++ 工具、CMake、Qt 6.11.2 MSVC2022 x64 SDK 和已 bootstrap 的 vcpkg。

```powershell
$env:QT_ROOT_DIR = 'C:\Qt\6.11.2\msvc2022_64'
$env:VCPKG_ROOT = 'C:\vcpkg'
./scripts/build_windows.ps1
```

vcpkg manifest 固定 libxml2/zlib 依赖基线。脚本构建应用、运行 CTest、使用 Qt 部署工具收集运行库，再生成 `dist/native/XmlMergeTool.exe`。
该 exe 是无需安装的原生启动器：每次启动将完整运行包释放到独占临时目录，程序退出后清理；支持中文路径和同时启动，不需要管理员权限。
它包含动态 Qt 运行库，并非将 Qt 静态链接到单个进程。运行不依赖 Python、PowerShell 或外部解压工具。

### 验证

```sh
uv sync --frozen --group dev
QT_QPA_PLATFORM=offscreen .venv/bin/python -m pytest tests -q
RF_REPORT_CPP="$PWD/build/desktop/rf-report-cpp" \
XML_MERGE_DRIVER="$PWD/build/desktop/xml-merge-driver" \
.venv/bin/python -m pytest cpp/tests/test_compat.py cpp/tests/test_app_compat.py -q
.venv/bin/python cpp/tests/test_package.py \
  dist/native/XmlMergeTool.app/Contents/MacOS/XmlMergeTool
```

`--smoke-test INPUT_XML OUTPUT_DIR` 是分发包验证入口：使用真实 Qt 平台插件和后台服务执行加载、视图切换、合并、Excel、单项 XML/日志，输出 `smoke-results.json`，测试设置与用户偏好隔离。
测试控制脚本可使用 Python，但被测进程移除 Python 环境及开发工具 PATH。

报告 CLI、高级选项、浏览器对照与验证边界见 [cpp/README.md](cpp/README.md) 和 [cpp/VALIDATION.md](cpp/VALIDATION.md)。
合成大文件的耗时与峰值内存测量方法见 [cpp/BENCHMARKS.md](cpp/BENCHMARKS.md)。
自动流水线为 `native-desktop.yml`；旧 Nuitka 流水线仅保留手工触发。旧 macOS Python 打包入口为 `scripts/build_macos_python.sh`。
第三方来源及授权见 [cpp/THIRD_PARTY_NOTICES.md](cpp/THIRD_PARTY_NOTICES.md)。

</details>

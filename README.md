# XmlMergeTool

用 Rust 和 GPUI 开发的 Robot Framework XML 桌面工具。可以在执行期间只读监听本地或 SSH 远程日志，也可以打开多轮测试结果，按套件选择要保留的轮次，一次生成 XML、离线日志、报告和冲突明细。
GUI 和命令行共用 [Rust 核心库](rust/core/src/lib.rs)。运行时无需安装 Qt、Python、Rebot 或 Node。

**快速开始**　macOS 解压后打开 `XmlMergeTool.app`，Windows 直接运行 `XmlMergeTool.exe`。把一个或多个 XML 拖入窗口，核对勾选项和左下角输出目录，再点「合并并生成报告」。默认输出到当前用户的下载目录。

- 勾选决定最终合并和 Excel 的内容。筛选只控制显示，隐藏的已勾选项仍然生效。
- 点击、Shift 多选或拖动框选只改变高亮范围。右键「合并高亮项为 XML」可单独导出一组套件。
- 按 `⌘O` / `Ctrl+O` 添加文件，`⌘F` / `Ctrl+F` 搜索，`⌘Enter` / `Ctrl+Enter` 合并，`⌘Shift+E` / `Ctrl+Shift+E` 导出 Excel。
- 报告设置、主题、输出目录、视图和各视图的列设置保存在用户配置目录的 `workspace.json`。GPUI 版使用独立偏好，首次启动使用默认值。

## 实时监听

点击窗口顶部的「实时监听」。远程执行时选择「SSH 监听」，本地执行时可将一个或多个 XML 文件或目录拖入工作区。也可以用「添加 XML」选择已有文件，用「指定路径」提前等待尚未生成的文件，或用「监听目录」递归查找名为 `output.xml` 的文件。命令行可以直接进入监听页。

```sh
XmlMergeTool --watch /path/to/output.xml /path/to/another-run/
```

- 已经启动的 Robot 无需重启或安装 Listener。应用从文件开头补读。本地文件约每 500 毫秒检查一次追加内容，目录每轮扫描结束后等待 3 秒再继续。子目录中的符号链接不参与递归。最多同时监听 16 个文件，手动添加的文件优先。移除文件后不再自动发现该路径，重新添加文件或重新选择目录可以恢复监听。
- 文件侧栏显示用例统计。点击节点展开或折叠，点击消息或行末的「…」查看详情。长正文分页显示，支持复制完整内容。右键可复制、定位父级、展开子树或折叠同级。工具栏最右侧的菜单可以切换时间戳和展开方式。
- 「首处失败」优先定位失败用例或套件清理、初始化中的失败分支。仅看失败会排除通过用例内部已处理的失败。用 `⌘F` / `Ctrl+F` 或 `/` 搜索，支持按用例、关键字、日志正文缩小范围，`Enter` 和 `Shift+Enter` 在匹配项之间跳转，`Esc` 返回完整上下文。
- 滚动查看历史或点击「暂停跟随」后仍然接收新节点，点击「回到最新」恢复。返回合并页时监听继续，原有合并勾选不变。监听结果不会自动加入合并列表。正常关闭后，下次启动从 `workspace.json` 恢复文件、目录、当前选择和暂停位置，重新从头建索引。仅在已读前缀的 SHA-256 一致时恢复定位，搜索词与正文不写入偏好文件。
- 监听页支持 UTF-8 Robot XML schema 3、4 和未声明版本的旧格式。仅显示已写入文件的内容，Robot 输出缓冲、共享盘缓存会影响可见时间。XML 未闭合或长时间无变化都不能证明进程仍在运行或已经失败。进程异常退出时，保留可解析的前缀，不补造结束状态。文件被替换或截断时重建索引。遇到无法确定的覆盖可手动点击刷新。
- 监听只读源文件，不上传日志。节点元数据暂存于本机临时索引，消息正文按偏移回读源文件。移除监听或退出时释放索引。单条消息或字段限制为 16 MiB，XML 最多嵌套 512 层，遇到 DTD 或不支持的格式会提示。监听期间请保留源文件，并确保临时目录有可用空间。

### 用 SSH 监听远程文件或目录

1. 点「实时监听」→「SSH 监听」，填写主机、端口（默认 22）、用户名和密码。将「远程路径」留空，点「登录」进入远程主目录。已知路径时，也可以填写绝对路径直接监听，如 `/home/robot/builds/` 或 `/home/robot/build 16/output.xml`。路径以 SFTP 服务端为准，不加引号，不展开 `~` 或变量。
2. 首次连接时，先通过独立渠道核对界面上的 SHA-256 主机指纹，再点「信任并连接」。确认前应用不会发送密码。已保存的指纹按主机和端口匹配，发现变化时阻止登录。核实服务器确实更换密钥后，可清除旧指纹，重新登录并核对新指纹。
3. 浏览器列出子目录和 XML 文件。点目录名进入，用「主目录」、上一级、刷新或地址栏跳转。点 XML 文件即可单独监听，也可以点一行右侧的「监听目录」或顶部的「监听此目录」。监听中点「浏览目录」可再选其他路径。
4. 目录页列出该目录和所有子目录中的 `output.xml`，点击相对路径打开日志树。每轮扫描结束后约 3 秒开始下一轮，运行期间新增的子目录和文件也会加入。文件名匹配忽略大小写，扫描跳过符号链接。某个目录不可读时会显示提示，并继续处理其他目录。
5. 本地和远程共用 16 个文件名额，目录不占名额。手动选择的文件优先，重叠目录中的同一路径只监听一次。点侧栏的 × 移除文件，可阻止下一轮自动加回。重新选择文件或目录可恢复。移除目录后，仍由其他目录覆盖的文件和单独选择的文件会保留。

相同主机、端口和用户名共用一次登录。「暂停跟随」只暂停视图滚动。「断开连接」停止该账号下所有监听的传输和扫描，已读日志仍可查看。移除最后一个远程来源也会关闭连接。网络中断后，已登录的连接按 1 到 30 秒退避重连，重新扫描目录并核对文件大小和已读区间首尾样本后续读。密码被拒绝后停止重试。

远程文件约每秒检查一次。已存在的文件从头补读，尚不存在的指定文件会等到创建。每块最多 256 KiB，单连接接收队列最多 8 块。源文件被截断、消失后重新创建、同长度修改时间变化或首尾样本不匹配时重建索引。同大小、同修改时间、采样区不变的原地覆盖无法可靠识别，必要时断开并重新登录。远程正文从本机临时副本读取，检索不需要重复下载文件。请为每个远程 XML 预留文件大小及索引所需的临时磁盘空间，移除或退出时释放。

服务器需允许 SSH 密码认证并启用 SFTP，账号需具备相应的目录浏览和文件读取权限。应用只通过 SFTP 浏览目录、查询属性和读取文件，不执行远程命令，无需改动 Robot 进程。`workspace.json` 保存主机、端口、用户名、监听路径、已移除的自动发现路径、已信任的指纹及视图位置。密码仅用于当前连接和自动重连，不写入偏好文件、命令行或应用日志。重启后选中 SSH 记录，点「重新登录」输入密码，即可恢复该账号的监听。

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

从仓库根目录运行。仓库中的 `rust/Cargo.lock` 固定依赖版本，当前使用 GPUI Kit 1.1.0 和 GPUI 0.3.0。安装 Rust stable 和目标系统的原生编译工具。SSH 功能通过 `ssh2` 和 libssh2 构建，非 Windows 目标默认编译内置 OpenSSL，需要 Perl、make 和 C 编译器。桌面应用和两个命令行程序可以独立运行。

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

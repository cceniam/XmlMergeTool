# Rust / GPUI 验证

## 实现边界

`core` 负责加载、候选推荐、套件清理、合并、Excel 和 RF 6.1.1 报告。`desktop` 负责 GPUI 视图和任务调度。命令行和桌面共用 `Batch`，业务层无需启动图形环境。桌面将文件处理交给工作线程，完成后在窗口线程更新视图。渲染只取可见行，候选索引独立于排序后的行号。

加载列表时使用 `quick-xml` 逐个事件读取并计算输入摘要，只保留套件、直接测试、清理和状态所需的数据。需要兼容编码、实体或恢复损坏文件时走完整解析路径。合并时校验选中源文件的摘要，按文件解析完整 XML，保留关键字细节；报告生成需要完整结果模型。大文件的合并峰值会随数据量增长。

## Windows 按需提权 · 2026-12-22

从普通 Windows 桌面直接启动应用。普通目录先按当前用户权限写入。创建暂存目录、创建输出文件或发布结果遇到权限拒绝时，主窗口使用 Windows 的 [`runas`](https://learn.microsoft.com/windows/win32/shell/launch) 启动同一 EXE 的后台写入进程。管理员权限只保留在该进程中，主窗口不重启。授权成功后，后续本地导出复用此进程。关闭应用时通信管道断开，写入进程退出。

两端用 Windows 进程标识核对单实例本机管道。写入进程只接收当前任务生成的结果文件清单和字节流，不读取用户原始 XML，不启动浏览器或执行外部命令。收到全部文件后再逐个发布。普通目录和受保护目录均保留源文件保护与自动命名规则。

测试在 Windows 11 x64 上使用专门创建的目录，普通桌面进程能读、不能新建文件夹，管理员可以写入。启动前以该桌面用户验证了普通目录写入成功，受保护目录返回 Win32 错误 5。没有修改系统 UAC 策略。

- 通过 SSH 在 Windows 上运行 12 项核心测试、21 项桌面及 Windows 专项测试，全部通过。既有三个对照套件通过 314 项，跳过 18 项指定时区切换和 1 项负时间戳测试。Edge 离线报告验收通过。macOS 上 12 项核心测试、17 项桌面测试通过，既有对照套件通过 404 项、跳过 3 项 Windows 专用测试。两端均通过 Clippy 全工作区检查。
- 最终单文件 EXE 的清单为 `asInvoker`，未启用 `uiAccess`，未做代码签名。清空开发环境 PATH 和 Python 环境后，使用中文相对路径并发运行两个实例通过。普通权限命令行写受保护目录时返回拒绝访问，目录内容未变。
- 使用最终 EXE 的“另存为”连续导出 4 次 Excel，每份 17 条记录。首次写普通目录只有未提升的主进程。接着两次写受保护目录，再写普通目录，始终为同一个普通权限主进程和同一个管理员写入进程。测试结束时强制结束专用测试主进程，确认写入进程也已退出。
- 在启用测试驱动的真实窗口中，首次向受保护目录合并后，主窗口仍为普通权限，写入进程已提升。用户从资源管理器拖入一份新的 XML，候选从 22 增至 23，选中从 17 增至 18。第二次合并的 XML 和 CSV 均包含拖入的测试。两次写入复用了同一管理员进程，正常关窗后两进程均已退出。
- 通过系统“另存为”将 Excel 和单套件 XML 写入受保护目录。另测了受保护目录下的新建子目录、7 个日志分片和 10,000 个候选的批量合并，得到 5,000 个测试及 10,000 条 CSV 记录。
- 这台主机的管理员提示策略为 [无需提示即可提升](https://learn.microsoft.com/windows/security/application-security/application-control/user-account-control/settings-and-configuration)（`ConsentPromptBehaviorAdmin=0`）。已实测实际进程权限与写入结果。最终实现对 UAC 取消使用 Win32 错误 1223 做自动化测试，未在需要交互确认的 UAC 安全桌面上复验。

人工复验时可用普通权限打开两个 XML，先导出到可写目录，再选一个已准备的管理员可写目录。核对 Windows 提示后继续，拖入第三个文件再合并。在任务管理器“详细信息”中显示“提升”列，确认主窗口未提升、后台写入进程已提升，重复写入时该进程的 PID 保持不变。关闭窗口后检查后台进程退出。在启用 UAC 确认的主机上，另测首次选择“否”，确认列表与勾选保留且目标未被改写。

## 本机结果 · 2026-12-21

Apple M4 Pro，48 GiB，macOS 27.3 arm64，Rust 1.100.1。使用锁定的 Cargo 依赖，Release 构建。应用最低部署目标为 macOS 15.0，仅在上述系统实际运行。

- `cargo fmt --check`、Clippy 全目标全特性检查通过。9 项核心测试和 16 项桌面测试通过。覆盖源文件变化、同名并发导出、UTF-16/32、命名空间、清理结果、失败时清理暂存文件，以及筛选、勾选、跨滚动框选、右键操作范围、对话框和关闭时的状态。
- 现有 `tests/` 和三个 `cpp/tests/test_*.py` 对照套件共 404 项通过，另有 14 个子测试通过。跳过 3 项 Windows 专用用例，分别涉及盘符、UTF-16 环境和目录权限。原有断言未修改。
- Chrome 离线对照通过。验证两版页面的统计、深层展开、级别切换、关键词消息顺序、错误锚点、搜索、排序、跨页导航、分片文件名编码和多个预览相互隔离。
- 解压 ZIP 后通过 `codesign --verify --deep --strict`。包内只有一个 Mach-O，动态链接检查只发现系统依赖。清空开发工具 PATH 和 Python 相关环境变量后，用带空格的相对中文路径并发启动两个进程，通过真实窗口和后台任务生成结果。另用 `open -W -n` 验证系统启动入口。
- 从独立源码包解压到空目录，使用本机已缓存的 Cargo 依赖和新建的编译目录离线构建。未包含旧版程序源码、Qt SDK、测试日志或 Python 脚本。25 个 Rust 测试、签名检查和重新打包后的双实例启动通过。
- GPUI Kit 测试驱动以合成输入检查 1280 × 780 及 940 × 590 窗口、深浅色主题、表格、树形、筛选、菜单与报告设置。驱动需要单独启用 `ui-driver` 特性，打包脚本不启用。未对所有原生文件选择器、辅助功能和显示器组合逐一人工验收。
- 合成的 10,000 个候选按路径组成 5,000 组冲突，每组一次 FAIL、一次 PASS。通过系统启动分发包，确认 XML 保留 5,000 个不同的测试 ID 和名称，Excel 有 5,000 条 PASS，CSV 有 10,000 条明细，输入摘要与原件一致。

## Windows 原机验证 · 2026-12-21

Windows 11 x64、MSVC 14.44、Windows SDK 10.0.26100、Rust 1.100.1。通过 SSH 同步并校验源码、资源和构建脚本，在原机打包。分发文件为 28,658,176 字节的单个 x64 GUI EXE。回传后 SHA-256 与构建机一致。`dumpbin /dependents` 只见系统 DLL，未发现额外的 Qt、Python 或 MSVC 可再发行组件。未做 Authenticode 签名。

- 同一组 25 项 Rust 测试全部通过。三个 Python 对照套件通过 314 项及 11 个子测试。跳过 18 项需要 `time.tzset` 的指定时区测试和 1 项当前平台不支持的负时间戳测试。macOS 上这 19 项已通过。
- 在已登录的 Windows 桌面以中文相对路径并发启动两个分发程序实例。两者均在清空开发环境 PATH 和 Python 变量后完成真实窗口测试，退出码为 0，输入摘要不变。Edge 离线验收通过，两个版本各实际载入 8 个日志分片。
- 单独启用调试驱动，以 Direct3D 11 渲染 1280 × 780 窗口。依次筛选冲突、切到路径树和深色主题、打开并退出报告设置、点击合并。筛选显示 10 / 22 条，输出仍含全部 17 个勾选项，其中 14 PASS、1 FAIL、2 SKIP。
- 使用与 macOS 摘要相同的 10,000 候选合成文件测试分发包。逐项核实 CSV 来源路径、Excel 来源文件名和 HTML 互链，再归一化本机路径、自动文件名和 XML 生成时间。两端合并 XML、单套件 XML、10,000 行 CSV、5,000 条 Excel 数据、日志、报告和单套件预览解码结果一致。真实用户日志仅在 Mac 本地使用。

## 同机大文件对照

真实输入副本 117,207,169 字节，136 个候选套件，默认选中 136 个。两个 Release 服务驱动各预热一次，之后交替先后顺序运行三轮。各轮单独启动进程，未清理系统缓存。服务耗时从调用合并开始，包含合并 XML、冲突 CSV、日志和报告写入，排除进程启动及加载选择。峰值 RSS 来自 `/usr/bin/time -l`，覆盖整个驱动进程，包含加载。

| 实现 | 三次合并耗时（秒） | 耗时中位数 | 峰值 RSS 中位数 |
| --- | --- | ---: | ---: |
| Rust | 1.431 / 1.764 / 1.611 | 1.611 秒 | 999.2 MiB |
| C++ / Qt | 4.270 / 4.335 / 4.450 | 4.335 秒 | 2602.5 MiB |

开始计时前比较完整的候选、推荐及冲突数据。每轮验证 CSV 原始摘要、仅去掉根节点生成时间的规范化 XML 和两页解码模型。报告中的动态文件名先核实指向本轮的正确页面，再做归一化。两边都是 100 PASS、36 FAIL、0 SKIP。输入原件、副本及参与计时的二进制文件摘要在运行前后均一致。

单独加载列表时，计时包含进程启动、文件读取、推荐和 JSON 序列化。两批对照都各预热 1 次，再交替运行 5 轮。第一批预热耗时为 Rust 1352 毫秒、Qt 611 毫秒，五轮中位数分别为 388 和 725 毫秒。第二批预热耗时为 495 和 678 毫秒，五轮中位数分别为 436 和 701 毫秒，峰值 RSS 中位数为 7.9 和 13.2 MiB。两批均逐轮核对了候选及推荐。启动和缓存状态会影响结果，尤其是首轮。

另用打包后的 GPUI 应用对同一副本运行两次 `--smoke-test`。两次从启动到退出分别为 3.70 秒和 3.75 秒，包含加载、切换视图、合并、Excel、单套件 XML 和日志。Excel 有 136 条数据及一行表头。合并 XML、CSV 和两个解码页面与 Qt 对照一致。此项覆盖范围更广，应与上表分开看待。以上结果只针对该输入和该 Mac，不能推断其他文件、Windows 性能或交互帧率。

## 复验步骤

从仓库根目录运行。构建方法见 [项目说明](../README.md)。测试控制端使用 Python、Robot Framework 6.1.1、Node 和 Playwright。桌面产物不依赖这些工具。

```sh
cargo fmt --manifest-path rust/Cargo.toml --all --check
cargo clippy --manifest-path rust/Cargo.toml --workspace --locked --all-targets --all-features -- -D warnings
cargo test --manifest-path rust/Cargo.toml --workspace --locked
./scripts/build_gpui_macos.sh
uv sync --frozen --group dev
export RF_REPORT_CPP="$PWD/rust/target/release/rf-report"
export XML_MERGE_DRIVER="$PWD/rust/target/release/xml-merge-driver"
QT_QPA_PLATFORM=offscreen .venv/bin/python -m pytest -q -rs tests \
  cpp/tests/test_compat.py cpp/tests/test_app_compat.py
.venv/bin/python cpp/tests/test_package.py dist/gpui/XmlMergeTool.app/Contents/MacOS/XmlMergeTool
npm ci --prefix cpp/tests
.venv/bin/python cpp/tests/browser_acceptance.py \
  --executable "$RF_REPORT_CPP" --driver "$XML_MERGE_DRIVER" --outputdir build/browser-gpui
```

`RF_REPORT_CPP` 沿用历史测试变量名，此处指向 Rust 可执行文件。默认浏览器检查使用本机 Chrome。也可用 `node cpp/tests/node_modules/playwright/cli.js install chromium` 安装独立 Chromium，追加 `--browser-channel chromium` 运行检查。

在 Windows PowerShell 中使用当前构建目录。分发程序测试需要已登录的图形桌面。浏览器对照示例使用本机 Edge。

```powershell
.\scripts\build_gpui_windows.ps1
uv sync --frozen --group dev
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "$PWD\rust\target" }
$bin = "$target\x86_64-pc-windows-msvc\release"
$env:RF_REPORT_CPP = "$bin\rf-report.exe"
$env:XML_MERGE_DRIVER = "$bin\xml-merge-driver.exe"
.\.venv\Scripts\python.exe -m pytest -q -rs cpp/tests/test_compat.py cpp/tests/test_app_compat.py
.\.venv\Scripts\python.exe cpp/tests/test_package.py .\dist\gpui\XmlMergeTool.exe
npm ci --prefix cpp/tests
.\.venv\Scripts\python.exe cpp/tests/browser_acceptance.py --executable $env:RF_REPORT_CPP --driver $env:XML_MERGE_DRIVER --browser-channel msedge --outputdir build/browser-edge
```

单独验证分发程序可用 `XmlMergeTool --smoke-test INPUT_XML OUTPUT_DIR`。指定空的测试目录，程序会隔离用户偏好、执行完整流程并写出 `smoke-results.json`。检查退出码、`success`、`source_unchanged` 及对应文件。测试不会自动打开浏览器。

### 复现性能对照

先按项目说明准备 Qt 的 Release 构建。指定有效的 RF 6 XML，预留足够磁盘空间保存所有结果。脚本复制输入，使用同一个副本，避免 CSV 的来源路径不同。

```sh
cmake --build build/desktop --target xml-merge-driver
.venv/bin/python rust/tests/compare_merge.py /path/to/input.xml --repeats 3
.venv/bin/python rust/tests/compare_merge.py /path/to/input.xml --load-only --repeats 5
```

每次会新建 `build/compare-gpui-*/`，`timings.json` 只记录计时，`verified.json` 在全部内容核对和摘要检查均通过后才写入。测试数据和产物可能含原始日志，请留在本地。

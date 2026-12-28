# ContactPilot 兼容性说明

## 1. 构建环境

| 项目 | 要求 | 实测 |
| --- | --- | --- |
| Rust 工具链 | `rust-version = 1.92`（Cargo.toml 声明） | rustc / cargo 1.100.1，Linux x86_64（Ubuntu 22.04 内核环境，云主机） |
| C 工具链 | 编译 `libsqlite3-sys`（bundled SQLite）、`aws-lc-sys` 等需要 C/C++ 编译器 | gcc 11 可用 |
| ONNX Runtime | `ocr` 特性需要 ONNX Runtime 1.31.0（x86_64-unknown-linux-gnu）。`ort-sys` 默认从 cdn.pyke.io 下载预编译静态库（`libonnxruntime.a`），但该静态库由较新的 GCC/glibc 构建，在 GCC 11 + glibc 2.35（Ubuntu 22.04）上链接报 `undefined symbol: _M_replace_cold`、`__isoc23_strtol`；且该 CDN 走 rustls/webpki 根证书，不信任本机 MITM 中间 CA。**解决办法**：`bash scripts/fetch_onnxruntime.sh` 用 curl 下载微软官方 `onnxruntime-linux-x64-1.31.0.tgz`（sha256 `cc5c72ba…3a57`）到 `vendor/onnxruntime/`，`.cargo/config.toml` 设置 `ORT_LIB_LOCATION=vendor/onnxruntime/lib` + `ORT_PREFER_DYNAMIC_LINK=1` 动态链接 `libonnxruntime.so.1.31.0`（只依赖 glibc ≤ 2.28 / GLIBCXX ≤ 3.4.22）；`--system` 可安装到 `/usr/local/lib` 并 `ldconfig`，否则运行前设 `LD_LIBRARY_PATH=vendor/onnxruntime/lib`。或 `--no-default-features` 关闭 OCR | 官方共享库 + `ldconfig` 后，默认（含 OCR）构建、全部测试与真实 OCR 推理均通过 |
| 中文字体（仅合成图与 OCR 测试） | 任一 CJK 字体的 TTF/TTC（默认尝试 NotoSansCJK、uming、wqy、DejaVu），或 `CONTACTPILOT_SYNTH_FONT` 指定 | `/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc` |
| 网络（首次 OCR） | 下载 PP-OCRv6 small 模型（det/rec/cls + 字典，约 31 MB）到 `CONTACTPILOT_MODELS_DIR`（默认 `./models`）；需 `CONTACTPILOT_OCR_ALLOW_DOWNLOAD=1`，或先执行 `bash scripts/fetch_ocr_models.sh`（curl + sha256 校验，绕过 rustls 中间 CA 问题） | 已用 `fetch_ocr_models.sh` 下载并校验 4 个文件，RapidOCR 实测识别合成详情/列表页 |

> 说明：`--no-default-features` 构建不依赖 ONNX Runtime，所有非 OCR 测试照常运行；`UnavailableOcrEngine` 在需要 OCR 时直接报错，不会返回假文本。

## 2. 平台适配器兼容性矩阵

| 适配器 | 平台名 | 操作系统要求 | 读联系人 | 读详情（含备注） | 改备注 | 读备注 | 改权限 | 读权限 | 权限能力探测 | 验证程度 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `SimulatedPlatform` | `wechat_sim` | 任意（纯 JSON 状态文件） | ✅ | ✅ | ✅（写状态文件） | ✅ | ✅（写状态文件） | ✅ | `Supported`（仅测试替身） | 单元/集成/CLI 全量测试通过 |
| `WeChatDesktop` | `wechat_desktop` | Windows + CursorTouch/Windows-MCP（经 MCP stdio） | ✅ 列表解析（UIA 行优先、OCR 兜底） | ✅ `备注：`/`朋友权限` 等标记 | ⛔ `UnverifiedCapability` | ✅（需详情页上下文） | ⛔ `UnverifiedCapability` | ⛔ `NotImplemented` | `Unknown` | 仅用 `mock_windows_mcp` 与脚本化 ScreenSource 验证；**未在真实 Windows 微信上运行** |
| `WeChatAndroid` | `wechat_android` | 任意 + 可执行 `adb` + 已连接开启 USB 调试的 Android 设备 | ✅ `uiautomator dump` 解析 + `screencap` OCR 兜底 | ✅ 详情页标记 `备注：`/`朋友权限` | ⛔ `UnverifiedCapability` | ⛔ `NotImplemented` | ⛔ `UnverifiedCapability` | ⛔ `NotImplemented` | `Unknown` | 仅用假 adb 脚本验证命令构造与解析；**未连接真机** |

图例：✅ 已实现并有测试；⛔ 明确拒绝（不伪造成功）。

### 2.1 微信版本差异

- 微信个人号不同版本（3.9.X / 4.x）之间联系人资料页 UI 文案与控件层级可能变化，本项目不做“猜测式”适配：`CONTACTPILOT_WECHAT_VERSION` 用于把权限能力按 `平台@版本` 隔离存储，未登记的版本一律 `UNKNOWN`。
- 调研发现 `cluic/wxauto` 仅支持微信 3.9.X 且禁止生产使用；`wxauto4` 无许可证。故本项目不依赖它们，也不复制其代码。

### 2.2 已知平台限制

- 桌面端真实 MCP 服务（`uvx --from windows-mcp windows-mcp`）只能在 Windows 上运行；本仓库的 `WindowsMcpBackend` 按真实工具 schema 构造参数，本机以 `mock_windows_mcp` 验证。
- `CursorTouch/Windows-MCP` 的 Snapshot 在不同 Windows 版本上返回的 UIA 树结构可能不同；`elements_from_snapshot` 做了字段名兼容（`id`/`runtime_id`、`label`/`name`、`role`/`type`、`text`/`value`），但仍需真实桌面验证。
- Android `input text` 不支持空格与部分 Unicode（脚本已把空格转 `%s`）；中文输入建议用 ADBKeyboard 等输入法（本项目未集成，属于后续工作）。
- 微信 `uiautomator dump` 可能在部分页面返回空树或权限受限，此时回退到 `screencap` + OCR。

## 3. 数据与配置兼容性

- SQLite 文件由 `rusqlite` bundled 引擎创建（默认 `./contactpilot.db`）；`sqlite://<path>`、`:memory:`、纯路径均支持。
- JSON 导出格式带版本化顶层结构（contacts / tags / remark_history / …），`import --replace` 可重建。
- 环境变量见 `.env.example` / `docs/architecture.md §11`。

## 4. 未验证项一览（如实列出）

1. 真实 Windows 微信桌面端：MCP 服务端连接、Screenshot/Snapshot 真实输出、改备注/改权限 UI 流程 —— **未验证（无 Windows 环境）**。
2. 真实 Android 真机：`adb devices`/`screencap`/`uiautomator dump` 真机输出、微信版本差异 —— **未验证（无设备）**。
3. 真实 LLM 供应商（Qwen/DeepSeek/Llama/Ollama）：HTTP 契约用本地假服务验证，未连真实云端端点 —— **未做真实厂商联调**。
4. 微信个人号权限任何一项在真实客户端上的支持情况 —— **全部 `UNKNOWN`**。
5. iOS —— **未实现**。
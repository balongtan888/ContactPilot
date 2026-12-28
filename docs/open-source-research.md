# ContactPilot 开源技术调研报告（最终版，全程 Rust 实现）

调研日期：2026-12-27（初版 Python 选型 → 当日按用户要求“这个项目全程用 Rust 的语言去写”完成全量 Rust 重写，本文件已同步为最终选型）
数据来源：通过 GitHub MCP 连接器实际查询仓库元数据（search_repositories，minimal_output=false），抓取仓库 README / crates.io 源码核对工具清单、参数与限制；crate 版本与许可证来自 `~/.cargo/registry` 中实际下载的 Cargo.toml。原始仓库数据见 `docs/open-source-research.json`（`repos`、`rust_stack`、`selection`）。

## 一、核实结论（与任务书链接的差异）

1. `microsoft/Windows-MCP`：经 GitHub 搜索与仓库查询，**该仓库不存在**。实际活跃的 Windows-MCP 项目是 `CursorTouch/Windows-MCP`（13,264 stars，MIT，Python，最近推送 2026-12-27）。工具名与参数（Screenshot / Snapshot / Click / Type / Scroll / Move / Shortcut / Wait / WaitFor / App …）已从其源码逐一核对，ContactPilot 的 Windows 后端按真实参数构造调用。
2. `OpenInterpreter/open-interpreter`：仓库已更名为 `openinterpreter/openinterpreter`（69,127 stars，Apache-2.0，Rust），定位已转为开放模型的 coding agent，不再是 GUI computer-use 执行层。
3. `microsoft/autogen`：仓库已 **archived（归档）**（62,047 stars，CC-BY-4.0，最后推送 2026-11-12），不适合作为新项目主框架。
4. `cluic/wxauto`：仅支持微信 3.9.X（Windows），README 明确写明“禁止用于实际生产项目”，只做参考实现，不直接依赖。`cluic/wxauto4` 没有 LICENSE 文件，不采用。
5. `ultralytics/ultralytics` 与 `Skyvern-AI/skyvern` 均为 **AGPL-3.0**，不进入默认依赖，避免许可证传染。
6. ADB 不是 GitHub 仓库，来自 Android SDK Platform-Tools；SQLite 为公有领域。

## 二、候选开源项目逐项评估（实测数据，2026-12-27）

### A. Computer Use / 电脑操作

1. CursorTouch/Windows-MCP — 13,264★，MIT，Python，推送 2026-12-27 — **选为 Windows 桌面主执行后端**（MCP stdio）。Snapshot 可带 UIA 元素树，工具面覆盖截图、点击、输入、滚动、拖拽、快捷键、窗口切换。本云主机是 Linux，无法运行其 Windows 服务端，因此用 `mock_windows_mcp`（同协议、同工具名/参数）验证了 MCP 客户端与 Windows 适配层全链路，真实桌面执行标注为未验证。
2. browser-use/browser-use — 124,482★，MIT，Python — 保留为 Web 扩展方向；微信网页版已不可用，首版不接入主链路。
3. openinterpreter/openinterpreter — 69,127★，Apache-2.0，Rust — 不选（不是 GUI 自动化执行层）。
4. Skyvern-AI/skyvern — 23,768★，AGPL-3.0，Python — 不选（AGPL + 仅浏览器场景）。

### B. 视觉识别与 OCR

1. PaddlePaddle/PaddleOCR — 95,047★，Apache-2.0，Python — PP-OCR 模型来源与精度基准；Python 运行时在 Rust 项目中不使用。
2. RapidAI/RapidOCR — 8,934★，Apache-2.0，Python — RapidOCR 的 ONNX Runtime 推理路线被 Rust crate `rapidocr-core` 复用，**成为默认 OCR**。
3. opencv/opencv — 92,205★，Apache-2.0，C++ — 首版无需图像预处理，不引入。
4. JaidedAI/EasyOCR — 30,249★，Apache-2.0 — 不选（PyTorch 体积大）。
5. ultralytics/ultralytics — 64,564★，AGPL-3.0 — 不进默认依赖。

### C. AI Agent 框架

1. langchain-ai/langgraph — 46,860★，MIT，Python — 评估后不采用：全项目 Rust 化后，ContactPilot 的 TaskEngine 是确定性 Rust 状态机（规划→预览→人工批准→执行→回读→报告），场景不需要图式 Agent 框架。
2. crewAIInc/crewAI — 62,301★，MIT，Python — 不选（角色协作型多 Agent，与“先预览再确认”的确定性批处理不匹配）。
3. microsoft/autogen — 62,047★，CC-BY-4.0，已归档 — 不选。
4. modelcontextprotocol/python-sdk — 25,273★，MIT，Python — Python 原型曾实测；Rust 版改用官方 **`rmcp` 3.17.0（Apache-2.0）**，客户端与服务端（mock）均用真实 stdio MCP 验证。

### D. 移动设备控制

1. appium/appium — 22,385★，Apache-2.0，TypeScript — 预留接口，首版不引入 Node 运行时。
2. Genymobile/scrcpy — 159,323★，Apache-2.0，C — 人工辅助镜像工具，不写进代码依赖。
3. openatx/uiautomator2 — 8,616★，MIT — Android 高层 UI 控制候选，无真机未验证。
4. ADB（Android SDK Platform-Tools）— **选为 Android 设备连接基础**：`AdbClient` 实现 devices / exec-out screencap -p / uiautomator dump + cat / input tap / input swipe / input text / keyevent / pm list packages；用假 adb 脚本验证了命令构造，未连接真实设备。

### E. 数据管理

1. SQLAlchemy、Pydantic — Python 专用，不采用。
2. SQLite — 公有领域；Rust 侧用 **`rusqlite` 0.44（MIT，bundled + backup）** 本地优先存储，`Connection::backup` 做备份/恢复，另有 JSON 导出/导入。
3. postgres/postgres — 23,370★，PostgreSQL License — 预留，仅 SQLite 实现。

### F. 微信适配相关（补充调研）

1. cluic/wxauto — 7,517★，Apache-2.0，仅微信 3.9.X，README 禁止生产使用 → 不依赖，只参考其 UIA 思路。
2. cluic/wxauto4 — 233★，无 LICENSE → 不采用。
3. yinkaisheng/Python-UIAutomation-for-Windows — 3,593★，Apache-2.0 → 思路参考（Python 运行时不用）。
4. pywinauto/pywinauto — 6,521★，BSD-3-Clause → 同上。
5. 微信个人号没有公开的联系人管理 API（微信开放平台只覆盖公众号/企业微信）；微信个人号适配只能走“用户授权 + 可见界面 UI 自动化”，不绕过登录验证、不使用逆向协议、不伪造成功。

### G. 本地模型运行时

1. ollama/ollama — 191,588★，MIT，Go — 推荐本地运行 Qwen / DeepSeek / Llama，经 OpenAI 兼容 HTTP 接口接入，可替换。

## 三、Rust 生态选型（实际写入 Cargo.toml 的依赖）

| 组件 | crate / 版本 | 许可证 | 决策 |
| --- | --- | --- | --- |
| OCR | `rapidocr-core` 0.3.1（White-NX/rapidocr-rs，8★） | Apache-2.0 | **采用**，默认特性 `ocr`；PP-OCRv6 small 模型经 ONNX Runtime CPU 本地推理，真实识别合成图（见 docs/testing.md） |
| ONNX Runtime 绑定 | `ort` / `ort-sys` 2.0.0-rc.15（pykeio/ort） | MIT OR Apache-2.0 | 随 rapidocr-core 传递引入；静态链接 ONNX Runtime 1.31.0（MIT） |
| OCR 备选 | `pure-onnx-ocr` / `ocrs` | 无 LICENSE / MPL-2.0 | 不采用：前者无许可证；后者仅拉丁字符，不支持中文 PP-OCR 模型 |
| MCP | `rmcp` 3.17.0（modelcontextprotocol/rust-sdk，4,281★） | Apache-2.0 | **采用**：客户端（TokioChildProcess）+ 服务端（stdio） |
| LLM 编排 | `rig` 0.48.0-rc.3 | MIT | 仅评估：仍是 rc；本项目改为 `reqwest` 直连任意 OpenAI 兼容 `/chat/completions`，LLM 只做可选意图兜底、标签建议、字段候选 |
| HTTP | `reqwest` 0.12（blocking + rustls） | MIT OR Apache-2.0 | 采用 |
| 存储 | `rusqlite` 0.44（bundled, backup） | MIT | 采用 |
| CLI | `clap` 4（derive） | MIT OR Apache-2.0 | 采用 |
| 合成图 | `image` 0.25 + `fontdue` 0.9 | MIT OR Apache-2.0 | 采用：`src/synth.rs` 渲染中文字体联系人页面用于 OCR 测试（标注 synthetic） |
| XML | `roxmltree` 0.20 | MIT OR Apache-2.0 | 采用：解析 `uiautomator dump` |
| 其他 | `serde`/`serde_json` 1、`chrono` 0.4、`uuid` 1、`regex` 1、`thiserror` 2、`tokio` 1、`base64` 0.22、`anyhow` 1（dev） | MIT OR Apache-2.0（tokio 为 MIT） | 采用 |

`cargo tree` 全量许可证清单见 `docs/third-party-licenses.md`（由 `cargo metadata` 生成）。

## 四、最终选型（最终生效）

- 主语言：**Rust**（edition 2021，rustc 1.100.1 可用；原 Python 原型已删除，仓库内无 Python 源码）
- 任务引擎：确定性 Rust 状态机 `TaskEngine`（`src/planner.rs` 规则规划 + 可选 LLM 兜底，`src/engine.rs` 预览/批准/执行/回读/重试/审计）
- 工具协议：`rmcp` 3.17（MCP stdio 客户端 + `mock_windows_mcp` 测试服务端）
- 电脑操作：CursorTouch/Windows-MCP（MIT）经 MCP stdio；`WindowsMcpBackend` / `WindowsMcpScreen`
- 视觉 / OCR：`rapidocr-core` 0.3.1（Apache-2.0，PP-OCRv6 small，ONNX Runtime）；`OcrEngine` trait 可替换；`--no-default-features` 可关闭 OCR
- 手机：ADB + `uiautomator dump` XML + `screencap` OCR（`AdbClient` / `WeChatAndroid`）；未接真机
- 数据：SQLite（rusqlite bundled）+ 备份/恢复 + JSON 导出/导入 + 审计日志
- LLM：OpenAI 兼容协议（Qwen / DeepSeek / Llama / Ollama / vLLM），非权威、只产候选
- 测试替身：`SimulatedPlatform`（平台名 `wechat_sim`，明确标注非真实微信）+ `mock_windows_mcp`（明确标注非真实 Windows）
- 许可证策略：默认依赖只用 MIT / Apache-2.0 / Zlib；AGPL 项目（ultralytics、skyvern）不进入默认依赖

## 五、没有直接复制第三方代码

本项目未复制任何第三方仓库源码；所有集成均通过依赖 crate 的公开 API 或进程间协议（MCP stdio、ADB 命令、OpenAI HTTP）完成。前端/文档/测试夹具均为原创。
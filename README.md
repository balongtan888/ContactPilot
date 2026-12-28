# ContactPilot

**开源 AI 智能联系人管理与 Computer Use 自动化（Rust 全程实现）**

[![Rust](https://img.shields.io/badge/Rust-1.92%2B-orange.svg)](https://www.rust-lang.org/)
[![License: MITNC-1.0](https://img.shields.io/badge/License-MITNC--1.0-red.svg)](LICENSE)
[![CI](https://github.com/balongtan888/ContactPilot/actions/workflows/ci.yml/badge.svg)](https://github.com/balongtan888/ContactPilot/actions/workflows/ci.yml)
[![Status](https://img.shields.io/badge/status-v0.2.0-yellow.svg)](CHANGELOG.md)

ContactPilot 是一个 AI 驱动的联系人整理 Agent：通过 **OCR / Computer Use（MCP）/ ADB** 读取微信联系人界面，用规则 + 可选 LLM 理解与分类联系人，生成统一备注（`姓名-公司-职位`）和标准标签，并在**用户显式确认**后执行批量备注/标签/权限任务，全程审计、可回读验证、可重试、可备份恢复。

> **真实性声明（请先读）**
> - 整个项目**全部用 Rust 编写**（仓库内无 Python 源码）。
> - 云端 Linux 环境没有 Windows 桌面与 Android 真机：桌面/安卓的**真实微信写入路径未验证**，调用会返回 `UnverifiedCapability`，**绝不伪造成功**。
> - 测试中的 `wechat_sim` 是**模拟平台测试替身**，`mock_windows_mcp` 是 **MCP 模拟服务端**，`synth.rs` 生成的是**合成页面**；所有输出都带标注，不冒充真实微信结果。
> - 实际已验证 / 未验证清单见 [docs/testing.md](docs/testing.md) 与 [docs/compatibility.md](docs/compatibility.md)。

---

## 核心特性

| 能力 | 说明 | 状态 |
| --- | --- | --- |
| 自然语言任务规划 | 7 类意图（查无备注 / 按公司 / 长期未联系 / 批量标签 / 批量备注 / 权限 / 未知）；规则优先，未知时回退 OpenAI 兼容 LLM | ✅ 已测试 |
| 统一联系人档案 | 字段带来源（`Ocr/Uia/User/Platform` 可 verified；`Llm/Rule` 仅候选）与置信度；`locked` 保护 | ✅ 已测试 |
| 统一备注规则 | `{name}-{company}-{title}`、个人 `{name}-个人朋友`、回退链、长度 32、冲突/重名检测 | ✅ 已测试 |
| 标准标签体系 | 6 类标签 + 别名 + 规则建议；人工确认写入；`sync` 保留本地标签 | ✅ 已测试 |
| 微信好友权限 | 6 种权限；能力表按 `平台@版本` 默认 `UNKNOWN`，仅 `SUPPORTED` 放行 | ✅ 门禁已测试（真实微信全部 `UNKNOWN`） |
| 批量任务引擎 | 预览 → 人工批准 → 执行 → 回读验证 → 重试 → 报告 → 审计 | ✅ 已测试 |
| OCR | `rapidocr-core` 0.3.1（PP-OCRv6 small，ONNX Runtime）真实 CPU 推理 | ✅ 合成图实测 |
| 桌面 Computer Use | MCP stdio 客户端（rmcp）+ CursorTouch/Windows-MCP 工具面 + `WindowsMcpBackend`/`WindowsMcpScreen` | ⚠️ 仅 mock MCP / 脚本化屏幕验证，**未上真实 Windows** |
| Android | `AdbClient` + `WeChatAndroid`（uiautomator XML + screencap OCR） | ⚠️ 仅假 adb 脚本验证，**未接真机** |
| 重复联系人识别 | 只读检测手机号（归一化 +86/分隔符）、邮箱、同名、同名同公司/相似公司；输出分组、置信度与 `--merge-preview` 合并预览 | ✅ 已测试 |
| 存储 | SQLite（rusqlite bundled）、备份/恢复、JSON 导出/导入、审计、备注历史 | ✅ 已测试 |
| LLM（可选） | OpenAI 兼容 `/chat/completions`（Qwen / DeepSeek / Llama / Ollama / vLLM） | ✅ HTTP 契约用本地假服务测试，未连真实厂商 |

## 快速开始

### 1. 环境要求

- Rust ≥ 1.92（实测 rustc/cargo 1.100.1）、C/C++ 编译器（bundled SQLite 等需要）
- 默认特性 `ocr` 需要 **ONNX Runtime 1.31.0**。`ort-sys` 默认从 cdn.pyke.io 下载的预编译静态库由较新的 GCC/glibc 构建，在 Ubuntu 22.04（GCC 11、glibc 2.35）上链接会报 `_M_replace_cold`、`__isoc23_strtol` 未定义。本项目改用微软官方发布的共享库（仅依赖 glibc ≤ 2.28 / GLIBCXX ≤ 3.4.22）：

```bash
bash scripts/fetch_onnxruntime.sh                 # 下载官方 onnxruntime-linux-x64-1.31.0 到 vendor/onnxruntime（sha256 校验）
sudo bash scripts/fetch_onnxruntime.sh --system   # 可选：安装到 /usr/local/lib 并 ldconfig
# 若未安装到系统库目录：export LD_LIBRARY_PATH="$PWD/vendor/onnxruntime/lib:$LD_LIBRARY_PATH"
cargo build --release                             # 含 OCR（默认）；.cargo/config.toml 已设置 ORT_LIB_LOCATION / ORT_PREFER_DYNAMIC_LINK=1
cargo build --release --no-default-features       # 无 OCR（不链接 ONNX Runtime）
```

`.cargo/config.toml` 把 `ORT_LIB_LOCATION` 指向 `vendor/onnxruntime/lib` 并启用动态链接（`ORT_PREFER_DYNAMIC_LINK=1`）；`ort-sys` 会把 `libonnxruntime.so*` 软链到 `target/debug` 供测试运行。运行时若提示找不到 `libonnxruntime.so.1`，执行上面的 `--system` 或设置 `LD_LIBRARY_PATH`。详见 [docs/compatibility.md §1](docs/compatibility.md)。

### 2. 三分钟体验（simulated 测试替身，非真实微信）

```bash
cp .env.example .env        # 可选；环境变量亦可直接 export
cargo run -- --help

# 1) 看内置演示：同步 wechat_sim 演示联系人并跑 7 条示例指令（只生成预览，不执行）
cargo run -- demo

# 2) 交互式完整流程（默认数据库 ./contactpilot.db）
cargo run -- sync
cargo run -- submit "找出所有没有备注的好友"       # 只读查询，立即完成
cargo run -- submit "按统一规则修改备注"           # 变更类 → 生成操作预览，停在待确认
cargo run -- preview <task_id>                    # 查看逐项 before → after
cargo run -- approve <task_id> --by 你的名字       # 人工确认
cargo run -- execute <task_id> --by 你的名字       # 执行 + 回读验证 + 审计
cargo run -- show <contact_id>                    # 查看联系人、来源、备注修改历史
cargo run -- audit                                # 审计日志

# 3) 一键自动批准（仍生成并记录预览）
cargo run -- run "为指定类别好友开启消息免打扰" --yes --by 你的名字
```

> `demo`、`seed-sim` 与 `--adapter sim` 都会在首次使用时写入 `./contactpilot.sim.json`（8 个演示联系人，`wechat_sim` 测试替身）。

### 3. 配置（环境变量）

完整列表见 [.env.example](.env.example)。最常用的：

| 变量 | 默认 | 说明 |
| --- | --- | --- |
| `CONTACTPILOT_DB_PATH` / `CONTACTPILOT_DB_URL` | `./contactpilot.db` | SQLite 本地库；`sqlite://<path>`、`:memory:` 均可 |
| `CONTACTPILOT_ADAPTER` | `sim` | `sim`（`wechat_sim` 测试替身）\| `wechat-desktop` \| `wechat-android` |
| `CONTACTPILOT_SIM_STATE` | `./contactpilot.sim.json` | simulated 平台状态文件 |
| `CONTACTPILOT_LLM_BASE_URL` / `_API_KEY` / `_MODEL` | 空 | 任意 OpenAI 兼容端点（如 Ollama `http://127.0.0.1:11434/v1`）；不填则只用规则 |
| `CONTACTPILOT_MAX_RETRIES` | `2` | 每项执行重试次数（总尝试 = 1 + 重试） |
| `CONTACTPILOT_OCR_ENGINE` | `rapidocr` | `rapidocr` \| `none` |
| `CONTACTPILOT_MODELS_DIR` | `./models` | OCR 模型缓存目录 |
| `CONTACTPILOT_OCR_MODEL_SET` | `ppocrv6-small` | rapidocr-core 模型集名称 |
| `CONTACTPILOT_OCR_ALLOW_DOWNLOAD` | 空 | `1`/`true` 才允许自动下载缺失模型，否则报 `ModelsMissing` |
| `CONTACTPILOT_WINDOWS_MCP_CMD` / `_ARGS` | 空 | Windows 上启动 Windows-MCP 的命令，如 `uvx` + `--from,windows-mcp,windows-mcp` |
| `CONTACTPILOT_ADB_PATH` / `CONTACTPILOT_ADB_SERIAL` | `adb` / 空 | Android ADB 路径与设备序列号 |
| `CONTACTPILOT_WECHAT_VERSION` | `unknown` | 真实微信版本号，用于权限能力表 `平台@版本` 隔离 |

### 4. OCR 实测（合成图，非真实微信截图）

```bash
bash scripts/fetch_ocr_models.sh   # 可选：用 curl 预下载模型到 ./models（sha256 校验；TLS 代理环境下更稳）
# 生成合成页面并运行真实 RapidOCR（首次会下载模型到 ./models，需允许下载）
CONTACTPILOT_OCR_ALLOW_DOWNLOAD=1 cargo run -- synth-page /tmp/cp_synth.png --title "通讯录" --line "张伟" --line "李娜"
CONTACTPILOT_OCR_ALLOW_DOWNLOAD=1 cargo run -- ocr /tmp/cp_synth.png
```

### 5. MCP 工具探测（无需 Windows）

```bash
CONTACTPILOT_WINDOWS_MCP_CMD=target/debug/mock_windows_mcp cargo run -- mcp-tools
# 或直接看 mock 服务端的 10 个工具：Screenshot / Snapshot / Click / Type / Scroll / Move / Shortcut / Wait / WaitFor / App
```

在真实 Windows 主机上改为：

```bash
CONTACTPILOT_WINDOWS_MCP_CMD=uvx CONTACTPILOT_WINDOWS_MCP_ARGS=--from,windows-mcp,windows-mcp \
  CONTACTPILOT_WECHAT_VERSION=<你的微信版本> cargo run -- --adapter wechat-desktop submit "按统一规则修改备注"
```

> 注意：`wechat-desktop` 目前只实现读路径（扫描/详情解析）；`set_remark` / `set_permission` 会返回 `UnverifiedCapability`（待真实 Windows 微信验证后再放开）。

### 6. 作为 Rust 库使用

```rust
use contactpilot::demo;
use contactpilot::engine::TaskEngine;
use contactpilot::ocr::UnavailableOcrEngine;
use contactpilot::platform::simulated::{SimState, SimulatedPlatform};
use contactpilot::storage::Storage;

let storage = Storage::open(":memory:")?;
let adapter = SimulatedPlatform::new(SimState { contacts: demo::demo_contacts(), ..Default::default() });
let mut engine = TaskEngine::new(&storage, Box::new(adapter), Box::new(UnavailableOcrEngine));
engine.sync_contacts()?;
let plan = engine.submit("按统一规则修改备注")?;      // 只生成预览
engine.approve(&plan.id, "me")?;
let report = engine.execute(&plan.id, "me")?;        // 执行 + 回读验证
println!("{} {} {}", report.succeeded, report.verified, report.failed);
```

完整示例：`cargo run --example quickstart --no-default-features`。

## CLI 命令一览

| 命令 | 作用 |
| --- | --- |
| `init` / `status` | 初始化数据库并探测权限能力 / 查看状态 |
| `seed-sim [--force]` | 写入 simulated 演示联系人（`wechat_sim`，非真实微信） |
| `sync` | 从当前适配器读取联系人并合并到本地库（保留本地已确认标签） |
| `contacts [--search X] [--tag T]` / `show <id>` | 列表 / 详情（来源、verified、备注历史） |
| `duplicates [--merge-preview]` | 只读查找重复联系人候选（分组/依据/置信度），可选显示合并预览 |
| `suggest-tags <id>` / `accept-tag <id> <tag>` | 标签建议（只读）/ 人工确认写入 |
| `submit "<指令>"` | 规划并执行：查询立即完成；变更类生成预览 |
| `preview <task_id>` / `approve` / `reject` / `execute` / `retry` | 预览 → 批准/拒绝 → 执行 → 仅重试失败项 |
| `run "<指令>" [--yes]` | 提交；`--yes` 自动批准并执行（仍记录预览） |
| `tasks` / `audit` / `permissions` / `permission-set <权限> <状态> --evidence ...` | 任务 / 审计 / 权限能力表 / 人工登记能力 |
| `backup <dest>` / `restore <src>` / `export <file>` / `import <file> [--replace]` | 备份恢复 / JSON 导出导入 |
| `ocr <image>` / `mcp-tools` / `synth-page <out> [--title] [--line]` / `demo [--yes]` | OCR 实测 / MCP 工具列表 / 合成页面 / 内置演示 |

全局参数：`--db-url <url>`、`--adapter sim|wechat-desktop|wechat-android`、`--state <sim_state.json>`、`--json`。

## 支持的意图与示例指令

| 指令示例 | 意图 | 行为 |
| --- | --- | --- |
| 找出所有没有备注的好友 | `find_no_remark` | 只读查询，立即返回 |
| 找出同一公司的联系人 / 查找〈公司〉的联系人 | `find_by_company` | 按公司分组或筛选 |
| 找出长期没有整理的联系人（默认 90 天，可带天数） | `find_stale` | 长期未联系/无最近联系记录 |
| 把机器人行业联系人统一分类 / 将供应商联系人批量添加标签「待激活」 | `batch_tag` | 预览 → 确认 → 写本地标签库 |
| 按统一规则修改备注 / 用模板「{name}-{company}」批量修改备注 | `batch_remark` | 预览 → 确认 → 回读验证 |
| 为指定类别好友开启消息免打扰 / 取消所有客户的消息免打扰 | `set_permission` | 能力门禁 → 预览 → 确认 → 回读验证 |
| 其他自然语言 | 规则未知时回退 LLM（若配置） | LLM 只给草稿，仍需预览确认 |

## 安全与隐私设计（要点）

- **事实 vs 推测**：`ContactField::observed()` 在类型层面拒绝 `Llm`/`Rule`；LLM 输出只进 `candidates`，人工确认前不写 `value`。
- **变更必须确认**：`execute` 仅接受 `Approved` 任务；`Rejected` 不可执行。
- **权限门禁**：默认 `UNKNOWN`，仅 `SUPPORTED` 且带验证时间才放行；真实适配器一律 `Unknown`，写入返回 `UnverifiedCapability`。
- **本地优先**：数据只存本地 SQLite；不提交数据库/截图/模型/密钥到 git；LLM 仅在显式配置后启用。
- **审计与回滚**：每次状态变化、每项执行结果、每次备注修改（before/after/任务/操作者）都有记录；`backup`/`restore` 支持恢复。

详见 [docs/security.md](docs/security.md)。

## 测试与验收

```bash
cargo test --no-fail-fast                    # 全量测试（含真实 RapidOCR 合成图测试；首次会下载模型）
cargo test --no-default-features             # 不链接 ONNX Runtime 的测试子集
bash scripts/run_acceptance_checks.sh        # 任务书 10 项验收检查（区分 真实 / 合成·替身 / BLOCKED）
```

测试结果与逐项验收对照见 [docs/testing.md](docs/testing.md)。

## 项目结构

```
src/
  main.rs              CLI（clap）
  lib.rs               模块导出
  models.rs            联系人/字段/标签/备注/权限/任务/预览/报告/审计数据结构 + 不变量
  config.rs            环境变量配置
  storage.rs           SQLite 存储 + 备份/恢复 + 导出/导入
  extract.rs           联系人文本字段抽取
  tagging.rs           标准标签体系 + 规则建议
  remark.rs            备注规则引擎（模板/回退/冲突）
  llm.rs               OpenAI 兼容 LLM 客户端（可选）
  ocr.rs               OcrEngine trait + RapidOcrEngine（rapidocr-core）
  mcp.rs               MCP stdio 客户端（rmcp）
  planner.rs           自然语言 → TaskPlan（规则 + LLM 兜底）
  engine.rs            TaskEngine：预览/批准/执行/回读/重试/审计
  permissions.rs       权限能力表与门禁
  synth.rs             合成页面渲染（image + fontdue，测试夹具）
  demo.rs              wechat_sim 演示夹具 + 7 条示例指令
  platform/
    mod.rs             PlatformAdapter trait、ScreenContext、UiElement
    simulated.rs       wechat_sim 测试替身
    windows.rs         WindowsMcpBackend / WindowsMcpScreen（CursorTouch/Windows-MCP 工具面）
    wechat_desktop.rs  微信桌面端列表/详情解析 + guarded 写入
    adb.rs             ADB 命令封装 + uiautomator XML 解析
    wechat_android.rs  WeChatAndroid 读路径 + guarded 写入
  bin/mock_windows_mcp.rs   本地 MCP 模拟服务端（同工具名/参数）
tests/                 集成测试（storage/foundations/simulated_engine/llm_planner/mcp_client/wechat_desktop/wechat_android/ocr_rapidocr/synth/cli）
examples/quickstart.rs 库用法示例
docs/                  调研/架构/安全/测试/兼容性/许可证/路线图
scripts/run_acceptance_checks.sh 验收脚本
scripts/fetch_onnxruntime.sh 下载官方 ONNX Runtime 1.31.0 共享库（OCR）
scripts/fetch_ocr_models.sh  预下载 PP-OCRv6 small 模型（可选）
.cargo/config.toml           动态链接 ONNX Runtime 的构建配置
```

## 文档索引

- [开源技术调研（最终选型）](docs/open-source-research.md) · [原始数据 JSON](docs/open-source-research.json)
- [架构设计](docs/architecture.md)
- [安全与数据保护](docs/security.md)
- [测试与验收记录](docs/testing.md)
- [兼容性与未验证项](docs/compatibility.md)
- [第三方依赖许可证清单](docs/third-party-licenses.md)
- [路线图](docs/roadmap.md)
- [贡献指南](CONTRIBUTING.md) · [安全策略](SECURITY.md) · [变更日志](CHANGELOG.md)

## 使用的开源项目

| 项目 | 许可证 | 用途 |
| --- | --- | --- |
| [CursorTouch/Windows-MCP](https://github.com/CursorTouch/Windows-MCP) | MIT | Windows Computer Use 的 MCP 工具面（工具名/参数逐项核对） |
| [rapidocr-core](https://github.com/White-NX/rapidocr-rs)（RapidOCR PP-OCR 模型 + ONNX Runtime） | Apache-2.0 | 默认 OCR 引擎 |
| [rmcp](https://github.com/modelcontextprotocol/rust-sdk) | Apache-2.0 | 官方 MCP Rust SDK（客户端 + 模拟服务端） |
| [rusqlite](https://github.com/rusqlite/rusqlite) | MIT | SQLite 存储与备份 |
| [reqwest](https://github.com/seanmonstar/reqwest) / [clap](https://github.com/clap-rs/clap) / [image](https://github.com/image-rs/image) / [fontdue](https://github.com/mooman219/fontdue) / [roxmltree](https://github.com/RazrFalcon/roxmltree) | MIT / Apache-2.0 | HTTP、CLI、合成图、XML |
| ADB（Android SDK Platform-Tools） | Android SDK License | 安卓设备控制（命令封装） |

完整调研（含未采用项目及原因）见 [docs/open-source-research.md](docs/open-source-research.md)；全量许可证见 [docs/third-party-licenses.md](docs/third-party-licenses.md)。

## 已知限制

1. 真实 Windows 微信桌面端的写入（改备注、六种权限）**未验证/未放开**；真实桌面 MCP 服务端未在本环境运行。
2. 真实 Android 真机未接入；安卓写入未实现（guarded）。
3. 平台标签写回微信未实现（标签仅存本地库）。
4. 真实微信上 6 种好友权限的支持情况**全部未知**（`UNKNOWN`），需人工在目标版本上验证后 `permission-set` 登记。
5. iOS 未实现。
6. 真实云端 LLM 未联调（HTTP 契约用本地假 OpenAI 服务验证）；LLM 只做候选与兜底，绝不当事实。

## 许可证

[MIT + NO CLAUDE License（MITNC-1.0）](LICENSE) © 2026 ContactPilot contributors —— 源码可用（Source Available）协议，非 OSI 标准开源、非 Non-Commercial，明确排除 Anthropic / Claude 及相关主体
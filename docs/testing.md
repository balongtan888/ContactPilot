# 测试与验收记录

> 本文件记录 **实际运行结果**（2026-12-27，Linux x86_64 云主机，rustc/cargo 1.100.1，GCC 11，glibc 2.35）。
> 自动生成的逐项验收表见 [acceptance-report.md](acceptance-report.md)（由 `bash scripts/run_acceptance_checks.sh` 产出）。
> 所有“替身 / 合成 / mock”结果均明确标注，**不冒充真实微信结果**。

## 1. 如何运行

```bash
# 1) ONNX Runtime 1.31.0 官方共享库（默认 ocr 特性需要；见 docs/compatibility.md §1）
bash scripts/fetch_onnxruntime.sh
sudo bash scripts/fetch_onnxruntime.sh --system     # 或 export LD_LIBRARY_PATH=$PWD/vendor/onnxruntime/lib
# 2) 可选：预下载 PP-OCRv6 small 模型（否则首次 OCR 测试会尝试自动下载）
bash scripts/fetch_ocr_models.sh

# 全量测试（含真实 RapidOCR 推理；串行执行，约 30s）
cargo test --no-fail-fast -- --test-threads=1
# 不依赖 ONNX Runtime 的测试子集
cargo test --no-default-features -- --test-threads=1
# 10 项验收检查（区分 PASS(real) / PASS(simulated) / PASS(synthetic) / PASS(mock) / BLOCKED）
bash scripts/run_acceptance_checks.sh
# 库用法示例
cargo run --example quickstart --no-default-features
```

## 2. 实测结果汇总（默认特性，`cargo test`）

**56 个集成测试全部通过，0 失败，0 忽略。**

| 测试文件 | 数量 | 结果 | 覆盖内容 |
| --- | --- | --- | --- |
| `tests/storage_test.rs` | 6 | ✅ 通过 | 联系人 upsert/唯一键、标签、备注历史、任务/预览/报告/能力/元数据、审计、`locked` 字段不被覆盖、SQLite 备份/恢复、JSON 导出/导入 |
| `tests/foundations_test.rs` | 14 | ✅ 通过 | 字段来源不变量（`verified` 仅限 Ocr/Uia/User/Platform）、字段抽取（标签 / 分段 / 手机号 / 邮箱 / 姓名启发式）、6 类标签目录 + 别名、标签建议、个人/沉睡判定、备注模板/回退/超长/冲突、规则规划器 7 条示例 + 变体 + 辅助函数 |
| `tests/simulated_engine_test.rs` | 7 | ✅ 通过 | `wechat_sim` 测试替身端到端：备注任务 pending=4/skip=4 → 审批前 execute 被拒 → approve → execute succeeded=4/verified=4 → 状态文件真实变更 → 二次全 skip；reject 不触碰平台；注入 5 次瞬时失败（max_retries=2）首次 PartiallyCompleted(failed=1, attempts=3) → `retry_failed` → Completed；权限任务 8 人放行/跳过/取消；标签任务与 quoted 新标签；只读查询 4/7(6 组)/2/0；`suggest_tags`→`accept_tag` 别名→`sync` 保留本地标签→`accept_field_candidate` |
| `tests/llm_planner_test.rs` | 5 | ✅ 通过 | 本地假 OpenAI HTTP 服务验证 `/chat/completions` 契约（Bearer、model、`response_format=json_object`、messages）；LLM 草稿经规划器后处理（标签别名去重、备注规则合并、权限类型校验）；HTTP 500 / 非 JSON / 未知意图优雅降级为 `Unknown` + 原因；`suggest_tags`/`extract_fields` 只产出候选、丢弃幻觉标签/未知字段；引擎用 LLM 规划 + 字段候选不覆盖已验证值，接受后写 `USER` 来源并审计 |
| `tests/mcp_client_test.rs` | 5 | ✅ 通过 | `rmcp` stdio 客户端驱动真实子进程 `mock_windows_mcp`：10 个工具列表；Snapshot 返回微信窗口元素树；Screenshot 返回 PNG 并落盘；Click/Type 调用与错误块；非对象参数返回 Protocol 错误；`WindowsMcpBackend` 辅助解析；`WindowsMcpScreen` 采集 → `detect_scene=="contact_detail"` / 列表 / 详情解析；未配置命令时报配置错误 |
| `tests/wechat_desktop_test.rs` | 5 | ✅ 通过 | 场景识别（列表 / 详情 / 未知 / 显式 scene 优先）；列表解析 UIA 行优先 + OCR 兜底（过滤公司名等噪声）；详情解析（姓名、备注、电话、公司、职位）；写操作全部返回 `UnverifiedCapability`、`read_permission` 未实现、权限探测 `Unknown`；引擎在桌面适配器上备注执行全部失败且无 `applied` 历史，权限预览全 blocked、报告 Failed |
| `tests/wechat_android_test.rs` | 4 | ✅ 通过 | 假 `adb` 脚本（记录调用）验证 `devices`/`screencap`/`uiautomator dump`/`tap`/`swipe`/`input text`（空格转 `%s`）/`keyevent`/`pm` 及缺失二进制报错；UIAutomator XML 与 bounds 解析；列表扫描（过滤非微信包与 chrome 节点）、截图落盘 `android_0001.png`、OCR 回退、详情页备注/电话；引擎备注全部失败（attempts=1）、权限 blocked、能力 `Unknown` |
| `tests/synth_test.rs` | 3 | ✅ 通过 | 查找本机 CJK 字体；合成列表/详情 PNG 尺寸与字节差异；`render_page` 拒绝零尺寸 |
| `tests/ocr_rapidocr_test.rs` | 3 | ✅ 通过（真实推理） | 禁用特性的 `UnavailableOcrEngine` 明确报错；缺模型且不允许下载 → `ModelsMissing`；未知模型集 → `Engine`；**RapidOCR 0.3.1（PP-OCRv6 small，ONNX Runtime CPU）真实识别** `synth.rs` 合成的联系人详情页与列表页：provider=`rapidocr-core:ppocrv6-small`、所有行 score>0.5、bbox/quad 完整、文本含姓名/公司/职位/电话/备注并可被 `extract_from_text` 正确抽取；列表页含 张伟/李娜/王强 |
| `tests/cli_test.rs` | 4 | ✅ 通过 | 真实 `contactpilot` 二进制 + `wechat_sim`：`seed-sim`→`sync`→`contacts --json`→只读查询（无备注=4）→`submit` 备注只预览→预览 pending=4/skip=4→未批准 execute 被拒→`approve`→`execute`（4 成功/4 跳过/4 回读验证）→平台状态文件断言→`show`/`tasks`/`audit`/`status`；`run` 无 `--yes` 只预览、`--yes` 执行权限 8 人、二次全 skip；`reject` 后不可执行；`permission-set ... unknown` 不覆盖已 `supported`；`backup`/`export`/`import`/`synth-page`/`restore` |

`cargo test --no-default-features`：**53 个测试通过**（`ocr_rapidocr_test` 因 `#![cfg(feature = "ocr")]` 整体跳过）。

`cargo run --example quickstart --no-default-features` 实际输出：同步 8 个演示联系人；“找出所有没有备注的好友”→4；“找出长期没有整理的联系人”→2；备注预览 pending=4/skip=4；执行 succeeded=4 verified=4 skipped=4；二次预览 pending=0 skip=8。

## 3. 任务书 10 项验收对照

状态标签：`PASS(real)` 真实组件实测；`PASS(simulated)` `wechat_sim` 测试替身（非真实微信）；`PASS(synthetic)` 合成页面 + 真实 OCR（非真实微信截图）；`PASS(mock)` `mock_windows_mcp` 经真实 MCP stdio（非真实 Windows）；`BLOCKED` 本环境缺硬件/软件，未验证。

| # | 验收项 | 状态 | 证据 | 未验证 / 限制 |
| --- | --- | --- | --- | --- |
| 1 | 连接电脑并识别目标窗口 | `PASS(mock)` | `mcp_client_test`：rmcp 客户端子进程调用 `mock_windows_mcp`，Snapshot 返回微信窗口元素树，Screenshot 返回真实 PNG；`WindowsMcpScreen` → `contact_detail`/列表解析 | 真实 Windows-MCP / 微信桌面端未运行（本环境无 Windows） |
| 2 | 视觉识别与 OCR 读取联系人页面 | `PASS(synthetic)` | `ocr_rapidocr_test`：RapidOCR（rapidocr-core 0.3.1，PP-OCRv6 small，ONNX Runtime CPU）真实推理合成详情/列表页并抽取字段，score>0.5 | 合成页面由 `synth.rs` 渲染，**不是真实微信截图**；真实窗口截图 OCR 待 Windows/真机 |
| 3 | 提取联系人基础信息 | `PASS(real)` | `foundations_test` 字段抽取/归一化/来源置信度 + `ocr_rapidocr_test` 真实 OCR 文本抽取 | 真实微信 UI 文案变体未覆盖 |
| 4 | AI 对联系人进行分类并生成备注建议 | `PASS(rule+llm-contract)` | `foundations_test` 标签/备注规则 + `llm_planner_test` 本地假 OpenAI 服务验证 LLM 契约、后处理、容错、候选不覆盖事实 | 未连接真实云端 LLM 厂商 |
| 5 | 对一批测试联系人生成标签方案 | `PASS(simulated)` | `simulated_engine_test::batch_tag_from_industry_classification` 等：8 个演示联系人的 batch_tag 预览、quoted 新标签、人工 `accept_tag` | `wechat_sim` 是测试替身；标签只写本地库，未写回微信 |
| 6 | 预览批量修改任务，用户确认后执行 | `PASS(simulated)` | `simulated_engine_test::end_to_end_...`：submit→Previewed(pending=4/skip=4)→审批前 execute 被拒→approve→execute(succeeded=4, verified=4) | 真实微信写入未验证（适配器返回 `UnverifiedCapability`） |
| 7 | 重新读取界面验证修改结果 | `PASS(simulated)` | execute 后 `read_remark`/`read_permission` 回读比对，写 `remark_history(status=applied)` 与 audit；状态文件断言 | 回读来自 `wechat_sim` 状态文件，非真实微信界面 |
| 8 | 失败重试、任务中断、日志记录 | `PASS(simulated)` | `transient_failures_...`：注入 5 次失败 + max_retries=2 → 首次 PartiallyCompleted(failed=1, attempts=3) → `retry_failed` → Completed；`rejected_preview_...`：reject 后不可执行且平台零写入；audit 全量记录 | 真实客户端断连/弹窗中断未模拟 |
| 9 | 验证权限设置的真实支持情况 | `BLOCKED(real)` / `PASS(gate)` | `wechat_desktop_test` / `wechat_android_test`：真实适配器探测全部 `Unknown`，权限预览全 blocked，写操作 `UnverifiedCapability`；仅 `wechat_sim` 替身放行 | **真实微信 6 种权限支持情况全部未验证**（需 Windows/真机人工确认后 `permission-set` 登记） |
| 10 | 数据备份、恢复和隐私保护 | `PASS(real)` | `storage_test` 备份/恢复/导出/导入 + `cli_test` 真实二进制 `backup`/`restore`/`export`/`import`；`.gitignore` 排除 DB/截图/模型/密钥 | 无（本地 SQLite 实测） |
| X1 | CLI 端到端（补充） | `PASS(simulated)` | `run "按统一规则修改备注" --yes`：预览→批准→执行→回读→报告 | 平台为 `wechat_sim` |

## 4. 本轮发现并修复的问题（真实测试驱动）

- **链接失败**：`ort-sys` 从 cdn.pyke.io 下载的 `libonnxruntime.a` 1.31.0 由较新 GCC/glibc 构建，GCC 11 + glibc 2.35 下报 `_M_replace_cold`、`__isoc23_strtol` 未定义；改为官方 `onnxruntime-linux-x64-1.31.0` 共享库动态链接（`scripts/fetch_onnxruntime.sh` + `.cargo/config.toml`）。
- **RapidOCR 测试**：`rapidocr_engine(...).unwrap_err()` 要求 Ok 类型实现 `Debug`（`dyn OcrEngine` 不满足）→ 改为 `match`；合成详情页宽度 720 导致长备注被右边界裁掉（OCR 读成“…-采购”）→ 详情页加宽到 980。
- **抽取**：`联系电话 139 1234 5678`（带空格 + 前缀标签）不被识别 → 手机号正则允许 `[-空格]` 分隔，标签匹配支持后缀（`联系电话`→`phone`）。
- **备注**：`is_personal` 曾把 `relationship=朋友` 的数据字段当作个人关系，导致走了个人模板而非 `{name}-{relationship}` 回退；改为只认显式 `relation=personal`。
- **公司名抽取**：非贪婪正则只截到“科技”；改为贪婪匹配 + 最长后缀。
- **任务引擎**：预览里 `skip` 项执行时 detail 写成 `skip` 而统计只认 `skipped`，导致 failed 虚高；`find_no_remark` 未过滤空备注；`permission-set unknown` 曾覆盖已验证 `supported`，现拒绝降级；`status` 未探测能力表。
- **桌面/安卓解析**：OCR 兜底把公司名当联系人；“好友”作为泛称被误判为标签别名「朋友」；安卓详情判定会被列表页 OCR 行误触发，改为只信任 UIA 节点文本；假 adb 脚本记录参数需 `shift` 去掉 `shell`。
- **CLI/测试夹具**：`write_sim_state_file` 同时接受目录或文件路径；存储列表排序改为 `created_at ASC, rowid ASC` 保证稳定顺序；桌面脚本化屏幕补充上下文；桌面刷新次数与预期对齐。

## 5. 尚未验证 / 未测试项（如实列出）

1. 真实 Windows 微信桌面端（Windows-MCP 服务端、真实截图/UIA 树、改备注与权限 UI 流程）——**未验证**，代码路径返回 `UnverifiedCapability`。
2. 真实 Android 真机（`adb` 输出、微信版本差异、中文输入法）——**未验证**，仅假 adb 脚本。
3. 真实云端 LLM（Qwen / DeepSeek / Ollama 等）——仅本地假 OpenAI 服务验证 HTTP 契约。
4. 真实微信 6 种好友权限支持情况——全部 `UNKNOWN`。
5. 平台标签写回微信、iOS 适配、真实窗口 OCR 端到端——未实现。
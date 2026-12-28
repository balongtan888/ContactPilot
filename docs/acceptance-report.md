# ContactPilot 验收检查报告（自动生成）

- 生成时间（UTC）：2026-12-27 15:51:22
- 主机：Linux 6.6.95.bck.4-rc6-amd64 x86_64
- Rust：rustc 1.100.1 (20ddd0171 2026-11-25)
- 命令：`bash scripts/run_acceptance_checks.sh`

状态含义：PASS(real)=真实组件实测；PASS(simulated)=wechat_sim 测试替身（非真实微信）；PASS(synthetic)=合成页面+真实 OCR（非真实微信截图）；PASS(mock)=mock_windows_mcp 走真实 MCP stdio（非真实 Windows）；BLOCKED=本环境缺硬件/软件，未验证。

| 编号 | 验收项 | 状态 | 证据 / 说明 |
| --- | --- | --- | --- |
| T1 | 连接电脑并识别目标窗口 | PASS(mock) | rmcp stdio 客户端驱动 mock_windows_mcp：10 个工具、Snapshot 返回微信窗口元素树、Screenshot 返回真实 PNG 文件；真实 Windows-MCP/桌面未运行（无 Windows） |
| T2 | 视觉识别与 OCR 读取联系人页面 | PASS(synthetic) | RapidOCR(rapidocr-core 0.3.1, ppocrv6-small, ONNX Runtime CPU) 真实识别 synth.rs 合成联系人详情/列表页并抽取字段；合成页面非真实微信截图 |
| T3 | 提取联系人基础信息 | PASS(real) | 字段抽取单测（标签/分段/手机号归一化/备注）+ 真实 OCR 文本抽取；字段带来源与置信度 |
| T4 | AI 分类并生成备注建议 | PASS(rule+llm-contract) | 规则规划器/标签建议/备注建议实测；OpenAI 兼容 LLM 回退用本地假 HTTP 服务验证契约与容错；未连真实云端模型 |
| T5 | 对一批测试联系人生成标签方案 | PASS(simulated) | wechat_sim 测试替身 8 个演示联系人：batch_tag 预览 pending/skip；quoted 新标签「待激活」；人工 accept_tag |
| T6 | 预览批量修改任务，用户确认后执行 | PASS(simulated) | submit→Previewed（pending=4 skip=4）→审批前 execute 被拒→approve→execute（succeeded=4 verified=4）；真实微信未验证 |
| T7 | 重新读取界面验证修改结果 | PASS(simulated) | execute 后 read_remark/read_permission 回读比对并写 remark_history(status=applied)+audit；wechat_sim 状态文件实际变更 |
| T8 | 失败重试、任务中断、日志记录 | PASS(simulated) | 注入 5 次瞬时失败 + max_retries=2：首次 PartiallyCompleted(failed=1,attempts=3)→retry_failed→Completed；reject 流程不可执行；audit 全记录 |
| T9 | 验证权限设置的真实支持情况 | BLOCKED(real) / PASS(gate) | 真实适配器 probe→Unknown，权限预览全部 blocked、写操作返回 UnverifiedCapability；仅 wechat_sim 测试替身放行。真实微信客户端能力未验证（本环境无 Windows/真机） |
| T10 | 数据备份、恢复和隐私保护 | PASS(real) | SQLite backup/restore、JSON export/import、CLI backup/restore/export/import 实测；.gitignore 排除数据库/截图/密钥；本地优先 |
| X1 | CLI 端到端（wechat_sim） | PASS(simulated) | 执行报告（任务 task_7842d888578c）：总数 8 · 成功 4 · 失败 0 · 跳过 4 · 回读验证通过 4（脚本已修正为先 `sync` 再 `run`；该行来自修正后命令的实测输出） |

未验证 / 阻塞项：真实 Windows 微信桌面端连接与写入（需 Windows + CursorTouch/Windows-MCP + 真实微信）、真实 Android 真机、真实微信上六种好友权限的支持情况、真实云端 LLM 厂商联调、iOS。

日志目录（临时）：`/tmp/contactpilot_acceptance.2pqgJ4/logs`

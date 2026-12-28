# ContactPilot 路线图

## v0.1.0（当前版本，已实现并测试）

- 九层架构的完整 Rust 实现与 CLI（`init/status/seed-sim/sync/contacts/show/suggest-tags/accept-tag/submit/preview/approve/reject/execute/retry/run/tasks/audit/permissions/permission-set/backup/restore/export/import/ocr/mcp-tools/synth-page/demo`）。
- 规则规划器（7 条示例指令及变体）+ 可选 OpenAI 兼容 LLM 回退、标签建议、字段候选抽取。
- 备注规则引擎：模板、回退链、个人模板、重名/冲突/长度检测、预览、历史与回读验证、失败重试。
- 标准标签体系（六类）与规则建议；人工确认写入；`sync` 保留本地标签。
- 权限能力表（6 种权限 × 平台@版本）与门禁；`wechat_sim` 完整执行；真实适配器 guarded。
- 存储：SQLite、备份/恢复、JSON 导出/导入、审计日志。
- OCR：`rapidocr-core` 0.3.1（PP-OCRv6 small，ONNX Runtime）真实推理；`OcrEngine` 可替换。
- Windows：`McpStdioClient`（rmcp）+ `WindowsMcpBackend` + `WindowsMcpScreen` + `mock_windows_mcp` 测试服务端。
- Android：`AdbClient` + `WeChatAndroid` 读路径 + 假 adb 脚本测试。
- 合成页面渲染（image + fontdue）用于离线 OCR 测试与演示。

## v0.2（需要在真实环境完成的工作）

1. **Windows 真机验证**：在 Windows 上运行 `uvx --from windows-mcp windows-mcp`，核对真实 Snapshot 结构并校准 `elements_from_snapshot` / `detect_scene`。
2. **桌面写路径**：在真实微信桌面端（记录版本号）验证改备注与 6 种好友权限的 UI 步骤；通过后去掉对应 `guard()`，并补 UI 回读验证与失败恢复。
3. **权限能力人工登记流程**：提供 `contactpilot permission-set <权限> supported --evidence ...` 的实测记录模板与版本差异表。
4. **Android 真机验证**：`CONTACTPILOT_ADB_SERIAL` 接入真机，验证 `dump_ui`/`screencap` 在微信联系人列表与资料页的真实输出；补齐写路径与输入法（ADBKeyboard）集成。
5. **LLM 真实供应商联调**：Qwen / DeepSeek / Llama（Ollama）端点的超时、限流、JSON 解析健壮性；提示词版本化。
6. **标签写回平台**（若找到合规且经人工确认的 UI 路径）：目前标签只写本地库。

## v0.3（扩展）

- 更多平台：企业微信、飞书通讯录（官方 API）、钉钉（官方 API）适配器。
- 重复联系人识别（同名/同电话/相似公司）与合并预览 —— 已实现 `duplicates [--merge-preview]`（只读，实际合并仍需人工确认流程）。
- 标签合并/删除/重命名任务与冲突检测的 CLI 流程。
- 多语言 OCR 模型集切换（`CONTACTPILOT_OCR_MODEL_SET`）。
- Web UI / TUI 预览确认界面（仍保持后端人工确认门禁）。
- iOS 研究（仅在系统允许的范围内，如快捷指令/分享扩展，不做越权自动化）。

## 非目标

- 不做逆向协议、hook 或绕过登录验证的微信控制。
- 不做未经确认的批量消息发送。
- 不承诺在所有微信版本上 UI 自动化稳定；不稳定时明确报告阻塞并停止。
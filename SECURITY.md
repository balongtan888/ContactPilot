# 安全策略（Security Policy）

## 支持的版本

| 版本 | 支持状态 |
| --- | --- |
| 0.1.x | ✅ 当前版本 |

## 报告漏洞

请**不要**在公开 Issue 中披露安全漏洞。请通过 GitHub 仓库的 Security → Report a vulnerability（私密漏洞报告）提交，或直接联系维护者（仓库主页公开联系方式）。请在报告中包含：

- 受影响版本、操作系统、复现步骤或 PoC；
- 影响评估（数据泄露 / 越权写入 / 绕过确认门禁 / 隐私问题等）；
- 如可能，给出修复建议。

我们在 7 天内确认收到，并在修复发布后致谢（如你愿意）。

## 安全边界（设计即安全）

- 所有变更类任务必须经过 `preview → approve → execute`，`execute` 只接受 `Approved` 任务。
- 只有直接观测来源（OCR / UIA / USER / PLATFORM）能写 `verified=true`；LLM 与规则仅写入 `candidates`。
- 权限能力默认 `UNKNOWN`，仅被验证为 `SUPPORTED` 才放行；真实适配器的写操作在验证前返回 `UnverifiedCapability`。
- 数据本地存储（SQLite），默认不上传；LLM 仅在显式配置后启用。
- 不使用微信逆向协议、不绕过登录验证或设备安全机制，不进行未经允许的批量消息发送。

## 使用注意

- 请勿把 `CONTACTPILOT_LLM_*` 指向不可信的第三方端点：启用后，联系人档案的可搜索文本与用户指令会发送到该端点。
- 请不要把真实数据库、截图、模型文件、`.env` 提交到 git（`.gitignore` 已覆盖）。
- `wechat_sim` / `mock_windows_mcp` 仅用于测试与演示，不应被视为真实微信/Windows 的自动化能力。
# ContactPilot 安全与数据保护

## 1. 合规边界

- 只处理用户**授权访问**的联系人数据；只读取当前屏幕/当前设备上用户可见的资料。
- **不绕过**微信登录验证、设备安全机制或风控；**不使用**未授权的账号协议、hook 或逆向接口（wxauto 等仅作调研参考，不进入依赖）。
- **不进行**未经允许的批量消息发送；本项目只做联系人资料整理（备注/标签/权限），不做群发。
- 微信个人号没有公开的联系人管理 API：所有真实客户端操作只能是“用户授权 + 可见界面 UI 自动化”。未在真实客户端上验证的写入路径直接返回 `UnverifiedCapability`，**不伪造成功**。

## 2. 事实与推测严格分离

| 来源 | 能否 `verified=true` | 写到哪里 |
| --- | --- | --- |
| `Ocr` / `Uia` / `User` / `Platform`（直接观测） | 可以 | `ContactField.value` + `source` + `confidence` |
| `Llm`（模型抽取/推理） | **不可以** | 仅 `ContactField.candidates`（`verified=false`） |
| `Rule`（规则推断） | **不可以** | 仅 `candidates` |

- `ContactField::observed()` 在类型层面拒绝 `Llm`/`Rule`（返回 `UnverifiedSource` 错误）。
- 人工 `accept_field_candidate` / `accept_tag` 后来源变为 `User`，才成为 verified。
- 已 verified 的字段不会被 LLM 候选覆盖；`locked` 字段不会被后续观测覆盖。

## 3. 先预览、再确认、后执行

1. 变更类指令提交后只生成 `OperationPreview`（逐项 before → after、pending/skip/blocked、warnings），任务停在 `Previewed`。
2. `execute` 在 `Approved` 之外的任何状态都返回 `InvalidState`；`Rejected` 不可再批准。
3. 预览与执行使用同一份持久化 payload；执行时对权限任务再次调用 `ensure_allowed`（双保险）。
4. 每个动作都有审计日志（`audit_log`）与备注历史（`remark_history`：before/after/任务 ID/操作者/状态）。

## 4. 权限能力门禁

- 6 种权限（消息免打扰、不看他（她）的朋友圈、不让他（她）看我的朋友圈、仅聊天、置顶聊天、星标好友）按 `平台@版本` 记录能力状态，默认 `UNKNOWN`。
- 只有 `Supported` 且带验证时间才放行；`UnverifiedCapability` 的适配器永远 `probe → Unknown`，其权限预览全部 `blocked`。
- `UNKNOWN` 的探测结果不会覆盖已有的人工登记；`set_verified` 只在人工于真实客户端确认后使用，并写审计（`permission.capability.set`）。
- `wechat_sim` 返回 `Supported` 仅是测试替身行为，证据字符串明确写“测试替身，不代表真实微信能力”。

## 5. 数据存储与隐私

- **本地优先**：默认 `./contactpilot.db`（SQLite，bundled）；不上传通讯录、聊天内容或截图。
- `.gitignore` 排除 `*.db*`、`contactpilot.sim.json`、`models/`、`*.png/*.jpg`、`.env*`；仓库不提交任何真实联系人或密钥。
- LLM 只在显式配置 `CONTACTPILOT_LLM_BASE_URL` + `CONTACTPILOT_LLM_MODEL` 时启用；启用后发送给 LLM 的内容仅限：用户指令、联系人可搜索文本（姓名/公司/职位/标签/备注等本地档案字段，提醒：若连接第三方云端模型，这等同于把该部分资料发往该服务，请自行评估）。不发送聊天记录、不发送截图。
- 审计日志与备注历史保留操作者、时间、before/after，用于追溯与回滚参考（`restore` 恢复数据库备份）。

## 6. 失败处理与可恢复性

- `CONTACTPILOT_MAX_RETRIES`（默认 2）控制每项重试次数（总尝试 = 1 + max_retries）。重试仅针对瞬时错误；全部尝试失败会写入 `failed` 备注历史与审计，不会标记成功。
- `retry_failed` 只重试失败项；`backup` / `restore` 使用 SQLite 在线备份 API。
- 合成测试服务端 `mock_windows_mcp` 支持 `fail_next_type` 注入失败以测试错误路径。

## 7. 已知限制（必须如实告知）

- 真实 Windows 微信桌面端：未在真实 Windows 主机上运行过 `CursorTouch/Windows-MCP`；`WeChatDesktop` 的写入（改备注、改权限）**未实现/未验证**，调用会返回 `UnverifiedCapability`。扫描/详情解析仅在合成上下文与 mock MCP 上验证。
- 真实 Android 微信：`AdbClient` 与 `WeChatAndroid` 只通过假 adb 脚本验证命令构造与解析；未连接真机，未在真实微信上验证；写入 guarded，`read_remark/read_permission` 为 `NotImplemented`。
- 平台标签写入（把标签写进微信）未实现：标签只写本地 ContactPilot 库。
- iOS：未实现（系统限制无法任意控制第三方 App，仅作为独立研究方向）。
- 权限能力：真实微信上任何权限均未验证（全部 `UNKNOWN`），因此真实适配器上权限批量任务一律 `blocked`。
- 供应商/模型：未对接真实云端 LLM 做自动评测；LLM 接入用本地假 OpenAI 服务验证了 HTTP 契约与容错。

## 8. 漏洞报告

见仓库根目录 `SECURITY.md`。
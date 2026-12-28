# ContactPilot 架构设计（Rust 全程实现）

## 1. 设计目标

- **真实可运行**：仓库内每个模块都有真实实现与测试；没有伪代码。
- **不把推测当事实**：只有直接观测来源（OCR / UIA / USER / PLATFORM）能写 `verified=true`；LLM 与规则只能写入 `candidates`。
- **不把预览当执行**：所有变更类任务必须经过 preview → approve → execute → 回读验证 → 审计/备注历史。
- **不把未验证能力当已实现**：权限能力默认 `UNKNOWN`，仅当某平台@版本被验证为 `SUPPORTED` 才放行；真实微信适配器的写操作在没有真机/真客户端验证前一律返回 `UnverifiedCapability`，绝不伪造成功。
- **明确区分真实 / 替身 / 合成**：`wechat_sim` 是测试替身，`mock_windows_mcp` 是 MCP 测试服务端，`synth.rs` 生成的是合成页面；所有输出都带标注。

## 2. 九层模块化架构 → 代码映射

| 层（任务书） | 模块（src/） | 职责 |
| --- | --- | --- |
| 1. AI Agent 层 | `planner.rs`、`llm.rs` | 自然语言 → `TaskPlan`；规则优先，未知时回退可选的 OpenAI 兼容 LLM；LLM 只产出计划草稿 / 标签建议 / 字段候选 |
| 2. Computer Use 层 | `mcp.rs`、`platform/windows.rs`、`bin/mock_windows_mcp.rs` | `McpStdioClient`（rmcp over stdio）；`WindowsMcpBackend` 按 CursorTouch/Windows-MCP 的真实工具名与参数发调用；`WindowsMcpScreen` 把 Screenshot+Snapshot 接到桌面适配器；`mock_windows_mcp` 是本地测试服务端 |
| 3. Mobile Automation 层 | `platform/adb.rs`、`platform/wechat_android.rs` | ADB 命令封装（devices/screencap/uiautomator dump/input）；`WeChatAndroid` 读路径（UIA 列表 + OCR 兜底 + 详情页解析），写路径 guarded |
| 4. Vision 层 | `ocr.rs`、`extract.rs`、`synth.rs` | `OcrEngine` trait；`RapidOcrEngine`（rapidocr-core + ONNX Runtime，默认特性 `ocr`）；`UnavailableOcrEngine` 失败即报错；字段抽取规则；合成页面渲染器（测试夹具） |
| 5. Contact Intelligence 层 | `tagging.rs`、`remark.rs`、`models.rs` | 标准标签体系（六类 + 别名 + 规则建议）；统一备注规则与模板回退、重名/冲突/长度检测；统一联系人档案与来源模型 |
| 6. Permission 层 | `permissions.rs`、`models.rs` | 六种微信好友权限；能力表按 `平台@版本` 存储；`ensure_allowed` 门禁；`set_verified` 人工登记 |
| 7. Task Engine 层 | `engine.rs`、`planner.rs` | 提交 → 选择联系人 → 预览 → 批准/拒绝 → 执行（逐项重试、回读验证）→ 报告；查询类只读立即完成；`retry_failed` 只重试失败项 |
| 8. Adapter 层 | `platform/mod.rs`（`PlatformAdapter` trait）、`simulated.rs`、`wechat_desktop.rs`、`wechat_android.rs` | 统一读写接口；`wechat_sim` 测试替身完整实现；真实适配器读路径尽力实现、写路径 guarded |
| 9. Storage 层 | `storage.rs`、`config.rs` | SQLite（rusqlite bundled）：contacts、tags、remark_history、tasks、previews、reports、capabilities、audit、meta；备份/恢复、JSON 导出/导入 |

横切：`main.rs`（clap CLI）、`demo.rs`（wechat_sim 演示夹具与 7 条示例指令）、`lib.rs`（模块导出）。

## 3. 数据流

```
自然语言指令
   │ planner.plan()  (规则 → 可选 LLM 兜底)
   ▼
TaskPlan (intent / params / filters)
   │ intent 是查询？──是──▶ 只读查询（select_contacts + 结果写回 plan.params.result）→ Completed
   │ 否
   ▼
select_contacts() + 意图处理器（备注/标签/权限）
   ▼
OperationPreview（pending / skip / blocked + counts + warnings）  ← 持久化，任务状态 Previewed
   │ 必须显式 approve（CLI: approve <task_id>）
   ▼
Approved → execute()：
   ├─ remark: set_remark → read_remark 回读 == 目标 → verified；重试 max_retries；写 remark_history + audit
   ├─ permission: ensure_allowed(平台@版本, kind) 再检查一次 → set_permission → read_permission 回读
   └─ tag: 写本地标签库（平台标签 API 未验证，本地为准）
   ▼
ExecutionReport（total/succeeded/failed/skipped/verified + 每项 attempts）→ 任务状态 Completed / PartiallyCompleted / Failed
```

## 4. 任务状态机

`Planned → Previewed → Approved → Executing → Completed | PartiallyCompleted | Failed`
`Previewed → Rejected`（拒绝后不可再批准/执行）；`PartiallyCompleted → (retry_failed) → Completed`。

- `execute` 只允许 `Approved`；`approve/reject` 只允许 `Previewed`。
- 报告状态判定：有失败且无成功 → `Failed`；有失败且有成功 → `PartiallyCompleted`；无失败但 `succeeded==0 && blocked>0`（全部被门禁拦下）→ `Failed`；其余 `Completed`。
- 查询类任务（`FindNoRemark` / `FindByCompany` / `FindStale`）不产生预览，立即 `Completed`；`Unknown` 意图 → `Failed` 并给出提示。
- 每次状态变化写审计日志（`task.submitted`、`preview.created`、`task.approved`、`task.rejected`、`task.executed`、`remark.applied` 等）。

## 5. 联系人与来源模型（`models.rs`）

- `ContactProfile`：`platform` + `platform_key` 唯一；`nickname`、`remark`、`fields: BTreeMap<String, ContactField>`、`tags`、`relation`、`origin`、`created_at/updated_at`。
- `ContactField`：`value: Option<String>`、`candidates: Vec<String>`、`verified`、`locked`、`source: Option<FieldSource>`。`ContactField::observed()` 拒绝 `Llm`/`Rule`（`UnverifiedSource`）；`ContactField::inferred()` 只接受 `Llm`/`Rule`（`InvalidInferredSource`）且 `value=None`。人工 `accept_candidate` 后来源变 `User` 并 verified。
- `locked` 字段不会被后续观测覆盖。
- 完整度 = 5 个核心字段（name/company/title/phone/email）中有值的比例。

## 6. 备注规则（`remark.rs`）

- 默认模板 `{name}-{company}-{title}`，分隔符 `-`，`max_length=32`，个人关系（`relation=personal`）用 `{name}-个人朋友`。
- 回退链：`{name}-{company}` → `{name}-{relationship}` → `{name}`；缺失占位符折叠多余分隔符。
- 状态：`Ok` / `Unchanged` / `MissingName` / `TooLong` / `Conflict` / `InvalidChars`。`Conflict` 包含“同一批次多个联系人提出相同备注”和“与库内其他联系人已有备注冲突”；另记录重名提示。
- 修改前保存 `before` 到 `remark_history`，执行后保存 `after`、任务 ID、操作者、状态（applied/failed/unverified）。

## 7. 标签体系（`tagging.rs`）

六类：商务关系（客户/供应商/合作伙伴/投资人）、个人关系（家人/亲戚/朋友/同学）、行业类别（人工智能→别名 AI、机器人、智能制造、电子、机械、软件）、业务价值（高价值→重点联系人、潜在客户、普通联系人）、联系状态（新联系→新好友、活跃→经常联系、沉睡→长期未联系）、管理等级（A级/B级/C级/D级，别名 A/B/C/D、A类…）。

- `suggest()` 纯规则打分（公司/职位/行业/标签/最近联系时间/关系），已有标签不重复建议；ASCII 关键词做词边界匹配（`ai` 不会命中 `email`）。
- 建议是候选；`accept_tag` 人工确认后才写入；`sync` 合并时保留本地已确认标签。
- 平台标签写入 API 未验证：批量加标签只写本地标签库，不谎称已在微信里打标签。

## 8. 权限层（`permissions.rs`）

- 六种权限：消息免打扰、不看他（她）的朋友圈、不让他（她）看我的朋友圈、仅聊天、置顶聊天、星标好友。
- 能力表主键 `(platform, kind, app_version)`，状态：`Supported / Unsupported / Unknown / Blocked`；`UNKNOWN` 不会覆盖已有的非 UNKNOWN 记录；`set_verified` 供人工在真实客户端确认后登记。
- `ensure_allowed`：只有 `Supported && verified_at.is_some()` 才放行，否则预览项 `blocked`、执行期再次拒绝。
- 适配器默认 `probe_permission → Unknown`；`wechat_sim` 返回 `Supported`（证据明确写“测试替身，不代表真实微信能力”）。

## 9. 适配器契约（`platform/mod.rs`）

```rust
pub trait PlatformAdapter {
    fn platform(&self) -> &str;
    fn app_version(&self) -> &str;
    fn scan_contacts(&mut self, ocr: &mut dyn OcrEngine) -> Result<Vec<ContactProfile>, PlatformError>;
    fn refresh_contact(&mut self, platform_key: &str) -> Result<Option<ContactProfile>, PlatformError>;
    fn set_remark(&mut self, platform_key: &str, new_remark: &str) -> Result<(), PlatformError>;
    fn read_remark(&mut self, platform_key: &str) -> Result<Option<String>, PlatformError>;
    fn set_permission(&mut self, platform_key: &str, kind: PermissionKind, enabled: bool) -> Result<(), PlatformError>;
    fn read_permission(&mut self, platform_key: &str, kind: PermissionKind) -> Result<Option<bool>, PlatformError>;
    fn probe_permission(&mut self, kind: PermissionKind) -> CapabilityStatus;
}
```

| 适配器 | 平台名 | 读路径 | 写路径 | 状态 |
| --- | --- | --- | --- | --- |
| `SimulatedPlatform` | `wechat_sim` | 完整（JSON 状态文件） | 完整（set_remark / set_permission 写状态文件并记录 actions；可注入瞬时失败） | 测试替身，**非真实微信** |
| `WeChatDesktop` | `wechat_desktop` | ScreenSource（真实为 `WindowsMcpScreen`：Screenshot+Snapshot+OCR）→ 列表/详情解析 | 返回 `UnverifiedCapability` | 桌面真实写入未验证 |
| `WeChatAndroid` | `wechat_android` | `adb dump_ui` + `screencap` + OCR → `scan_from_nodes` | 返回 `UnverifiedCapability`；`read_remark/read_permission` 为 `NotImplemented` | 真机写入未验证 |

`MockWindowsMcp`（`mock_windows_mcp` 二进制）实现与 `CursorTouch/Windows-MCP` 相同的 10 个工具名与参数校验，用于无 Windows 环境下的协议级测试。

## 10. 存储层（`storage.rs`）

表：`contacts`（JSON 档案 + platform/key 唯一）、`contact_tags`、`remark_history`、`tasks`、`previews`、`reports`、`permission_capabilities`、`audit_log`、`meta`。
能力：upsert（同 platform+key 复用 id 与 created_at）、按标签查询、备份（SQLite backup API）、从备份恢复、JSON 导出/导入（replace 或 merge）。

## 11. 配置（`config.rs`）

全部来自环境变量（见 `.env.example`）：`CONTACTPILOT_DB_PATH/DB_URL`、`CONTACTPILOT_ADAPTER`、`CONTACTPILOT_SIM_STATE`、`CONTACTPILOT_LLM_*`、`CONTACTPILOT_MAX_RETRIES`、`CONTACTPILOT_OCR_ENGINE/MODELS_DIR/OCR_MODEL_SET/OCR_ALLOW_DOWNLOAD`、`CONTACTPILOT_WINDOWS_MCP_CMD/ARGS`、`CONTACTPILOT_ADB_PATH/SERIAL`、`CONTACTPILOT_WECHAT_VERSION`。

## 12. 扩展点

- 新平台：实现 `PlatformAdapter` 并在 `main.rs` 的 `--adapter` 选择中注册。
- 新 OCR：实现 `OcrEngine`。
- 新意图：`TaskIntent` + `planner.rs` 规则/LLM prompt + `engine.rs` 预览/执行分支。
- 新标签：`tagging.rs` 的 `TagCatalog` 或外部 JSON 目录。
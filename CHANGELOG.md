# Changelog

本项目遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/) 风格。

## [0.18.0] - 2027-01-02

### Added
- 新增 vCard 3.0 导出：`vcard` 模块提供 `contact_to_vcard`/`contacts_to_vcard`，输出 CRLF 换行的 `FN`/`N`/`ORG`/`TITLE`/`TEL`/`EMAIL`/`NOTE`/`CATEGORIES`，并转义反斜杠、分号、逗号与换行；新增 CLI `export-vcf <file>` 并写入 `db.export_vcf` 审计记录；新增单元与 CLI 回归测试。
- `contacts` 命令新增 `--company <关键词>`，按 company 字段大小写不敏感包含过滤；新增 CLI 回归测试。

## [0.17.0] - 2027-01-01

### Fixed
- `OcrResult::mean_confidence` 将 NaN/Infinity 行置信度按 0 处理，避免单行异常分数让整页置信度变成 NaN；新增回归测试。
- `extract_from_lines` 对非有限平均置信度回退到保守下限 0.3，修复所有抽取字段置信度被污染为 NaN 的问题；新增回归测试。

## [0.16.0] - 2026-12-30

### Fixed
- `ContactField::observed`/`inferred` 拒绝 NaN/Infinity 置信度并返回 `InvalidConfidence`，修复 `clamp(0,1)` 对非有限值失效、置信度序列化异常的问题；新增回归测试。
- 操作预览解析 `params.rule` 改为严格校验：字段缺失使用默认规则，但只要显式提供畸形规则（非对象、字段类型错误）即返回 `InvalidState`，不再静默回退默认模板生成错误备注；新增回归测试。

## [0.15.0] - 2026-12-30

### Fixed
- `select_contacts` 严格校验 filters：必须为对象，仅接受 company/tag/category（字符串）与 same_company（布尔），未知字段或错误类型返回 InvalidState，不再静默忽略并扩大批量写入选人范围；同时把公司关键词小写化与分类标签计算移出逐联系人闭包，减少重复分配；新增预览畸形 filters 回归测试。
- `Storage::list_tasks` / `list_audit` 在绑定 SQLite `LIMIT` 前校验 usize→i64 转换，超限返回明确错误，避免溢出为负数后 `LIMIT -1` 变为无限制返回全表；新增超限回归测试。

## [0.14.0] - 2026-12-29

### Fixed
- LLM 解释结果严格校验 `params`/`filters` 必须为 JSON 对象，非对象返回明确解析错误，避免畸形 filters 被静默忽略扩大选人范围；置信度统一限制到 [0,1] 并拒绝非有限值，修复超大值转 f32 溢出；新增回归测试。
- 计划器将批量备注 `max_length` 限制在 1–256，权限任务保留畸形 `enabled` 原值并在预览阶段要求必须为布尔值，修复字符串 `"false"` 被默认为 true 误开权限；新增回归测试。

## [0.13.0] - 2026-12-29

### Fixed
- LLM 客户端校验超时配置：非有限值（NaN/Infinity）返回明确配置错误，超大有限值限制在 24 小时内，避免 `Duration::from_secs_f64` 在配置异常时 panic；新增回归测试。

## [0.12.0] - 2026-12-29

### Fixed
- `Storage::restore` 改为两阶段原子恢复：先校验备份完整性与目标排除，随后复制到同目录唯一临时文件并同步落盘，再关闭连接、清理 SQLite 旁路文件并原子替换；失败时保留或重新打开原数据库连接与数据并清理临时文件；新增 Unix 暂存失败回归测试。

## [0.11.0] - 2026-12-29

### Fixed
- `Storage::import_json` 在删除现有联系人前先校验 `contacts` 数组与全部联系人数据，并把替换与写入放入同一事务；修复畸形导入清空已有联系人、缺失 `contacts` 字段却执行替换删除、或中途失败留下部分数据的问题；新增原子导入回归测试。
- 备注模板 `render_optional` 改为按模板片段清理缺失占位符与分隔符，不再对已渲染字段值做全局分隔符替换或边界裁剪，保留公司名等字段自带的末尾标点与重复分隔符；新增回归测试。

## [0.10.0] - 2026-12-29

### Fixed
- `Storage::restore` 拒绝备份源与当前活动数据库为同一文件（含符号链接与硬链接），避免误把当前数据库当作备份源复制回自身导致截断损坏；新增存活数据保护回归测试。
- `Storage::export_json` 导出任务与审计记录时不再按 10,000 条截断，完整保留全部历史；新增超过 10,000 条审计记录仍完整导出的回归测试。
- Windows MCP 截图目录改为每个后端实例独立的 UUID 子目录，修复并发实例共用 `contactpilot_screenshots/shot_00001.png` 相互覆盖、读到半写文件导致 PNG 校验失败的问题；新增并发隔离回归测试。

## [0.9.0] - 2026-12-29

### Fixed
- 文本抽取的标签映射改为精确匹配、后缀名词优先、最后前缀回退，`公司邮箱`、`工作邮箱` 等复合标签归入 `email`，不再被 `公司` 前缀误判为 `company`；`手机号码` 等标签保持正确映射；新增复合标签回归测试。

## [0.8.0] - 2026-12-29

### Fixed
- `Storage::backup` 改为先写入同目录唯一临时文件，成功后原子重命名覆盖目标，备份失败不再破坏已有备份；拒绝把目标指向当前打开的活动数据库文件，避免误删运行中的库；补充回归测试。

## [0.7.0] - 2026-12-29

### Changed
- 文本抽取的 3 个正则改为 `OnceLock` 静态缓存，批量处理 OCR 文本时不再每次调用都重新编译正则。

### Fixed
- `last_contact` 为未来日期时不再被标记为“活跃”并输出负的“距今”天数，避免脏日期污染联系状态；补充回归测试。

## [0.6.0] - 2026-12-29

### Changed
- 备注模板渲染复用 `OnceLock` 缓存的正则，并改为单遍构造输出，避免批量生成备注时每个联系人都重复编译正则和反复整串替换。

### Fixed
- 字段值中包含 `{placeholder}` 时不再被二次展开；分隔符按字面量处理，不再因 `regex::escape` 破坏 `.`、`+` 等分隔符的折叠逻辑；补充回归测试。

## [0.5.0] - 2026-12-29

### Changed
- 重复联系人检测预计算每个联系人的规范化公司名、字符数与 bigram 集合，同名分组内不再对每一对联系人重复规范化和构建集合，消除 O(k²) 重复分配。
- `normalize_phone` 去掉 86 国家码改为原地 `drain`，避免额外字符串分配。

### Added
- 新增 80 个同名不同公司联系人的重复检测分组回归测试。

## [0.4.0] - 2026-12-29

### Fixed
- `Storage::restore` 关闭旧连接后清理残留 WAL/SHM/journal 边车文件、复制备份并重新应用 PRAGMA，修复恢复后 journal_mode 等连接设置丢失及旧 WAL 回放风险。
- `delete_contact` 使用事务同时删除联系人与标签，避免半删除。

### Changed
- 增加 `idx_contacts_platform_created` 索引支撑按平台列表查询。

## [0.3.0] - 2026-12-28

### Changed
- 重复联系人分组先把边按最终并查集根节点分桶，复杂度由 O(分组数 × 边数) 降为 O(边数 + 分组数)。
- SQLite 启用 WAL、`synchronous=NORMAL`、`busy_timeout=5000` 与 `temp_store=MEMORY`，并为备注历史、任务状态、预览、执行记录、审计与标签补齐索引。

## [0.2.0] - 2026-12-28

### Added

- `contactpilot duplicates [--merge-preview]`：只读重复联系人检测（归一化手机号 / 邮箱 / 同名 / 同名同公司或相似公司），按并查集分组，输出去重依据、置信度与可选合并预览（`src/dedupe.rs`，5 个单元测试）。
- 统一工程化：新增 Issue 模板、PR 模板与 Dependabot 配置，README 增加 CI 徽章并更新状态徽章，版本升级到 0.2.0。

### Changed

- 许可协议由 Apache-2.0 改为 **MIT + NO CLAUDE License（MITNC-1.0）**（源码可用协议，非 OSI 标准开源，非 Non-Commercial，排除 Anthropic / Claude 及相关主体）；`Cargo.toml` 改为 `license-file = "LICENSE"`，同步更新 README / CONTRIBUTING。
- 新增 `CODE_OF_CONDUCT.md` 与 GitHub Actions CI。

## [0.1.0] - 2026-12-27

首个公开版本：ContactPilot 全程 Rust 实现（从 Python 原型完整重写）。

### Added

- **核心模型**：`ContactProfile` / `ContactField`（observed vs inferred 类型级隔离、`locked`、来源与置信度）、标签、备注规则、权限能力、任务/预览/报告/审计结构。
- **存储**：SQLite（rusqlite bundled）联系人/标签/备注历史/任务/预览/报告/权限能力/审计/元数据；`backup`/`restore`（SQLite backup API）；JSON `export`/`import`。
- **抽取与规则**：中文联系人文本字段抽取（姓名/公司/职位/电话/邮箱/备注）；标准标签体系（六类 + 别名 + 规则建议 + ASCII 词边界匹配）；备注规则引擎（模板/回退链/个人模板/冲突与重名/长度限制）。
- **规划器**：规则规划 7 类意图及变体；未知指令可回退 OpenAI 兼容 LLM（`reqwest`），LLM 失败优雅降级。
- **任务引擎**：预览 → 批准/拒绝 → 执行 → 回读验证 → 失败重试（`max_retries`）→ `retry_failed` → 报告；只读查询立即完成；审计日志。
- **权限层**：6 种微信好友权限；能力表按 `平台@版本` 默认 `UNKNOWN`；`ensure_allowed` 门禁；`set_verified` 人工登记。
- **平台适配器**：`wechat_sim` 测试替身（完整读写、瞬时失败注入、状态文件）；`WeChatDesktop`（Windows-MCP via MCP，读路径 + guarded 写入）；`WeChatAndroid`（ADB uiautomator + screencap OCR，读路径 + guarded 写入）。
- **MCP**：`rmcp` 3.17 stdio 客户端 `McpStdioClient`；`WindowsMcpBackend` / `WindowsMcpScreen`（Screenshot/Snapshot/Click/Type/Scroll/Move/Shortcut/Wait/WaitFor/App 参数与 CursorTouch/Windows-MCP 对齐）；`mock_windows_mcp` 本地 MCP 模拟服务端。
- **OCR**：`OcrEngine` trait；`RapidOcrEngine`（`rapidocr-core` 0.3.1，PP-OCRv6 small，ONNX Runtime，`ocr` 默认特性）；`UnavailableOcrEngine` 明确报错。
- **合成页面**：`synth.rs`（image + fontdue）渲染中文联系人列表/详情页，用于离线 OCR 测试。
- **CLI**：`init/status/seed-sim/sync/contacts/show/suggest-tags/accept-tag/submit/preview/approve/reject/execute/retry/run/tasks/audit/permissions/permission-set/backup/restore/export/import/ocr/mcp-tools/synth-page/demo`，支持 `--json`。
- **测试**：10 个集成测试文件（storage/foundations/simulated_engine/llm_planner/mcp_client/wechat_desktop/wechat_android/ocr_rapidocr/synth/cli）+ 文档；`scripts/run_acceptance_checks.sh` 验收脚本。
- **文档**：README、架构、安全、测试、兼容性、第三方许可证、路线图、调研报告、贡献指南、安全策略。

### Known limitations

- 真实 Windows 微信桌面端写入与真实 Android 真机未验证（适配器 guarded）。
- 真实微信上六种权限支持情况未知（全部 `UNKNOWN`）。
- 平台标签写回未实现（标签仅本地库）。
- iOS 未实现。
- 真实云端 LLM 未联调（HTTP 契约用本地假服务测试）。

[0.1.0]: https://github.com/balongtan888/ContactPilot/releases/tag/v0.1.0
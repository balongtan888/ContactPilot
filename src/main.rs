//! `contactpilot` command-line interface.

use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};
use serde_json::{json, Value};

use contactpilot::config::Settings;
use contactpilot::dedupe::{find_duplicates, DuplicateGroup};
use contactpilot::demo;
use contactpilot::engine::{contact_summary, EngineError, TaskEngine};
use contactpilot::llm::LlmClient;
use contactpilot::models::{
    CapabilityStatus, ExecutionReport, OperationPreview, PermissionKind, TaskPlan, TaskStatus,
    PROFILE_FIELD_KEYS,
};
use contactpilot::ocr::{self, OcrEngine, UnavailableOcrEngine};
use contactpilot::permissions::PermissionManager;
use contactpilot::platform::adb::AdbClient;
use contactpilot::platform::simulated::{SimState, SimulatedPlatform};
use contactpilot::platform::wechat_android::WeChatAndroid;
use contactpilot::platform::wechat_desktop::WeChatDesktop;
use contactpilot::platform::windows::{WindowsMcpBackend, WindowsMcpScreen};
use contactpilot::platform::PlatformAdapter;
use contactpilot::storage::Storage;
use contactpilot::synth;

#[derive(Parser, Debug)]
#[command(
    name = "contactpilot",
    version,
    about = "ContactPilot — 开源 AI 智能联系人管理与 Computer Use 自动化（全程 Rust）"
)]
struct Cli {
    /// 数据库 URL（sqlite://path / :memory: / 纯路径）；默认取 CONTACTPILOT_DB_URL 或 CONTACTPILOT_DB_PATH
    #[arg(long, global = true)]
    db_url: Option<String>,
    /// 平台适配器：sim（默认，simulated 测试替身）| wechat-desktop | wechat-android
    #[arg(long, global = true)]
    adapter: Option<String>,
    /// simulated 平台的状态文件（默认 CONTACTPILOT_SIM_STATE 或 ./contactpilot.sim.json）
    #[arg(long, global = true)]
    state: Option<String>,
    /// 输出 JSON
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// 初始化数据库并探测权限能力
    Init,
    /// 查看数据库与当前平台状态
    Status,
    /// 写入 simulated 平台的演示数据（wechat_sim，非真实微信）
    SeedSim {
        #[arg(long)]
        force: bool,
    },
    /// 从平台读取联系人并合并到本地库
    Sync,
    /// 列出联系人
    Contacts {
        #[arg(long)]
        search: Option<String>,
        #[arg(long)]
        tag: Option<String>,
        /// 只显示 company 字段包含该关键词的联系人（大小写不敏感）
        #[arg(long)]
        company: Option<String>,
    },
    /// 查找重复联系人候选（只读；--merge-preview 显示合并预览，不写库）
    Duplicates {
        #[arg(long)]
        merge_preview: bool,
    },
    /// 查看单个联系人详情
    Show { contact_id: String },
    /// 给出标签建议（只读，不写入）
    SuggestTags { contact_id: String },
    /// 人工确认一个标签
    AcceptTag {
        contact_id: String,
        tag: String,
        #[arg(long, default_value = "user")]
        by: String,
    },
    /// 提交自然语言指令：查询直接完成；变更类生成操作预览
    Submit { instruction: String },
    /// 查看某个任务的预览
    Preview { task_id: String },
    /// 批准一个待确认任务
    Approve {
        task_id: String,
        #[arg(long, default_value = "user")]
        by: String,
    },
    /// 拒绝一个待确认任务
    Reject {
        task_id: String,
        #[arg(long, default_value = "user")]
        by: String,
    },
    /// 执行一个已批准任务（回读验证 + 审计）
    Execute {
        task_id: String,
        #[arg(long, default_value = "user")]
        by: String,
    },
    /// 仅重试失败项
    Retry {
        task_id: String,
        #[arg(long, default_value = "user")]
        by: String,
    },
    /// 提交指令；--yes 时自动批准并执行（预览仍会生成并记录）
    Run {
        instruction: String,
        #[arg(long)]
        yes: bool,
        #[arg(long, default_value = "user")]
        by: String,
    },
    /// 列出最近任务
    Tasks {
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// 查看审计日志
    Audit {
        #[arg(long, default_value_t = 30)]
        limit: usize,
    },
    /// 查看当前平台/版本的权限能力表
    Permissions,
    /// 人工登记权限能力探测结果（如 supported）
    PermissionSet {
        kind: String,
        status: String,
        #[arg(long)]
        evidence: String,
    },
    /// 备份 SQLite 数据库
    Backup { dest: String },
    /// 从备份恢复数据库
    Restore { src: String },
    /// 导出 JSON
    Export { file: String },
    /// 导出 vCard 3.0（.vcf）
    ExportVcf { file: String },
    /// 从 JSON 导入联系人
    Import {
        file: String,
        #[arg(long)]
        replace: bool,
    },
    /// 对图片运行 OCR（验证 OCR 引擎）
    Ocr { image: String },
    /// 启动 Windows-MCP（或 mock_windows_mcp）并列出工具
    McpTools,
    /// 生成合成联系人页面 PNG（测试用，非真实微信截图）
    SynthPage {
        out: String,
        #[arg(long, default_value = "通讯录")]
        title: String,
        #[arg(long)]
        line: Vec<String>,
    },
    /// 演示：同步 simulated 联系人并跑 7 条示例指令
    Demo {
        #[arg(long)]
        yes: bool,
        #[arg(long, default_value = "user")]
        by: String,
    },
}

fn print_duplicate_group(g: &DuplicateGroup) {
    println!(
        "  {}（{} 人，置信度 {:.2}，依据：{}）",
        g.group_id,
        g.contacts.len(),
        g.confidence,
        g.reasons.join("、")
    );
    for c in &g.contacts {
        println!(
            "    - {} | {} | {} | 电话：{} | 公司：{} | 标签：{}",
            c.id,
            c.platform,
            c.display_name,
            c.phone.as_deref().unwrap_or("（无）"),
            c.company.as_deref().unwrap_or("（无）"),
            if c.tags.is_empty() {
                "（无）".to_string()
            } else {
                c.tags.join("、")
            }
        );
    }
    if let Some(preview) = &g.merge_preview {
        println!(
            "    合并预览（仅展示）：{} | 标签：{}",
            preview
                .fields
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("，"),
            if preview.tags.is_empty() {
                "（无）".to_string()
            } else {
                preview.tags.join("、")
            }
        );
    }
}

fn status_label(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Planned => "已规划",
        TaskStatus::Previewed => "待确认（预览已生成）",
        TaskStatus::Approved => "已批准",
        TaskStatus::Rejected => "已拒绝",
        TaskStatus::Cancelled => "已取消",
        TaskStatus::Executing => "执行中",
        TaskStatus::Completed => "已完成",
        TaskStatus::PartiallyCompleted => "部分完成",
        TaskStatus::Failed => "失败",
    }
}

fn print_plan(plan: &TaskPlan, as_json: bool) {
    if as_json {
        println!("{}", serde_json::to_string_pretty(plan).unwrap_or_default());
        return;
    }
    println!("任务 {}：{}", plan.id, plan.title);
    println!(
        "  状态：{}  意图：{:?}  规划器：{}",
        status_label(plan.status),
        plan.intent,
        plan.planner
    );
    if !plan.summary.is_empty() {
        println!("  说明：{}", plan.summary);
    }
    if let Some(preview) = &plan.preview_id {
        println!("  预览 ID：{preview}");
    }
    if plan.intent.is_query() {
        if let Some(result) = plan.params.get("result") {
            println!(
                "  结果：\n{}",
                serde_json::to_string_pretty(result).unwrap_or_default()
            );
        }
    }
}

fn print_preview(preview: &OperationPreview, as_json: bool) {
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(preview).unwrap_or_default()
        );
        return;
    }
    println!(
        "操作预览 {}（任务 {}，共 {} 项）",
        preview.id,
        preview.plan_id,
        preview.items.len()
    );
    println!(
        "  统计：{}",
        preview
            .counts
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("  ")
    );
    for item in &preview.items {
        println!(
            "  [{}] {} · {} · {} → {}（{}）",
            item.status,
            item.contact_label,
            item.action,
            item.before.clone().unwrap_or_else(|| "空".to_string()),
            item.after.clone().unwrap_or_else(|| "空".to_string()),
            item.reason
        );
    }
    for warning in &preview.warnings {
        println!("  警告：{warning}");
    }
    println!("  该预览必须经用户显式确认（approve）后才能执行。");
}

fn print_report(report: &ExecutionReport, as_json: bool) {
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(report).unwrap_or_default()
        );
        return;
    }
    println!(
        "执行报告（任务 {}）：总数 {} · 成功 {} · 失败 {} · 跳过 {} · 回读验证通过 {}",
        report.plan_id,
        report.total,
        report.succeeded,
        report.failed,
        report.skipped,
        report.verified
    );
    for item in &report.results {
        println!(
            "  [{}] {} · {} → {} · 验证={} · 尝试={}{}",
            if item.success { "成功" } else { "未成功" },
            item.contact_label,
            item.action,
            item.target.clone().unwrap_or_else(|| "空".to_string()),
            item.verified,
            item.attempts,
            item.error
                .clone()
                .map(|e| format!(" · {}", e))
                .unwrap_or_default()
        );
    }
}

fn resolve_sim_state_path(cli: &Cli, settings: &Settings) -> PathBuf {
    cli.state
        .clone()
        .map(PathBuf::from)
        .unwrap_or_else(|| settings.sim_state_path.clone())
}

fn build_engine<'a>(
    storage: &'a Storage,
    cli: &Cli,
) -> Result<TaskEngine<'a>, Box<dyn std::error::Error>> {
    let settings = Settings::from_env();
    let kind = cli
        .adapter
        .clone()
        .or_else(|| std::env::var("CONTACTPILOT_ADAPTER").ok())
        .unwrap_or_else(|| "sim".to_string());
    let adapter: Box<dyn PlatformAdapter> = match kind.trim().to_lowercase().as_str() {
        "sim" | "simulated" | "wechat_sim" => {
            let path = resolve_sim_state_path(cli, &settings);
            let wrote = demo::seed_demo(&path, false)?;
            if wrote {
                eprintln!(
                    "[info] 已写入 simulated 演示数据：{}（wechat_sim 为测试替身，非真实微信）",
                    path.display()
                );
            }
            let mut sim = SimulatedPlatform::new(SimState::default());
            sim = sim.with_state_file(&path);
            Box::new(sim)
        }
        "wechat-desktop" | "wechat_desktop" | "windows" => {
            let backend = WindowsMcpBackend::from_settings(&settings)?;
            let app_version = std::env::var("CONTACTPILOT_WECHAT_VERSION")
                .unwrap_or_else(|_| "unknown".to_string());
            let screen = WindowsMcpScreen::new(backend, "微信", &app_version);
            Box::new(WeChatDesktop::new(Box::new(screen)))
        }
        "wechat-android" | "wechat_android" | "android" => {
            let adb = AdbClient::from_env();
            let app_version = std::env::var("CONTACTPILOT_WECHAT_VERSION")
                .unwrap_or_else(|_| "unknown".to_string());
            Box::new(WeChatAndroid::new(
                adb,
                &app_version,
                std::env::temp_dir().join("contactpilot_android"),
            ))
        }
        other => {
            return Err(format!(
                "未知 adapter `{other}`（可选 sim | wechat-desktop | wechat-android）"
            )
            .into())
        }
    };
    let ocr: Box<dyn OcrEngine> = match ocr::engine_from_env() {
        Ok(engine) => engine,
        Err(e) => {
            if !cli.json {
                eprintln!("[warn] OCR 引擎不可用，回退为 UnavailableOcrEngine：{e}");
            }
            Box::new(UnavailableOcrEngine)
        }
    };
    let llm = match LlmClient::from_settings(&settings) {
        Ok(llm) => llm,
        Err(e) => {
            if !cli.json {
                eprintln!("[warn] LLM 配置无效：{e}");
            }
            None
        }
    };
    let mut engine = TaskEngine::new(storage, adapter, ocr).with_llm(llm);
    engine.max_retries = settings.max_retries;
    Ok(engine)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    let settings = Settings::from_env();
    let db_url = cli
        .db_url
        .clone()
        .unwrap_or_else(|| settings.db_url.clone());
    let mut storage = Storage::open(&db_url)?;

    match &cli.command {
        Commands::Init => {
            let mut engine = build_engine(&storage, &cli)?;
            engine.probe_capabilities();
            let caps =
                PermissionManager::new(&storage).all_for(engine.platform(), engine.app_version());
            if cli.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "db_url": storage.db_url(),
                        "platform": engine.platform(),
                        "app_version": engine.app_version(),
                        "capabilities": caps,
                    }))?
                );
            } else {
                println!("已初始化数据库：{}", storage.db_url());
                println!("当前平台：{}@{}", engine.platform(), engine.app_version());
                for cap in &caps {
                    println!(
                        "  权限能力「{}」：{:?}（{}）",
                        cap.kind.label(),
                        cap.status,
                        cap.evidence
                    );
                }
            }
            Ok(())
        }
        Commands::Status => {
            let mut engine = build_engine(&storage, &cli)?;
            engine.probe_capabilities();
            let contacts = storage.list_contacts(Some(engine.platform()))?;
            let tasks = storage.list_tasks(50)?;
            let caps =
                PermissionManager::new(&storage).all_for(engine.platform(), engine.app_version());
            let audit_count = storage.list_audit(1000, None)?.len();
            if cli.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "db_url": storage.db_url(),
                        "platform": engine.platform(),
                        "app_version": engine.app_version(),
                        "contacts": contacts.len(),
                        "tasks": tasks.len(),
                        "audit_entries_sampled": audit_count,
                        "capabilities": caps,
                    }))?
                );
            } else {
                println!("数据库：{}", storage.db_url());
                println!("平台：{}@{}", engine.platform(), engine.app_version());
                println!(
                    "联系人：{} 个，任务：{} 个，审计日志（最近样本）：{} 条",
                    contacts.len(),
                    tasks.len(),
                    audit_count
                );
                for cap in &caps {
                    println!(
                        "  权限能力「{}」：{:?}（{}）",
                        cap.kind.label(),
                        cap.status,
                        cap.evidence
                    );
                }
            }
            Ok(())
        }
        Commands::SeedSim { force } => {
            let path = resolve_sim_state_path(&cli, &settings);
            let wrote = demo::seed_demo(&path, *force)?;
            println!(
                "{}：{}（{} 个演示联系人，wechat_sim 测试替身，非真实微信）",
                if wrote {
                    "已写入"
                } else {
                    "已存在，未覆盖（如需重置请加 --force）"
                },
                path.display(),
                demo::demo_contacts().len()
            );
            Ok(())
        }
        Commands::Sync => {
            let mut engine = build_engine(&storage, &cli)?;
            let count = engine.sync_contacts()?;
            println!(
                "已从 {}@{} 同步 {count} 个联系人到本地库（字段均为observed，源类型见联系人详情）",
                engine.platform(),
                engine.app_version()
            );
            Ok(())
        }
        Commands::Contacts { search, tag, company } => {
            let engine = build_engine(&storage, &cli)?;
            let contacts = storage.list_contacts(Some(engine.platform()))?;
            let needle = search.as_ref().map(|s| s.to_lowercase());
            let filtered: Vec<_> = contacts
                .into_iter()
                .filter(|c| {
                    if let Some(needle) = &needle {
                        if !c.searchable_text().to_lowercase().contains(needle) {
                            return false;
                        }
                    }
                    if let Some(tag) = tag {
                        if !c.tags.iter().any(|t| t == tag) {
                            return false;
                        }
                    }
                    if let Some(company) = company {
                        let needle = company.trim().to_lowercase();
                        if !needle.is_empty()
                            && !c
                                .field_value("company")
                                .map(|v| v.to_lowercase().contains(&needle))
                                .unwrap_or(false)
                        {
                            return false;
                        }
                    }
                    true
                })
                .collect();
            if cli.json {
                let rows: Vec<Value> = filtered.iter().map(contact_summary).collect();
                println!("{}", serde_json::to_string_pretty(&rows)?);
            } else {
                println!(
                    "共 {} 个联系人（平台 {}）：",
                    filtered.len(),
                    engine.platform()
                );
                for c in &filtered {
                    println!(
                        "  {} | {} | 备注：{} | 公司：{} | 职位：{} | 标签：{}",
                        c.id,
                        c.display_name(),
                        c.remark
                            .value
                            .clone()
                            .unwrap_or_else(|| "（无）".to_string()),
                        c.field_value("company").unwrap_or("（无）"),
                        c.field_value("title").unwrap_or("（无）"),
                        if c.tags.is_empty() {
                            "（无）".to_string()
                        } else {
                            c.tags.join("、")
                        }
                    );
                }
            }
            Ok(())
        }
        Commands::Duplicates { merge_preview } => {
            let contacts = storage.list_contacts(None)?;
            let report = find_duplicates(&contacts, *merge_preview);
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "共扫描 {} 个联系人，发现 {} 组重复候选人（只读，不会修改任何数据）：",
                    report.total_contacts, report.total_groups
                );
                for g in &report.groups {
                    print_duplicate_group(g);
                }
            }
            Ok(())
        }
        Commands::Show { contact_id } => {
            let contact = storage
                .get_contact(contact_id)?
                .ok_or_else(|| format!("找不到联系人 {contact_id}"))?;
            let history = storage.list_remark_history(Some(contact_id))?;
            if cli.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(
                        &json!({"contact": contact, "remark_history": history})
                    )?
                );
            } else {
                println!(
                    "{}（{}）  平台：{}@{}  完整度：{:.2}",
                    contact.display_name(),
                    contact.id,
                    contact.platform,
                    contact.platform_key,
                    contact.completeness()
                );
                println!("  关系：{}  来源：{}", contact.relation, contact.origin);
                println!(
                    "  昵称：{}  [verified={}]",
                    contact
                        .nickname
                        .value
                        .clone()
                        .unwrap_or_else(|| "（空）".to_string()),
                    contact.nickname.verified
                );
                println!(
                    "  备注：{}  [verified={}]",
                    contact
                        .remark
                        .value
                        .clone()
                        .unwrap_or_else(|| "（空）".to_string()),
                    contact.remark.verified
                );
                println!(
                    "  标签：{}",
                    if contact.tags.is_empty() {
                        "（无）".to_string()
                    } else {
                        contact.tags.join("、")
                    }
                );
                let mut printed = Vec::new();
                for key in PROFILE_FIELD_KEYS {
                    if let Some(field) = contact.fields.get(key) {
                        printed.push(key.to_string());
                        print_field(key, field);
                    }
                }
                for key in contact.fields.keys() {
                    if !printed.contains(key) {
                        print_field(key, &contact.fields[key]);
                    }
                }
                if !history.is_empty() {
                    println!("  备注修改历史：");
                    for h in &history {
                        println!(
                            "    #{} {}: {} → {} [{}]（{}）",
                            h.id,
                            h.changed_at,
                            h.old_remark.clone().unwrap_or_else(|| "空".to_string()),
                            h.new_remark.clone().unwrap_or_else(|| "空".to_string()),
                            h.status,
                            h.changed_by
                        );
                    }
                }
            }
            Ok(())
        }
        Commands::SuggestTags { contact_id } => {
            let engine = build_engine(&storage, &cli)?;
            let suggestions = engine.suggest_tags(contact_id)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&suggestions)?);
            } else if suggestions.is_empty() {
                println!("没有新的标签建议（已有标签不会重复建议）");
            } else {
                println!("标签建议（候选，需人工 accept-tag 确认后才写入）：");
                for s in &suggestions {
                    println!(
                        "  {}（{}） 置信度 {:.2}：{}",
                        s.tag, s.category, s.confidence, s.reason
                    );
                }
            }
            Ok(())
        }
        Commands::AcceptTag {
            contact_id,
            tag,
            by,
        } => {
            let mut engine = build_engine(&storage, &cli)?;
            let contact = engine.accept_tag(contact_id, tag, by)?;
            println!(
                "已确认标签「{}」，现在 {} 的标签：{}",
                tag,
                contact.display_name(),
                contact.tags.join("、")
            );
            Ok(())
        }
        Commands::Submit { instruction } => {
            let mut engine = build_engine(&storage, &cli)?;
            let plan = engine.submit(instruction)?;
            print_plan(&plan, cli.json);
            if !cli.json {
                if let Some(preview) = storage.get_preview(&plan.id)? {
                    print_preview(&preview, false);
                }
            }
            Ok(())
        }
        Commands::Preview { task_id } => {
            let preview = storage
                .get_preview(task_id)?
                .ok_or_else(|| format!("任务 {task_id} 没有操作预览"))?;
            print_preview(&preview, cli.json);
            Ok(())
        }
        Commands::Approve { task_id, by } => {
            let mut engine = build_engine(&storage, &cli)?;
            let plan = engine.approve(task_id, by)?;
            print_plan(&plan, cli.json);
            Ok(())
        }
        Commands::Reject { task_id, by } => {
            let mut engine = build_engine(&storage, &cli)?;
            let plan = engine.reject(task_id, by)?;
            print_plan(&plan, cli.json);
            Ok(())
        }
        Commands::Execute { task_id, by } => {
            let mut engine = build_engine(&storage, &cli)?;
            let report = engine.execute(task_id, by)?;
            print_report(&report, cli.json);
            Ok(())
        }
        Commands::Retry { task_id, by } => {
            let mut engine = build_engine(&storage, &cli)?;
            let report = engine.retry_failed(task_id, by)?;
            print_report(&report, cli.json);
            Ok(())
        }
        Commands::Run {
            instruction,
            yes,
            by,
        } => {
            let mut engine = build_engine(&storage, &cli)?;
            let plan = engine.submit(instruction)?;
            print_plan(&plan, cli.json);
            let Some(preview) = storage.get_preview(&plan.id)? else {
                return Ok(());
            };
            print_preview(&preview, cli.json);
            if plan.status != TaskStatus::Previewed {
                return Ok(());
            }
            if *yes {
                let approved = engine.approve(&plan.id, by)?;
                let report = engine.execute(&approved.id, by)?;
                print_report(&report, cli.json);
            } else {
                println!(
                    "未执行。确认无误后运行：contactpilot approve {} --by <你的名字> && contactpilot execute {} --by <你的名字>",
                    plan.id, plan.id
                );
            }
            Ok(())
        }
        Commands::Tasks { limit } => {
            let tasks = storage.list_tasks(*limit)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&tasks)?);
            } else {
                println!("最近 {} 个任务：", tasks.len());
                for t in &tasks {
                    println!(
                        "  {} | {} | {:?} | {} | 预览：{}",
                        t.id,
                        status_label(t.status),
                        t.intent,
                        t.title,
                        t.preview_id.clone().unwrap_or_else(|| "-".to_string())
                    );
                    if t.intent.is_query() {
                        if let Some(count) = t.params.pointer("/result/count") {
                            println!("      查询命中：{count}");
                        }
                    }
                }
            }
            Ok(())
        }
        Commands::Audit { limit } => {
            let entries = storage.list_audit(*limit, None)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&entries)?);
            } else {
                println!("最近 {} 条审计日志：", entries.len());
                for e in entries.iter().rev() {
                    println!(
                        "  #{} {} [{}] {} {}/{} {}",
                        e.id.unwrap_or(0),
                        e.ts.format("%Y-%m-%d %H:%M:%S"),
                        e.actor,
                        e.action,
                        e.entity,
                        e.entity_id,
                        e.detail
                    );
                }
            }
            Ok(())
        }
        Commands::Permissions => {
            let engine = build_engine(&storage, &cli)?;
            let caps =
                PermissionManager::new(&storage).all_for(engine.platform(), engine.app_version());
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&caps)?);
            } else {
                println!(
                    "权限能力表（{}@{}）：",
                    engine.platform(),
                    engine.app_version()
                );
                for c in &caps {
                    println!(
                        "  {}：{:?}  verified_at={}  {}",
                        c.kind.label(),
                        c.status,
                        c.verified_at
                            .map(|t| t.to_rfc3339())
                            .unwrap_or_else(|| "-".to_string()),
                        c.evidence
                    );
                }
                println!("默认 UNKNOWN；只有人工在真实客户端验证并标记 supported 后，权限批量任务才会放行。");
            }
            Ok(())
        }
        Commands::PermissionSet {
            kind,
            status,
            evidence,
        } => {
            let engine = build_engine(&storage, &cli)?;
            let kind_input = kind.trim();
            let perm_kind = PermissionKind::all()
                .into_iter()
                .find(|k| {
                    k.label() == kind_input || format!("{k:?}").eq_ignore_ascii_case(kind_input)
                })
                .ok_or_else(|| {
                    format!(
                        "未知权限类型 `{kind_input}`；可选：{}",
                        PermissionKind::all().map(|k| k.label()).join(" / ")
                    )
                })?;
            let cap_status = match status.trim().to_lowercase().as_str() {
                "supported" => CapabilityStatus::Supported,
                "unsupported" => CapabilityStatus::Unsupported,
                "blocked" => CapabilityStatus::Blocked,
                "unknown" => CapabilityStatus::Unknown,
                other => {
                    return Err(format!(
                        "未知状态 `{other}`（supported|unsupported|blocked|unknown）"
                    )
                    .into())
                }
            };
            let cap = PermissionManager::new(&storage).set_verified(
                engine.platform(),
                engine.app_version(),
                perm_kind,
                cap_status,
                evidence,
            )?;
            println!(
                "已登记：{}@{}「{}」→ {:?}（{}）",
                cap.platform,
                cap.app_version,
                cap.kind.label(),
                cap.status,
                cap.evidence
            );
            Ok(())
        }
        Commands::Backup { dest } => {
            let path = storage.backup(Path::new(dest))?;
            storage.add_audit(
                "cli",
                "db.backup",
                "database",
                "",
                json!({"dest": path.display().to_string()}),
            )?;
            println!("已备份数据库到 {}", path.display());
            Ok(())
        }
        Commands::Restore { src } => {
            storage.restore(Path::new(src))?;
            println!("已从 {} 恢复数据库（当前 {}）", src, storage.db_url());
            Ok(())
        }
        Commands::Export { file } => {
            let data = storage.export_json()?;
            if let Some(parent) = Path::new(file).parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent)?;
                }
            }
            std::fs::write(file, serde_json::to_string_pretty(&data)?)?;
            let n = data
                .get("contacts")
                .and_then(|v| v.as_array())
                .map(|a| a.len())
                .unwrap_or(0);
            println!("已导出 {n} 个联系人到 {file}");
            Ok(())
        }
        Commands::ExportVcf { file } => {
            let contacts = storage.list_contacts(None)?;
            let text = contactpilot::vcard::contacts_to_vcard(&contacts);
            if let Some(parent) = Path::new(file).parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent)?;
                }
            }
            std::fs::write(file, text)?;
            storage.add_audit(
                "cli",
                "db.export_vcf",
                "database",
                "",
                json!({"file": file, "contacts": contacts.len()}),
            )?;
            println!("已导出 {} 个联系人到 {}（vCard 3.0）", contacts.len(), file);
            Ok(())
        }
        Commands::Import { file, replace } => {
            let raw = std::fs::read_to_string(file)?;
            let data: Value = serde_json::from_str(&raw)?;
            let n = storage.import_json(&data, *replace)?;
            storage.add_audit(
                "cli",
                "db.import",
                "database",
                "",
                json!({"file": file, "contacts": n, "replace": replace}),
            )?;
            println!("已从 {file} 导入 {n} 个联系人（replace={replace}）");
            Ok(())
        }
        Commands::Ocr { image } => {
            let mut engine = ocr::engine_from_env()?;
            let result = engine.recognize(Path::new(image))?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&result)?);
            } else {
                println!(
                    "OCR 引擎：{} · 耗时 {} ms · 平均置信度 {:.3}",
                    result.provider,
                    result.elapsed_ms,
                    result.mean_confidence()
                );
                for line in &result.lines {
                    println!("  [{:.3}] {}", line.score, line.text);
                }
            }
            Ok(())
        }
        Commands::McpTools => {
            let backend = WindowsMcpBackend::from_settings(&settings)?;
            let tools = backend.list_tools()?;
            if cli.json {
                let rows: Vec<Value> = tools
                    .iter()
                    .map(|t| json!({"name": t.name, "description": t.description, "input_schema": t.input_schema}))
                    .collect();
                println!("{}", serde_json::to_string_pretty(&rows)?);
            } else {
                println!("MCP 服务端提供 {} 个工具：", tools.len());
                for t in &tools {
                    println!(
                        "  - {}：{}",
                        t.name,
                        t.description.lines().next().unwrap_or("")
                    );
                }
            }
            Ok(())
        }
        Commands::SynthPage { out, title, line } => {
            let path = synth::render_page(Path::new(out), title, line, 720, 0, 30.0)?;
            println!(
                "已生成合成页面（synthetic，非真实截图）：{}",
                path.display()
            );
            Ok(())
        }
        Commands::Demo { yes, by } => {
            let mut engine = build_engine(&storage, &cli)?;
            let count = engine.sync_contacts()?;
            println!("【simulated 平台 wechat_sim，演示数据非真实微信】已同步 {count} 个联系人的观测数据");
            for instruction in demo::demo_instructions() {
                println!("\n──────── 指令：{instruction}");
                let plan = engine.submit(instruction)?;
                print_plan(&plan, false);
                if let Some(preview) = storage.get_preview(&plan.id)? {
                    print_preview(&preview, false);
                }
                if *yes && plan.status == TaskStatus::Previewed {
                    let approved = engine.approve(&plan.id, by)?;
                    let report = engine.execute(&approved.id, by)?;
                    print_report(&report, false);
                }
            }
            println!(
                "\n演示结束。使用 --yes 可自动批准并执行（所有变更仍经过预览、审计与回读验证）。"
            );
            Ok(())
        }
    }
}

fn print_field(key: &str, field: &contactpilot::models::ContactField) {
    let source = field
        .source
        .as_ref()
        .map(|s| format!("{:?} / {}", s.source_type, s.detail))
        .unwrap_or_else(|| "无来源".to_string());
    println!(
        "  {}: {}  [verified={} locked={} 来源={} 置信度={}]",
        key,
        field.value.clone().unwrap_or_else(|| "（空）".to_string()),
        field.verified,
        field.locked,
        source,
        field.source.as_ref().map(|s| s.confidence).unwrap_or(0.0)
    );
    if !field.candidates.is_empty() {
        println!("      候选（待人工确认）：{}", field.candidates.join("、"));
    }
}

#[allow(dead_code)]
fn _engine_error_is_send(_: EngineError) {}

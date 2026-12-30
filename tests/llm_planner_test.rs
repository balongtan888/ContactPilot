mod common;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

use common::{read_sim_state, temp_dir, write_sim_state_file};
use serde_json::{json, Value};

use contactpilot::demo;
use contactpilot::engine::TaskEngine;
use contactpilot::llm::LlmClient;
use contactpilot::models::{SourceType, TaskIntent, TaskPlan, TaskStatus};
use contactpilot::ocr::UnavailableOcrEngine;
use contactpilot::planner::TaskPlanner;
use contactpilot::platform::simulated::{SimState, SimulatedPlatform};
use contactpilot::platform::PlatformAdapter;
use contactpilot::storage::Storage;
use contactpilot::tagging::TagCatalog;

#[derive(Debug, Clone)]
struct Recorded {
    path: String,
    auth: String,
    body: Value,
}

struct FakeLlm {
    base_url: String,
    recorded: Arc<Mutex<Vec<Recorded>>>,
}

impl FakeLlm {
    fn recorded(&self) -> Vec<Recorded> {
        self.recorded.lock().unwrap().clone()
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4)
}

/// Minimal OpenAI-compatible server: pops one canned (status, content) per request.
fn spawn_fake_llm(responses: Vec<(u16, String)>) -> FakeLlm {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let recorded: Arc<Mutex<Vec<Recorded>>> = Arc::new(Mutex::new(Vec::new()));
    let rec = recorded.clone();
    let responses = Arc::new(Mutex::new(responses.into_iter()));
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut buf: Vec<u8> = Vec::new();
            let mut tmp = [0u8; 2048];
            let head_end = loop {
                let n = stream.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break None;
                }
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = find_header_end(&buf) {
                    break Some(pos);
                }
            };
            let Some(head_end) = head_end else { continue };
            let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
            let content_length: usize = head
                .lines()
                .find_map(|l| {
                    let lower = l.to_lowercase();
                    lower
                        .strip_prefix("content-length:")
                        .map(|v| v.trim().parse().unwrap_or(0))
                })
                .unwrap_or(0);
            while buf.len() < head_end + content_length {
                let n = stream.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            let body_bytes = &buf[head_end..buf.len().min(head_end + content_length)];
            let body: Value = serde_json::from_slice(body_bytes).unwrap_or(Value::Null);
            let path = head
                .lines()
                .next()
                .unwrap_or("")
                .split_whitespace()
                .nth(1)
                .unwrap_or("")
                .to_string();
            let auth = head
                .lines()
                .find_map(|l| {
                    let lower = l.to_lowercase();
                    if lower.starts_with("authorization:") {
                        Some(
                            l.split_once(':')
                                .map(|(_, v)| v.trim().to_string())
                                .unwrap_or_default(),
                        )
                    } else {
                        None
                    }
                })
                .unwrap_or_default();
            rec.lock().unwrap().push(Recorded { path, auth, body });

            let (status, content) = responses
                .lock()
                .unwrap()
                .next()
                .unwrap_or((500, "no canned response".to_string()));
            let response_body = if status == 200 {
                json!({
                    "id": "chatcmpl-test",
                    "object": "chat.completion",
                    "choices": [{
                        "index": 0,
                        "message": {"role": "assistant", "content": content},
                        "finish_reason": "stop"
                    }]
                })
                .to_string()
            } else {
                json!({"error": {"message": content}}).to_string()
            };
            let reason = if status == 200 {
                "OK"
            } else {
                "Internal Server Error"
            };
            let head = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                response_body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(response_body.as_bytes());
            let _ = stream.flush();
        }
    });
    FakeLlm {
        base_url: format!("http://{addr}/v1"),
        recorded,
    }
}

fn client(base_url: &str) -> LlmClient {
    LlmClient::new(base_url, "sk-test", "test-model", 5.0).unwrap()
}

#[test]
fn llm_fallback_interprets_instruction_and_calls_openai_contract() {
    let fake = spawn_fake_llm(vec![(
        200,
        "```json\n{\"intent\":\"batch_tag\",\"title\":\"给华为客户打上高价值标签\",\"params\":{\"tags\":[\"高价值\"]},\"filters\":{\"company\":\"华为\"},\"summary\":\"为华为相关联系人批量添加高价值标签\",\"confidence\":0.92}\n```"
            .to_string(),
    )]);
    let planner = TaskPlanner::new().with_llm(client(&fake.base_url));
    let plan = planner.plan("把和华为做生意的几位标成重点客户");

    assert_eq!(plan.planner, "llm");
    assert_eq!(plan.intent, TaskIntent::BatchTag);
    assert_eq!(plan.title, "给华为客户打上高价值标签");
    assert_eq!(plan.params["tags"], json!(["高价值"]));
    assert_eq!(plan.filters["company"], "华为");
    assert_eq!(plan.summary, "为华为相关联系人批量添加高价值标签");

    let requests = fake.recorded();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/v1/chat/completions");
    assert_eq!(requests[0].auth, "Bearer sk-test");
    assert_eq!(requests[0].body["model"], "test-model");
    assert_eq!(requests[0].body["response_format"]["type"], "json_object");
    assert_eq!(
        requests[0].body["messages"][1]["content"],
        "把和华为做生意的几位标成重点客户"
    );
}

#[test]
fn llm_draft_is_post_processed_by_planner() {
    let fake = spawn_fake_llm(vec![
        (
            200,
            json!({
                "intent": "set_permission",
                "title": "仅聊天",
                "params": {"kind": "仅聊天", "enabled": true},
                "filters": {"category": "客户"},
                "summary": "把客户设为仅聊天",
                "confidence": 0.8
            })
            .to_string(),
        ),
        (
            200,
            json!({
                "intent": "batch_remark",
                "params": {"rule": {"template": "{name}-{company}", "max_length": 50}},
                "filters": {}
            })
            .to_string(),
        ),
        (
            200,
            json!({
                "intent": "batch_tag",
                "params": {"tags": ["机器人行业", "机器人"]},
                "filters": null
            })
            .to_string(),
        ),
    ]);
    let planner = TaskPlanner::new().with_llm(client(&fake.base_url));

    let plan = planner.plan("让那批做买卖的人只能聊天");
    assert_eq!(plan.intent, TaskIntent::SetPermission);
    assert_eq!(plan.params["kind"], "仅聊天");
    assert_eq!(plan.params["enabled"], true);
    assert_eq!(plan.filters["category"], "客户");

    let plan = planner.plan("把联系人名字的写法换成姓名加公司那种");
    assert_eq!(plan.intent, TaskIntent::BatchRemark);
    assert_eq!(plan.params["rule"]["template"], "{name}-{company}");
    assert_eq!(plan.params["rule"]["max_length"], 50);
    assert_eq!(plan.params["rule"]["fallbacks"][0], "{name}-{company}");

    let plan = planner.plan("把机器人圈子里的人捯饬一下");
    assert_eq!(plan.intent, TaskIntent::BatchTag);
    assert_eq!(
        plan.params["tags"],
        json!(["机器人"]),
        "alias resolved and deduplicated"
    );
    assert_eq!(plan.filters, json!({}));
}

#[test]
fn llm_failures_degrade_gracefully_to_unknown() {
    // 1. LLM answers `unknown`.
    let fake = spawn_fake_llm(vec![
        (
            200,
            json!({"intent": "unknown", "summary": "看不懂"}).to_string(),
        ),
        // 2. HTTP error.
        (500, "upstream exploded".to_string()),
        // 3. Non-JSON content.
        (200, "这不是 JSON".to_string()),
        // 4. Unknown intent enum value.
        (200, r#"{"intent":"delete_everything"}"#.to_string()),
    ]);
    let planner = TaskPlanner::new().with_llm(client(&fake.base_url));

    let plan = planner.plan("随便整点啥");
    assert_eq!(plan.intent, TaskIntent::Unknown);
    assert_eq!(plan.planner, "rule");
    assert!(
        plan.summary.contains("未能给出有效意图"),
        "{}",
        plan.summary
    );

    let plan = planner.plan("随便整点啥");
    assert_eq!(plan.intent, TaskIntent::Unknown);
    assert!(plan.summary.contains("LLM 回退失败"), "{}", plan.summary);
    assert!(plan.summary.contains("500"), "{}", plan.summary);

    let plan = planner.plan("随便整点啥");
    assert_eq!(plan.intent, TaskIntent::Unknown);
    assert!(plan.summary.contains("LLM 回退失败"), "{}", plan.summary);

    let plan = planner.plan("随便整点啥");
    assert_eq!(plan.intent, TaskIntent::Unknown);
    assert!(plan.summary.contains("LLM 回退失败"), "{}", plan.summary);
    assert_eq!(fake.recorded().len(), 4);
}

#[test]
fn llm_suggest_tags_and_extract_fields_are_candidates_only() {
    let fake = spawn_fake_llm(vec![
        (
            200,
            json!({"tags": [
                {"tag": "机器人", "confidence": 0.93, "reason": "公司名含机器人"},
                {"tag": "客户", "confidence": 0.7, "reason": "职位采购经理"},
                {"tag": "不存在的标签", "confidence": 0.99, "reason": "幻觉标签"}
            ]})
            .to_string(),
        ),
        (
            200,
            json!({"fields": {"name": "张伟", "relationship": "客户", "unknown_key": "x", "title": "  "}}).to_string(),
        ),
    ]);
    let llm = client(&fake.base_url);
    let catalog = TagCatalog::standard();
    let names: Vec<String> = catalog.tags().iter().map(|t| t.name.clone()).collect();
    let mut adapter = SimulatedPlatform::new(contactpilot::demo::demo_state());
    let mut profiles = adapter.scan_contacts(&mut UnavailableOcrEngine).unwrap();
    let mut profile = profiles.remove(0);
    profile.tags = vec!["供应商".into()];

    let suggestions = llm.suggest_tags(&profile, &names).unwrap();
    let tags: Vec<&str> = suggestions.iter().map(|s| s.tag.as_str()).collect();
    assert_eq!(
        tags,
        vec!["机器人", "客户"],
        "unknown tags from the LLM are dropped"
    );
    assert!((suggestions[0].confidence - 0.93).abs() < 1e-6);
    let req = &fake.recorded()[0];
    let system_prompt = req.body["messages"][0]["content"].as_str().unwrap();
    assert!(system_prompt.contains("机器人") && system_prompt.contains("管理等级"));

    let fields = llm.extract_fields("张伟，关系：客户").unwrap();
    assert_eq!(
        fields.len(),
        2,
        "unknown keys and blank values dropped: {fields:?}"
    );
    assert_eq!(fields["name"].value, "张伟");
    assert_eq!(fields["name"].rule, "llm");
}

#[test]
fn engine_uses_llm_for_planning_and_field_candidates_without_verifying_them() {
    let dir = temp_dir("llm_engine");
    let state_path = write_sim_state_file(&dir, demo::demo_contacts());
    let storage = Storage::open(":memory:").unwrap();
    let fake = spawn_fake_llm(vec![
        (
            200,
            json!({
                "intent": "batch_tag",
                "title": "给华为相关联系人加高价值标签",
                "params": {"tags": ["高价值"]},
                "filters": {"company": "华为"},
                "summary": "LLM 规划：按公司筛人后加标签",
                "confidence": 0.88
            })
            .to_string(),
        ),
        (
            200,
            json!({"fields": {"name": "李四", "relationship": "客户"}}).to_string(),
        ),
    ]);
    let adapter = SimulatedPlatform::new(SimState::default()).with_state_file(&state_path);
    let mut engine = TaskEngine::new(&storage, Box::new(adapter), Box::new(UnavailableOcrEngine))
        .with_llm(Some(client(&fake.base_url)));
    engine.sync_contacts().unwrap();

    let plan = engine.submit("把和华为做生意的那几位标成重点客户").unwrap();
    assert_eq!(plan.planner, "llm");
    assert_eq!(plan.intent, TaskIntent::BatchTag);
    assert_eq!(plan.status, TaskStatus::Previewed);
    let preview = storage.get_preview(&plan.id).unwrap().unwrap();
    assert!(preview.requires_confirmation);
    assert_eq!(preview.counts.get("pending"), None);
    assert_eq!(preview.counts.get("skip"), None);
    assert!(preview.warnings.iter().any(|w| w.contains("没有匹配")));

    // LLM field extraction only adds candidates; verified observations stay.
    let zhang = storage
        .list_contacts(Some("wechat_sim"))
        .unwrap()
        .into_iter()
        .find(|c| c.display_name() == "张伟")
        .unwrap();
    let returned = engine.extract_candidates_with_llm(&zhang.id).unwrap();
    assert!(returned.contains_key("name") && returned.contains_key("relationship"));
    let after = storage.get_contact(&zhang.id).unwrap().unwrap();
    assert_eq!(
        after.field_value("name"),
        Some("张伟"),
        "verified name never overwritten by LLM"
    );
    assert!(after.fields["name"].verified);
    assert!(after.fields["relationship"]
        .candidates
        .contains(&"客户".to_string()));
    assert!(after.fields["relationship"].value.is_none());
    assert!(!after.fields["relationship"].verified);

    // Accepting the candidate promotes it with USER provenance.
    let accepted = engine
        .accept_field_candidate(&zhang.id, "relationship", "客户", "tester")
        .unwrap();
    assert_eq!(accepted.field_value("relationship"), Some("客户"));
    assert!(accepted.fields["relationship"].verified);
    assert_eq!(
        accepted.fields["relationship"]
            .source
            .as_ref()
            .unwrap()
            .source_type,
        SourceType::User
    );

    // Audit trail recorded the extraction and the promotion.
    let actions: Vec<String> = storage
        .list_audit(100, None)
        .unwrap()
        .into_iter()
        .map(|a| a.action)
        .collect();
    assert!(actions.contains(&"contact.candidates.extracted".to_string()));
    assert!(actions.contains(&"contact.field.confirmed".to_string()));

    // And the plan returned for the LLM-tagged task was never executed against the platform.
    let state = read_sim_state(&state_path);
    assert!(state.actions.iter().all(|a| a["action"] == "scan_contacts"));
}

#[test]
fn llm_rejects_non_object_params_or_filters_and_clamps_confidence() {
    let fake = spawn_fake_llm(vec![
        (
            200,
            json!({"intent": "batch_tag", "params": ["高价值"], "filters": {}}).to_string(),
        ),
        (
            200,
            json!({"intent": "batch_tag", "params": {"tags": ["高价值"]}, "filters": "华为"})
                .to_string(),
        ),
        (
            200,
            json!({"intent": "batch_tag", "params": {"tags": ["高价值"]}, "filters": {}, "confidence": 1e300})
                .to_string(),
        ),
        (
            200,
            json!({"intent": "batch_tag", "params": {"tags": ["高价值"]}, "filters": {}, "confidence": -2.5})
                .to_string(),
        ),
    ]);
    let llm = client(&fake.base_url);

    let err = llm.interpret_task("给客户打标签").unwrap_err();
    assert!(
        err.to_string().contains("'params' must be a JSON object"),
        "{err}"
    );
    let err = llm.interpret_task("给客户打标签").unwrap_err();
    assert!(
        err.to_string().contains("'filters' must be a JSON object"),
        "{err}"
    );
    assert_eq!(llm.interpret_task("给客户打标签").unwrap().confidence, 1.0);
    assert_eq!(llm.interpret_task("给客户打标签").unwrap().confidence, 0.0);
}

#[test]
fn llm_suggest_tags_clamps_out_of_range_confidence() {
    let fake = spawn_fake_llm(vec![(
        200,
        json!({"tags": [
            {"tag": "机器人", "confidence": 1e300},
            {"tag": "客户", "confidence": -5.0}
        ]})
        .to_string(),
    )]);
    let llm = client(&fake.base_url);
    let catalog = TagCatalog::standard();
    let names: Vec<String> = catalog.tags().iter().map(|t| t.name.clone()).collect();
    let mut adapter = SimulatedPlatform::new(demo::demo_state());
    let mut profiles = adapter.scan_contacts(&mut UnavailableOcrEngine).unwrap();
    let profile = profiles.remove(0);
    let suggestions = llm.suggest_tags(&profile, &names).unwrap();
    assert_eq!(suggestions.len(), 2);
    assert_eq!(suggestions[0].confidence, 1.0);
    assert_eq!(suggestions[1].confidence, 0.0);
}

#[test]
fn planner_clamps_remark_length_and_engine_rejects_non_boolean_permission_flag() {
    let fake = spawn_fake_llm(vec![
        (
            200,
            json!({
                "intent": "set_permission",
                "params": {"kind": "仅聊天", "enabled": "false"},
                "filters": {}
            })
            .to_string(),
        ),
        (
            200,
            json!({
                "intent": "batch_remark",
                "params": {"rule": {"template": "{name}", "max_length": 0}},
                "filters": {}
            })
            .to_string(),
        ),
        (
            200,
            json!({
                "intent": "batch_remark",
                "params": {"rule": {"template": "{name}", "max_length": 100000}},
                "filters": {}
            })
            .to_string(),
        ),
    ]);
    let planner = TaskPlanner::new().with_llm(client(&fake.base_url));

    let plan = planner.plan("让那批做买卖的人只能聊天");
    assert_eq!(plan.intent, TaskIntent::SetPermission);
    assert_eq!(plan.params["kind"], "仅聊天");
    assert_eq!(plan.params["enabled"], "false");

    let storage = Storage::open(":memory:").unwrap();
    let adapter = SimulatedPlatform::new(demo::demo_state());
    let mut engine = TaskEngine::new(&storage, Box::new(adapter), Box::new(UnavailableOcrEngine));
    engine.sync_contacts().unwrap();
    let err = engine.preview_plan(&plan).unwrap_err();
    assert!(
        err.to_string().contains("enabled 必须是布尔值"),
        "malformed permission flag must fail preview instead of enabling it: {err}"
    );

    let plan = planner.plan("把联系人名字的写法换成姓名加公司那种");
    assert_eq!(plan.params["rule"]["max_length"], 1);
    let plan = planner.plan("把联系人名字的写法换成姓名加公司那种");
    assert_eq!(plan.params["rule"]["max_length"], 256);
}

#[test]
fn engine_rejects_malformed_or_unknown_filters_instead_of_widening_selection() {
    let storage = Storage::open(":memory:").unwrap();
    let adapter = SimulatedPlatform::new(demo::demo_state());
    let mut engine = TaskEngine::new(&storage, Box::new(adapter), Box::new(UnavailableOcrEngine));
    let synced = engine.sync_contacts().unwrap();
    assert!(synced > 0);

    for (bad_filters, needle) in [
        (json!({"company": ["华为"]}), "filters.company 必须是字符串"),
        (json!({"company": null}), "filters.company 必须是字符串"),
        (json!({"same_company": "yes"}), "filters.same_company 必须是布尔值"),
        (json!({"compnay": "华为"}), "未知字段"),
        (json!(["华为"]), "filters 必须是 JSON 对象"),
    ] {
        let mut plan = TaskPlan::new("批量改备注", TaskIntent::BatchRemark, "测试", "test");
        plan.filters = bad_filters.clone();
        let err = engine.preview_plan(&plan).unwrap_err();
        assert!(
            err.to_string().contains(needle),
            "filters={bad_filters}: expected {needle:?}, got {err}"
        );
    }

    let contacts = storage.list_contacts(Some("wechat_sim")).unwrap();
    let selected = engine
        .select_contacts(&contacts, &json!({"company": "机器人", "same_company": true}))
        .unwrap();
    assert!(!selected.is_empty());
    assert!(selected.iter().all(|c| c.field_value("company").is_some()));
}

#[test]
fn preview_rejects_malformed_remark_rule_instead_of_falling_back_to_default() {
    let storage = Storage::open(":memory:").unwrap();
    let adapter = SimulatedPlatform::new(demo::demo_state());
    let mut engine = TaskEngine::new(&storage, Box::new(adapter), Box::new(UnavailableOcrEngine));
    engine.sync_contacts().unwrap();

    for bad_rule in [
        json!("invalid-rule"),
        json!({"template": "{name}-{company}", "max_length": "not-a-number"}),
        json!({"template": 42}),
    ] {
        let mut plan = TaskPlan::new("批量改备注", TaskIntent::BatchRemark, "测试", "test");
        plan.params = json!({"rule": bad_rule.clone()});
        let err = engine.preview_plan(&plan).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("备注规则格式无效"), "rule={bad_rule}: {msg}");
    }
}

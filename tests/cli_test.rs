mod common;

use std::path::Path;
use std::process::Command;

use common::{read_json, temp_dir};
use serde_json::Value;

fn cli(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_contactpilot"));
    cmd.env("CONTACTPILOT_DB_PATH", dir.join("cp.db"))
        .env("CONTACTPILOT_ADAPTER", "sim")
        .env("CONTACTPILOT_SIM_STATE", dir.join("sim.json"))
        .env("CONTACTPILOT_OCR_ENGINE", "none")
        .env("CONTACTPILOT_MODELS_DIR", dir.join("models"))
        .env_remove("CONTACTPILOT_DB_URL")
        .env_remove("CONTACTPILOT_LLM_BASE_URL")
        .env_remove("CONTACTPILOT_LLM_MODEL")
        .env_remove("CONTACTPILOT_LLM_API_KEY");
    cmd
}

fn run_ok(cmd: &mut Command) -> String {
    let out = cmd.output().expect("spawn contactpilot");
    assert!(
        out.status.success(),
        "command failed (exit {:?})\nstdout:\n{}\nstderr:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn run_fail(cmd: &mut Command) -> (String, String) {
    let out = cmd.output().expect("spawn contactpilot");
    assert!(
        !out.status.success(),
        "command unexpectedly succeeded:\n{}",
        String::from_utf8_lossy(&out.stdout)
    );
    (
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

fn parse_json(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("not JSON: {e}\n{text}"))
}

#[test]
fn cli_full_simulated_workflow_with_approval_gate() {
    let dir = temp_dir("cli_flow");

    // 1. seed-sim writes the demo state file.
    let out = run_ok(cli(&dir).args(["seed-sim"]));
    assert!(
        out.contains("8 个演示联系人") && out.contains("非真实微信"),
        "{out}"
    );
    let state = read_json(&dir.join("sim.json"));
    assert_eq!(state["contacts"].as_array().unwrap().len(), 8);

    // 2. sync
    let out = run_ok(cli(&dir).args(["sync"]));
    assert!(out.contains("同步 8 个联系人"), "{out}");

    // 3. contacts --json
    let out = run_ok(cli(&dir).args(["contacts", "--json"]));
    let rows = parse_json(&out);
    assert_eq!(rows.as_array().unwrap().len(), 8);
    let zhang = rows
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "张伟")
        .expect("张伟 in list");
    assert_eq!(zhang["company"], "重庆某某机器人科技有限公司");
    assert_eq!(zhang["remark"], Value::Null);

    // 4. read-only query completes immediately
    let out = run_ok(cli(&dir).args(["submit", "找出所有没有备注的好友", "--json"]));
    let plan = parse_json(&out);
    assert_eq!(plan["intent"], "find_no_remark");
    assert_eq!(plan["status"], "completed");
    assert_eq!(plan["params"]["result"]["count"], 4);

    // 5. mutating instruction → preview only
    let out = run_ok(cli(&dir).args(["submit", "按统一规则修改备注", "--json"]));
    let plan = parse_json(&out);
    let plan_id = plan["id"].as_str().unwrap().to_string();
    assert_eq!(plan["status"], "previewed");
    assert!(plan["preview_id"].is_string());
    // Platform untouched so far.
    let state = read_json(&dir.join("sim.json"));
    assert!(!state["actions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a["action"] == "set_remark"));

    // 6. preview shows pending/skip counts
    let out = run_ok(cli(&dir).args(["preview", &plan_id, "--json"]));
    let preview = parse_json(&out);
    assert_eq!(preview["counts"]["pending"], 4);
    assert_eq!(preview["counts"]["skip"], 4);
    assert_eq!(preview["requires_confirmation"], true);

    // 7. execute before approve is refused (non-zero exit, clear message)
    let (_, stderr) = run_fail(cli(&dir).args(["execute", &plan_id]));
    assert!(
        stderr.contains("只有已批准") || stderr.contains("Previewed"),
        "stderr: {stderr}"
    );

    // 8. approve → execute
    let out = run_ok(cli(&dir).args(["approve", &plan_id, "--by", "tester", "--json"]));
    let approved = parse_json(&out);
    assert_eq!(approved["status"], "approved");
    assert_eq!(approved["approved_by"], "tester");

    let out = run_ok(cli(&dir).args(["execute", &plan_id, "--by", "tester", "--json"]));
    let report = parse_json(&out);
    assert_eq!(report["total"], 8);
    assert_eq!(report["succeeded"], 4);
    assert_eq!(report["failed"], 0);
    assert_eq!(report["skipped"], 4);
    assert_eq!(report["verified"], 4);

    // 9. simulated platform state file really changed
    let state = read_json(&dir.join("sim.json"));
    let zhang_sim = state["contacts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "wx_zhangwei")
        .unwrap();
    assert_eq!(
        zhang_sim["remark"],
        "张伟-重庆某某机器人科技有限公司-采购经理"
    );
    assert_eq!(
        state["actions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|a| a["action"] == "set_remark")
            .count(),
        4
    );

    // 10. contact detail via show shows verified remark + history
    let out = run_ok(cli(&dir).args(["contacts", "--search", "张伟", "--json"]));
    let rows = parse_json(&out);
    assert_eq!(rows.as_array().unwrap().len(), 1);
    let zhang_id = rows[0]["id"].as_str().unwrap().to_string();
    let out = run_ok(cli(&dir).args(["show", &zhang_id, "--json"]));
    let detail = parse_json(&out);
    assert_eq!(
        detail["contact"]["remark"]["value"],
        "张伟-重庆某某机器人科技有限公司-采购经理"
    );
    assert_eq!(detail["contact"]["remark"]["verified"], true);
    assert_eq!(detail["remark_history"].as_array().unwrap().len(), 1);
    assert_eq!(detail["remark_history"][0]["status"], "applied");

    // 11. tasks / audit / status
    let out = run_ok(cli(&dir).args(["tasks", "--json"]));
    let tasks = parse_json(&out);
    let done = tasks
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == plan_id.as_str())
        .unwrap();
    assert_eq!(done["status"], "completed");
    let out = run_ok(cli(&dir).args(["audit", "--json"]));
    let audit = parse_json(&out);
    let actions: Vec<&str> = audit
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["action"].as_str().unwrap())
        .collect();
    assert!(
        actions.contains(&"task.approved") && actions.contains(&"task.executed"),
        "{actions:?}"
    );
    let out = run_ok(cli(&dir).args(["status", "--json"]));
    let status = parse_json(&out);
    assert_eq!(status["platform"], "wechat_sim");
    assert_eq!(status["contacts"], 8);
    assert_eq!(status["capabilities"].as_array().unwrap().len(), 6);
    assert_eq!(status["capabilities"][0]["status"], "supported");
}

#[test]
fn cli_run_requires_yes_and_then_executes_permission_task() {
    let dir = temp_dir("cli_run");
    run_ok(cli(&dir).args(["sync"]));

    // without --yes: preview only, no write
    let out = run_ok(cli(&dir).args(["run", "为指定类别好友开启消息免打扰"]));
    assert!(
        out.contains("操作预览") && out.contains("未执行") && out.contains("approve"),
        "{out}"
    );
    let state = read_json(&dir.join("sim.json"));
    assert!(state["contacts"]
        .as_array()
        .unwrap()
        .iter()
        .all(|c| c["permissions"]
            .as_object()
            .map(|m| m.is_empty())
            .unwrap_or(true)));

    // with --yes: approve + execute in one go, then verified
    let out = run_ok(cli(&dir).args([
        "run",
        "为指定类别好友开启消息免打扰",
        "--yes",
        "--by",
        "tester",
    ]));
    assert!(
        out.contains("执行报告") && out.contains("回读验证通过 8"),
        "{out}"
    );
    let state = read_json(&dir.join("sim.json"));
    assert!(state["contacts"]
        .as_array()
        .unwrap()
        .iter()
        .all(|c| c["permissions"]["消息免打扰"] == true));

    // rerun: everything already satisfied → skipped, nothing executed
    let out = run_ok(cli(&dir).args(["run", "为指定类别好友开启消息免打扰", "--yes"]));
    assert!(out.contains("skip=8") || out.contains("跳过 8"), "{out}");
}

#[test]
fn cli_reject_backup_export_permissions_and_synth_smoke() {
    let dir = temp_dir("cli_misc");
    run_ok(cli(&dir).args(["sync"]));

    // reject flow
    let out = run_ok(cli(&dir).args(["submit", "按统一规则修改备注", "--json"]));
    let plan = parse_json(&out);
    let plan_id = plan["id"].as_str().unwrap().to_string();
    let out = run_ok(cli(&dir).args(["reject", &plan_id, "--by", "tester", "--json"]));
    assert_eq!(parse_json(&out)["status"], "rejected");
    let (_, stderr) = run_fail(cli(&dir).args(["execute", &plan_id]));
    assert!(
        stderr.contains("Rejected") || stderr.contains("只有已批准"),
        "stderr: {stderr}"
    );

    // init --json lists capabilities (all simulated-supported)
    let out = run_ok(cli(&dir).args(["init", "--json"]));
    let init = parse_json(&out);
    assert_eq!(init["platform"], "wechat_sim");
    assert_eq!(init["capabilities"].as_array().unwrap().len(), 6);
    assert!(init["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .all(|c| c["status"] == "supported"));

    // permission-set (manual registration is audited but defaults stay untouched for sim)
    let out = run_ok(cli(&dir).args([
        "permission-set",
        "消息免打扰",
        "unknown",
        "--evidence",
        "测试登记",
    ]));
    assert!(out.contains("消息免打扰"), "{out}");
    let out = run_ok(cli(&dir).args(["permissions", "--json"]));
    let caps = parse_json(&out);
    let mute = caps
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["kind"] == "消息免打扰")
        .unwrap();
    // UNKNOWN must never overwrite an already verified SUPPORTED capability.
    assert_eq!(mute["status"], "supported", "{mute}");

    // backup → mutate (delete via import? simpler: backup file exists) → restore
    let backup = dir.join("backup.db");
    run_ok(cli(&dir).args(["backup", backup.to_str().unwrap()]));
    assert!(backup.exists());
    let export = dir.join("export.json");
    run_ok(cli(&dir).args(["export", export.to_str().unwrap()]));
    let exported = read_json(&export);
    assert_eq!(exported["contacts"].as_array().unwrap().len(), 8);
    // import into a second db
    let dir2 = temp_dir("cli_import");
    let out = run_ok(cli(&dir2).args(["import", export.to_str().unwrap()]));
    assert!(out.contains("8"), "{out}");
    let out = run_ok(cli(&dir2).args(["contacts", "--json"]));
    assert_eq!(parse_json(&out).as_array().unwrap().len(), 8);

    // synth-page generates a synthetic PNG (non-real screenshot)
    let png = dir.join("synth.png");
    let out = run_ok(cli(&dir).args([
        "synth-page",
        png.to_str().unwrap(),
        "--title",
        "通讯录",
        "--line",
        "张伟",
        "--line",
        "李娜",
    ]));
    assert!(out.contains("合成页面") && png.exists(), "{out}");
    assert!(std::fs::read(&png)
        .unwrap()
        .starts_with(&[0x89, b'P', b'N', b'G']));

    // restore round-trip (backup restored into existing db keeps contacts)
    run_ok(cli(&dir).args(["restore", backup.to_str().unwrap()]));
    let out = run_ok(cli(&dir).args(["contacts", "--json"]));
    assert_eq!(parse_json(&out).as_array().unwrap().len(), 8);
}

#[test]
fn cli_demo_without_yes_is_preview_only() {
    let dir = temp_dir("cli_demo");
    let out = run_ok(cli(&dir).args(["demo"]));
    assert!(out.contains("非真实微信"), "{out}");
    assert!(out.contains("找出所有没有备注的好友"), "{out}");
    assert!(out.contains("操作预览"), "{out}");
    assert!(out.contains("演示结束"), "{out}");
    let state = read_json(&dir.join("sim.json"));
    assert!(!state["actions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a["action"] == "set_remark"));
}

#[test]
fn cli_export_vcf_and_filter_contacts_by_company() {
    let dir = temp_dir("cli_vcf");
    run_ok(cli(&dir).args(["seed-sim"]));
    run_ok(cli(&dir).args(["sync"]));

    let out = run_ok(cli(&dir).args(["contacts", "--company", "机器人", "--json"]));
    let rows = parse_json(&out);
    let arr = rows.as_array().unwrap();
    assert!(!arr.is_empty(), "expected robot companies in demo data");
    assert!(arr
        .iter()
        .all(|row| row["company"].as_str().unwrap_or("").contains("机器人")));

    let out = run_ok(cli(&dir).args(["contacts", "--company", "不存在的公司", "--json"]));
    assert_eq!(parse_json(&out).as_array().unwrap().len(), 0);

    let vcf = dir.join("contacts.vcf");
    let out = run_ok(cli(&dir).args(["export-vcf", vcf.to_str().unwrap()]));
    assert!(out.contains("8 个联系人") && out.contains("vCard 3.0"), "{out}");
    let text = std::fs::read_to_string(&vcf).unwrap();
    assert!(text.starts_with("BEGIN:VCARD\r\nVERSION:3.0\r\n"), "{text}");
    assert_eq!(text.matches("BEGIN:VCARD").count(), 8);
    assert_eq!(text.matches("END:VCARD").count(), 8);
    assert!(text.contains("FN:张伟"), "{text}");
}

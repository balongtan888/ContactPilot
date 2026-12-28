//! Minimal library tour: sync the simulated platform (`wechat_sim`, a test
//! double — NOT real WeChat), run a read-only query, then take a mutating
//! task through preview → approve → execute (with read-back verification).
//!
//! Run with: `cargo run --example quickstart --no-default-features`

use contactpilot::demo;
use contactpilot::engine::TaskEngine;
use contactpilot::ocr::UnavailableOcrEngine;
use contactpilot::platform::simulated::{SimState, SimulatedPlatform};
use contactpilot::storage::Storage;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let storage = Storage::open(":memory:")?;
    let state = SimState {
        contacts: demo::demo_contacts(),
        ..Default::default()
    };
    let adapter = SimulatedPlatform::new(state);
    let mut engine = TaskEngine::new(&storage, Box::new(adapter), Box::new(UnavailableOcrEngine));

    let synced = engine.sync_contacts()?;
    println!(
        "[quickstart] synced {synced} simulated contacts (wechat_sim test double, NOT real WeChat)"
    );

    // 1) Read-only queries finish immediately.
    let plan = engine.submit("找出所有没有备注的好友")?;
    println!(
        "[quickstart] query「找出所有没有备注的好友」→ {} hits",
        plan.params["result"]["count"]
    );

    let plan = engine.submit("找出长期没有整理的联系人")?;
    println!(
        "[quickstart] query「找出长期没有整理的联系人」→ {} hits (>= {} days)",
        plan.params["result"]["count"], plan.params["result"]["days"]
    );

    // 2) Mutating tasks stop at Previewed until a human approves.
    let plan = engine.submit("按统一规则修改备注")?;
    let preview = storage
        .get_preview(&plan.id)?
        .ok_or("no preview generated")?;
    println!(
        "[quickstart] plan {} preview: pending={} skip={} blocked={}",
        plan.id,
        preview.counts.get("pending").copied().unwrap_or(0),
        preview.counts.get("skip").copied().unwrap_or(0),
        preview.counts.get("blocked").copied().unwrap_or(0),
    );
    for item in preview.items.iter().filter(|i| i.status == "pending") {
        println!(
            "  [pending] {}: {} → {}",
            item.contact_label,
            item.before.clone().unwrap_or_else(|| "(空)".into()),
            item.after.clone().unwrap_or_default()
        );
    }

    // 3) Explicit approval, then execution with read-back verification.
    engine.approve(&plan.id, "quickstart")?;
    let report = engine.execute(&plan.id, "quickstart")?;
    println!(
        "[quickstart] executed: succeeded={} failed={} verified={} skipped={}",
        report.succeeded, report.failed, report.verified, report.skipped
    );

    // 4) Re-running the same instruction is a no-op: every remark is Unchanged.
    let plan2 = engine.submit("按统一规则修改备注")?;
    let preview2 = storage
        .get_preview(&plan2.id)?
        .ok_or("no preview generated")?;
    println!(
        "[quickstart] second preview: pending={} skip={}",
        preview2.counts.get("pending").copied().unwrap_or(0),
        preview2.counts.get("skip").copied().unwrap_or(0),
    );
    Ok(())
}

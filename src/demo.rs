//! Deterministic demo fixture for the simulated platform (`wechat_sim`).
//!
//! These contacts are synthetic test data used for offline demos and tests.
//! They are NOT real WeChat contacts.

use std::fs;
use std::path::Path;

use chrono::{Duration, Utc};

use crate::platform::simulated::{SimContact, SimState};

fn days_ago(days: i64) -> String {
    (Utc::now().date_naive() - Duration::days(days))
        .format("%Y-%m-%d")
        .to_string()
}

pub fn demo_contacts() -> Vec<SimContact> {
    vec![
        SimContact::with_detail(
            "wx_zhangwei",
            "张伟",
            &[
                "姓名：张伟",
                "公司：重庆某某机器人科技有限公司",
                "职位：采购经理",
                "行业：机器人",
                "手机：13800001234",
                "邮箱：zhangwei@example.com",
            ],
        )
        .with_last_contact(&days_ago(10)),
        SimContact::with_detail(
            "wx_lina",
            "李娜",
            &[
                "姓名：李娜",
                "公司：重庆某某机器人科技有限公司",
                "职位：技术总监",
                "行业：机器人",
                "手机：13800001235",
            ],
        )
        .with_remark("李娜-重庆某某机器人科技有限公司-技术总监")
        .with_tags(&["客户", "机器人", "B级"])
        .with_last_contact(&days_ago(5)),
        SimContact::with_detail(
            "wx_wangqiang",
            "王强",
            &[
                "姓名：王强",
                "公司：深圳某某自动化有限公司",
                "职位：销售经理",
                "行业：机器人",
                "手机：13800001236",
            ],
        )
        .with_remark("王强-深圳某某自动化有限公司-销售经理")
        .with_tags(&["供应商", "机器人"])
        .with_last_contact(&days_ago(200)),
        SimContact::with_detail(
            "wx_liuyang",
            "刘洋",
            &[
                "姓名：刘洋",
                "公司：成都某某智能科技有限公司",
                "职位：总经理",
                "行业：人工智能",
                "手机：13800001237",
            ],
        )
        .with_remark("刘洋-成都某某智能科技有限公司-总经理")
        .with_tags(&["合作伙伴", "人工智能"])
        .with_last_contact(&days_ago(30)),
        SimContact::with_detail("wx_chenjing", "陈静", &["姓名：陈静"])
            .with_relation("personal")
            .with_last_contact(&days_ago(3)),
        SimContact::with_detail(
            "wx_zhaolei",
            "赵磊",
            &[
                "姓名：赵磊",
                "公司：重庆某某制造有限公司",
                "职位：设备工程师",
                "行业：制造业",
                "手机：13800001238",
            ],
        )
        .with_remark("")
        .with_last_contact(&days_ago(120)),
        SimContact::with_detail(
            "wx_sunli",
            "孙丽",
            &[
                "姓名：孙丽",
                "公司：重庆某某科技有限公司",
                "职位：人事主管",
                "手机：13800001239",
            ],
        )
        .with_remark("孙丽-重庆某某科技有限公司-人事主管")
        .with_tags(&["客户", "B级"])
        .with_last_contact(&days_ago(60)),
        SimContact::with_detail(
            "wx_zhouming",
            "周明",
            &[
                "姓名：周明",
                "公司：上海某某投资集团",
                "职位：投资总监",
                "行业：金融",
                "手机：13800001240",
            ],
        )
        .with_last_contact(&days_ago(15)),
    ]
}

pub fn demo_state() -> SimState {
    SimState {
        contacts: demo_contacts(),
        ..Default::default()
    }
}

/// Write the demo state file if missing (or when `force`). Returns whether the
/// file was written.
pub fn seed_demo(path: &Path, force: bool) -> std::io::Result<bool> {
    if path.exists() && !force {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let raw = serde_json::to_string_pretty(&demo_state()).map_err(std::io::Error::other)?;
    fs::write(path, raw)?;
    Ok(true)
}

/// The seven example instructions from the project brief.
pub fn demo_instructions() -> Vec<&'static str> {
    vec![
        "找出所有没有备注的好友",
        "把机器人行业联系人统一分类",
        "找出同一公司的联系人",
        "将供应商联系人批量添加标签「待激活」",
        "为指定类别好友开启消息免打扰",
        "按统一规则修改备注",
        "找出长期没有整理的联系人",
    ]
}

use std::collections::BTreeSet;

use contactpilot::extract::{
    extract_from_lines, extract_from_text, extract_name_candidate, is_likely_person_name,
    normalize_phone,
};
use contactpilot::models::{
    ContactField, ContactProfile, ModelError, RemarkRule, RemarkStatus, SourceType, TaskIntent,
};
use contactpilot::planner::{extract_company, extract_days, extract_quoted, TaskPlanner};
use contactpilot::remark::{propose_batch, propose_remark};
use contactpilot::tagging::{text_matches, TagCatalog};

fn profile_with(name: &str, company: Option<&str>, title: Option<&str>) -> ContactProfile {
    let mut p = ContactProfile::new("wechat_sim", &format!("key_{name}"));
    p.set_observed("name", name, SourceType::Platform, "test", None, 1.0)
        .unwrap();
    if let Some(c) = company {
        p.set_observed("company", c, SourceType::Platform, "test", None, 0.9)
            .unwrap();
    }
    if let Some(t) = title {
        p.set_observed("title", t, SourceType::Platform, "test", None, 0.9)
            .unwrap();
    }
    p
}

// ---------------------------------------------------------------- provenance

#[test]
fn verified_only_from_directly_observed_sources() {
    assert!(matches!(
        ContactField::observed("x", SourceType::Llm, "test", None, 0.9),
        Err(ModelError::UnverifiedSource(SourceType::Llm))
    ));
    assert!(matches!(
        ContactField::observed("x", SourceType::Rule, "test", None, 0.9),
        Err(ModelError::UnverifiedSource(SourceType::Rule))
    ));
    assert!(
        ContactField::observed("x", SourceType::Ocr, "test", None, 0.9)
            .unwrap()
            .verified
    );
    assert!(
        ContactField::observed("x", SourceType::Uia, "test", None, 0.9)
            .unwrap()
            .verified
    );
    assert!(
        ContactField::observed("x", SourceType::User, "test", None, 0.9)
            .unwrap()
            .verified
    );
    assert!(
        ContactField::observed("x", SourceType::Platform, "test", None, 0.9)
            .unwrap()
            .verified
    );

    let inferred = ContactField::inferred("某公司", SourceType::Llm, "llm", None, 0.86).unwrap();
    assert!(!inferred.verified);
    assert!(inferred.value.is_none());
    assert_eq!(inferred.candidates, vec!["某公司".to_string()]);
    assert!(matches!(
        ContactField::inferred("x", SourceType::Ocr, "test", None, 0.9),
        Err(ModelError::InvalidInferredSource(SourceType::Ocr))
    ));

    let mut field = inferred;
    field.accept_candidate("某公司", "tester");
    assert!(field.verified);
    assert_eq!(field.value.as_deref(), Some("某公司"));
    assert_eq!(field.source.as_ref().unwrap().source_type, SourceType::User);
    assert!(field.candidates.is_empty());
}

#[test]
fn profile_display_name_completeness_and_search() {
    let mut p = profile_with("张伟", Some("重庆某某机器人科技有限公司"), None);
    assert_eq!(p.display_name(), "张伟");
    // name + company filled = 2 of 5 core fields
    assert!((p.completeness() - 0.4).abs() < 1e-6);
    p.tags.push("机器人".into());
    let text = p.searchable_text();
    assert!(
        text.contains("张伟")
            && text.contains("重庆某某机器人科技有限公司")
            && text.contains("机器人")
    );

    let empty = ContactProfile::new("wechat_sim", "wx_only_key");
    assert_eq!(empty.display_name(), "wx_only_key");
    assert_eq!(empty.completeness(), 0.0);
}

// ------------------------------------------------------------------ extract

#[test]
fn extract_labeled_fields_from_detail_text() {
    let text = "姓名：张伟\n公司：重庆某某机器人科技有限公司\n职位：采购经理\n手机：13800001234\n邮箱：zhangwei@example.com";
    let fields = extract_from_text(text);
    assert_eq!(fields["name"].value, "张伟");
    assert_eq!(fields["company"].value, "重庆某某机器人科技有限公司");
    assert_eq!(fields["title"].value, "采购经理");
    assert_eq!(fields["phone"].value, "13800001234");
    assert_eq!(fields["email"].value, "zhangwei@example.com");
    assert_eq!(fields["name"].rule, "label:name");
    assert!(fields["phone"].confidence >= 0.9);
}

#[test]
fn compound_labels_prefer_trailing_field_noun() {
    let fields = extract_from_text(
        "姓名：张伟\n公司邮箱：zhangwei@corp.example\n公司名称：重庆某某科技有限公司",
    );
    assert_eq!(fields["email"].value, "zhangwei@corp.example");
    assert_eq!(fields["company"].value, "重庆某某科技有限公司");
    assert_eq!(fields["email"].rule, "label:email");
    assert_eq!(fields["company"].rule, "label:company");

    // A leading field alias followed by a suffix must still map to the noun.
    let fields = extract_from_text("手机号码：13800001234");
    assert_eq!(fields["phone"].value, "13800001234");
}

#[test]
fn extract_segmented_line_and_phone_email_regex() {
    let fields = extract_from_text("张伟 | 重庆某某机器人科技有限公司 | 采购经理\n联系电话 139 1234 5678，邮箱 alice@example.org");
    assert_eq!(fields["name"].value, "张伟");
    assert_eq!(fields["company"].value, "重庆某某机器人科技有限公司");
    assert_eq!(fields["title"].value, "采购经理");
    assert_eq!(fields["phone"].value, "13912345678");
    assert_eq!(fields["email"].value, "alice@example.org");
}

#[test]
fn extract_remark_label_and_name_helpers() {
    let fields = extract_from_text("张伟\n备注：张伟-重庆某某机器人科技有限公司-采购经理");
    assert_eq!(
        fields["remark"].value,
        "张伟-重庆某某机器人科技有限公司-采购经理"
    );
    assert_eq!(fields["name"].value, "张伟");

    assert_eq!(
        normalize_phone("+86 138-0000-1234"),
        Some("13800001234".to_string())
    );
    assert_eq!(normalize_phone("23800001234"), None);
    assert_eq!(normalize_phone("12345"), None);

    assert!(is_likely_person_name("张伟"));
    assert!(is_likely_person_name("Alice Wang"));
    assert!(!is_likely_person_name("重庆某某机器人科技有限公司"));
    assert!(!is_likely_person_name("采购经理"));
    assert_eq!(
        extract_name_candidate(&["张伟 - 备注".to_string()]),
        Some("张伟".to_string())
    );

    let lines = vec!["姓名：李娜".to_string(), "公司：某某科技".to_string()];
    let scaled = extract_from_lines(&lines, 0.8);
    assert!(
        scaled["name"].confidence < 0.95,
        "confidence scaled by mean OCR confidence"
    );
}

// ------------------------------------------------------------------ tagging

#[test]
fn standard_catalog_covers_six_categories_and_aliases() {
    let catalog = TagCatalog::standard();
    let categories: BTreeSet<&str> = catalog.tags().iter().map(|t| t.category.as_str()).collect();
    let expected: BTreeSet<&str> = [
        "商务关系",
        "个人关系",
        "行业类别",
        "业务价值",
        "联系状态",
        "管理等级",
    ]
    .into_iter()
    .collect();
    assert_eq!(categories, expected);
    assert_eq!(catalog.resolve("机器人行业").unwrap().name, "机器人");
    assert_eq!(catalog.resolve("AI").unwrap().name, "人工智能");
    assert_eq!(catalog.resolve("VIP").unwrap().name, "高价值");
    assert_eq!(catalog.resolve("A类").unwrap().name, "A级");
    assert!(catalog.validate("供应商"));
    assert!(!catalog.validate("完全不存在的标签"));
    assert_eq!(catalog.resolve("行业类别").unwrap().category, "行业类别");
}

#[test]
fn tag_suggestions_use_rules_and_skip_existing() {
    let catalog = TagCatalog::standard();
    let mut p = profile_with("张伟", Some("重庆某某机器人科技有限公司"), Some("采购经理"));
    p.set_observed(
        "industry",
        "机器人",
        SourceType::Platform,
        "test",
        None,
        0.9,
    )
    .unwrap();
    let suggestions = catalog.suggest(&p);
    let tags: Vec<&str> = suggestions.iter().map(|s| s.tag.as_str()).collect();
    assert!(
        tags.contains(&"机器人"),
        "industry/company keyword should suggest 机器人: {tags:?}"
    );
    assert!(
        tags.contains(&"客户"),
        "采购 keyword should suggest 客户: {tags:?}"
    );
    assert!(tags.contains(&"新联系"));
    assert!(tags.contains(&"B级"));
    assert!(
        !tags.contains(&"人工智能"),
        "`ai` must not be matched inside other ASCII words"
    );
    let robot = suggestions.iter().find(|s| s.tag == "机器人").unwrap();
    assert_eq!(robot.category, "行业类别");
    assert!(robot.confidence >= 0.85);

    // Already-present tags must never be re-suggested.
    p.tags.push("机器人".into());
    let suggestions2 = catalog.suggest(&p);
    assert!(!suggestions2.iter().any(|s| s.tag == "机器人"));
}

#[test]
fn ascii_keyword_boundary_matching() {
    assert!(!text_matches("email: alice@email.com", "ai"));
    assert!(text_matches("我们做 ai 应用", "ai"));
    assert!(text_matches("ai", "ai"));
    assert!(text_matches("深圳ai科技", "ai"));
    assert!(text_matches("人工智能公司", "人工智能"));
    assert!(!text_matches("机械制造", "人工智能"));
}

#[test]
fn personal_relation_and_stale_contact_suggestions() {
    let catalog = TagCatalog::standard();
    let mut p = profile_with("陈静", None, None);
    p.relation = "personal".to_string();
    let tags: Vec<String> = catalog.suggest(&p).into_iter().map(|s| s.tag).collect();
    assert!(tags.contains(&"朋友".to_string()));
    assert!(tags.contains(&"D级".to_string()));

    let mut stale = profile_with("王强", Some("深圳某某自动化有限公司"), Some("销售经理"));
    stale
        .set_observed(
            "last_contact",
            "2020-01-01",
            SourceType::Platform,
            "test",
            None,
            1.0,
        )
        .unwrap();
    let tags: Vec<String> = catalog.suggest(&stale).into_iter().map(|s| s.tag).collect();
    assert!(tags.contains(&"沉睡".to_string()), "{tags:?}");
}

#[test]
fn future_last_contact_date_is_not_reported_as_active() {
    let catalog = TagCatalog::standard();
    let mut future_dated = profile_with("赵敏", Some("重庆某某科技有限公司"), Some("经理"));
    let future = (chrono::Utc::now().date_naive() + chrono::Duration::days(10))
        .format("%Y-%m-%d")
        .to_string();
    future_dated
        .set_observed(
            "last_contact",
            &future,
            SourceType::Platform,
            "test",
            None,
            1.0,
        )
        .unwrap();
    let suggestions = catalog.suggest(&future_dated);
    assert!(
        !suggestions.iter().any(|s| s.tag == "活跃"),
        "future date must not produce a negative day count / active tag: {:?}",
        suggestions
            .iter()
            .map(|s| (&s.tag, &s.reason))
            .collect::<Vec<_>>()
    );
    assert!(
        !suggestions.iter().any(|s| s.reason.contains("距今 -")),
        "{:?}",
        suggestions
    );
}

// ------------------------------------------------------------------- remark

#[test]
fn remark_default_rule_variants() {
    let rule = RemarkRule::default();
    let p = profile_with("张伟", Some("重庆某某机器人科技有限公司"), Some("采购经理"));
    let proposal = propose_remark(&p, &rule);
    assert_eq!(proposal.status, RemarkStatus::Ok);
    assert_eq!(
        proposal.proposed_remark.as_deref(),
        Some("张伟-重庆某某机器人科技有限公司-采购经理")
    );
    assert!(proposal.current_remark.is_none());

    // Missing title → collapse separator, keep name-company.
    let p = profile_with("张伟", Some("某某科技有限公司"), None);
    let proposal = propose_remark(&p, &rule);
    assert_eq!(
        proposal.proposed_remark.as_deref(),
        Some("张伟-某某科技有限公司")
    );

    // Only name + relationship → fallback `{name}-{relationship}`.
    let mut p = profile_with("张伟", None, None);
    p.set_observed(
        "relationship",
        "朋友",
        SourceType::Platform,
        "test",
        None,
        0.9,
    )
    .unwrap();
    let proposal = propose_remark(&p, &rule);
    assert_eq!(proposal.proposed_remark.as_deref(), Some("张伟-朋友"));
    assert!(proposal.reasons.iter().any(|r| r.contains("回退模板")));

    // Only name → name itself.
    let p = profile_with("张伟", None, None);
    let proposal = propose_remark(&p, &rule);
    assert_eq!(proposal.proposed_remark.as_deref(), Some("张伟"));

    // Missing name → MissingName, no proposal.
    let mut p = ContactProfile::new("wechat_sim", "wx_noname");
    p.set_observed(
        "company",
        "某某公司",
        SourceType::Platform,
        "test",
        None,
        0.9,
    )
    .unwrap();
    let proposal = propose_remark(&p, &rule);
    assert_eq!(proposal.status, RemarkStatus::MissingName);
    assert!(proposal.proposed_remark.is_none());

    // Personal relation → personal template.
    let mut p = profile_with("陈静", None, None);
    p.relation = "personal".to_string();
    let proposal = propose_remark(&p, &rule);
    assert_eq!(proposal.proposed_remark.as_deref(), Some("陈静-个人朋友"));

    // Unchanged when the current remark already equals the proposal.
    let mut p = profile_with("张伟", Some("重庆某某机器人科技有限公司"), Some("采购经理"));
    p.remark = ContactField::observed(
        "张伟-重庆某某机器人科技有限公司-采购经理",
        SourceType::Platform,
        "test",
        None,
        1.0,
    )
    .unwrap();
    let proposal = propose_remark(&p, &rule);
    assert_eq!(proposal.status, RemarkStatus::Unchanged);

    // Too long → TooLong without proposal.
    let strict = RemarkRule {
        max_length: 10,
        ..Default::default()
    };
    let p = profile_with("张伟", Some("重庆某某机器人科技有限公司"), Some("采购经理"));
    let proposal = propose_remark(&p, &strict);
    assert_eq!(proposal.status, RemarkStatus::TooLong);
    assert!(proposal.proposed_remark.is_none());
}

#[test]
fn remark_conflict_detection_between_contacts_and_existing() {
    let rule = RemarkRule::default();
    // Two contacts that generate the same remark.
    let a = profile_with("张伟", Some("某某科技有限公司"), Some("采购经理"));
    let b = profile_with("张伟", Some("某某科技有限公司"), Some("采购经理"));
    let proposals = propose_batch(&[a, b], &rule);
    assert!(proposals.iter().all(|p| p.status == RemarkStatus::Conflict));
    assert!(proposals[0].reasons.iter().any(|r| r.contains("相同备注")));

    // Proposal collides with another contact's existing remark.
    let mut c = profile_with("李娜", Some("某某科技有限公司"), Some("技术总监"));
    c.remark = ContactField::observed(
        "李娜-某某科技有限公司-技术总监",
        SourceType::Platform,
        "old",
        None,
        1.0,
    )
    .unwrap();
    let mut d = profile_with("李娜", Some("某某科技有限公司"), Some("技术总监"));
    d.id = "ct_other".into();
    d.platform_key = "wx_lina_2".into();
    let proposals = propose_batch(&[c, d], &rule);
    assert_eq!(proposals[0].status, RemarkStatus::Unchanged);
    assert_eq!(proposals[1].status, RemarkStatus::Conflict);
    assert!(proposals[1].reasons.iter().any(|r| r.contains("冲突")));
}

// ------------------------------------------------------------------ planner

#[test]
fn planner_covers_seven_brief_examples() {
    let planner = TaskPlanner::new();

    let plan = planner.plan("找出所有没有备注的好友");
    assert_eq!(plan.intent, TaskIntent::FindNoRemark);
    assert!(plan.intent.is_query());

    let plan = planner.plan("把机器人行业联系人统一分类");
    assert_eq!(plan.intent, TaskIntent::BatchTag);
    assert_eq!(plan.params["tags"], serde_json::json!(["机器人"]));
    assert_eq!(plan.filters["tag"], "机器人");

    let plan = planner.plan("找出同一公司的联系人");
    assert_eq!(plan.intent, TaskIntent::FindByCompany);
    assert_eq!(plan.filters["same_company"], true);

    let plan = planner.plan("将供应商联系人批量添加标签「待激活」");
    assert_eq!(plan.intent, TaskIntent::BatchTag);
    assert_eq!(plan.params["tags"], serde_json::json!(["待激活"]));
    assert_eq!(plan.filters["tag"], "供应商");

    let plan = planner.plan("为指定类别好友开启消息免打扰");
    assert_eq!(plan.intent, TaskIntent::SetPermission);
    assert_eq!(plan.params["kind"], "消息免打扰");
    assert_eq!(plan.params["enabled"], true);

    let plan = planner.plan("按统一规则修改备注");
    assert_eq!(plan.intent, TaskIntent::BatchRemark);
    assert_eq!(plan.params["rule"]["template"], "{name}-{company}-{title}");

    let plan = planner.plan("找出长期没有整理的联系人");
    assert_eq!(plan.intent, TaskIntent::FindStale);
    assert_eq!(plan.params["days"], 90);
}

#[test]
fn planner_handles_variants_and_unknowns() {
    let planner = TaskPlanner::new();

    let plan = planner.plan("查找华为公司的联系人");
    assert_eq!(plan.intent, TaskIntent::FindByCompany);
    assert_eq!(plan.filters["company"], "华为公司");

    let plan = planner.plan("查找重庆某某机器人科技有限公司的联系人");
    assert_eq!(plan.filters["company"], "重庆某某机器人科技有限公司");

    let plan = planner.plan("找出超过 180 天没联系的好友");
    assert_eq!(plan.intent, TaskIntent::FindStale);
    assert_eq!(plan.params["days"], 180);

    let plan = planner.plan("取消所有客户的消息免打扰");
    assert_eq!(plan.intent, TaskIntent::SetPermission);
    assert_eq!(plan.params["enabled"], false);
    assert_eq!(plan.filters["tag"], "客户");

    let plan = planner.plan("把这批人「A级」标签加上去");
    assert_eq!(plan.intent, TaskIntent::BatchTag);
    assert_eq!(plan.params["tags"], serde_json::json!(["A级"]));

    let plan = planner.plan("用模板「{name}-{company}」批量修改备注");
    assert_eq!(plan.intent, TaskIntent::BatchRemark);
    assert_eq!(plan.params["rule"]["template"], "{name}-{company}");

    let plan = planner.plan("今天天气怎么样");
    assert_eq!(plan.intent, TaskIntent::Unknown);
    assert!(plan.planner == "rule");
}

#[test]
fn planner_helpers() {
    assert_eq!(extract_days("超过 45 天未联系"), Some(45));
    assert_eq!(extract_days("没有数字"), None);
    assert_eq!(
        extract_quoted("把「机器人」和“客户”加上"),
        vec!["机器人".to_string(), "客户".to_string()]
    );
    assert_eq!(
        extract_company("找出华为公司的联系人").as_deref(),
        Some("华为公司")
    );
    assert_eq!(extract_company("找出同一公司的联系人"), None);
    assert_eq!(
        extract_company("查找重庆某某机器人科技有限公司的联系人").as_deref(),
        Some("重庆某某机器人科技有限公司")
    );
    assert_eq!(extract_company("找出同一公司的联系人"), None);
}

#[test]
fn contact_field_rejects_non_finite_confidence() {
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let err = ContactField::observed("x", SourceType::Ocr, "ocr", None, bad).unwrap_err();
        assert!(matches!(err, ModelError::InvalidConfidence(_)), "{err}");
        let err = ContactField::inferred("x", SourceType::Llm, "llm", None, bad).unwrap_err();
        assert!(matches!(err, ModelError::InvalidConfidence(_)), "{err}");
    }
    // Finite out-of-range values keep being clamped to [0, 1].
    let hi = ContactField::observed("x", SourceType::Ocr, "ocr", None, 3.0).unwrap();
    assert_eq!(hi.source.unwrap().confidence, 1.0);
    let lo = ContactField::inferred("x", SourceType::Llm, "llm", None, -1.0).unwrap();
    assert_eq!(lo.source.unwrap().confidence, 0.0);
}

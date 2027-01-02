//! Minimal vCard 3.0 export for contact interoperability (phone/address book apps).

use crate::models::ContactProfile;

fn escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\r' => {}
            '\n' => out.push_str("\\n"),
            _ => out.push(c),
        }
    }
    out
}

/// Render one contact as a CRLF-terminated vCard 3.0 record.
pub fn contact_to_vcard(contact: &ContactProfile) -> String {
    let display = contact.display_name();
    let name = contact.field_value("name").unwrap_or(&display);
    let mut lines = vec![
        "BEGIN:VCARD".to_string(),
        "VERSION:3.0".to_string(),
        format!("FN:{}", escape(&display)),
        format!("N:{};;;;", escape(name)),
    ];
    if let Some(company) = contact.field_value("company").filter(|v| !v.trim().is_empty()) {
        lines.push(format!("ORG:{}", escape(company)));
    }
    if let Some(title) = contact.field_value("title").filter(|v| !v.trim().is_empty()) {
        lines.push(format!("TITLE:{}", escape(title)));
    }
    if let Some(phone) = contact.field_value("phone").filter(|v| !v.trim().is_empty()) {
        lines.push(format!("TEL;TYPE=CELL:{}", escape(phone)));
    }
    if let Some(email) = contact.field_value("email").filter(|v| !v.trim().is_empty()) {
        lines.push(format!("EMAIL;TYPE=INTERNET:{}", escape(email)));
    }
    if let Some(remark) = contact
        .remark
        .value
        .as_deref()
        .filter(|v| !v.trim().is_empty())
    {
        lines.push(format!("NOTE:{}", escape(remark)));
    }
    if !contact.tags.is_empty() {
        let tags: Vec<String> = contact.tags.iter().map(|t| escape(t)).collect();
        lines.push(format!("CATEGORIES:{}", tags.join(",")));
    }
    lines.push("END:VCARD".to_string());
    let mut out = lines.join("\r\n");
    out.push_str("\r\n");
    out
}

/// Render all contacts as one vCard 3.0 document.
pub fn contacts_to_vcard(contacts: &[ContactProfile]) -> String {
    contacts.iter().map(contact_to_vcard).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ContactField, SourceType};

    fn sample() -> ContactProfile {
        let mut c = ContactProfile::new("wechat", "wx_1");
        c.set_observed("name", "张伟", SourceType::Platform, "test", None, 0.9)
            .unwrap();
        c.set_observed(
            "company",
            "Acme; Robotics, Inc",
            SourceType::Platform,
            "test",
            None,
            0.9,
        )
        .unwrap();
        c.set_observed("title", "总经理", SourceType::Platform, "test", None, 0.9)
            .unwrap();
        c.set_observed("phone", "13800000000", SourceType::Platform, "test", None, 0.9)
            .unwrap();
        c.remark = ContactField::observed("VIP\n重点", SourceType::User, "test", None, 1.0).unwrap();
        c.tags = vec!["客户".into(), "机器人".into()];
        c
    }

    #[test]
    fn renders_vcard_with_escaping_and_fields() {
        let c = sample();
        let card = contact_to_vcard(&c);
        assert!(card.starts_with("BEGIN:VCARD\r\nVERSION:3.0\r\n"));
        assert!(card.ends_with("END:VCARD\r\n"));
        assert!(card.contains("FN:张伟\r\n"));
        assert!(card.contains("N:张伟;;;;\r\n"));
        assert!(card.contains("ORG:Acme\\; Robotics\\, Inc\r\n"));
        assert!(card.contains("TITLE:总经理\r\n"));
        assert!(card.contains("TEL;TYPE=CELL:13800000000\r\n"));
        assert!(card.contains("NOTE:VIP\\n重点\r\n"));
        assert!(card.contains("CATEGORIES:客户,机器人\r\n"));
    }

    #[test]
    fn concatenates_multiple_contacts() {
        let doc = contacts_to_vcard(&[sample(), sample()]);
        assert_eq!(doc.matches("BEGIN:VCARD").count(), 2);
        assert_eq!(doc.matches("END:VCARD").count(), 2);
    }
}

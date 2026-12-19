use crate::domain;
use myscoutee_base::domain::chat;

pub fn presentation() -> chat::service::chat::Presentation {
    chat::service::chat::Presentation {
        moderate: Some(domain::chat::service::chat_call_access::can_moderate),
        system_text: domain::chat::api::system_chat_messages::SYSTEM_TEXT,
        counters: Some(domain::accounts::service::chat_counters),
        channels: domain::chat::service::resource_chat_member_pages::CHANNELS,
        member_page: Some(domain::chat::service::resource_chat_member_pages::members),
        restrict: Some(domain::chat::service::case_chat_access_restriction::allows),
        present_page: Some(domain::chat::service::chat_activity_presentation::present),
        saved_contacts: Some(domain::accounts::repository::navigator_contacts::saved_contacts),
    }
}

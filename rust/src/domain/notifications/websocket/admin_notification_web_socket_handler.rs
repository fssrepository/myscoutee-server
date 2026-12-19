use crate::domain::administration::service::administrative_actor;
use axum::{
    Extension, Router,
    extract::{State, WebSocketUpgrade, ws::Message},
    http::{HeaderMap, StatusCode, Uri},
    response::Response,
    routing::get,
};
use myscoutee_base::domain::{
    accounts::{AccountLogin, auth::Authenticated, query},
    chat::{
        handshake,
        websocket::chat_web_socket_handler::{acknowledge_close, allowed_origin},
    },
    notifications::service::{
        admin_notification_socket_session_registry::AdminNotificationSession,
        notification_rule_registry::NotificationRuleRegistry,
    },
};
use std::{sync::Arc, time::Duration};

type Registries = Vec<Arc<NotificationRuleRegistry>>;

pub fn routes(login: Arc<AccountLogin>, registries: &Registries) -> Router {
    Router::new()
        .route("/admin/notifications/ws", get(serve))
        .layer(Extension(registries.clone()))
        .with_state(login)
}
async fn serve(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    Extension(registries): Extension<Registries>,
    uri: Uri,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, StatusCode> {
    if !allowed_origin(&headers) {
        return Err(StatusCode::FORBIDDEN);
    }
    handshake(&uri, &headers)?;
    let selected = query(&uri, "adminUserId").unwrap_or_default();
    let actor = administrative_actor::resolve(&login, &a, &selected).await?;
    let registry = registries
        .iter()
        .find(|r| login.databases.shared || r.demo == a.demo)
        .ok_or(StatusCode::FORBIDDEN)?;
    let mut session = AdminNotificationSession::subscribe(registry, actor.group);
    Ok(ws.max_message_size(65536).on_upgrade(move|mut socket|async move{
 loop{
 tokio::select!{
 frame=socket.recv()=>match frame{
 Some(Ok(Message::Ping(_)|Message::Pong(_)))=>continue,
 Some(Ok(Message::Close(_)))=>{acknowledge_close(&mut socket).await;break},
 _=>break,
 },
 data=session.next()=>{
 let Some(data)=data else{break};
 if !matches!(tokio::time::timeout(Duration::from_secs(10),socket.send(Message::Text(data.into()))).await,Ok(Ok(()))){break}
 }
 }
 }
 }))
}

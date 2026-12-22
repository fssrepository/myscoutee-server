mod common;
mod domain;
use domain::{
    groups::{api::base_groups::BASE_IDS, service::community_groups},
    payments::service::payment_simulator_registration_client,
};
use myscoutee_base::{
    common::bootstrap::{self, Databases, Error},
    domain::{accounts, chat, email, help, localization, media, notifications, platform},
};

#[tokio::main(flavor = "multi_thread")]
async fn main() -> Result<(), Error> {
    let db = Databases::open()
        .await
        .map_err(|_| "invalid database configuration")?;
    use domain::affinity::service::{affinity_recompute_task, rating_indexes};
    notifications::config::ensure_grouped(
        &db.real,
        "notificationTemplates",
        "templateKey",
        "notification_template_key_group",
        "notification_template_key",
    )
    .await?;
    notifications::config::ensure_rules(&db.real).await?;
    domain::operator::service::operator_registry::ensure_indexes(&db.real).await?;
    chat::config::ensure_media_indexes(&db.real).await?;
    domain::payments::config::ensure_basket_indexes(&db.real).await?;
    domain::accounts::repository::contact_chat_access_operations::ensure_indexes(&db.real).await?;
    domain::events::service::activities_mingle::ensure_indexes(&db.real).await?;
    domain::events::service::event_watch::ensure_indexes(&db.real).await?;
    domain::events::service::event_ticket::ensure_indexes(&db.real).await?;
    domain::events::service::event_lifecycle_work::ensure_index(&db.real).await?;
    common::delivery::lifecycle::ensure_index(&db.real, "assets").await?;
    domain::events::service::event_scheduler::ensure_plan_index(&db.real).await?;
    domain::feedback::service::feedback_counter_work::ensure_indexes(&db.real).await?;
    domain::community::config::ensure_indexes(&db.real).await?;
    domain::campaigns::config::ensure_indexes(&db.real).await?;
    domain::email::service::scheduled_message_worker::ensure_indexes(&db.real).await?;
    domain::content::config::content_media_index_initializer::ensure_indexes(&db.real).await?;
    domain::administration::service::admin_telemetry_batch::ensure_indexes(&db.real).await?;
    domain::affinity::service::admin_affinity_graph_layout::ensure_indexes(&db.real).await?;
    affinity_recompute_task::ensure_indexes(&db.real).await?;
    domain::integrations::service::integration_participant_invite::ensure_indexes(&db.real).await?;
    domain::integrations::service::integration_webhook::ensure_indexes(&db.real).await?;
    rating_indexes::initialize(&db.real).await?;
    if !db.shared {
        notifications::config::ensure_grouped(
            &db.demo,
            "notificationTemplates",
            "templateKey",
            "notification_template_key_group",
            "notification_template_key",
        )
        .await?;
        notifications::config::ensure_rules(&db.demo).await?;
        domain::operator::service::operator_registry::ensure_indexes(&db.demo).await?;
        chat::config::ensure_media_indexes(&db.demo).await?;
        domain::payments::config::ensure_basket_indexes(&db.demo).await?;
        domain::accounts::repository::contact_chat_access_operations::ensure_indexes(&db.demo)
            .await?;
        domain::events::service::activities_mingle::ensure_indexes(&db.demo).await?;
        domain::events::service::event_watch::ensure_indexes(&db.demo).await?;
        domain::events::service::event_ticket::ensure_indexes(&db.demo).await?;
        domain::events::service::event_lifecycle_work::ensure_index(&db.demo).await?;
        common::delivery::lifecycle::ensure_index(&db.demo, "assets").await?;
        domain::events::service::event_scheduler::ensure_plan_index(&db.demo).await?;
        domain::feedback::service::feedback_counter_work::ensure_indexes(&db.demo).await?;
        domain::community::config::ensure_indexes(&db.demo).await?;
        domain::campaigns::config::ensure_indexes(&db.demo).await?;
        domain::email::service::scheduled_message_worker::ensure_indexes(&db.demo).await?;
        domain::content::config::content_media_index_initializer::ensure_indexes(&db.demo).await?;
        domain::administration::service::admin_telemetry_batch::ensure_indexes(&db.demo).await?;
        domain::affinity::service::admin_affinity_graph_layout::ensure_indexes(&db.demo).await?;
        affinity_recompute_task::ensure_indexes(&db.demo).await?;
        domain::integrations::service::integration_participant_invite::ensure_indexes(&db.demo)
            .await?;
        domain::integrations::service::integration_webhook::ensure_indexes(&db.demo).await?;
        rating_indexes::initialize(&db.demo).await?;
    }
    let documents = domain::help::config::documents();
    let mut login = accounts::AccountLogin::start(&db).await?;
    login.workspace = Some(domain::accounts::service::community_group_profiles::select);
    login.notifications = notifications::Routing {
        parameters: Some(common::config::platform_parameters::notifications),
        workspaces: Some(domain::groups::service::group_directory::notification_workspaces),
    };
    let login = std::sync::Arc::new(login);
    let chat_state =
        chat::controller::chats::ChatState::new(&login, domain::chat::config::presentation());
    let registries = notifications::service::scheduled_jobs(&db, true);
    for registry in &registries {
        let stream = if registry.demo {
            &db.demo_changes
        } else {
            &db.changes
        };
        domain::events::service::community_membership::watch(stream, registry.db.clone());
        domain::community::service::community_case_counter_work::watch(stream, registry.db.clone());
        domain::campaigns::service::campaign_counter_work::watch(stream, registry.db.clone());
        domain::community::service::community_voting_worker::watch(
            stream,
            registry.clone(),
            login.clone(),
        );
        {
            use domain::community::service::community_scheduled_tasks_worker as scheduled;
            let state = chat_state.clone();
            let redis = db.redis.clone();
            let login = login.clone();
            let db = registry.db.clone();
            let demo = registry.demo;
            scheduled::watch(stream, registry.clone(), move |change| {
                let state = state.clone();
                let redis = redis.clone();
                let login = login.clone();
                let db = db.clone();
                async move {
                    let profile = mongodb::bson::Document::new();
                    let chats = state.for_profile(&db, &redis, demo, &profile);
                    domain::chat::service::resource_conversation::sync_case(
                        &chats,
                        &change.id(),
                        &change.record,
                    )
                    .await
                    .map_err(mongodb::error::Error::custom)?;
                    let mut outbox = login.roles(demo).outbox;
                    outbox.group = Some(BASE_IDS[1]);
                    change
                        .notify(&db, scheduled::RULE, &outbox)
                        .await
                        .map_err(mongodb::error::Error::custom)
                }
            })
        }
        domain::integrations::service::integration_change_listener::watch(
            stream,
            registry.db.clone(),
        );
        domain::events::service::event_lifecycle_work::watch(
            stream,
            registry.db.clone(),
            login.clone(),
            registry.demo,
        );
        domain::accounts::service::contact_chat_access_workflow::watch(
            stream,
            login.clone(),
            registry.demo,
        );
        domain::assets::service::asset_lifecycle_work::watch(
            stream,
            registry.db.clone(),
            login.clone(),
            registry.demo,
        );
        domain::feedback::service::feedback_counter_work::watch(stream, registry.db.clone());
        domain::feedback::service::feedback_evaluation::watch(stream, registry.db.clone());
        {
            let state = chat_state.clone();
            let redis = db.redis.clone();
            let login = login.clone();
            domain::payments::service::event_payment_cancellation::watch(
                stream,
                registry.clone(),
                login.clone(),
                move |demo, profile, id, uid| {
                    let state = state.clone();
                    let redis = redis.clone();
                    let login = login.clone();
                    async move {
                        domain::events::controller::activities_members::apply_event_removal(
                            &domain::payments::service::event_payment_cancellation::Payments::Local,
                            &login.roles(demo).outbox,
                            &redis,
                            &state,
                            &profile,
                            &id,
                            &uid,
                        )
                        .await
                        .map(|_| ())
                        .map_err(|status| mongodb::error::Error::custom(status.to_string()))
                    }
                },
            );
        }
        domain::payments::service::exchange_rate_job::watch(
            stream,
            registry.clone(),
            login.clone(),
        );
        domain::payments::service::payment_method_expiry_task::watch(
            stream,
            registry.clone(),
            login.clone(),
        );
        domain::payments::service::event_checkout_basket_purge::watch(
            stream,
            registry.clone(),
            login.clone(),
        );
        domain::events::service::event_scheduler::watch_jobs(
            stream,
            registry.clone(),
            login.clone(),
            db.redis.clone(),
            chat_state.clone(),
        );
        domain::integrations::service::integration_encounter_publisher::watch(
            stream,
            registry.clone(),
        );
        domain::events::service::activities_mingle_worker::watch(
            stream,
            registry.clone(),
            login.clone(),
        );
        domain::events::service::event_watch_worker::watch(stream, registry.clone(), login.clone());
        domain::content::service::content_moderation_worker::watch(
            stream,
            registry.clone(),
            chat_state.clone(),
            db.redis.clone(),
        );
    }
    let store = media::S3Store::from_env()?.map(std::sync::Arc::new);
    let retries = common::delivery::OutboundRetryWorker::new()?;
    let integration_config =
        myscoutee_base::domain::integrations::controller::integration_settings::Config {
            product: Some(domain::integrations::controller::integration_api::routes),
            webhook: Some(
                myscoutee_base::domain::integrations::controller::integration_webhook::Watch {
                    configure: domain::integrations::service::integration_webhook::configure,
                    send: domain::integrations::service::integration_webhook::send,
                },
            ),
            event_ownership: Some(domain::integrations::service::integration_event_query::owns),
            capabilities: Some(
                domain::integrations::service::group_integration_capabilities::describe,
            ),
            admin_statistics: Some(
                domain::integrations::service::admin_moderation_attention::admin_statistics,
            ),
            summaries: Some(
                domain::integrations::service::participant_statistics::account_summaries,
            ),
            workspace: Some(domain::integrations::service::group_mcp_workspace_access::workspace),
            disable_webhooks: Some(
                domain::integrations::service::integration_webhook::disable_token_webhooks,
            ),
        };
    for worker in myscoutee_base::domain::integrations::controller::integration_webhook::workers(
        &login,
        &registries,
        integration_config,
    ) {
        let stream = if worker.registry.demo {
            &db.demo_changes
        } else {
            &db.changes
        };
        domain::integrations::service::integration_webhook_delivery::register_retries(
            &retries, stream, worker,
        )
        .await?;
    }
    common::config::mongo::admin_projection_signal_outbox::start(&db, &registries, &retries)
        .await?;
    let deletions =
        media::service::start_deletion_workers(&registries, store.clone(), true).await?;
    for worker in &deletions {
        let stream = if worker.registry.demo {
            &db.demo_changes
        } else {
            &db.changes
        };
        domain::community::service::community_document_deletion_work::watch(
            stream,
            worker.processor.clone(),
        );
        domain::media::service::media_deletion::register_retries(&retries, stream, worker).await?;
    }
    accounts::service::deleted_account_purge::start(
        &registries,
        store.clone(),
        domain::accounts::service::deleted_account_purge::AccountPurge::default(),
        true,
    );
    let connected = chat_state.clone();
    notifications::service::notification_outbox_worker::start(
        &registries,
        &login,
        std::sync::Arc::new(move |demo, chat, user| connected.connected(demo, chat, user)),
    );
    let observer = accounts::service::profile_status_work::StatusObserver {
        changed: domain::affinity::service::affinity_recompute_task::admin_status_changed,
        support: std::sync::Arc::new({
            let state = chat_state.clone();
            let redis = db.redis.clone();
            move |store, demo, user, message| {
                let state = state.clone();
                let redis = redis.clone();
                Box::pin(async move {
                    let chats = state.for_profile(&store, &redis, demo, &user);
                    domain::chat::service::support_conversation::send_admin_support_message(
                        &chats, &user, &message, "blocked",
                    )
                    .await
                    .is_ok()
                })
            }
        }),
    };
    let (localized, labels) = localization::routes_with_caches(&db)
        .await
        .map_err(|_| "cannot load localization")?;
    domain::operator::service::operator_report_delivery::start(db.real.clone(), labels[0].clone());
    domain::operator::service::operator_global_identity::start(
        db.real.clone(),
        db.demo.clone(),
        labels.clone(),
    );
    for registry in &registries {
        let stream = if registry.demo {
            &db.demo_changes
        } else {
            &db.changes
        };
        domain::email::service::promotional_email_planner::watch(
            stream,
            registry.clone(),
            login.clone(),
            labels[usize::from(registry.demo)].clone(),
        );
        domain::email::service::promotional_email_delivery_processor::watch(
            stream,
            registry.clone(),
            labels[usize::from(registry.demo)].clone(),
        );
        domain::email::service::scheduled_message_worker::watch(
            stream,
            registry.clone(),
            login.clone(),
            observer.clone(),
            labels[usize::from(registry.demo)].clone(),
        );
        domain::affinity::service::admin_affinity_graph_layout_worker::start(
            registry.clone(),
            labels[usize::from(registry.demo)].clone(),
        );
        domain::administration::service::admin_stats_telemetry_worker::start(
            stream,
            registry.clone(),
            labels[usize::from(registry.demo)].clone(),
            db.redis.clone(),
        );
        domain::affinity::service::affinity_recompute_worker::start(
            stream,
            registry.clone(),
            login.clone(),
            labels[usize::from(registry.demo)].clone(),
        );
    }
    accounts::service::deleted_account_warning::start(
        &registries,
        labels.clone(),
        domain::accounts::service::deleted_account_purge::AccountPurge::default(),
    );
    let routes = localized
        .merge(
            myscoutee_base::domain::integrations::controller::integration_settings::routes(
                login.clone(),
                integration_config,
                chat_state.clone(),
            )
            .layer(axum::Extension(labels.clone()))
            .layer(axum::Extension(
                domain::integrations::controller::integration_api::ImportResources {
                    store: store.clone(),
                    redis: db.redis.clone(),
                },
            )),
        )
        .merge(email::controller::routes(login.clone(), labels.clone()))
        .merge(domain::operator::controller::operator_registry::routes(
            login.clone(),
            labels.clone(),
        ))
        .merge(platform::controller::operator_update::routes(
            login.clone(),
            "myscoutee",
        )?)
        .merge(platform::controller::operator_configuration::routes(
            login.clone(),
            Some(domain::payments::service::payment_provider::available_providers),
            Some(domain::payments::service::exchange_rate_source::valid_exchange_source),
            labels.clone(),
        ))
        .merge(platform::controller::operator_tls::routes(
            login.clone(),
            "/var/lib/myscoutee/tls",
        ))
        .merge(domain::accounts::controller::routes(
            login.clone(),
            labels.clone(),
        ))
        .merge(
            domain::integrations::controller::integration_participant_claim::routes(login.clone()),
        )
        .merge(
            domain::administration::controller::admin_notification::routes(
                login.clone(),
                &registries,
                deletions,
                chat_state.clone(),
                labels.clone(),
            ),
        )
        .merge(
            domain::administration::controller::admin_moderation::routes(
                login.clone(),
                chat_state.clone(),
                observer.clone(),
            ),
        )
        .merge(accounts::lifecycle::routes(
            login.clone(),
            Some(observer),
            labels.clone(),
        ))
        .merge(domain::assets::controller::routes(login.clone()))
        .merge(domain::community::controller::routes(
            login.clone(),
            chat_state.clone(),
        ))
        .merge(domain::campaigns::controller::routes(login.clone()))
        .merge(domain::affinity::controller::routes(login.clone()))
        .merge(domain::feedback::controller::routes(login.clone()))
        .merge(domain::groups::controller::routes(login.clone()))
        .merge(domain::payments::controller::admin_payment_simulator::routes(login.clone()))
        .merge(domain::payments::controller::saved_payment_methods::routes(
            login.clone(),
        ))
        .merge(
            domain::payments::controller::payment_gateway_webhook::routes(
                login.clone(),
                chat_state.clone(),
            ),
        )
        .merge(domain::payments::controller::payment_rest::routes(
            login.clone(),
            labels.clone(),
        ))
        .merge(domain::events::controller::activities_events::routes(
            login.clone(),
            chat_state.clone(),
            domain::payments::service::event_payment_cancellation::Payments::Local,
        ))
        .merge(domain::events::controller::activities_members::routes(
            login.clone(),
            chat_state.clone(),
            domain::payments::service::event_payment_cancellation::Payments::Local,
        ))
        .merge(domain::content::controller::content_moderation::routes(
            login.clone(),
            chat_state.clone(),
        ))
        .merge(domain::content::controller::photo_feed::routes(
            login.clone(),
        ))
        .merge(domain::content::controller::share_tokens::routes(
            login.clone(),
        ))
        .merge(accounts::auth::routes(
            login.clone(),
            Some(domain::accounts::service::home_user_profile::read),
            labels.clone(),
        ))
        .merge(chat::controller::chat_devices::routes(login.clone()))
        .merge(domain::administration::controller::admin_affinity_graph::routes(login.clone()))
        .merge(domain::administration::controller::admin_stats::routes(
            login.clone(),
            labels.clone(),
        ))
        .merge(domain::administration::controller::admin_params::routes(
            login.clone(),
            labels.clone(),
        ))
        .merge(domain::administration::controller::admin_help::routes(
            login.clone(),
            documents,
            labels.clone(),
        ))
        .merge(domain::administration::controller::admin_ideas::routes(
            login.clone(),
            documents,
            store.clone(),
        ))
        .merge(media::controller::routes(
            login.clone(),
            chat_state.clone(),
            Some(domain::access::security::media_policy_facts::resource_media),
            store,
        ))
        .merge(chat::controller::chats::routes(
            login.clone(),
            chat_state.clone(),
        ))
        .merge(domain::chat::controller::chats::routes(
            login.clone(),
            chat_state.clone(),
        ))
        .merge(domain::chat::controller::resource_conversations::routes(
            login.clone(),
            chat_state.clone(),
        ))
        .merge(domain::chat::controller::support_chats::routes(
            login.clone(),
            chat_state,
        ))
        .merge(notifications::controller::routes(login.clone(), true))
        .merge(
            domain::notifications::websocket::admin_notification_web_socket_handler::routes(
                login.clone(),
                &registries,
            ),
        )
        .merge(help::privacy_consent::routes(login.clone()))
        .merge(help::routes(&db, documents))
        .merge(domain::content::controller::landing_content::routes(
            &db,
            documents,
            labels.clone(),
        ))
        .merge(platform::routes(
            &db,
            Some(payment_simulator_registration_client::demo_provider),
        ))
        .merge(accounts::routes(
            &db,
            Some(community_groups::memberships),
            labels,
        ));
    bootstrap::run(db, routes, 1).await
}

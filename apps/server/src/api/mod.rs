use axum::{
    extract::DefaultBodyLimit, routing::delete, routing::get, routing::patch, routing::post, Router,
};
use serde::{Deserialize, Serialize};

use crate::{auth::AuthIdentity, AppError, AppResult, AppState};

/// Compute a composite rate-limit key for an `AuthIdentity` (user or agent).
/// Using a composite key ensures user and agent identities never share a bucket.
pub fn rate_limit_key_for_auth(prefix: &str, auth: &AuthIdentity) -> String {
    match auth {
        AuthIdentity::User(u) => format!("{}:user:{}", prefix, u.id),
        AuthIdentity::Agent(a) => {
            format!("{}:agent:{}:{}", prefix, a.organization_id, a.agent_key.id)
        }
    }
}

/// Apply a per-minute rate limit and convert a rejection into an `AppError`.
pub fn enforce_rate_limit(state: &AppState, key: &str, limit: u32) -> AppResult<()> {
    let result = state.rate_limiter.check(key, limit);
    if !result.allowed {
        return Err(AppError::RateLimitExceeded {
            retry_after_secs: result.retry_after_secs.unwrap_or(60),
            limit: result.limit,
            remaining: result.remaining,
        });
    }
    Ok(())
}

pub mod agent_keys;
pub mod alerts;
pub mod auth;
pub mod billing;
pub mod comments;
pub mod events;
pub mod integrations;
pub mod issues;
pub mod log_alert_rules;
pub mod log_saved_searches;
pub mod logs;
pub mod metrics;
pub mod monitors;
pub mod performance;
pub mod projects;
pub mod replay;
pub mod sourcemaps;
#[cfg(feature = "saas")]
pub mod webhooks;

pub fn router() -> Router<AppState> {
    let router = Router::new()
        // Auth routes
        .route("/auth/signup", post(auth::signup))
        .route("/auth/login", post(auth::login))
        .route("/auth/logout", post(auth::logout))
        .route("/auth/refresh", post(auth::refresh))
        .route("/auth/me", get(auth::me).patch(auth::update_profile))
        .route("/auth/change-password", post(auth::change_password))
        .route("/auth/forgot-password", post(auth::forgot_password))
        .route("/auth/reset-password", post(auth::reset_password))
        // Agent API Keys (JWT auth required to manage)
        .route(
            "/agent-keys",
            get(agent_keys::list).post(agent_keys::create),
        )
        .route("/agent-keys/:key_id", delete(agent_keys::revoke))
        .route("/agent-keys/:key_id/audit-log", get(agent_keys::audit_log))
        // OpenAPI spec
        .route("/openapi.yaml", get(serve_openapi_spec))
        // Event ingestion
        .route("/events", post(events::ingest))
        // Resolve a client event_id to its issue/project (for notification deep-links)
        .route("/events/:event_id", get(events::resolve))
        // Transaction ingestion (performance monitoring)
        .route("/transactions", post(performance::ingest_transaction))
        // Server metrics ingestion (agent pushes here)
        .route("/metrics", post(metrics::ingest_metrics))
        // Log ingestion (SDK → server, API key auth)
        .route("/logs", post(logs::ingest))
        // Source map upload / management (CLI -> server, API key auth)
        .route(
            "/sourcemaps",
            post(sourcemaps::upload)
                .layer(DefaultBodyLimit::max(sourcemaps::MAX_UPLOAD_BODY_BYTES))
                .get(sourcemaps::list),
        )
        .route("/sourcemaps/:id", delete(sourcemaps::delete))
        // Log monitoring (dashboard, JWT auth, tier gated)
        .route("/projects/:project_id/logs", get(logs::list_logs))
        .route("/projects/:project_id/logs/stats", get(logs::get_stats))
        .route("/projects/:project_id/logs/tail", get(logs::tail_logs))
        .route("/projects/:project_id/logs/facets", get(logs::get_facets))
        .route(
            "/projects/:project_id/logs/:log_entry_id/issue",
            post(logs::link_issue).delete(logs::unlink_issue),
        )
        // Log saved searches (Pro+)
        .route(
            "/projects/:project_id/log-saved-searches",
            get(log_saved_searches::list).post(log_saved_searches::create),
        )
        .route(
            "/projects/:project_id/log-saved-searches/:search_id",
            delete(log_saved_searches::delete),
        )
        // Log alert rules (Pro+)
        .route(
            "/projects/:project_id/log-alert-rules",
            get(log_alert_rules::list).post(log_alert_rules::create),
        )
        .route(
            "/projects/:project_id/log-alert-rules/:rule_id",
            patch(log_alert_rules::update).delete(log_alert_rules::delete),
        )
        // Projects
        .route("/projects", get(projects::list).post(projects::create))
        .route(
            "/projects/:id",
            get(projects::get)
                .patch(projects::update)
                .delete(projects::delete),
        )
        .route("/projects/:id/keys", post(projects::rotate_key))
        .route(
            "/projects/:id/onboarding/complete",
            post(projects::complete_onboarding),
        )
        .route("/projects/:id/verify", get(projects::verify_events))
        // Cross-project routes (must come before project-specific routes)
        .route("/issues/across-projects", get(issues::list_across_projects))
        .route(
            "/issues/stats/by-project",
            get(issues::get_stats_by_project),
        )
        .route(
            "/alerts/across-projects",
            get(alerts::list_alert_logs_across_projects),
        )
        .route(
            "/monitors/across-projects",
            get(monitors::list_across_projects),
        )
        // Issues - specific routes MUST come before parameterized :issue_id route
        .route("/projects/:project_id/issues", get(issues::list))
        .route("/projects/:project_id/issues/_search", post(issues::search))
        .route(
            "/projects/:project_id/issues/facets",
            get(issues::get_facets),
        )
        // Nested issue routes with :issue_id
        .route(
            "/projects/:project_id/issues/:issue_id/events/:event_id",
            get(issues::get_event),
        )
        .route(
            "/projects/:project_id/issues/:issue_id/frequency",
            get(issues::get_frequency),
        )
        .route(
            "/projects/:project_id/issues/:issue_id/impact",
            get(issues::get_impact),
        )
        // Generic :issue_id route LAST (catches "search" if above doesn't match)
        .route(
            "/projects/:project_id/issues/:issue_id",
            get(issues::get)
                .patch(issues::update)
                .delete(issues::delete),
        )
        // Issue Comments
        .route(
            "/projects/:project_id/issues/:issue_id/comments",
            get(comments::list).post(comments::create),
        )
        .route(
            "/projects/:project_id/issues/:issue_id/comments/:comment_id",
            patch(comments::update).delete(comments::delete),
        )
        // Monitors
        .route(
            "/projects/:project_id/monitors",
            get(monitors::list).post(monitors::create),
        )
        .route(
            "/projects/:project_id/monitors/:monitor_id",
            get(monitors::get)
                .patch(monitors::update)
                .delete(monitors::delete),
        )
        .route(
            "/projects/:project_id/monitors/:monitor_id/checks",
            get(monitors::list_checks),
        )
        // Server monitoring
        .route("/projects/:project_id/servers", get(metrics::list_servers))
        .route(
            "/projects/:project_id/servers/status",
            get(metrics::servers_status),
        )
        .route(
            "/projects/:project_id/servers/:server_id/metrics",
            get(metrics::get_server_metrics),
        )
        .route(
            "/projects/:project_id/servers/:server_id/metrics/latest",
            get(metrics::get_latest_metrics),
        )
        // Performance monitoring
        .route(
            "/projects/:project_id/performance/summary",
            get(performance::get_summary),
        )
        .route(
            "/projects/:project_id/performance/transactions",
            get(performance::list_transactions),
        )
        .route(
            "/projects/:project_id/performance/charts",
            get(performance::get_charts),
        )
        // Alerts
        .route(
            "/projects/:project_id/alerts",
            get(alerts::list_alert_rules).post(alerts::create_alert_rule),
        )
        .route(
            "/projects/:project_id/alerts/logs",
            get(alerts::list_alert_logs),
        )
        .route(
            "/projects/:project_id/alerts/:alert_id",
            patch(alerts::update_alert_rule).delete(alerts::delete_alert_rule),
        )
        .route(
            "/projects/:project_id/alerts/:alert_id/mute",
            post(alerts::mute_alert_rule),
        )
        .route(
            "/projects/:project_id/alerts/:alert_id/unmute",
            post(alerts::unmute_alert_rule),
        )
        .route(
            "/projects/:project_id/alerts/:alert_id/test",
            post(alerts::test_alert_rule),
        )
        // Notification Channels
        .route(
            "/projects/:project_id/channels",
            get(alerts::list_channels).post(alerts::create_channel),
        )
        .route(
            "/projects/:project_id/channels/:channel_id",
            patch(alerts::update_channel).delete(alerts::delete_channel),
        )
        .route(
            "/projects/:project_id/channels/:channel_id/test",
            post(alerts::test_channel),
        )
        // Session Replay (SDK ingestion - API key auth)
        .route("/replay/segments", post(replay::ingest_segment))
        .route("/replay/finish", post(replay::finish_recording))
        // Session Replay (dashboard - user auth, tier gated)
        .route("/projects/:project_id/replay", get(replay::list_recordings))
        .route(
            "/projects/:project_id/replay/:recording_id",
            get(replay::get_recording),
        )
        .route(
            "/projects/:project_id/replay/:recording_id/segments",
            get(replay::get_segments),
        )
        .route(
            "/projects/:project_id/issues/:issue_id/replay",
            get(replay::get_issue_replay),
        )
        // Integrations
        .route("/integrations", get(integrations::list_integrations))
        .route(
            "/integrations/oauth/:provider/authorize",
            get(integrations::oauth_authorize),
        )
        .route(
            "/integrations/oauth/:provider/callback",
            get(integrations::oauth_callback),
        )
        .route(
            "/integrations/:integration_id",
            delete(integrations::delete_integration),
        )
        .route(
            "/projects/:project_id/issues/:issue_id/links",
            get(integrations::list_issue_links).post(integrations::create_issue_link),
        )
        .route(
            "/projects/:project_id/issues/:issue_id/links/:link_id",
            delete(integrations::delete_issue_link),
        )
        // Integration webhooks (no auth)
        .route("/webhooks/github", post(integrations::github_webhook))
        .route("/webhooks/jira", post(integrations::jira_webhook))
        .route("/webhooks/linear", post(integrations::linear_webhook))
        // Organization routes (always available)
        .route(
            "/organization",
            get(billing::get_organization)
                .post(billing::create_organization)
                .patch(billing::update_organization),
        )
        // Organization members (always available)
        .route(
            "/organization/members",
            get(billing::list_members).post(billing::add_member),
        )
        .route(
            "/organization/members/:member_user_id",
            patch(billing::update_member_role).delete(billing::remove_member),
        );

    // SaaS-only routes: billing and Stripe webhooks
    #[cfg(feature = "saas")]
    let router = router
        // Subscription
        .route("/billing/subscription", get(billing::get_subscription))
        .route("/billing/checkout", post(billing::create_checkout))
        .route("/billing/verify-checkout", post(billing::verify_checkout))
        .route("/billing/portal", post(billing::create_portal))
        .route("/billing/cancel", post(billing::cancel_subscription))
        // Plan changes
        .route("/billing/change-plan", post(billing::change_plan))
        .route(
            "/billing/preview-change",
            post(billing::preview_plan_change),
        )
        .route("/billing/seats", post(billing::update_seats))
        // Invoices
        .route("/billing/invoices", get(billing::list_invoices))
        .route("/billing/invoices/:invoice_id", get(billing::get_invoice))
        // Payment methods
        .route(
            "/billing/payment-methods",
            get(billing::list_payment_methods),
        )
        .route("/billing/setup-intent", post(billing::create_setup_intent))
        .route(
            "/billing/payment-methods/default",
            post(billing::set_default_payment_method),
        )
        .route(
            "/billing/payment-methods/:payment_method_id",
            delete(billing::delete_payment_method),
        )
        // Coupons
        .route("/billing/validate-coupon", post(billing::validate_coupon))
        // Tax IDs
        .route(
            "/billing/tax-ids",
            get(billing::get_tax_ids).post(billing::add_tax_id),
        )
        // Dashboard & usage history
        .route("/billing/dashboard", get(billing::get_billing_dashboard))
        .route("/billing/usage/history", get(billing::get_usage_history))
        // Usage
        .route("/billing/usage", get(billing::get_usage))
        // Webhooks (no auth required)
        .route("/webhooks/stripe", post(webhooks::stripe_webhook));

    router
}

/// Serve OpenAPI 3.1 specification
async fn serve_openapi_spec() -> axum::response::Response {
    use axum::http::{header, StatusCode};
    use axum::response::IntoResponse;
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/yaml")],
        include_str!("../../openapi.yaml"),
    )
        .into_response()
}

/// Standard API success response
#[derive(Serialize)]
pub struct ApiResponse<T> {
    pub data: T,
}

/// Pagination parameters
#[derive(Debug, Deserialize)]
pub struct PaginationParams {
    #[serde(default = "default_page")]
    pub page: u32,
    /// Capped at 200 by `cap_per_page` — any larger value is silently clamped.
    #[serde(default = "default_per_page", deserialize_with = "cap_per_page")]
    pub per_page: u32,
}

fn default_page() -> u32 {
    1
}

fn default_per_page() -> u32 {
    20
}

fn cap_per_page<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    let v = u32::deserialize(d)?;
    Ok(v.clamp(1, 100))
}

/// Paginated response wrapper
#[derive(Serialize)]
pub struct PaginatedResponse<T> {
    pub data: Vec<T>,
    pub pagination: PaginationMeta,
}

#[derive(Debug, Serialize)]
pub struct PaginationMeta {
    pub page: u32,
    pub per_page: u32,
    pub total: u32,
    pub total_pages: u32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::types::{Bool, Timestamp};
    use crate::{
        auth::{agent::AgentAuth, AuthIdentity},
        db::models::{AgentKey, User},
    };

    fn make_user(id: &str) -> User {
        User {
            id: id.to_string(),
            email: "t@example.com".to_string(),
            password_hash: "h".to_string(),
            name: None,
            created_at: Timestamp::now(),
            email_verified: Bool(true),
            failed_login_attempts: 0,
            locked_until: None,
        }
    }

    fn make_agent(org_id: &str, key_id: &str) -> AgentAuth {
        AgentAuth {
            agent_key: AgentKey {
                id: key_id.to_string(),
                organization_id: org_id.to_string(),
                name: "Agent".to_string(),
                key_hash: "hash".to_string(),
                key_prefix: "bw_agent_abc".to_string(),
                permissions: "[]".to_string(),
                created_by: "user-1".to_string(),
                last_used_at: None,
                created_at: Timestamp::now(),
                revoked_at: None,
            },
            organization_id: org_id.to_string(),
            permissions: vec![],
        }
    }

    #[test]
    fn rate_limit_key_user_format() {
        let auth = AuthIdentity::User(make_user("user-42"));
        assert_eq!(
            rate_limit_key_for_auth("ingest", &auth),
            "ingest:user:user-42"
        );
    }

    #[test]
    fn rate_limit_key_agent_format() {
        let auth = AuthIdentity::Agent(make_agent("org-99", "ak-7"));
        assert_eq!(
            rate_limit_key_for_auth("ingest", &auth),
            "ingest:agent:org-99:ak-7"
        );
    }

    #[test]
    fn rate_limit_user_and_agent_never_collide() {
        let user = AuthIdentity::User(make_user("id"));
        let agent = AuthIdentity::Agent(make_agent("id", "id"));
        assert_ne!(
            rate_limit_key_for_auth("p", &user),
            rate_limit_key_for_auth("p", &agent)
        );
    }

    #[test]
    fn pagination_defaults() {
        let p: PaginationParams = serde_json::from_str("{}").unwrap();
        assert_eq!(p.page, 1);
        assert_eq!(p.per_page, 20);
    }

    #[test]
    fn per_page_clamped_to_100() {
        let p: PaginationParams = serde_json::from_str(r#"{"per_page":999}"#).unwrap();
        assert_eq!(p.per_page, 100);
    }

    #[test]
    fn per_page_zero_clamped_to_1() {
        let p: PaginationParams = serde_json::from_str(r#"{"per_page":0}"#).unwrap();
        assert_eq!(p.per_page, 1);
    }

    #[test]
    fn per_page_in_range_unchanged() {
        let p: PaginationParams = serde_json::from_str(r#"{"per_page":50}"#).unwrap();
        assert_eq!(p.per_page, 50);
    }
}

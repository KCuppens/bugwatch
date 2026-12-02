use anyhow::Result;
use reqwest::Client;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;
use tokio::time;
use tracing::{error, info, warn};

use super::alerting::AlertingService;
use crate::db::{
    models::Monitor,
    repositories::{MonitorCheckRepository, MonitorIncidentRepository, MonitorRepository},
    DbPool,
};

/// Maximum concurrent health checks — bounds in-flight requests (OOM guard for
/// accumulated timeouts) and sizes the per-cycle claim batch. Must cover the fleet:
/// at a 10s cycle, capacity is 6×this per minute vs one check per monitor per
/// interval_seconds (60s default) — 10 capped us at 60 checks/min against 500+
/// active monitors, stretching every "60s" monitor to ~9 minutes.
const MAX_CONCURRENT_CHECKS: usize = 100;

/// Health check worker that monitors endpoints
pub struct HealthCheckWorker {
    pool: DbPool,
    client: Client,
    check_interval: Duration,
    alerting: Arc<AlertingService>,
    semaphore: Arc<Semaphore>,
}

impl HealthCheckWorker {
    /// Create a new HealthCheckWorker with its own AlertingService
    #[allow(dead_code)]
    pub async fn new(pool: DbPool, app_url: String) -> Self {
        let alerting = Arc::new(AlertingService::new(pool.clone(), app_url).await);
        Self::with_alerting(pool, alerting)
    }

    /// Create a new HealthCheckWorker with a shared AlertingService
    pub fn with_alerting(pool: DbPool, alerting: Arc<AlertingService>) -> Self {
        let client = Client::builder()
            .timeout(Duration::from_secs(30))
            .user_agent("Bugwatch-Monitor/1.0")
            .danger_accept_invalid_certs(false) // Keep security, but document option
            .build()
            .expect("Failed to create HTTP client");

        let semaphore = Arc::new(Semaphore::new(MAX_CONCURRENT_CHECKS));

        Self {
            pool,
            client,
            // Check for monitors to process every 10 seconds
            check_interval: Duration::from_secs(10),
            alerting,
            semaphore,
        }
    }

    /// Start the health check worker
    pub async fn run(&self) {
        info!("Starting health check worker");

        let mut interval = time::interval(self.check_interval);

        loop {
            interval.tick().await;

            if let Err(e) = self.process_monitors().await {
                error!("Error processing monitors: {}", e);
            }
        }
    }

    /// Process all monitors that need checking.
    /// Uses SELECT FOR UPDATE SKIP LOCKED to claim a batch atomically, preventing
    /// duplicate checks when multiple worker instances run concurrently.
    async fn process_monitors(&self) -> Result<()> {
        let monitors =
            MonitorRepository::claim_due_monitors(&self.pool, MAX_CONCURRENT_CHECKS as i32).await?;

        tracing::debug!(claimed = monitors.len(), "Claimed monitors for this cycle");

        for monitor in monitors {
            // Acquire semaphore permit to limit concurrent checks
            let Ok(permit) = self.semaphore.clone().acquire_owned().await else {
                warn!(
                    "Failed to acquire semaphore permit for monitor {}",
                    monitor.id
                );
                continue;
            };

            // Spawn check in background to not block other checks
            let pool = self.pool.clone();
            let client = self.client.clone();
            let monitor = monitor.clone();
            let alerting = self.alerting.clone();

            tokio::spawn(async move {
                // Hold permit until check completes
                let _permit = permit;
                if let Err(e) = check_monitor(&pool, &client, &monitor, &alerting).await {
                    error!("Error checking monitor {}: {}", monitor.id, e);
                }
            });
        }

        Ok(())
    }
}

/// Delay before re-checking a monitor whose check just failed while it was up.
const CONFIRM_RETRY_DELAY: Duration = Duration::from_secs(5);

struct ProbeOutcome {
    status: String,
    status_code: Option<i32>,
    error_message: Option<String>,
    response_time_ms: i32,
}

/// Send one request for the monitor and classify the result as up or down.
async fn probe(
    client: &Client,
    monitor: &Monitor,
    headers: &std::collections::HashMap<String, String>,
) -> ProbeOutcome {
    let start = Instant::now();

    // Build request
    let mut request = match monitor.method.to_uppercase().as_str() {
        "GET" => client.get(&monitor.url),
        "POST" => client.post(&monitor.url),
        "PUT" => client.put(&monitor.url),
        "DELETE" => client.delete(&monitor.url),
        "HEAD" => client.head(&monitor.url),
        "PATCH" => client.patch(&monitor.url),
        _ => client.get(&monitor.url),
    };

    // Add headers (cap at 20, limit key/value to 1 KB each to prevent memory amplification)
    for (key, value) in headers.iter().take(20) {
        if key.len() > 1024 || value.len() > 1024 {
            warn!(monitor_id = %monitor.id, "Skipping oversized header '{}'", key);
            continue;
        }
        request = request.header(key, value);
    }

    // Add body if present
    if let Some(body) = &monitor.body {
        request = request.body(body.clone());
    }

    // Set timeout
    request = request.timeout(Duration::from_millis(monitor.timeout_ms as u64));

    // Execute request
    let result = request.send().await;
    let response_time_ms = start.elapsed().as_millis() as i32;

    let (status, status_code, error_message) = match result {
        Ok(response) => {
            let code = response.status().as_u16() as i32;
            let expected = monitor.expected_status.unwrap_or(200);

            if code == expected || (expected == 200 && (200..300).contains(&code)) {
                ("up".to_string(), Some(code), None)
            } else {
                (
                    "down".to_string(),
                    Some(code),
                    Some(format!("Unexpected status code: {}", code)),
                )
            }
        }
        Err(e) => {
            let error_msg = if e.is_timeout() {
                "Request timed out".to_string()
            } else if e.is_connect() {
                format!("Connection failed: {}", e.without_url())
            } else if e.is_request() {
                format!("Request error: {}", e.without_url())
            } else {
                format!("Failed: {}", e.without_url())
            };
            ("down".to_string(), None, Some(error_msg))
        }
    };

    ProbeOutcome {
        status,
        status_code,
        error_message,
        response_time_ms,
    }
}

/// Perform a health check on a monitor
async fn check_monitor(
    pool: &DbPool,
    client: &Client,
    monitor: &Monitor,
    alerting: &AlertingService,
) -> Result<()> {
    // Validate URL against SSRF before making the request
    if let Err(e) = crate::utils::validate_monitor_url(&monitor.url) {
        warn!(
            "Monitor '{}' has unsafe URL ({}): {}",
            monitor.name, monitor.url, e
        );
        let now = chrono::Utc::now();
        MonitorCheckRepository::create(
            pool,
            &monitor.id,
            "error",
            None,
            None,
            Some(&format!("URL validation failed: {}", e)),
        )
        .await?;
        MonitorRepository::update_status(pool, &monitor.id, "error", now).await?;
        return Ok(());
    }

    let now = chrono::Utc::now();

    // Parse headers
    let headers: std::collections::HashMap<String, String> = serde_json::from_str(&monitor.headers)
        .unwrap_or_else(|e| {
            warn!(monitor_id = %monitor.id, "Failed to parse monitor headers: {}", e);
            Default::default()
        });

    let mut outcome = probe(client, monitor, &headers).await;

    // One failed check is not an outage: a dropped connection or an edge that
    // rewrites the request once paged on every blip. Confirm before going down.
    if outcome.status == "down" && monitor.current_status != "down" {
        time::sleep(CONFIRM_RETRY_DELAY).await;
        outcome = probe(client, monitor, &headers).await;
    }

    let ProbeOutcome {
        status,
        status_code,
        error_message,
        response_time_ms,
    } = outcome;

    // Record the check
    MonitorCheckRepository::create(
        pool,
        &monitor.id,
        &status,
        Some(response_time_ms),
        status_code,
        error_message.as_deref(),
    )
    .await?;

    // Update monitor status
    MonitorRepository::update_status(pool, &monitor.id, &status, now).await?;

    // Handle incident tracking and alerting
    let previous_status = &monitor.current_status;

    // Log status changes for debugging
    if status != *previous_status {
        info!(
            "Monitor '{}' status changed: {} -> {}",
            monitor.name, previous_status, status
        );
    }

    if status == "down" && previous_status != "down" {
        // Start new incident
        info!(
            "Monitor {} is DOWN, triggering alerts: {:?}",
            monitor.name, error_message
        );
        MonitorIncidentRepository::create(pool, &monitor.id, error_message.as_deref()).await?;

        // Trigger alert
        if let Err(e) = alerting
            .on_monitor_down(&monitor.project_id, monitor, error_message.as_deref())
            .await
        {
            error!("Failed to trigger monitor down alert: {}", e);
        }
    } else if status == "up" && previous_status == "down" {
        // Resolve existing incident
        info!("Monitor {} is back UP", monitor.name);
        if let Some(incident) =
            MonitorIncidentRepository::find_open_by_monitor(pool, &monitor.id).await?
        {
            MonitorIncidentRepository::resolve(pool, &incident.id).await?;
        }

        // Trigger recovery alert
        if let Err(e) = alerting
            .on_monitor_recovery(&monitor.project_id, monitor)
            .await
        {
            error!("Failed to trigger monitor recovery alert: {}", e);
        }
    }

    Ok(())
}

#[allow(dead_code)]
pub async fn cleanup_old_checks(pool: &DbPool, retention_days: i32) -> Result<u64> {
    let deleted = MonitorCheckRepository::cleanup_old_checks(pool, retention_days).await?;
    if deleted > 0 {
        info!("Cleaned up {} old monitor checks", deleted);
    }
    Ok(deleted)
}

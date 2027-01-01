//! SSRF-safe async Discord webhook sender for shop purchases and notable claim events.

use crate::config::{WebhookConfig, validate_webhook_url};
use crate::error::{ClaimError, ClaimResult};

/// Dispatches a Discord embed payload asynchronously on a short-lived background task.
pub fn send_embed_async(cfg: WebhookConfig, title: String, description: String) -> ClaimResult<()> {
    if !cfg.enabled || cfg.url.trim().is_empty() {
        return Ok(());
    }
    validate_webhook_url(&cfg.url)?;
    let url = cfg.url.clone();
    let username = cfg.username.clone();
    let color = cfg.embed_color;
    let thumb = cfg.thumbnail_url.clone();
    let timeout = std::time::Duration::from_secs(cfg.timeout_secs.clamp(2, 15));

    std::thread::Builder::new()
        .name("claimcore-webhook".to_owned())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            rt.block_on(async move {
                let Ok(client) = reqwest::Client::builder().timeout(timeout).build() else {
                    return;
                };
                let mut embed = serde_json::json!({
                    "title": title,
                    "description": description,
                    "color": color,
                });
                if !thumb.trim().is_empty() && validate_webhook_url(&thumb).is_ok() {
                    embed["thumbnail"] = serde_json::json!({ "url": thumb });
                }
                let body = serde_json::json!({
                    "username": username,
                    "embeds": [embed],
                });
                let _ = client.post(&url).json(&body).send().await;
            });
        })
        .map_err(|e| ClaimError::Webhook(e.to_string()))?;
    Ok(())
}

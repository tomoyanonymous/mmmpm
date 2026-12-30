//! Check in the browser that a person uses a new key
//!
//! See ADR-0009.

use crate::error::RegistryError;
use mmmpm_common::crypto::PublicKey;
use serde::{Deserialize, Serialize};
use std::time::Duration;

const VERIFY_URL: &str = "https://challenges.cloudflare.com/turnstile/v0/siteverify";
const VERIFY_TIMEOUT: Duration = Duration::from_secs(20);
/// Name of the check, which the answer has to repeat
const ACTION: &str = "confirm-key";
/// Rules for the browser: only the scripts and frames of Turnstile, and no other site can show the
/// page in a frame
pub const CONTENT_SECURITY_POLICY: &str = "default-src 'none'; \
    script-src https://challenges.cloudflare.com; \
    frame-src https://challenges.cloudflare.com; \
    style-src 'unsafe-inline'; \
    form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

/// Cloudflare Turnstile with the keys of a widget
#[derive(Debug, Clone)]
pub struct Turnstile {
    site_key: String,
    secret_key: String,
    verify_url: String,
    client: reqwest::Client,
}

/// Fields of the page that the browser sends
#[derive(Deserialize)]
pub struct Confirmation {
    pub key: PublicKey,
    #[serde(rename = "cf-turnstile-response", default)]
    pub token: String,
}

#[derive(Serialize)]
struct Question<'a> {
    secret: &'a str,
    response: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    remoteip: Option<&'a str>,
}

#[derive(Deserialize)]
struct Answer {
    success: bool,
    /// Missing in the answers for the test keys of Turnstile
    action: Option<String>,
    #[serde(rename = "error-codes", default)]
    errors: Vec<String>,
}

/// Reasons for a refusal that the visitor of the page causes. All others are problems with the
/// settings, or at Cloudflare.
const VISITOR_ERRORS: [&str; 3] = [
    "missing-input-response",
    "invalid-input-response",
    "timeout-or-duplicate",
];

impl Turnstile {
    pub fn new(
        site_key: impl Into<String>,
        secret_key: impl Into<String>,
    ) -> Result<Self, reqwest::Error> {
        Ok(Self {
            site_key: site_key.into(),
            secret_key: secret_key.into(),
            verify_url: VERIFY_URL.to_string(),
            client: reqwest::Client::builder().timeout(VERIFY_TIMEOUT).build()?,
        })
    }

    /// Ask another server than the one of Cloudflare, for example in tests.
    pub fn with_verify_url(self, url: impl Into<String>) -> Self {
        Self {
            verify_url: url.into(),
            ..self
        }
    }

    /// Whether the token shows that a person used the page.
    pub async fn verify(&self, token: &str, address: Option<&str>) -> Result<bool, RegistryError> {
        if token.is_empty() {
            return Ok(false);
        }
        let question = Question {
            secret: &self.secret_key,
            response: token,
            remoteip: address,
        };
        let answer: Answer = self
            .client
            .post(&self.verify_url)
            .json(&question)
            .send()
            .await
            .map_err(RegistryError::Confirmation)?
            .json()
            .await
            .map_err(RegistryError::Confirmation)?;
        if let Some(error) = answer
            .errors
            .iter()
            .find(|error| !answer.success && !VISITOR_ERRORS.contains(&error.as_str()))
        {
            return Err(RegistryError::Turnstile(error.clone()));
        }
        Ok(answer.success && answer.action.is_none_or(|action| action == ACTION))
    }

    /// Page on which a person confirms a key
    pub fn question_page(&self, key: &PublicKey) -> String {
        let site_key = escape(&self.site_key);
        page(&format!(
            r#"<p>To publish packages with this key for the first time, confirm that you are a person.</p>
<p><code>{key}</code></p>
<p>Continue only if you started <code>mmmpm publish</code> yourself, and it shows the same key.</p>
<form method="post" action="confirm">
<input type="hidden" name="key" value="{key}">
<div class="cf-turnstile" data-sitekey="{site_key}" data-action="{ACTION}"></div>
<noscript><p>This check needs JavaScript.</p></noscript>
<button type="submit">Confirm this key</button>
</form>
<script src="https://challenges.cloudflare.com/turnstile/v0/api.js" async defer></script>"#
        ))
    }
}

/// Page after a key was confirmed
pub fn success_page() -> String {
    page("<p>The key is confirmed. You can close this page and return to the terminal.</p>")
}

/// Page after the check failed
pub fn failure_page(key: &PublicKey) -> String {
    page(&format!(
        r#"<p>The check failed or took too long. <a href="confirm?key={key}">Try again</a></p>"#
    ))
}

/// Page for a request that failed
pub fn error_page(message: &str) -> String {
    page(&format!("<p>{}</p>", escape(message)))
}

fn page(content: &str) -> String {
    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Confirm your key - mmmpm</title>
<style>
body {{ font-family: system-ui, sans-serif; line-height: 1.5; max-width: 36rem; margin: 3rem auto; padding: 0 1rem; }}
code {{ overflow-wrap: anywhere; }}
button {{ font: inherit; padding: 0.5rem 1rem; margin-top: 1rem; }}
</style>
</head>
<body>
<h1>Confirm your key</h1>
{content}
</body>
</html>
"#
    )
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('"', "&quot;")
}

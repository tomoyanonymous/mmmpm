//! Check in the browser that a person uses a new key, and agreement to the policy
//!
//! See ADR-0009.

use crate::error::RegistryError;
use mmmpm_common::crypto::{Digest, PublicKey};
use serde::{Deserialize, Serialize};
use std::time::Duration;

const VERIFY_URL: &str = "https://challenges.cloudflare.com/turnstile/v0/siteverify";
const VERIFY_TIMEOUT: Duration = Duration::from_secs(20);
/// Name of the check, which the answer has to repeat
const ACTION: &str = "confirm-key";
const TITLE: &str = "Confirm your key";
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

/// Address of the page, which only the owner of the key can create
#[derive(Debug, Clone, Deserialize)]
pub struct Link {
    pub key: PublicKey,
    /// Signature under a `ConfirmationRequest`
    #[serde(default)]
    pub signature: String,
}

/// Fields of the page that the browser sends
#[derive(Deserialize)]
pub struct Confirmation {
    #[serde(flatten)]
    pub link: Link,
    #[serde(rename = "cf-turnstile-response", default)]
    pub token: String,
    /// Checkbox, which browsers leave out if it is not set
    #[serde(default)]
    pub agree: Option<String>,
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

    fn widget(&self) -> String {
        let site_key = escape(&self.site_key);
        format!(
            r#"<div class="cf-turnstile" data-sitekey="{site_key}" data-action="{ACTION}"></div>
<noscript><p>This check needs JavaScript.</p></noscript>
<script src="https://challenges.cloudflare.com/turnstile/v0/api.js" async defer></script>"#
        )
    }
}

/// Rules of a registry, to which authors agree before they publish
#[derive(Debug, Clone)]
pub struct Policy {
    /// Authors have to agree again if this changes. A small correction of the text can keep it.
    pub(crate) version: String,
    pub(crate) text: String,
    pub(crate) digest: Digest,
}

impl Policy {
    pub fn new(version: impl Into<String>, text: impl Into<String>) -> Self {
        let text = text.into();
        Self {
            version: version.into(),
            digest: Digest::of(text.as_bytes()),
            text,
        }
    }

    /// Page with the text
    pub fn page(&self) -> String {
        page(
            "Policy of this registry",
            &format!(
                "<p>Version {}</p>\n<pre>{}</pre>",
                escape(&self.version),
                escape(&self.text)
            ),
        )
    }

    fn question(&self) -> String {
        format!(
            r#"<p>Read the <a href="policy" target="_blank" rel="noopener">policy of this registry</a> (version {version}).</p>
<p><label><input type="checkbox" name="agree" value="yes" required> I agree to the policy</label></p>"#,
            version = escape(&self.version)
        )
    }
}

/// Page on which a person confirms a key and agrees to the policy, as far as that is missing
pub fn question_page(
    link: &Link,
    turnstile: Option<&Turnstile>,
    policy: Option<&Policy>,
) -> String {
    let key = link.key;
    let signature = escape(&link.signature);
    let policy = policy.map(Policy::question).unwrap_or_default();
    let widget = turnstile.map(Turnstile::widget).unwrap_or_default();
    page(
        TITLE,
        &format!(
            r#"<p>Before you publish packages with this key, the registry needs your confirmation.</p>
<p><code>{key}</code></p>
<p>Continue only if you started <code>mmmpm publish</code> yourself, and it shows the same key.</p>
<form method="post" action="confirm">
<input type="hidden" name="key" value="{key}">
<input type="hidden" name="signature" value="{signature}">
{policy}
{widget}
<button type="submit">Confirm this key</button>
</form>"#
        ),
    )
}

/// Page after a key was confirmed
pub fn success_page() -> String {
    page(
        TITLE,
        "<p>The key is confirmed. You can close this page and return to the terminal.</p>",
    )
}

/// Page after the check failed
pub fn failure_page(link: &Link) -> String {
    page(
        TITLE,
        &format!(
            r#"<p>The check failed or took too long, or you did not agree to the policy. <a href="confirm?key={}&amp;signature={}">Try again</a></p>"#,
            link.key,
            escape(&link.signature)
        ),
    )
}

/// Page for a request that failed
pub fn error_page(message: &str) -> String {
    page(TITLE, &format!("<p>{}</p>", escape(message)))
}

fn page(title: &str, content: &str) -> String {
    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title} - mmmpm</title>
<style>
body {{ font-family: system-ui, sans-serif; line-height: 1.5; max-width: 36rem; margin: 3rem auto; padding: 0 1rem; }}
code {{ overflow-wrap: anywhere; }}
pre {{ font: inherit; white-space: pre-wrap; overflow-wrap: anywhere; }}
button {{ font: inherit; padding: 0.5rem 1rem; margin-top: 1rem; }}
</style>
</head>
<body>
<h1>{title}</h1>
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

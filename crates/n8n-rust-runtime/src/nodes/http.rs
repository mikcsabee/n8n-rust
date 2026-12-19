//! The httpRequest node: the one shape the flows use — a JSON request with
//! the `openRouterApi` Bearer credential, OpenRouter origins rewritten to
//! the env's base URL. Non-2xx fails the node, like n8n.

use serde_json::Value;

use crate::error::MessageError;
use crate::run::{HttpRequest, Run};

/// n8n's OpenRouter origin — the only one rewritten.
const OPENROUTER_ORIGIN: &str = "https://openrouter.ai/api";

/// httpRequest@4.3's parameters, already evaluated.
pub struct HttpJsonParams {
    pub method: String,
    pub url: String,
    /// "openRouterApi" attaches the Bearer credential; None sends no auth.
    pub auth: Option<String>,
    pub body: Option<Value>,
}

/// The node: one JSON request through the env's `HttpClient`.
pub async fn http_json(r: &Run<'_>, p: &HttpJsonParams) -> Result<Value, MessageError> {
    let env = r.env();
    let openrouter = p.auth.as_deref() == Some("openRouterApi");
    let mut url = p.url.clone();
    if p.auth.is_some() && !openrouter {
        return Err(MessageError("Unsupported HTTP credential".into()));
    }
    if openrouter {
        if !matches!(
            url.strip_prefix(OPENROUTER_ORIGIN),
            Some("/v1/images" | "/v1/chat/completions" | "/alpha/decisions")
        ) || p.method != "POST"
        {
            return Err(MessageError("OpenRouter endpoint denied".into()));
        }
        if env.openrouter_api_key.is_empty() {
            return Err(MessageError("OpenRouter credential unavailable".into()));
        }
        let base = env
            .openrouter_base_url
            .unwrap_or(OPENROUTER_ORIGIN)
            .trim_end_matches('/');
        url = format!("{}{}", base, &url[OPENROUTER_ORIGIN.len()..]);
    }

    let mut headers: Vec<(String, String)> = Vec::new();
    if openrouter {
        headers.push((
            "Authorization".to_string(),
            format!("Bearer {}", env.openrouter_api_key),
        ));
    }
    let mut body: Option<Value> = None;
    if let Some(json_body) = &p.body {
        headers.push(("Content-Type".to_string(), "application/json".to_string()));
        body = Some(json_body.clone());
    }

    let response = env
        .http
        .request(HttpRequest {
            method: p.method.clone(),
            url,
            headers,
            body,
        })
        .await
        .map_err(MessageError)?;

    if !(200..300).contains(&response.status) {
        return Err(MessageError(format!(
            "HTTP request failed with status {}: {}",
            response.status, response.body
        )));
    }
    let parsed: Value = serde_json::from_str(&response.body)
        .map_err(|_| MessageError("response is not JSON".to_string()))?;
    // `response.json() ?? {}`: a null body reads as an empty object.
    Ok(match parsed {
        Value::Null => Value::Object(serde_json::Map::new()),
        other => other,
    })
}

/// A real transport over reqwest, for hosts that run the
/// httpRequest node against the live OpenRouter API. n8n's default
/// timeout applies ("set default timeout to 5 minutes").
#[cfg(feature = "openrouter")]
pub struct ReqwestHttpClient {
    client: reqwest::Client,
}

#[cfg(feature = "openrouter")]
impl ReqwestHttpClient {
    pub fn new() -> Self {
        Self {
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(std::time::Duration::from_secs(300))
                .build()
                .expect("the HTTP client builds"),
        }
    }
}

#[cfg(feature = "openrouter")]
impl Default for ReqwestHttpClient {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "openrouter")]
#[async_trait::async_trait]
impl crate::run::HttpClient for ReqwestHttpClient {
    async fn request(
        &self,
        req: crate::run::HttpRequest,
    ) -> Result<crate::run::HttpResponse, String> {
        let mut request = self.client.request(
            reqwest::Method::from_bytes(req.method.as_bytes()).map_err(|e| e.to_string())?,
            req.url,
        );
        for (name, value) in req.headers {
            request = request.header(name, value);
        }
        if let Some(body) = req.body {
            request = request.json(&body);
        }
        let response = request.send().await.map_err(|e| e.to_string())?;
        let status = response.status().as_u16();
        let body = response.text().await.map_err(|e| e.to_string())?;
        Ok(crate::run::HttpResponse { status, body })
    }
}

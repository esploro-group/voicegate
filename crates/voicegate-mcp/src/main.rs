use std::{env, net::SocketAddr, time::Duration};

use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use reqwest::{Client, RequestBuilder, Response, StatusCode, Url, header};
use rmcp::{
    ServiceExt,
    handler::server::wrapper::Parameters,
    model::CallToolResult,
    schemars, tool, tool_router,
    transport::{
        stdio,
        streamable_http_server::{
            StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
        },
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use voicegate_common::{ApiError, Transcript as ApiTranscript};

#[derive(Clone)]
struct Voicegate {
    http: Client,
    jobs: Url,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct ListJobs {
    /// Number of results, 1 to 100 (default 20).
    limit: Option<u32>,
    /// Inclusive ISO 8601 timestamp with time zone.
    since: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct Summary {
    id: String,
    status: String,
    created_on: DateTime<Utc>,
    duration_seconds: Option<f64>,
    language: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Job {
    job_id: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Format {
    Text,
    Json,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Version {
    Redacted,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Transcript {
    job_id: String,
    format: Format,
    /// Pass "redacted" to require a redacted transcript; omit for the API default.
    version: Option<Version>,
}

impl Voicegate {
    fn new(mut base: Url, key: &str) -> Result<Self> {
        ensure!(
            matches!(base.scheme(), "http" | "https")
                && base.username().is_empty()
                && base.password().is_none()
                && base.query().is_none()
                && base.fragment().is_none(),
            "Expected a Voicegate HTTP(S) API base URL"
        );
        ensure!(!key.trim().is_empty(), "VOICEGATE_API_KEY is empty");
        let mut auth = header::HeaderValue::from_str(&format!("Bearer {key}"))?;
        auth.set_sensitive(true);
        let mut headers = header::HeaderMap::new();
        headers.insert(header::AUTHORIZATION, auth);
        let http = Client::builder()
            .default_headers(headers)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .build()?;
        base.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("Invalid base URL"))?
            .pop_if_empty()
            .push("jobs");
        Ok(Self { http, jobs: base })
    }

    fn job_url(&self, id: &str) -> Result<Url, String> {
        if id.is_empty()
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err("Invalid job_id".into());
        }
        let mut url = self.jobs.clone();
        url.path_segments_mut().unwrap().push(id);
        Ok(url)
    }
}

// Never relay raw upstream error bodies; surface only safe Conflict ApiError messages.
async fn read(request: RequestBuilder) -> Result<Response, String> {
    let response = request
        .send()
        .await
        .map_err(|_| "Voicegate request failed")?;
    match response.status() {
        StatusCode::NOT_FOUND => Err("Job or transcript not found".into()),
        StatusCode::CONFLICT => {
            let message = response
                .json::<ApiError>()
                .await
                .ok()
                .map(|err| err.message)
                .filter(|msg| !msg.trim().is_empty())
                .unwrap_or_else(|| {
                    format!("Voicegate returned HTTP {}", StatusCode::CONFLICT.as_u16())
                });
            Err(message)
        }
        status if status.is_success() => Ok(response),
        status => Err(format!("Voicegate returned HTTP {}", status.as_u16())),
    }
}

#[tool_router(server_handler)]
impl Voicegate {
    #[tool(
        description = "List job summaries. since filters the first API page by creation time.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn list_jobs(
        &self,
        Parameters(args): Parameters<ListJobs>,
    ) -> Result<CallToolResult, String> {
        let limit = args.limit.unwrap_or(20);
        if !(1..=100).contains(&limit) {
            return Err("limit must be 1 to 100".into());
        }
        let since = args
            .since
            .map(|s| s.parse::<DateTime<Utc>>())
            .transpose()
            .map_err(|_| "since must be an RFC 3339 timestamp")?;
        let page_size = if since.is_some() { 100 } else { limit };
        let request = self
            .http
            .get(self.jobs.clone())
            .query(&[("limit", page_size)]);
        let mut jobs: Vec<Summary> = read(request)
            .await?
            .json()
            .await
            .map_err(|_| "Invalid job list")?;
        jobs.retain(|job| since.is_none_or(|start| job.created_on >= start));
        jobs.truncate(limit as usize);
        Ok(CallToolResult::structured(json!({"jobs": jobs})))
    }

    #[tool(
        description = "Get a Voicegate job by ID.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn get_job(&self, Parameters(args): Parameters<Job>) -> Result<CallToolResult, String> {
        let job = read(self.http.get(self.job_url(&args.job_id)?))
            .await?
            .json::<Value>()
            .await
            .map_err(|_| "Invalid job response")?;
        Ok(CallToolResult::structured(job))
    }

    #[tool(
        description = "Read call text or JSON. Sets redacted from the API source.version field; pass version \"redacted\" to request redacted output.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn get_transcript(
        &self,
        Parameters(args): Parameters<Transcript>,
    ) -> Result<CallToolResult, String> {
        let mut url = self.job_url(&args.job_id)?;
        url.path_segments_mut().unwrap().push("transcript");
        let mut request = self
            .http
            .get(url)
            .header(header::ACCEPT, "application/json");
        if matches!(args.version, Some(Version::Redacted)) {
            request = request.query(&[("version", "redacted")]);
        }
        let response = read(request).await?;
        let body = response
            .json::<Value>()
            .await
            .map_err(|_| "Invalid transcript JSON")?;
        let redacted = match body.pointer("/source/version").and_then(Value::as_str) {
            Some("redacted") => true,
            Some("original") => false,
            _ => return Err("Unknown transcript version. No transcript returned.".into()),
        };
        let transcript = match args.format {
            Format::Text => {
                let parsed: ApiTranscript =
                    serde_json::from_value(body).map_err(|_| "Invalid transcript JSON")?;
                Value::String(parsed.to_plain_text())
            }
            Format::Json => body,
        };
        Ok(CallToolResult::structured(
            json!({"redacted": redacted, "transcript": transcript}),
        ))
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let server = Voicegate::new(
        env::var("VOICEGATE_API_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:8080".into())
            .parse()?,
        &env::var("VOICEGATE_API_KEY").context("Set VOICEGATE_API_KEY")?,
    )?;
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [] => {
            server.serve(stdio()).await?.waiting().await?;
        }
        [flag, addr] if flag == "--http" => {
            let addr: SocketAddr = addr.parse()?;
            ensure!(
                addr.ip().is_loopback(),
                "Bind HTTP to a loopback address behind mpl"
            );
            let service = StreamableHttpService::new(
                move || Ok(server.clone()),
                LocalSessionManager::default().into(),
                StreamableHttpServerConfig::default()
                    .with_legacy_session_mode(false)
                    .with_json_response(true),
            );
            let app = axum::Router::new().nest_service("/mcp", service);
            axum::serve(tokio::net::TcpListener::bind(addr).await?, app).await?;
        }
        _ => anyhow::bail!("Usage: voicegate-mcp [--http 127.0.0.1:8090]"),
    }
    Ok(())
}

#[cfg(test)]
mod tests;

//! Transcript command implementation

use anyhow::Result;

use crate::output::{OutputFormat, print_success};
use voicegate_client::VoicegateClient;

pub async fn run(
    job_id: &str,
    format: OutputFormat,
    save: Option<String>,
    api_key: &str,
    endpoint: &str,
) -> Result<()> {
    let client = VoicegateClient::new(endpoint, api_key);

    let transcript = client.get_transcript(job_id).await?;
    let formatted = format.format_transcript(&transcript);

    if let Some(path) = save {
        tokio::fs::write(&path, &formatted).await?;
        print_success(&format!("Transcript saved to: {}", path));
    } else {
        println!("{}", formatted);
    }

    Ok(())
}

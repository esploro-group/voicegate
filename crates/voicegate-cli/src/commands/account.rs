//! Account command implementation

use anyhow::Result;

use crate::output::{OutputFormat, format_account};
use voicegate_client::VoicegateClient;

pub async fn run(api_key: &str, endpoint: &str, output: OutputFormat) -> Result<()> {
    let client = VoicegateClient::new(endpoint, api_key);

    let account = client.get_account().await?;
    println!("{}", format_account(&account, output));

    Ok(())
}

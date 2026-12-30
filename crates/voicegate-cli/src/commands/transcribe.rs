//! Transcribe command implementation

use std::path::Path;

use anyhow::Result;
use indicatif::{ProgressBar, ProgressStyle};

use crate::TranscribeCommands;
use crate::output::{OutputFormat, format_job, print_error, print_info, print_success};
use voicegate_client::{TranscribeOptions, VoicegateClient};

pub async fn run(
    command: TranscribeCommands,
    api_key: &str,
    endpoint: &str,
    output: OutputFormat,
    quiet: bool,
) -> Result<()> {
    let client = VoicegateClient::new(endpoint, api_key);

    match command {
        TranscribeCommands::File {
            file,
            language,
            speakers,
            skip_diarization,
            skip_punctuation,
            remove_disfluencies,
            filter_profanity,
            vocabulary,
            priority,
            wait,
            poll_interval,
            timeout,
        } => {
            let path = Path::new(&file);
            if !path.exists() {
                print_error(&format!("File not found: {}", file));
                std::process::exit(1);
            }

            let options = TranscribeOptions {
                language: Some(language),
                speakers_count: speakers,
                skip_diarization,
                skip_punctuation,
                remove_disfluencies,
                filter_profanity,
                vocabulary_id: vocabulary,
                priority: Some(priority),
                callback_url: None,
            };

            if !quiet {
                print_info(&format!("Uploading file: {}", file));
            }

            let job = client.submit_file(path, options).await?;

            if wait {
                wait_and_output(&client, &job.id, poll_interval, timeout, output, quiet).await
            } else {
                println!("{}", format_job(&job, output));
                if !quiet {
                    print_success(&format!("Job submitted: {}", job.id));
                }
                Ok(())
            }
        }

        TranscribeCommands::Url {
            url,
            language,
            speakers,
            skip_diarization,
            skip_punctuation,
            remove_disfluencies,
            filter_profanity,
            vocabulary,
            priority,
            wait,
            poll_interval,
            timeout,
        } => {
            let options = TranscribeOptions {
                language: Some(language),
                speakers_count: speakers,
                skip_diarization,
                skip_punctuation,
                remove_disfluencies,
                filter_profanity,
                vocabulary_id: vocabulary,
                priority: Some(priority),
                callback_url: None,
            };

            if !quiet {
                print_info(&format!("Submitting URL: {}", url));
            }

            let job = client.submit_url(&url, options).await?;

            if wait {
                wait_and_output(&client, &job.id, poll_interval, timeout, output, quiet).await
            } else {
                println!("{}", format_job(&job, output));
                if !quiet {
                    print_success(&format!("Job submitted: {}", job.id));
                }
                Ok(())
            }
        }
    }
}

async fn wait_and_output(
    client: &VoicegateClient,
    job_id: &str,
    poll_interval: u64,
    timeout: u64,
    output: OutputFormat,
    quiet: bool,
) -> Result<()> {
    let spinner = if !quiet {
        let pb = ProgressBar::new_spinner();
        pb.set_style(
            ProgressStyle::default_spinner()
                .template("{spinner:.blue} {msg}")
                .unwrap(),
        );
        pb.set_message(format!("Processing job {}...", job_id));
        pb.enable_steady_tick(std::time::Duration::from_millis(100));
        Some(pb)
    } else {
        None
    };

    let job = client.wait_for_job(job_id, poll_interval, timeout).await?;

    if let Some(pb) = spinner {
        pb.finish_and_clear();
    }

    if job.status == voicegate_common::JobStatus::Transcribed {
        if !quiet {
            print_success("Transcription complete!");
        }

        // Get and output transcript
        let transcript = client.get_transcript(job_id).await?;
        println!("{}", output.format_transcript(&transcript));
    } else {
        print_error(&format!(
            "Job failed: {}",
            job.failure.as_deref().unwrap_or("Unknown error")
        ));
        std::process::exit(1);
    }

    Ok(())
}

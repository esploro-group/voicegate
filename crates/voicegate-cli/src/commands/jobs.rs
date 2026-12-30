//! Jobs command implementation

use anyhow::Result;
use indicatif::{ProgressBar, ProgressStyle};

use crate::JobCommands;
use crate::output::{OutputFormat, format_job, format_job_list, print_error, print_success};
use voicegate_client::VoicegateClient;

pub async fn run(
    command: JobCommands,
    api_key: &str,
    endpoint: &str,
    output: OutputFormat,
    quiet: bool,
) -> Result<()> {
    let client = VoicegateClient::new(endpoint, api_key);

    match command {
        JobCommands::List {
            limit,
            starting_after,
        } => {
            let jobs = client.list_jobs(limit, starting_after.as_deref()).await?;
            println!("{}", format_job_list(&jobs, output));
            Ok(())
        }

        JobCommands::Get { job_id } => {
            let job = client.get_job(&job_id).await?;
            println!("{}", format_job(&job, output));
            Ok(())
        }

        JobCommands::Delete { job_id, force } => {
            if !force {
                eprint!("Are you sure you want to delete job {}? [y/N] ", job_id);
                let mut input = String::new();
                std::io::stdin().read_line(&mut input)?;
                if !input.trim().eq_ignore_ascii_case("y") {
                    println!("Cancelled.");
                    return Ok(());
                }
            }

            client.delete_job(&job_id).await?;
            if !quiet {
                print_success(&format!("Job {} deleted.", job_id));
            }
            Ok(())
        }

        JobCommands::Wait {
            job_id,
            poll_interval,
            timeout,
        } => {
            let spinner = if !quiet {
                let pb = ProgressBar::new_spinner();
                pb.set_style(
                    ProgressStyle::default_spinner()
                        .template("{spinner:.blue} {msg}")
                        .unwrap(),
                );
                pb.set_message(format!("Waiting for job {}...", job_id));
                pb.enable_steady_tick(std::time::Duration::from_millis(100));
                Some(pb)
            } else {
                None
            };

            let job = client.wait_for_job(&job_id, poll_interval, timeout).await?;

            if let Some(pb) = spinner {
                pb.finish_and_clear();
            }

            if job.status == voicegate_common::JobStatus::Transcribed {
                if !quiet {
                    print_success("Job completed!");
                }
            } else {
                print_error(&format!(
                    "Job failed: {}",
                    job.failure.as_deref().unwrap_or("Unknown error")
                ));
            }

            println!("{}", format_job(&job, output));
            Ok(())
        }
    }
}

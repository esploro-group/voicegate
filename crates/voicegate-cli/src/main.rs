//! voicegate CLI: Command-line interface for the voicegate API

use anyhow::Result;
use clap::{Parser, Subcommand};

mod commands;
mod config;
mod output;

use config::CliConfig;
use output::OutputFormat;

#[derive(Parser)]
#[command(name = "voicegate")]
#[command(author = "esploro-group voicegate contributors")]
#[command(version)]
#[command(
    about = "voicegate CLI: transcribe recordings and manage jobs on your own voicegate deployment"
)]
#[command(
    long_about = "Voicegate CLI provides command-line access to the voicegate API.\n\n\
    Transcribe audio files, manage jobs, and retrieve transcripts without writing code."
)]
pub struct Cli {
    /// API key (or set VOICEGATE_API_KEY env var)
    #[arg(short = 'k', long, env = "VOICEGATE_API_KEY", global = true)]
    api_key: Option<String>,

    /// API endpoint URL
    #[arg(short, long, global = true)]
    endpoint: Option<String>,

    /// Output format
    #[arg(short, long, value_enum, default_value = "json", global = true)]
    output: OutputFormat,

    /// Suppress progress output
    #[arg(short, long, global = true)]
    quiet: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Transcribe audio from file or URL
    Transcribe {
        #[command(subcommand)]
        command: TranscribeCommands,
    },

    /// Manage transcription jobs
    Jobs {
        #[command(subcommand)]
        command: JobCommands,
    },

    /// Get transcript from completed job
    Transcript {
        /// Job ID
        job_id: String,

        /// Output format (overrides global)
        #[arg(short, long, value_enum)]
        format: Option<OutputFormat>,

        /// Save transcript to file
        #[arg(short, long)]
        save: Option<String>,
    },

    /// View account information
    Account,

    /// Manage CLI configuration
    Config {
        #[command(subcommand)]
        command: ConfigCommands,
    },
}

#[derive(Subcommand)]
pub enum TranscribeCommands {
    /// Transcribe a local audio file
    File {
        /// Path to audio file
        file: String,

        /// Language code (e.g., en, es, fr)
        #[arg(long, default_value = "en")]
        language: String,

        /// Expected number of speakers
        #[arg(long)]
        speakers: Option<u8>,

        /// Skip speaker diarization
        #[arg(long)]
        skip_diarization: bool,

        /// Skip automatic punctuation
        #[arg(long)]
        skip_punctuation: bool,

        /// Remove filler words (um, uh)
        #[arg(long)]
        remove_disfluencies: bool,

        /// Replace profanity with asterisks
        #[arg(long)]
        filter_profanity: bool,

        /// Custom vocabulary ID
        #[arg(long)]
        vocabulary: Option<String>,

        /// Job priority (realtime, high, standard, low, batch)
        #[arg(long, default_value = "standard")]
        priority: String,

        /// Wait for job completion
        #[arg(long)]
        wait: bool,

        /// Polling interval in seconds (when waiting)
        #[arg(long, default_value = "2")]
        poll_interval: u64,

        /// Timeout in seconds (when waiting)
        #[arg(long, default_value = "3600")]
        timeout: u64,
    },

    /// Transcribe audio from URL
    Url {
        /// URL of audio file
        url: String,

        /// Language code (e.g., en, es, fr)
        #[arg(long, default_value = "en")]
        language: String,

        /// Expected number of speakers
        #[arg(long)]
        speakers: Option<u8>,

        /// Skip speaker diarization
        #[arg(long)]
        skip_diarization: bool,

        /// Skip automatic punctuation
        #[arg(long)]
        skip_punctuation: bool,

        /// Remove filler words (um, uh)
        #[arg(long)]
        remove_disfluencies: bool,

        /// Replace profanity with asterisks
        #[arg(long)]
        filter_profanity: bool,

        /// Custom vocabulary ID
        #[arg(long)]
        vocabulary: Option<String>,

        /// Job priority (realtime, high, standard, low, batch)
        #[arg(long, default_value = "standard")]
        priority: String,

        /// Wait for job completion
        #[arg(long)]
        wait: bool,

        /// Polling interval in seconds (when waiting)
        #[arg(long, default_value = "2")]
        poll_interval: u64,

        /// Timeout in seconds (when waiting)
        #[arg(long, default_value = "3600")]
        timeout: u64,
    },
}

#[derive(Subcommand)]
pub enum JobCommands {
    /// List all jobs
    List {
        /// Maximum number of jobs to list
        #[arg(long, default_value = "100")]
        limit: u32,

        /// Pagination cursor (job ID to start after)
        #[arg(long)]
        starting_after: Option<String>,
    },

    /// Get job details
    Get {
        /// Job ID
        job_id: String,
    },

    /// Delete a job
    Delete {
        /// Job ID
        job_id: String,

        /// Skip confirmation prompt
        #[arg(long)]
        force: bool,
    },

    /// Wait for job to complete
    Wait {
        /// Job ID
        job_id: String,

        /// Polling interval in seconds
        #[arg(long, default_value = "2")]
        poll_interval: u64,

        /// Timeout in seconds
        #[arg(long, default_value = "3600")]
        timeout: u64,
    },
}

#[derive(Subcommand)]
pub enum ConfigCommands {
    /// Interactive setup wizard
    Init,

    /// Set a configuration value
    Set {
        /// Configuration key
        key: String,

        /// Configuration value
        value: String,
    },

    /// Get a configuration value
    Get {
        /// Configuration key
        key: String,
    },

    /// Show config file path
    Path,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let config = CliConfig::load().unwrap_or_default();

    // Handle config commands (don't need API key)
    if let Commands::Config { command } = &cli.command {
        return commands::config::run(command, &config).await;
    }

    // Resolve API key
    let api_key = config
        .resolve_api_key(cli.api_key.as_deref())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "No API key provided.\n\n\
                Set VOICEGATE_API_KEY environment variable:\n  \
                export VOICEGATE_API_KEY=\"your_api_key\"\n\n\
                Or use --api-key flag:\n  \
                voicegate --api-key your_key <command>\n\n\
                Or run 'voicegate config init' to set up configuration."
            )
        })?;

    let endpoint = config.resolve_endpoint(cli.endpoint.as_deref());

    // Execute command
    match cli.command {
        Commands::Transcribe { command } => {
            commands::transcribe::run(command, &api_key, &endpoint, cli.output, cli.quiet).await
        }
        Commands::Jobs { command } => {
            commands::jobs::run(command, &api_key, &endpoint, cli.output, cli.quiet).await
        }
        Commands::Transcript {
            job_id,
            format,
            save,
        } => {
            let output_format = format.unwrap_or(cli.output);
            commands::transcript::run(&job_id, output_format, save, &api_key, &endpoint).await
        }
        Commands::Account => commands::account::run(&api_key, &endpoint, cli.output).await,
        Commands::Config { .. } => unreachable!(),
    }
}

//! Headless Kotoba Work Harness CLI (`kotoba-cli`).
//!
//! This binary shares `kotoba_lib` with the desktop application but never
//! constructs a Tauri app, WebView, or GUI window. It is the deterministic
//! execution harness used for evals, fine-tuning trajectories, offline/air-gap
//! runs, and standalone audit verification.
//!
//! The model is an untrusted planner. Every mutating step is mediated by the
//! policy engine, recorded in the hash-chained audit ledger, and checked by a
//! deterministic verifier before the kernel may commit an artifact.

#[path = "kotoba_cli/runner.rs"]
mod runner;
#[path = "kotoba_cli/subcommands.rs"]
mod subcommands;
#[cfg(test)]
#[path = "kotoba_cli/tests.rs"]
mod tests;

use clap::{Args, Parser, Subcommand, ValueEnum};
use kotoba_lib::policy::DeploymentProfile as PolicyProfile;
use kotoba_lib::providers::airgap::DeploymentProfile as AirGapProfile;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum ProfileArg {
    #[value(name = "standard", alias = "std")]
    Standard,
    #[value(name = "enterprise", alias = "ent")]
    Enterprise,
    #[value(name = "healthcare_hipaa", alias = "healthcare-hipaa", alias = "hipaa")]
    HealthcareHipaa,
    #[value(name = "defense_airgap", alias = "defense-airgap", alias = "airgap")]
    DefenseAirgap,
}

impl ProfileArg {
    fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Enterprise => "enterprise",
            Self::HealthcareHipaa => "healthcare_hipaa",
            Self::DefenseAirgap => "defense_airgap",
        }
    }

    fn policy(self) -> PolicyProfile {
        match self {
            Self::Standard => PolicyProfile::Standard,
            Self::Enterprise => PolicyProfile::Enterprise,
            Self::HealthcareHipaa => PolicyProfile::HealthcareHipaa,
            Self::DefenseAirgap => PolicyProfile::DefenseAirgap,
        }
    }

    fn airgap(self) -> AirGapProfile {
        AirGapProfile::parse(self.as_str()).expect("profile args map to air-gap profiles")
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "kotoba-cli",
    version,
    about = "Headless Kotoba work harness for deterministic evals, fine-tuning traces, and offline runs",
    long_about = "Runs the same policy-mediated Plan -> Execute -> Verify -> Commit kernel as the \
                  desktop app, with no WebView or GUI. Trajectories are canonical JSONL records \
                  containing the system prompt, signed skill manifest, native thinking traces, \
                  tool calls/outputs, deterministic verifier results, and artifact hashes."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Execute one task file through the full harness state machine.
    Run(RunArgs),
    /// Parse and verify a canonical `trace.jsonl` trajectory.
    Replay(ReplayArgs),
    /// Verify a tamper-evident audit ledger or SIEM/WORM JSONL export.
    Audit(AuditArgs),
    /// Inspect or verify the signed starter skill pack.
    Skills(SkillsArgs),
    /// Quarantine-check an Office archive without opening or executing it.
    Office(OfficeArgs),
}

#[derive(Debug, Args)]
struct RunArgs {
    /// Task JSON file (see `kotoba-cli run --help` for accepted fields).
    #[arg(long, value_name = "FILE")]
    task: PathBuf,
    /// Writable matter workspace. Source paths in the task resolve from here.
    #[arg(long, value_name = "DIR")]
    workspace: PathBuf,
    /// Deployment profile; controls fail-closed policy and egress rules.
    #[arg(long, value_enum)]
    profile: ProfileArg,
    /// Model endpoint. When omitted the CLI stays in deterministic offline
    /// mode; when supplied (here or in the task file) a real OpenAI-compatible
    /// POST is gated by the air-gap guard and policy engine before any socket.
    #[arg(long, value_name = "ENDPOINT")]
    model: Option<String>,
    /// Destination for the canonical JSONL trajectory.
    #[arg(long, value_name = "FILE")]
    trace_out: PathBuf,
    /// Destination directory for artifacts, summary JSON, and the audit DB.
    #[arg(long, value_name = "DIR")]
    artifacts_out: PathBuf,
}

#[derive(Debug, Args)]
struct ReplayArgs {
    /// Canonical trajectory file produced by `kotoba-cli run`.
    #[arg(long, value_name = "FILE")]
    trace: PathBuf,
    /// Validate structure, completeness, verifier outcomes, and artifact hashes.
    /// This is the only replay mode; the flag is accepted for spec compatibility.
    #[arg(long)]
    verify_only: bool,
}

#[derive(Debug, Args)]
struct AuditArgs {
    #[command(subcommand)]
    action: AuditAction,
}

#[derive(Debug, Subcommand)]
enum AuditAction {
    /// Verify a SQLite audit hash chain and its Ed25519 checkpoints.
    Verify {
        /// SQLite ledger written by a harness run.
        #[arg(long, value_name = "FILE")]
        db: Option<PathBuf>,
        /// Standalone SIEM/WORM JSONL bundle.
        #[arg(long, value_name = "FILE")]
        jsonl: Option<PathBuf>,
        /// Trusted Ed25519 public key (32-byte lowercase hex). Required for
        /// `--jsonl`; optional for `--db` (checkpoint-embedded keys are used
        /// when omitted).
        #[arg(long, value_name = "HEX")]
        pubkey: Option<String>,
    },
}

#[derive(Debug, Args)]
struct SkillsArgs {
    #[command(subcommand)]
    action: SkillsAction,
}

#[derive(Debug, Subcommand)]
enum SkillsAction {
    /// List signed starter skills with digest pins and declared capabilities.
    List,
    /// Verify digest pins, offline trust roots, signatures, and capability grants.
    Verify,
}

#[derive(Debug, Args)]
struct OfficeArgs {
    /// Office archive to inspect (DOCX/XLSX/PPTX or legacy OLE compound file).
    #[arg(value_name = "FILE")]
    file: PathBuf,
}

fn main() {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Run(args) => crate::runner::cmd_run(args),
        Command::Replay(args) => crate::subcommands::cmd_replay(args),
        Command::Audit(args) => crate::subcommands::cmd_audit(args),
        Command::Skills(args) => crate::subcommands::cmd_skills(args),
        Command::Office(args) => crate::subcommands::cmd_office(args),
    };
    if let Err(error) = result {
        eprintln!("kotoba-cli: {error}");
        std::process::exit(1);
    }
}

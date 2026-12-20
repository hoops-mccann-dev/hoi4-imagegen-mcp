//! `hoi4-imagegen` command-line tool.

use std::process::ExitCode;
use std::sync::Arc;

use clap::Parser;
use imagegen_cli::{account, account_action, execute, is_ledger_command, ledger_command, status_action, status_command, Cli};
use imagegen_core::config::ProcessEnv;
use imagegen_core::hashing::SystemClock;
use imagegen_mcp::{Engine, RunMode};
use imagegen_providers::UreqTransport;

fn main() -> ExitCode {
    let cli = Cli::parse();
    // signing in and out concerns the user, not a mod project, so it runs without opening one
    if let Some((action, _)) = account_action(&cli.command) {
        // with --json, a login that opens no page (signed in and held, or a page already open) answers as JSON
        if cli.json && (action == "login" || action == "login-force") {
            match provider_chatgpt_login::cli::login_precheck(&ProcessEnv, &SystemClock, action == "login-force") {
                Ok(Some(answer)) => {
                    println!("{}", serde_json::to_string_pretty(&answer).unwrap_or_else(|_| answer.to_string()));
                    return ExitCode::SUCCESS;
                }
                Ok(None) => {}
                Err(e) => {
                    eprintln!("hoi4-imagegen: {e}");
                    return ExitCode::from(1);
                }
            }
        }
        return match account(&cli.command, &ProcessEnv, &SystemClock) {
            Ok(text) => {
                println!("{text}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("hoi4-imagegen: {e}");
                ExitCode::from(1)
            }
        };
    }
    // the status commands read recorded state only and never fail: a signed-out machine exits 0
    if let Some(end) = status_action(&cli.command) {
        println!("{}", status_command(&cli, end, &ProcessEnv, &SystemClock));
        return ExitCode::SUCCESS;
    }
    // the ComfyUI route belongs to the user, not to a mod project, so it runs without opening one
    if let imagegen_cli::Command::Comfy(c) = &cli.command {
        let env = imagegen_mcp::keyenv::SetupKeyEnv::new(ProcessEnv);
        let ctx = imagegen_cli::comfy::Ctx {
            env: &env,
            transport: Arc::new(UreqTransport::new()),
            sleeper: Arc::new(imagegen_providers::types::RealSleeper),
            project_root: &cli.project_root,
        };
        let (text, code) = imagegen_cli::comfy::run(c, cli.json, &ctx);
        println!("{text}");
        return ExitCode::from(u8::try_from(code).unwrap_or(1));
    }
    // settings belong to the user, not to a mod project
    if let imagegen_cli::Command::Config(c) = &cli.command {
        let env = imagegen_mcp::keyenv::SetupKeyEnv::new(ProcessEnv);
        let (text, code) = imagegen_cli::config_cmd::run(c, cli.json, &env);
        println!("{text}");
        return ExitCode::from(u8::try_from(code).unwrap_or(1));
    }
    // the ledger commands need no engine, and a broken ledger must not stop them from running
    if is_ledger_command(&cli.command) {
        return match ledger_command(&cli, Arc::new(SystemClock)) {
            Ok((text, code)) => {
                println!("{text}");
                ExitCode::from(u8::try_from(code).unwrap_or(1))
            }
            Err(e) => {
                eprintln!("hoi4-imagegen: {e}");
                ExitCode::from(1)
            }
        };
    }
    let engine = match Engine::open(
        &cli.project_root,
        Arc::new(imagegen_mcp::keyenv::SetupKeyEnv::new(ProcessEnv)),
        Arc::new(UreqTransport::new()),
        Arc::new(SystemClock),
        RunMode::Cli,
    ) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("hoi4-imagegen: cannot open the project at {}: {e}", cli.project_root.display());
            return ExitCode::from(2);
        }
    };
    let code = execute(&engine, &cli, &mut std::io::stdout());
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}

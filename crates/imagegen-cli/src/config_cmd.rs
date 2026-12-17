//! `hoi4-imagegen config set|get`: small per-user settings, kept in `settings.json` in the same folder as the ComfyUI
//! route file. Writes are atomic (a temporary file, then a rename). No project is needed.
//!
//! The one setting is `setup-keychain` (`on` or `off`): whether this tool reads the keys HOI4 Agentic Setup saved in the
//! operating system's credential store. `HOI4_IMAGEGEN_SETUP_KEYCHAIN` in the environment wins over the setting, and the
//! default is off on macOS (a Keychain item belongs to the program that made it, so macOS asks for the login password) and
//! on elsewhere. This is not verified on a Mac.

use clap::Subcommand;
use imagegen_core::config::EnvSource;
use imagegen_providers::comfy_route;
use serde_json::{json, Value};

/// `config` subcommands.
#[derive(Subcommand, Debug, Clone)]
pub enum ConfigCommand {
    /// Set a per-user setting: `setup-keychain on` or `setup-keychain off`.
    Set {
        /// The setting.
        name: String,
        /// Its value.
        value: String,
    },
    /// Show a per-user setting and where its value comes from (`env`, `settings` or `default`).
    Get {
        /// The setting.
        name: String,
    },
}

const SCHEMA: u32 = 1;
const SETTING: &str = "setup-keychain";

fn error(code: &str, message: String) -> Value {
    json!({"schema": SCHEMA, "ok": false, "error": {"code": code, "message": message, "next_step": comfy_route::next_step(code)}})
}

fn answer(env: &dyn EnvSource, macos: bool) -> Value {
    let s = comfy_route::setup_keychain(env, macos);
    json!({"schema": SCHEMA, "ok": true, "setting": SETTING, "value": s.value, "source": s.source})
}

/// Run a `config` command against an environment. `macos` selects the platform default. Returns the object and the exit code.
pub fn run_value(cmd: &ConfigCommand, env: &dyn EnvSource, macos: bool) -> (Value, i32) {
    match cmd {
        ConfigCommand::Get { name } if name == SETTING => (answer(env, macos), 0),
        ConfigCommand::Set { name, value } if name == SETTING => {
            let on = match value.as_str() {
                "on" => true,
                "off" => false,
                other => return (error("bad_setting", format!("'{other}' is not a value of {SETTING}. Use on or off")), 1),
            };
            let Some(dir) = comfy_route::route_dir(env) else {
                return (error("no_route", "there is no per-user folder (APPDATA or HOME) to keep the settings in".into()), 1);
            };
            if let Err(e) = comfy_route::set_setup_keychain(&dir, on) {
                return (error("bad_setting", e), 1);
            }
            let mut v = answer(env, macos);
            if v["source"] == json!("env") {
                v["note"] = json!("the variable HOI4_IMAGEGEN_SETUP_KEYCHAIN is set and wins over the saved setting");
            }
            (v, 0)
        }
        ConfigCommand::Get { name } | ConfigCommand::Set { name, .. } => {
            (error("bad_setting", format!("there is no setting '{name}'. The only setting is {SETTING}")), 1)
        }
    }
}

/// Run a `config` command. Returns the text to print and the exit code.
pub fn run(cmd: &ConfigCommand, json_out: bool, env: &dyn EnvSource) -> (String, i32) {
    let (v, code) = run_value(cmd, env, cfg!(target_os = "macos"));
    let text = if json_out {
        serde_json::to_string_pretty(&v).unwrap_or_else(|_| "{}".into())
    } else if v["ok"] == json!(true) {
        format!(
            "{} is {} (from {})",
            v["setting"].as_str().unwrap_or(SETTING),
            v["value"].as_str().unwrap_or("?"),
            v["source"].as_str().unwrap_or("?")
        )
    } else {
        format!("failed [{}]: {}", v["error"]["code"].as_str().unwrap_or("?"), v["error"]["message"].as_str().unwrap_or(""))
    };
    (text, code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use imagegen_core::config::MapEnv;

    fn set(name: &str, value: &str) -> ConfigCommand {
        ConfigCommand::Set { name: name.into(), value: value.into() }
    }

    fn get(name: &str) -> ConfigCommand {
        ConfigCommand::Get { name: name.into() }
    }

    #[test]
    fn the_setting_is_saved_read_back_and_beaten_by_the_variable() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().display().to_string();
        let env = MapEnv::from_pairs(&[(comfy_route::DIR_ENV, d.as_str())]);
        let (v, code) = run_value(&get("setup-keychain"), &env, true);
        assert_eq!((code, v["value"].as_str(), v["source"].as_str()), (0, Some("off"), Some("default")), "macOS is off by default: {v}");
        let (v, _) = run_value(&get("setup-keychain"), &env, false);
        assert_eq!((v["value"].as_str(), v["source"].as_str()), (Some("on"), Some("default")));
        let (v, code) = run_value(&set("setup-keychain", "on"), &env, true);
        assert_eq!((code, v["value"].as_str(), v["source"].as_str()), (0, Some("on"), Some("settings")), "{v}");
        assert!(dir.path().join("settings.json").exists());
        assert_eq!(run_value(&get("setup-keychain"), &env, true).0["value"], "on");
        let (v, _) = run_value(&set("setup-keychain", "off"), &env, false);
        assert_eq!((v["value"].as_str(), v["source"].as_str()), (Some("off"), Some("settings")));
        // the environment wins, and the saved value is kept for later
        let env2 = MapEnv::from_pairs(&[(comfy_route::DIR_ENV, d.as_str()), (comfy_route::SETUP_KEYCHAIN_ENV, "1")]);
        let (v, _) = run_value(&get("setup-keychain"), &env2, false);
        assert_eq!((v["value"].as_str(), v["source"].as_str()), (Some("on"), Some("env")));
        assert_eq!(run_value(&get("setup-keychain"), &env, false).0["value"], "off");
    }

    #[test]
    fn an_unknown_setting_or_value_is_refused_and_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().display().to_string();
        let env = MapEnv::from_pairs(&[(comfy_route::DIR_ENV, d.as_str())]);
        for cmd in [set("nope", "on"), get("nope"), set("setup-keychain", "maybe"), set("setup-keychain", "")] {
            let (v, code) = run_value(&cmd, &env, false);
            assert_eq!((code, v["ok"].as_bool(), v["error"]["code"].as_str()), (1, Some(false), Some("bad_setting")), "{cmd:?} {v}");
        }
        assert!(!dir.path().join("settings.json").exists());
    }

    #[test]
    fn other_settings_in_the_file_survive_and_no_temporary_file_is_left() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("settings.json"), r#"{"schema":1,"other":"kept"}"#).unwrap();
        comfy_route::set_setup_keychain(dir.path(), true).unwrap();
        let text = std::fs::read_to_string(dir.path().join("settings.json")).unwrap();
        assert!(text.contains("\"other\"") && text.contains("\"setup-keychain\""), "{text}");
        let names: Vec<String> = std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        assert_eq!(names, vec!["settings.json".to_string()], "no temporary file is left");
    }
}

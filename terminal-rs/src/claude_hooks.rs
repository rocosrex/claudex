//! Adds hooks to the settings of Claude Code, so that it tells this app when it
//! is done or has a question (`notices.rs`), and removes them again.

use crate::state::write_file;
use anyhow::{Context as _, bail};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

/// Does nothing outside of this app. Never fails nor prints anything: Claude
/// would show or read it. Names the variable, by which it is found again.
pub const COMMAND: &str = r#"[ -z "$CLAUDEX_TERMINAL" ] || /usr/bin/nc -U -w 2 "$CLAUDEX_TERMINAL" >/dev/null 2>&1 || :"#;

/// With the tools they are for.
const EVENTS: [(&str, Option<&str>); 6] = [
    ("UserPromptSubmit", None),
    ("PreToolUse", Some("AskUserQuestion|ExitPlanMode")),
    ("PermissionRequest", None),
    ("Stop", None),
    ("StopFailure", None),
    ("SessionEnd", None),
];

pub fn default_path() -> PathBuf {
    let folder = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|f| !f.is_empty()).map(PathBuf::from);
    folder.unwrap_or_else(|| std::env::home_dir().unwrap_or_default().join(".claude")).join("settings.json")
}

fn group(tools: Option<&str>) -> Value {
    let mut group = json!({ "hooks": [{ "type": "command", "command": COMMAND, "timeout": 5 }] });
    if let Some(tools) = tools {
        group["matcher"] = tools.into();
    }
    group
}

fn is_ours(hook: &Value) -> bool {
    hook["command"].as_str().is_some_and(|c| c.contains(crate::notices::VARIABLE))
}

fn read(path: &Path) -> anyhow::Result<(String, Map<String, Value>)> {
    let text = match std::fs::read_to_string(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
        text => text.with_context(|| format!("could not read {}", path.display()))?,
    };
    if text.trim().is_empty() {
        return Ok(Default::default());
    }
    let settings = serde_json::from_str(&text).with_context(|| format!("{} is not valid, so it was left alone", path.display()))?;
    Ok((text, settings))
}

/// All of them are there, as this version needs them.
pub fn is_on(path: &Path) -> anyhow::Result<bool> {
    let (_, settings) = read(path)?;
    let Some(hooks) = settings.get("hooks") else { return Ok(false) };
    Ok(EVENTS.iter().all(|(event, tools)| hooks[event].as_array().is_some_and(|groups| groups.contains(&group(*tools)))))
}

/// Everything else in there stays as it is. A copy of the file is kept.
pub fn set(path: &Path, on: bool) -> anyhow::Result<()> {
    // Some keep the file elsewhere and have a link to it
    let path = &path.canonicalize().unwrap_or_else(|_| path.into());
    let (text, mut settings) = read(path)?;
    let before = settings.clone();
    if let Some(hooks) = settings.get_mut("hooks") {
        let Some(hooks) = hooks.as_object_mut() else { bail!("“hooks” in {} is not as expected, so it was left alone", path.display()) };
        remove(hooks);
        if hooks.is_empty() {
            settings.shift_remove("hooks");
        }
    }
    if on {
        let hooks = settings.entry("hooks").or_insert_with(|| json!({}));
        for (event, tools) in EVENTS {
            let groups = hooks.as_object_mut().and_then(|h| h.entry(event).or_insert_with(|| json!([])).as_array_mut());
            let Some(groups) = groups else { bail!("“{event}” in {} is not as expected, so it was left alone", path.display()) };
            groups.push(group(tools));
        }
    }
    if settings == before {
        return Ok(());
    }
    let mut json = serde_json::to_string_pretty(&settings)?;
    if text.ends_with('\n') {
        json.push('\n');
    }
    let permissions = std::fs::metadata(path).map(|m| m.permissions()).ok();
    if permissions.is_some() {
        std::fs::copy(path, path.with_extension("json.claudex-backup")).context("could not keep a copy of the settings")?;
    }
    write_file(path, json.as_bytes())?;
    if let Some(permissions) = permissions {
        std::fs::set_permissions(path, permissions)?;
    }
    Ok(())
}

/// Ours, and what is empty without them.
fn remove(hooks: &mut Map<String, Value>) {
    hooks.retain(|_, groups| {
        let Some(groups) = groups.as_array_mut() else { return true };
        let before = groups.len();
        groups.retain_mut(|group| {
            let Some(hooks) = group["hooks"].as_array_mut() else { return true };
            let before = hooks.len();
            hooks.retain(|hook| !is_ours(hook));
            hooks.len() == before || !hooks.is_empty()
        });
        groups.len() == before || !groups.is_empty()
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("claudex-hooks-{name}-{}", std::process::id()));
        _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn the_rest_of_the_settings_stays() {
        use std::os::unix::fs::PermissionsExt;
        let folder = folder("rest");
        let (path, link) = (folder.join("real.json"), folder.join("settings.json"));
        let own = "{\n  \"zebra\": 1.50,\n  \"hooks\": {\n    \"Stop\": [\n      {\n        \"hooks\": [\n          {\n            \"type\": \"command\",\n            \"command\": \"say 끝\"\n          }\n        ]\n      }\n    ],\n    \"PreCompact\": []\n  },\n  \"alpha\": {}\n}\n";
        // As it is written back, so that nothing but the hooks can differ
        let own = own.replace("1.50", "1.5");
        std::fs::write(&path, &own).unwrap();
        std::fs::set_permissions(&path, PermissionsExt::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(!is_on(&link).unwrap());
        set(&link, true).unwrap();
        set(&link, true).unwrap();
        assert!(is_on(&link).unwrap());
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches("/usr/bin/nc").count(), EVENTS.len(), "not twice");
        assert!(text.contains("say 끝") && text.find("zebra") < text.find("alpha"));
        assert_eq!(std::fs::read_to_string(folder.join("real.json.claudex-backup")).unwrap(), own);
        assert!(link.is_symlink());
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        set(&link, false).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), own);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn an_older_version_is_replaced() {
        let folder = folder("older");
        let path = folder.join("settings.json");
        std::fs::write(&path, r#"{"hooks":{"Stop":[{"hooks":[{"command":"old $CLAUDEX_TERMINAL"},{"command":"mine"}]}],"Old":[{"hooks":[{"command":"old $CLAUDEX_TERMINAL"}]}]}}"#).unwrap();
        assert!(!is_on(&path).unwrap());
        set(&path, true).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(is_on(&path).unwrap() && text.contains("mine") && !text.contains("old") && !text.contains("Old"));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn missing_or_damaged_files() {
        let folder = folder("damaged");
        let path = folder.join("new/settings.json");
        assert!(!is_on(&path).unwrap());
        set(&path, false).unwrap();
        assert!(!path.exists());
        set(&path, true).unwrap();
        assert!(is_on(&path).unwrap());
        for damaged in ["{ \"a\": 1, }", "[]", r#"{"hooks":[]}"#, r#"{"hooks":{"Stop":{}}}"#] {
            std::fs::write(&path, damaged).unwrap();
            assert!(set(&path, true).is_err(), "{damaged}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), damaged);
        }
        std::fs::remove_dir_all(folder).unwrap();
    }
}

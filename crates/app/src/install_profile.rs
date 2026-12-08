//! Apply a successful Setup run once per user profile, before loading CAD preferences.
use super::project_session::atomic_write;
use crate::recent_projects::lock_history;
use serde_json::{json, Value};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub(super) const MARKER: &str = "install-instance-id.txt";

fn instance_id(text: &str) -> io::Result<String> {
    let id = text.trim();
    if id.len() != 36
        || !id.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid S33D install ID",
        ));
    }
    Ok(id.to_ascii_lowercase())
}

fn valid_preferences(bytes: &[u8]) -> Option<Value> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    if !value.is_object()
        || value
            .get("settings")
            .is_some_and(|settings| !settings.is_object())
    {
        return None;
    }
    serde_json::from_value::<super::UiStateFile>(value.clone()).ok()?;
    Some(value)
}

fn preserve_damaged_preferences(stable: &Path, bytes: &[u8]) -> io::Result<()> {
    use io::Write;
    for sequence in 1_u64.. {
        let backup = stable.with_file_name(format!("ui_state.recovery-{sequence}.json"));
        match fs::File::create_new(&backup) {
            Ok(mut file) => {
                file.write_all(bytes)?;
                return file.sync_all();
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                if fs::read(&backup)? == bytes {
                    return Ok(());
                }
            }
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("No available settings recovery filename"))
}

fn read_preferences(stable: &Path, legacy: &[PathBuf]) -> io::Result<Value> {
    // Patch only the two installation defaults, including in older profiles
    // that contain unrelated settings this version does not understand.
    match fs::read(stable) {
        Ok(bytes) => {
            if let Some(value) = valid_preferences(&bytes) {
                return Ok(value);
            }
            preserve_damaged_preferences(stable, &bytes)?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    Ok(legacy
        .iter()
        .find_map(|path| {
            fs::read(path)
                .ok()
                .and_then(|bytes| valid_preferences(&bytes))
        })
        .unwrap_or_else(|| json!({})))
}

pub(super) fn apply(marker: &Path, stable: &Path, legacy: &[PathBuf]) -> io::Result<()> {
    let id = match fs::read_to_string(marker) {
        Ok(text) => instance_id(&text)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let receipt = stable.with_file_name("applied-installs").join(id);
    if receipt.try_exists()? {
        return Ok(());
    }
    let recent = stable.with_file_name("recent_projects.json");
    let _lock = lock_history(&recent)?;
    if receipt.try_exists()? {
        return Ok(());
    }
    let mut state = read_preferences(stable, legacy)?;
    let object = state.as_object_mut().ok_or(io::ErrorKind::InvalidData)?;
    let settings = object
        .entry("settings")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or(io::ErrorKind::InvalidData)?;
    settings.insert("recent_projects".into(), json!([]));
    settings.insert("agent_control_enabled".into(), Value::Bool(true));
    fs::create_dir_all(stable.with_file_name("applied-installs"))?;
    atomic_write(&recent, b"[]")?;
    atomic_write(stable, &serde_json::to_vec_pretty(&state)?)?;
    if super::read_ui_state(stable)
        .is_none_or(|s| !s.settings.agent_control_enabled || !s.settings.recent_projects.is_empty())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Could not verify installed preferences",
        ));
    }
    // Publish the receipt last so an interrupted migration is retried. Separate
    // receipts also let multiple installations share one profile without resets.
    fs::File::create_new(receipt)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{load_desktop_profile, persist_profile, read_ui_state, UiLanguage};
    use crate::recent_projects;

    const FIRST: &str = "7aaa9e5d-1556-4b9e-8d6c-a155cada0001";
    const NEXT: &str = "7aaa9e5d-1556-4b9e-8d6c-a155cada0002";

    fn test_dir() -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("s33d-install-{}-{stamp}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        dir
    }

    #[test]
    fn installation_defaults_apply_once_per_setup_and_keep_changes_from_other_windows() {
        let dir = test_dir();
        let marker = dir.join(MARKER);
        let stable = dir.join("ui_state.json");
        let legacy = dir.join("legacy.json");
        let recent = dir.join("recent_projects.json");
        let project = dir.join("drawing.s33d");
        fs::write(&project, b"project contents").unwrap();
        fs::write(&legacy, serde_json::to_vec(&json!({"settings":{
            "recent_projects":[project],"agent_control_enabled":false,"language":"ChineseSimplified",
            "agent_control_port":53432,"beginner_mode":true,"custom_setting":123}})).unwrap()).unwrap();
        recent_projects::record(&recent, &[], &project).unwrap();
        apply(&marker, &stable, std::slice::from_ref(&legacy)).unwrap();
        assert!(!stable.exists()); // Portable run without Setup.

        fs::write(&marker, format!("{FIRST}\r\n")).unwrap();
        apply(&marker, &stable, std::slice::from_ref(&legacy)).unwrap();
        let mut window = read_ui_state(&stable).unwrap();
        let mut stale_window = window.clone();
        assert!(
            window.settings.agent_control_enabled && window.settings.recent_projects.is_empty()
        );
        assert_eq!(recent_projects::read(&recent).unwrap(), Some(vec![]));
        assert_eq!(window.settings.language, UiLanguage::ChineseSimplified);
        assert!(window.settings.beginner_mode);
        assert_eq!(window.settings.agent_control_port, 53432);
        assert_eq!(
            read_preferences(&stable, &[]).unwrap()["settings"]["custom_setting"],
            123
        );

        window.settings.agent_control_enabled = false;
        recent_projects::record(&recent, &[], &project).unwrap();
        persist_profile(&stable, &mut window, true).unwrap();
        apply(&marker, &stable, &[]).unwrap();
        persist_profile(&stable, &mut stale_window, false).unwrap();
        assert_eq!(
            read_preferences(&stable, &[]).unwrap()["settings"]["custom_setting"],
            123
        );
        let saved = read_ui_state(&stable).unwrap();
        assert!(!saved.settings.agent_control_enabled);
        assert_eq!(saved.settings.recent_projects, vec![project.clone()]);

        fs::write(&marker, NEXT).unwrap(); // Reinstall the very same build.
        apply(&marker, &stable, &[]).unwrap();
        let saved = read_ui_state(&stable).unwrap();
        assert!(saved.settings.agent_control_enabled && saved.settings.recent_projects.is_empty());
        assert_eq!(recent_projects::read(&recent).unwrap(), Some(vec![]));
        assert_eq!(fs::read(&project).unwrap(), b"project contents");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn concurrent_installation_defaults_leave_newly_opened_projects_visible() {
        let dir = test_dir();
        let marker = dir.join(MARKER);
        let stable = dir.join("ui_state.json");
        let recent = dir.join("recent_projects.json");
        fs::write(&marker, FIRST).unwrap();
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for name in ["first.s33d", "second.s33d"] {
                let path = dir.join(name);
                let (barrier, marker, stable, recent) = (&barrier, &marker, &stable, &recent);
                scope.spawn(move || {
                    barrier.wait();
                    apply(marker, stable, &[]).unwrap();
                    recent_projects::record(recent, &[], &path).unwrap();
                });
            }
        });
        assert_eq!(recent_projects::read(&recent).unwrap().unwrap().len(), 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn failed_installation_defaults_retry_without_marking_the_profile() {
        let dir = test_dir();
        let marker = dir.join(MARKER);
        let stable = dir.join("ui_state.json");
        let recent = dir.join("recent_projects.json");
        fs::write(&marker, "../wrong").unwrap();
        assert!(apply(&marker, &stable, &[]).is_err());
        assert!(!stable.exists());
        fs::write(&marker, NEXT.to_ascii_uppercase()).unwrap();
        fs::write(&stable, br#"{"settings":{"agent_control_enabled":false}}"#).unwrap();
        fs::create_dir(&recent).unwrap();
        assert!(apply(&marker, &stable, &[]).is_err());
        assert!(!dir.join("applied-installs").join(NEXT).exists());
        fs::remove_dir(&recent).unwrap();
        apply(&marker, &stable, &[]).unwrap();
        assert!(
            read_ui_state(&stable)
                .unwrap()
                .settings
                .agent_control_enabled
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn damaged_preferences_are_backed_up_and_repaired_before_ordinary_save() {
        for damaged in [
            b"invalid JSON".as_slice(),
            br#"{"settings":{"language":"unknown"}}"#,
            b"[]",
        ] {
            let dir = test_dir();
            let marker = dir.join(MARKER);
            let stable = dir.join("ui_state.json");
            let legacy = dir.join("legacy.json");
            let backup = dir.join("ui_state.recovery-1.json");
            fs::write(&backup, b"older backup").unwrap();
            fs::write(&marker, FIRST).unwrap();
            fs::write(&stable, damaged).unwrap();
            fs::write(&legacy, br#"{"custom_top":1,"settings":{"custom_key":2,"language":"ChineseSimplified","agent_control_port":54321,"recent_projects":["old"],"agent_control_enabled":false}}"#).unwrap();
            let mut state =
                load_desktop_profile(&stable, vec![legacy], UiLanguage::English, Ok(marker));
            assert!(!state.settings.profile_read_only);
            assert!(
                state.settings.agent_control_enabled && state.settings.recent_projects.is_empty()
            );
            assert_eq!(state.settings.language, UiLanguage::ChineseSimplified);
            assert_eq!(state.settings.agent_control_port, 54321);
            persist_profile(&stable, &mut state, false).unwrap();
            let raw = read_preferences(&stable, &[]).unwrap();
            assert_eq!(raw["custom_top"], 1);
            assert_eq!(raw["settings"]["custom_key"], 2);
            assert_eq!(fs::read(&backup).unwrap(), b"older backup");
            assert_eq!(
                fs::read(dir.join("ui_state.recovery-2.json")).unwrap(),
                damaged
            );
            assert!(read_ui_state(&stable).is_some());
            assert!(dir.join("applied-installs").join(FIRST).is_file());
            fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn failed_profile_repair_keeps_the_old_bytes_through_startup_and_save() {
        let dir = test_dir();
        let stable = dir.join("ui_state.json");
        let marker = dir.join(MARKER);
        let legacy = dir.join("legacy.json");
        let recent = dir.join("recent_projects.json");
        let blocked = dir.join("applied-installs");
        fs::write(&marker, FIRST).unwrap();
        fs::write(&stable, b"damaged").unwrap();
        fs::write(
            &legacy,
            br#"{"settings":{"recent_projects":["old"],"agent_control_enabled":false}}"#,
        )
        .unwrap();
        fs::write(&recent, br#"["stale"]"#).unwrap();
        fs::write(&blocked, b"occupied").unwrap();
        let mut state = load_desktop_profile(
            &stable,
            vec![legacy.clone()],
            UiLanguage::English,
            Ok(marker.clone()),
        );
        assert!(state.settings.profile_read_only && state.settings.agent_control_enabled);
        assert!(state.settings.recent_projects.is_empty());
        assert!(persist_profile(&stable, &mut state, false).is_err());
        assert_eq!(fs::read(&stable).unwrap(), b"damaged");
        assert_eq!(fs::read(&recent).unwrap(), br#"["stale"]"#);
        fs::remove_file(blocked).unwrap();
        let retry = load_desktop_profile(&stable, vec![legacy], UiLanguage::English, Ok(marker));
        assert!(!retry.settings.profile_read_only && retry.settings.recent_projects.is_empty());
        assert!(dir.join("applied-installs").join(FIRST).is_file());
        fs::remove_dir_all(dir).unwrap();
    }
}

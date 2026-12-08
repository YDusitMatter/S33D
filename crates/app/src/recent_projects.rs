//! Recently used editable projects are shared by desktop windows in one profile.
use std::path::{Path, PathBuf};

pub const LIMIT: usize = 10;

pub fn profile_path() -> PathBuf {
    crate::agent_protocol::user_ui_state_path().with_file_name("recent_projects.json")
}

pub fn read(path: &Path) -> Result<Option<Vec<PathBuf>>, String> {
    match std::fs::read(path) {
        Ok(bytes) => {
            let paths: Vec<PathBuf> = serde_json::from_slice(&bytes)
                .map_err(|err| format!("{}: {err}", path.display()))?;
            Ok(Some(normalize(paths)))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(format!("{}: {err}", path.display())),
    }
}

pub(crate) fn lock_history(path: &Path) -> std::io::Result<std::fs::File> {
    if let Some(parent) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    // Serialize read/modify/write across instances. The lock is released when
    // the handle is dropped, including when a window closes unexpectedly.
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path.with_extension("lock"))?;
    lock.lock()?;
    Ok(lock)
}

pub fn record(path: &Path, legacy: &[PathBuf], project: &Path) -> Result<Vec<PathBuf>, String> {
    let path_error = |err: std::io::Error| format!("{}: {err}", path.display());
    let _lock = lock_history(path).map_err(path_error)?;
    let mut entries = read(path)?.unwrap_or_else(|| legacy.to_vec());
    remember(&mut entries, project);
    let bytes = serde_json::to_vec_pretty(&entries).map_err(|err| err.to_string())?;
    crate::app::project_session::atomic_write(path, &bytes).map_err(path_error)?;
    Ok(entries)
}

fn absolute_path(path: &Path) -> Option<PathBuf> {
    if path.as_os_str().is_empty() {
        return None;
    }
    // Preferences may contain offline network drives. Normalize the spelling
    // without probing the filesystem or waiting for an unavailable server.
    let path = std::path::absolute(path).ok()?;
    #[cfg(windows)]
    {
        // Keep the ordinary Windows path readable in menus and preferences.
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return Some(PathBuf::from(format!(r"\\{rest}")));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return Some(PathBuf::from(rest));
        }
    }
    Some(path)
}

fn same_path(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    {
        a.as_os_str().to_string_lossy().to_lowercase()
            == b.as_os_str().to_string_lossy().to_lowercase()
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

pub fn normalize(paths: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut result: Vec<PathBuf> = Vec::new();
    for path in paths {
        if let Some(path) = absolute_path(&path) {
            if !result.iter().any(|p| same_path(p, &path)) {
                result.push(path);
            }
        }
        if result.len() == LIMIT {
            break;
        }
    }
    result
}

pub fn remember(paths: &mut Vec<PathBuf>, path: &Path) {
    *paths = normalize(std::iter::once(path.to_path_buf()).chain(std::mem::take(paths)));
}

pub fn name(path: &Path) -> String {
    path.file_stem()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn successful_opens_from_stale_windows_share_one_recent_list() {
        let temp = tempfile_for_recents();
        let history = temp.join("recent_projects.json");
        let older = temp.join("Previous session.s33d");
        let first = temp.join("Window A.s33d");
        let second = temp.join("Window B.s33d");
        let legacy_snapshot = vec![older.clone()];
        assert_eq!(read(&history).unwrap(), None);
        assert_eq!(
            record(&history, &legacy_snapshot, &first).unwrap(),
            vec![first.clone(), older.clone()]
        );
        assert_eq!(
            record(&history, &legacy_snapshot, &second).unwrap(),
            vec![second.clone(), first.clone(), older.clone()]
        );
        assert_eq!(
            record(&history, &legacy_snapshot, &first).unwrap(),
            vec![first.clone(), second.clone(), older.clone()]
        );
        assert_eq!(read(&history).unwrap().unwrap(), vec![first, second, older]);
        std::fs::remove_file(history.with_extension("lock")).unwrap();
        std::fs::remove_file(history).unwrap();
        std::fs::remove_dir(temp).unwrap();
    }

    fn tempfile_for_recents() -> PathBuf {
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        std::env::temp_dir().join(format!(
            "s33d-recent-{}-{}",
            std::process::id(),
            time.as_nanos()
        ))
    }

    #[test]
    fn recency_keeps_ten_unique_absolute_paths_and_survives_preferences_restart() {
        let mut settings = crate::app::AppSettings::default();
        for i in 0..12 {
            remember(
                &mut settings.recent_projects,
                &PathBuf::from(format!("项目 {i}.s33d")),
            );
        }
        assert_eq!(settings.recent_projects.len(), 10);
        assert_eq!(name(&settings.recent_projects[0]), "项目 11");
        let older = settings.recent_projects[7].clone();
        remember(&mut settings.recent_projects, &older);
        assert_eq!(settings.recent_projects[0], older);
        assert_eq!(settings.recent_projects.len(), 10);
        assert!(settings.recent_projects.iter().all(|p| p.is_absolute()));
        let reopened: crate::app::AppSettings =
            serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert_eq!(reopened.recent_projects, settings.recent_projects);
        assert_eq!(
            serde_json::from_str::<crate::app::AppSettings>("{}")
                .unwrap()
                .recent_projects,
            Vec::<PathBuf>::new()
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_case_aliases_do_not_consume_multiple_recent_slots() {
        let mut paths = Vec::new();
        remember(&mut paths, Path::new(r"D:\example\Model.s33d"));
        remember(&mut paths, Path::new(r"d:\EXAMPLE\model.s33d"));
        assert_eq!(paths.len(), 1);
    }
}

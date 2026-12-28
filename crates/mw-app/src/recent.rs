use std::path::{Path, PathBuf};

const MAX_RECENT_FILES: usize = 10;

/// Tracks recently opened `.glb`/`.gltf` files, persisted as JSON in Application Support.
#[derive(Debug, Default)]
pub struct RecentFiles {
    entries: Vec<PathBuf>,
    storage_path: Option<PathBuf>,
}

impl RecentFiles {
    pub fn load_default() -> Self {
        let storage_path = default_storage_path();
        Self::load_from(storage_path)
    }

    pub fn load_from(storage_path: Option<PathBuf>) -> Self {
        let entries = storage_path
            .as_deref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|text| serde_json::from_str::<Vec<PathBuf>>(&text).ok())
            .unwrap_or_default();

        let mut rf = Self {
            entries,
            storage_path,
        };
        rf.dedup_and_truncate();
        rf
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn entries(&self) -> &[PathBuf] {
        &self.entries
    }

    pub fn record(&mut self, path: &Path) {
        let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.entries.retain(|p| p != &canonical);
        self.entries.insert(0, canonical);
        self.dedup_and_truncate();
        self.save();
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn clear(&mut self) {
        self.entries.clear();
        self.save();
    }

    fn dedup_and_truncate(&mut self) {
        let mut seen = Vec::with_capacity(self.entries.len());
        self.entries.retain(|p| {
            if seen.contains(p) {
                false
            } else {
                seen.push(p.clone());
                true
            }
        });
        self.entries.truncate(MAX_RECENT_FILES);
    }

    fn save(&self) {
        let Some(path) = &self.storage_path else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(&self.entries) {
            let _ = std::fs::write(path, json);
        }
    }
}

/// Formats display labels for the `Open Recent` menu, disambiguating duplicate filenames
/// by appending their parent directory name.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn format_recent_labels(paths: &[PathBuf]) -> Vec<String> {
    let file_names: Vec<String> = paths
        .iter()
        .map(|p| {
            p.file_name()
                .and_then(|s| s.to_str())
                .map(str::to_string)
                .unwrap_or_else(|| p.display().to_string())
        })
        .collect();

    paths
        .iter()
        .enumerate()
        .map(|(i, path)| {
            let name = &file_names[i];
            let has_dup = file_names
                .iter()
                .enumerate()
                .any(|(j, other)| j != i && other == name);
            if has_dup
                && let Some(parent) = path
                    .parent()
                    .and_then(|p| p.file_name())
                    .and_then(|s| s.to_str())
            {
                format!("{name} — {parent}")
            } else {
                name.clone()
            }
        })
        .collect()
}

fn default_storage_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let mut path = std::env::var_os("APPDATA").map(PathBuf::from).or_else(|| {
        std::env::var_os("USERPROFILE").map(|p| {
            let mut pb = PathBuf::from(p);
            pb.push(".config");
            pb
        })
    })?;
    #[cfg(not(target_os = "windows"))]
    let mut path = PathBuf::from(std::env::var_os("HOME")?);

    #[cfg(target_os = "macos")]
    {
        path.push("Library");
        path.push("Application Support");
        path.push("meshwatch");
    }
    #[cfg(target_os = "windows")]
    {
        path.push("meshwatch");
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        path.push(".config");
        path.push("meshwatch");
    }
    path.push("recent_files.json");
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_files_dedups_moves_to_front_and_caps_at_ten() {
        let mut rf = RecentFiles::load_from(None);
        for i in 0..12 {
            rf.record(Path::new(&format!("/tmp/model_{i}.glb")));
        }
        assert_eq!(rf.entries().len(), MAX_RECENT_FILES);
        assert_eq!(rf.entries()[0], PathBuf::from("/tmp/model_11.glb"));

        // Recording an existing path promotes it to the front without duplicating
        rf.record(Path::new("/tmp/model_5.glb"));
        assert_eq!(rf.entries().len(), MAX_RECENT_FILES);
        assert_eq!(rf.entries()[0], PathBuf::from("/tmp/model_5.glb"));

        rf.clear();
        assert!(rf.entries().is_empty());
    }

    #[test]
    fn format_recent_labels_disambiguates_duplicate_filenames() {
        let paths = vec![
            PathBuf::from("/proj/ships/model.glb"),
            PathBuf::from("/proj/props/model.glb"),
            PathBuf::from("/proj/unique.glb"),
        ];
        let labels = format_recent_labels(&paths);
        assert_eq!(
            labels,
            vec!["model.glb — ships", "model.glb — props", "unique.glb"]
        );
    }
}

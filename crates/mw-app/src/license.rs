use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Honor-system local license choice — zero telemetry, zero online verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LicenseChoice {
    Free,
    Purchased,
}

impl LicenseChoice {
    pub fn label(self) -> &'static str {
        match self {
            Self::Free => "Free (Indie / Personal / Student)",
            Self::Purchased => "Purchased / Supporter — Thank you!",
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct PersistedLicense {
    choice: LicenseChoice,
}

/// Persists the user's one-time license acknowledgement locally so the prompt only appears once.
#[derive(Debug)]
pub struct LicenseState {
    choice: Option<LicenseChoice>,
    storage_path: Option<PathBuf>,
}

impl LicenseState {
    pub fn load_default() -> Self {
        Self::load_from(default_storage_path())
    }

    pub fn load_from(storage_path: Option<PathBuf>) -> Self {
        let choice = storage_path
            .as_deref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|text| serde_json::from_str::<PersistedLicense>(&text).ok())
            .map(|p| p.choice);

        Self {
            choice,
            storage_path,
        }
    }

    pub fn choice(&self) -> Option<LicenseChoice> {
        self.choice
    }

    pub fn needs_prompt(&self) -> bool {
        self.choice.is_none()
    }

    pub fn set_choice(&mut self, choice: LicenseChoice) {
        self.choice = Some(choice);
        self.save();
    }

    fn save(&self) {
        let (Some(path), Some(choice)) = (&self.storage_path, self.choice) else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let payload = PersistedLicense { choice };
        if let Ok(json) = serde_json::to_string_pretty(&payload) {
            let _ = std::fs::write(path, json);
        }
    }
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
    path.push("license_state.json");
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn license_state_prompts_once_and_persists_choice() {
        let path = std::env::temp_dir().join("meshwatch_license_state_test.json");
        let _ = std::fs::remove_file(&path);

        let mut state = LicenseState::load_from(Some(path.clone()));
        assert!(state.needs_prompt());
        assert_eq!(state.choice(), None);

        state.set_choice(LicenseChoice::Purchased);
        assert!(!state.needs_prompt());
        assert_eq!(state.choice(), Some(LicenseChoice::Purchased));

        let reloaded = LicenseState::load_from(Some(path.clone()));
        assert!(!reloaded.needs_prompt());
        assert_eq!(reloaded.choice(), Some(LicenseChoice::Purchased));

        let _ = std::fs::remove_file(&path);
    }
}

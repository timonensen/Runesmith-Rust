use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::model::{GameData, RunePage};

pub struct Store {
    pub root: PathBuf,
}

impl Store {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn pages_path(&self) -> PathBuf {
        self.root.join("runepages.json")
    }

    pub fn game_data_path(&self) -> PathBuf {
        self.root.join("game-data.json")
    }

    pub fn load_pages(&self) -> Result<Vec<RunePage>, String> {
        read_json_or_default(&self.pages_path())
    }

    pub fn save_pages(&self, pages: &[RunePage]) -> Result<(), String> {
        write_json(&self.pages_path(), pages)
    }

    pub fn load_game_data(&self) -> Result<GameData, String> {
        read_json_or_default(&self.game_data_path())
    }

    pub fn save_game_data(&self, data: &GameData) -> Result<(), String> {
        write_json(&self.game_data_path(), data)
    }

    pub fn load_log(&self) -> Result<String, String> {
        let path = self.root.join("runesmith.log");
        match fs::read_to_string(&path) {
            Ok(contents) => Ok(contents),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(error) => Err(format!("Could not read log {}: {error}", path.display())),
        }
    }
}

pub fn append_log(root: &Path, message: &str) -> Result<(), String> {
    let path = root.join("runesmith.log");
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|error| format!("Could not open log {}: {error}", path.display()))?;
    writeln!(file, "[{:?}] {message}", SystemTime::now())
        .map_err(|error| format!("Could not write log {}: {error}", path.display()))
}

pub fn cached_asset_path(root: &Path, api_path: &str) -> Option<PathBuf> {
    let normalized = api_path.trim_start_matches('/');
    let relative = normalized
        .strip_prefix("lol-game-data/assets/v1/")
        .or_else(|| normalized.strip_prefix("lol-game-data/assets/"))
        .unwrap_or(normalized);
    let path = Path::new(relative);
    if path
        .components()
        .any(|part| !matches!(part, std::path::Component::Normal(_)))
    {
        return None;
    }
    Some(root.join("assets").join(path))
}

fn read_json_or_default<T>(path: &Path) -> Result<T, String>
where
    T: serde::de::DeserializeOwned + Default,
{
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|error| format!("Could not parse {}: {error}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(format!("Could not read {}: {error}", path.display())),
    }
}

fn write_json<T: serde::Serialize + ?Sized>(path: &Path, value: &T) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|error| format!("Could not serialize {}: {error}", path.display()))?;
    fs::write(path, bytes).map_err(|error| format!("Could not write {}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caches_v1_and_legacy_lcu_asset_paths() {
        let root = Path::new("cache");
        assert_eq!(
            cached_asset_path(root, "/lol-game-data/assets/v1/champion-icons/1.png"),
            Some(root.join("assets/champion-icons/1.png"))
        );
        assert_eq!(
            cached_asset_path(root, "/lol-game-data/assets/ASSETS/Items/Icons2D/item.png"),
            Some(root.join("assets/ASSETS/Items/Icons2D/item.png"))
        );
    }

    #[test]
    fn rejects_asset_path_traversal() {
        assert_eq!(
            cached_asset_path(
                Path::new("cache"),
                "/lol-game-data/assets/../../outside.png"
            ),
            None
        );
    }

    #[test]
    fn loads_existing_log_and_treats_a_missing_log_as_empty() {
        let root = std::env::temp_dir().join(format!(
            "runesmith-log-test-{}",
            SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock")
                .as_nanos()
        ));
        fs::create_dir_all(&root).expect("create test directory");
        let store = Store::new(root.clone());

        assert_eq!(store.load_log().expect("load missing log"), "");
        fs::write(root.join("runesmith.log"), "test log entry").expect("write log");
        assert_eq!(
            store.load_log().expect("load existing log"),
            "test log entry"
        );

        fs::remove_dir_all(root).expect("remove test directory");
    }
}

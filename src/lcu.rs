use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use fs2::FileExt;
use reqwest::blocking::Client;
use serde_json::{json, Value};
use sysinfo::System;

use crate::data;
use crate::model::{GameData, Role, RunePage};
use crate::store::{append_log, cached_asset_path, Store};

#[derive(Clone)]
struct LcuClient {
    http: Client,
    base_url: String,
    identity: String,
    token: String,
}

impl LcuClient {
    fn get_json(&self, path: &str) -> Result<Value, String> {
        self.http
            .get(format!("{}{}", self.base_url, path))
            .basic_auth("riot", Some(self.token.as_str()))
            .send()
            .and_then(reqwest::blocking::Response::error_for_status)
            .and_then(|response| response.json::<Value>())
            .map_err(|error| format!("LCU request {path} failed: {error}"))
    }

    fn post_json(&self, path: &str, body: Value) -> Result<(), String> {
        self.http
            .post(format!("{}{}", self.base_url, path))
            .basic_auth("riot", Some(self.token.as_str()))
            .json(&body)
            .send()
            .and_then(reqwest::blocking::Response::error_for_status)
            .map(|_| ())
            .map_err(|error| format!("LCU request {path} failed: {error}"))
    }

    fn delete(&self, path: &str) -> Result<(), String> {
        self.http
            .delete(format!("{}{}", self.base_url, path))
            .basic_auth("riot", Some(self.token.as_str()))
            .send()
            .and_then(reqwest::blocking::Response::error_for_status)
            .map(|_| ())
            .map_err(|error| format!("LCU request {path} failed: {error}"))
    }
}

pub fn start_monitor(root: PathBuf) -> Arc<Mutex<String>> {
    let status = Arc::new(Mutex::new("Waiting for League client".to_owned()));
    let worker_status = Arc::clone(&status);
    thread::spawn(move || monitor(root, worker_status));
    status
}

pub fn run_monitor(root: PathBuf) {
    monitor(root, Arc::new(Mutex::new(String::new())));
}

pub fn should_show_initial_lcu_notice(root: &Path, game_data: &GameData) -> bool {
    let has_cached_data = !game_data.champions.is_empty()
        && !game_data.trees.is_empty()
        && !game_data.shards.is_empty();
    if has_cached_data {
        return false;
    }

    let status = Arc::new(Mutex::new(String::new()));
    match discover_client(root, &status) {
        Ok(Some(client)) => match client.get_json("/lol-gameflow/v1/gameflow-phase") {
            Ok(_) => false,
            Err(error) => {
                report_error(root, &status, &error);
                true
            }
        },
        Ok(None) => true,
        Err(error) => {
            report_error(root, &status, &error);
            true
        }
    }
}

fn monitor(root: PathBuf, status: Arc<Mutex<String>>) {
    let lock_path = root.join("monitor.lock");
    let lock_file = match OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(&lock_path)
    {
        Ok(file) => file,
        Err(error) => {
            let message = format!(
                "Could not open monitor lock {}: {error}",
                lock_path.display()
            );
            report_error(&root, &status, &message);
            return;
        }
    };
    loop {
        match lock_file.try_lock_exclusive() {
            Ok(()) => break,
            Err(error) if is_lock_contention(&error) => {
                set_status(&status, "Another Runesmith monitor is active; waiting");
                thread::sleep(Duration::from_secs(2));
            }
            Err(error) => {
                let message = format!("Could not acquire monitor lock: {error}");
                report_error(&root, &status, &message);
                return;
            }
        }
    }

    let store = Store::new(root.clone());
    let mut client_identity = None;
    let mut last_sync = Instant::now() - Duration::from_secs(600);
    let mut last_applied: Option<RunePage> = None;
    let mut selected_champion = None;

    loop {
        let client = match discover_client(&root, &status) {
            Ok(Some(client)) => client,
            Ok(None) => {
                set_status(&status, "Waiting for League client");
                client_identity = None;
                last_applied = None;
                selected_champion = None;
                thread::sleep(Duration::from_secs(3));
                continue;
            }
            Err(error) => {
                report_error(&root, &status, &error);
                thread::sleep(Duration::from_secs(3));
                continue;
            }
        };

        let client_changed = client_identity.as_deref() != Some(client.identity.as_str());
        if client_changed || last_sync.elapsed() >= Duration::from_secs(600) {
            if client_changed {
                last_applied = None;
                selected_champion = None;
            }
            set_status(&status, "Connected to League; refreshing local game data");
            match sync_game_data(&client, &store, client_changed) {
                Ok((game_data, asset_error)) => {
                    if let Some(error) = asset_error {
                        report_error(&root, &status, &format!("Game data synced; {error}"));
                    } else {
                        set_status(
                            &status,
                            &format!(
                                "Connected; synced {} champions, {} rune trees and {} items",
                                game_data.champions.len(),
                                game_data.trees.len(),
                                game_data.items.len()
                            ),
                        );
                    }
                }
                Err(error) => {
                    report_error(&root, &status, &format!("Game data sync failed: {error}"));
                }
            }
            client_identity = Some(client.identity.clone());
            last_sync = Instant::now();
        }

        poll_champ_select(
            &client,
            &store,
            &status,
            &mut last_applied,
            &mut selected_champion,
        );
        thread::sleep(Duration::from_secs(2));
    }
}

fn poll_champ_select(
    client: &LcuClient,
    store: &Store,
    status: &Arc<Mutex<String>>,
    last_applied: &mut Option<RunePage>,
    selected_champion: &mut Option<i32>,
) {
    let phase = match client.get_json("/lol-gameflow/v1/gameflow-phase") {
        Ok(phase) => phase,
        Err(error) => {
            report_error(&store.root, status, &error);
            *last_applied = None;
            *selected_champion = None;
            return;
        }
    };
    if phase.as_str() != Some("ChampSelect") {
        *last_applied = None;
        *selected_champion = None;
        return;
    }

    let selection = match client.get_json("/lol-champ-select/v1/session/my-selection") {
        Ok(selection) => selection,
        Err(error) => {
            report_error(&store.root, status, &error);
            *last_applied = None;
            *selected_champion = None;
            return;
        }
    };
    let champion_id = selection
        .get("championId")
        .and_then(Value::as_i64)
        .and_then(|id| i32::try_from(id).ok())
        .unwrap_or_default();
    if champion_id <= 0 {
        *last_applied = None;
        *selected_champion = None;
        return;
    }
    if *selected_champion != Some(champion_id) {
        *selected_champion = Some(champion_id);
        *last_applied = None;
    }

    let pages = match store.load_pages() {
        Ok(pages) => pages,
        Err(error) => {
            report_error(&store.root, status, &error);
            return;
        }
    };
    let game_data = match store.load_game_data() {
        Ok(data) => data,
        Err(error) => {
            report_error(&store.root, status, &error);
            return;
        }
    };
    let has_role_restricted_page = pages
        .iter()
        .any(|page| page.champion_id == champion_id && !page.roles.is_empty());
    let champ_select_state = if has_role_restricted_page {
        match client.get_json("/lol-champ-select/v1/session") {
            Ok(session) => Some(read_champ_select_state(&session, &selection)),
            Err(error) => {
                report_error(&store.root, status, &error);
                None
            }
        }
    } else {
        None
    };
    let page = pages.iter().rev().find(|page| {
        page.champion_id == champion_id
            && game_data.supports_page(page)
            && page_roles_match(&page.roles, champ_select_state)
    });
    let Some(page) = page else {
        if has_role_restricted_page {
            match champ_select_state {
                Some((false, _)) => {
                    set_status(
                        status,
                        "Waiting for champion lock-in before applying role page",
                    );
                }
                Some((true, None)) => {
                    set_status(status, "Waiting for League to assign your role");
                }
                Some((true, Some(role))) => set_status(
                    status,
                    &format!(
                        "No runepage for champion {champion_id} in {} role",
                        role.display_name()
                    ),
                ),
                None => {}
            }
        } else {
            set_status(
                status,
                &format!("No saved runepage for champion {champion_id}"),
            );
        }
        return;
    };
    if last_applied.as_ref() == Some(page) {
        return;
    }

    match apply_page(client, page) {
        Ok(()) => {
            set_status(
                status,
                &format!("Applied '{}' for champion {champion_id}", page.name),
            );
            *last_applied = Some(page.clone());
        }
        Err(error) => {
            report_error(
                &store.root,
                status,
                &format!("Could not apply runepage: {error}"),
            );
        }
    }
}

fn read_champ_select_state(session: &Value, selection: &Value) -> (bool, Option<Role>) {
    let local_cell_id = session.get("localPlayerCellId").and_then(Value::as_i64);
    let local_player = local_cell_id.and_then(|cell_id| {
        session
            .get("myTeam")
            .and_then(Value::as_array)?
            .iter()
            .find(|player| player.get("cellId").and_then(Value::as_i64) == Some(cell_id))
    });
    let assigned_position = local_player
        .and_then(|player| {
            player
                .get("assignedPosition")
                .or_else(|| player.get("position"))
        })
        .and_then(Value::as_str)
        .or_else(|| selection.get("position").and_then(Value::as_str));
    let role = assigned_position.and_then(Role::from_lcu_position);
    let locked_in = selection
        .get("isLockedIn")
        .and_then(Value::as_bool)
        .unwrap_or_else(|| {
            local_cell_id.is_some_and(|cell_id| has_completed_pick(session, cell_id))
        });
    (locked_in, role)
}

fn has_completed_pick(session: &Value, local_cell_id: i64) -> bool {
    let Some(actions) = session.get("actions").and_then(Value::as_array) else {
        return false;
    };
    actions.iter().any(|stage| {
        let stage_actions = stage.as_array().map_or_else(
            || std::slice::from_ref(stage),
            |stage_actions| stage_actions.as_slice(),
        );
        stage_actions.iter().any(|action| {
            action.get("actorCellId").and_then(Value::as_i64) == Some(local_cell_id)
                && action.get("type").and_then(Value::as_str) == Some("pick")
                && action.get("completed").and_then(Value::as_bool) == Some(true)
        })
    })
}

fn page_roles_match(roles: &[Role], champ_select_state: Option<(bool, Option<Role>)>) -> bool {
    roles.is_empty()
        || matches!(
            champ_select_state,
            Some((true, Some(role))) if roles.contains(&role)
        )
}

fn discover_client(root: &Path, status: &Arc<Mutex<String>>) -> Result<Option<LcuClient>, String> {
    let mut system = System::new_all();
    system.refresh_all();

    for process in system.processes().values() {
        let name = process.name().to_string_lossy().to_ascii_lowercase();
        if !name.contains("leagueclientux") {
            continue;
        }
        let Some(executable) = process.exe() else {
            continue;
        };

        for directory in executable.ancestors().take(8) {
            let lockfile = directory.join("lockfile");
            if !lockfile.is_file() {
                continue;
            }
            match read_lockfile(&lockfile) {
                Ok(client) => return Ok(Some(client)),
                Err(error) => report_error(root, status, &error),
            }
        }
    }
    Ok(None)
}

fn is_lock_contention(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::WouldBlock
        || (cfg!(windows) && error.raw_os_error() == Some(33))
}

fn report_error(root: &Path, status: &Arc<Mutex<String>>, message: &str) {
    let visible_message = match append_log(root, message) {
        Ok(()) => message.to_owned(),
        Err(error) => format!("{message}; {error}"),
    };
    set_status(status, &visible_message);
}

fn read_lockfile(path: &Path) -> Result<LcuClient, String> {
    let contents = fs::read_to_string(path)
        .map_err(|error| format!("Could not read League lockfile {}: {error}", path.display()))?;
    let fields = contents.trim().split(':').collect::<Vec<_>>();
    if fields.len() != 5 {
        return Err(format!(
            "League lockfile has an unexpected format: {}",
            path.display()
        ));
    }
    let port = fields[2];
    let token = fields[3];
    let http = Client::builder()
        .danger_accept_invalid_certs(true)
        .timeout(Duration::from_secs(8))
        .build()
        .map_err(|error| format!("Could not create LCU HTTP client: {error}"))?;

    Ok(LcuClient {
        http,
        base_url: format!("https://127.0.0.1:{port}"),
        identity: format!("{port}:{token}"),
        token: token.to_owned(),
    })
}

fn sync_game_data(
    client: &LcuClient,
    store: &Store,
    refresh_assets: bool,
) -> Result<(GameData, Option<String>), String> {
    let champions = client.get_json("/lol-game-data/assets/v1/champion-summary.json")?;
    let styles = client.get_json("/lol-game-data/assets/v1/perkstyles.json")?;
    let perks = client.get_json("/lol-game-data/assets/v1/perks.json")?;
    let items = client.get_json("/lol-game-data/assets/v1/items.json")?;
    let game_data = data::parse_game_data(champions, styles, perks, items);
    store.save_game_data(&game_data)?;

    let paths = data::asset_paths(&game_data);
    let asset_error = sync_assets(client, &store.root, paths, refresh_assets).err();
    Ok((game_data, asset_error))
}

fn sync_assets(
    client: &LcuClient,
    root: &Path,
    paths: Vec<String>,
    refresh_assets: bool,
) -> Result<(), String> {
    let pending = paths
        .into_iter()
        .filter(|path| {
            refresh_assets
                || cached_asset_path(root, path)
                    .map(|cached| !cached.is_file())
                    .unwrap_or(true)
        })
        .collect::<Vec<_>>();
    if pending.is_empty() {
        return Ok(());
    }

    let paths = Arc::new(pending);
    let next = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let failures = Arc::new(Mutex::new(Vec::new()));
    thread::scope(|scope| {
        for _ in 0..6 {
            let client = client.clone();
            let root = root.to_path_buf();
            let paths = Arc::clone(&paths);
            let next = Arc::clone(&next);
            let failures = Arc::clone(&failures);
            scope.spawn(move || loop {
                let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(path) = paths.get(index) else {
                    break;
                };
                if let Err(error) = download_asset(&client, &root, path) {
                    failures.lock().unwrap().push(error);
                }
            });
        }
    });

    let failures = failures.lock().unwrap();
    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{} asset download(s) failed; first error: {}",
            failures.len(),
            failures[0]
        ))
    }
}

fn download_asset(client: &LcuClient, root: &Path, api_path: &str) -> Result<(), String> {
    let target = cached_asset_path(root, api_path)
        .ok_or_else(|| format!("LCU returned an unsafe asset path: {api_path}"))?;
    if target.is_file() {
        return Ok(());
    }

    let relative = api_path.trim_start_matches('/');
    if !relative.starts_with("lol-game-data/assets/") {
        return Err(format!(
            "LCU returned an unsupported asset path: {api_path}"
        ));
    }
    let response = client
        .http
        .get(format!("{}/{}", client.base_url, relative))
        .basic_auth("riot", Some(client.token.as_str()))
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .and_then(reqwest::blocking::Response::bytes)
        .map_err(|error| format!("Could not download LCU asset {api_path}: {error}"))?;
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            format!(
                "Could not create asset directory {}: {error}",
                parent.display()
            )
        })?;
    }
    fs::write(&target, response)
        .map_err(|error| format!("Could not cache asset {}: {error}", target.display()))
}

fn apply_page(client: &LcuClient, page: &RunePage) -> Result<(), String> {
    if !page.is_ready() {
        return Err(format!("Runepage '{}' is incomplete", page.name));
    }

    let pages = client.get_json("/lol-perks/v1/pages")?;
    let pages = pages
        .as_array()
        .ok_or_else(|| "LCU pages response was not an array".to_owned())?;
    let current_page = pages
        .iter()
        .find(|lcu_page| lcu_page.get("current").and_then(Value::as_bool) == Some(true));

    if current_page.is_some_and(|lcu_page| lcu_page_matches(lcu_page, page)) {
        return Ok(());
    }

    if let Some(current_page) = current_page {
        if let Some(id) = deletable_current_page_id(current_page)? {
            client.delete(&format!("/lol-perks/v1/pages/{id}"))?;
        }
    }

    client.post_json("/lol-perks/v1/pages", lcu_page_payload(page))
}

fn deletable_current_page_id(lcu_page: &Value) -> Result<Option<i64>, String> {
    let is_current = lcu_page.get("current").and_then(Value::as_bool) == Some(true);
    let is_editable = lcu_page.get("isEditable").and_then(Value::as_bool) == Some(true);
    let is_deletable = lcu_page.get("isDeletable").and_then(Value::as_bool) == Some(true);
    if !is_current || !is_editable || !is_deletable {
        return Ok(None);
    }

    lcu_page
        .get("id")
        .and_then(Value::as_i64)
        .filter(|id| *id > 0)
        .map(Some)
        .ok_or_else(|| "Current editable LCU page had no valid numeric ID".to_owned())
}

fn lcu_page_payload(page: &RunePage) -> Value {
    json!({
        "name": page.name,
        "primaryStyleId": page.primary_tree_id,
        "subStyleId": page.secondary_tree_id,
        "selectedPerkIds": page.selected_perk_ids(),
        "current": true,
    })
}

fn lcu_page_matches(lcu_page: &Value, page: &RunePage) -> bool {
    let Some(selected_perk_ids) = lcu_page
        .get("selectedPerkIds")
        .and_then(Value::as_array)
        .and_then(|ids| {
            ids.iter()
                .map(|id| id.as_i64().and_then(|id| i32::try_from(id).ok()))
                .collect::<Option<Vec<_>>>()
        })
    else {
        return false;
    };

    lcu_page.get("primaryStyleId").and_then(Value::as_i64) == Some(page.primary_tree_id.into())
        && lcu_page.get("subStyleId").and_then(Value::as_i64) == Some(page.secondary_tree_id.into())
        && selected_perk_ids == page.selected_perk_ids()
}

fn set_status(status: &Arc<Mutex<String>>, message: &str) {
    if let Ok(mut current) = status.lock() {
        *current = message.to_owned();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_page() -> RunePage {
        RunePage {
            id: "test".into(),
            name: "Test page".into(),
            champion_id: 1,
            roles: vec![],
            primary_tree_id: 8000,
            secondary_tree_id: 8100,
            primary_perks: vec![8001, 8002, 8003, 8004],
            secondary_perks: vec![8101, 8102],
            shard_perks: [5005, 5002, 5001],
        }
    }

    #[test]
    fn role_restricted_pages_wait_for_lock_in_and_match_the_latest_assigned_role() {
        let mut session = json!({
            "localPlayerCellId": 2,
            "myTeam": [
                {"cellId": 2, "assignedPosition": "middle"},
                {"cellId": 1, "assignedPosition": "top"}
            ],
            "actions": [[{
                "actorCellId": 2,
                "type": "pick",
                "completed": false
            }]]
        });
        let selection = json!({});

        assert_eq!(
            read_champ_select_state(&session, &selection),
            (false, Some(Role::Middle))
        );
        assert!(!page_roles_match(
            &[Role::Middle],
            Some(read_champ_select_state(&session, &selection))
        ));

        session["myTeam"][0]["assignedPosition"] = json!("bottom");
        session["actions"][0][0]["completed"] = json!(true);
        let state = read_champ_select_state(&session, &selection);
        assert_eq!(state, (true, Some(Role::Bottom)));
        assert!(page_roles_match(&[Role::Bottom], Some(state)));
        assert!(!page_roles_match(&[Role::Middle], Some(state)));
        assert!(page_roles_match(&[], None));
    }

    #[test]
    fn lcu_payload_marks_the_page_current_and_contains_all_selected_perks() {
        let page = test_page();
        let payload = lcu_page_payload(&page);

        assert_eq!(payload["name"], "Test page");
        assert_eq!(payload["primaryStyleId"], 8000);
        assert_eq!(payload["subStyleId"], 8100);
        assert_eq!(payload["current"], true);
        assert_eq!(
            payload["selectedPerkIds"],
            json!([8001, 8002, 8003, 8004, 8101, 8102, 5005, 5002, 5001])
        );
        assert!(lcu_page_matches(&payload, &page));
    }

    #[test]
    fn only_a_current_editable_and_deletable_lcu_page_is_selected_for_deletion() {
        let page = json!({
            "id": 42,
            "current": true,
            "isEditable": true,
            "isDeletable": true
        });
        assert_eq!(deletable_current_page_id(&page).unwrap(), Some(42));

        let protected_page = json!({
            "id": 42,
            "current": true,
            "isEditable": false,
            "isDeletable": true
        });
        assert_eq!(deletable_current_page_id(&protected_page).unwrap(), None);

        let inactive_page = json!({
            "id": 42,
            "current": false,
            "isEditable": true,
            "isDeletable": true
        });
        assert_eq!(deletable_current_page_id(&inactive_page).unwrap(), None);
    }

    #[test]
    fn validates_lockfile_fields_before_building_client() {
        let path = std::env::temp_dir().join("runesmith-invalid-lockfile");
        fs::write(&path, "not:a:valid:file").expect("write fixture");
        assert!(read_lockfile(&path).is_err());
        fs::remove_file(path).expect("remove fixture");
    }

    #[test]
    fn treats_would_block_as_lock_contention() {
        let error = std::io::Error::from(std::io::ErrorKind::WouldBlock);
        assert!(is_lock_contention(&error));
    }

    #[cfg(windows)]
    #[test]
    fn treats_windows_lock_violation_as_lock_contention() {
        let error = std::io::Error::from_raw_os_error(33);
        assert!(is_lock_contention(&error));
    }

    #[test]
    fn asset_paths_are_deduplicated() {
        let data = GameData {
            champions: vec![crate::model::Champion {
                id: 1,
                name: "Test".into(),
                icon_path: "/lol-game-data/assets/v1/test.png".into(),
            }],
            ..Default::default()
        };
        let paths = data::asset_paths(&data);
        assert_eq!(paths, vec!["/lol-game-data/assets/v1/test.png"]);
        let unique = paths.iter().collect::<std::collections::BTreeSet<_>>();
        assert_eq!(unique.len(), paths.len());
    }
}

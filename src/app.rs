use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use auto_launch::AutoLaunchBuilder;
use eframe::egui;

use crate::data;
use crate::lcu;
use crate::model::{Champion, GameData, Role, Rune, RunePage, RuneTree};
use crate::store::{append_log, cached_asset_path, Store};
use crate::update::{self, UpdateEvent, UpdateInfo};

enum UpdateStatus {
    Checking,
    UpToDate,
    Available(UpdateInfo),
    Downloading,
    Restarting,
    Failed(String),
    Unsupported,
}

pub struct RunesmithApp {
    store: Store,
    game_data: GameData,
    pages: Vec<RunePage>,
    draft: RunePage,
    editing_id: Option<String>,
    status: Arc<Mutex<String>>,
    message: String,
    textures: HashMap<String, egui::TextureHandle>,
    last_data_refresh: Instant,
    auto_launch_enabled: bool,
    champion_search: String,
    show_initial_lcu_notice: bool,
    show_full_log: bool,
    show_options: bool,
    log_text: String,
    log_error: Option<String>,
    update_status: UpdateStatus,
    update_sender: Sender<UpdateEvent>,
    update_receiver: Receiver<UpdateEvent>,
}

impl RunesmithApp {
    pub fn new(cc: &eframe::CreationContext<'_>, root: PathBuf) -> Self {
        configure_theme(&cc.egui_ctx);
        let store = Store::new(root);
        let mut startup_errors = Vec::new();
        let pages = match store.load_pages() {
            Ok(pages) => pages,
            Err(error) => {
                startup_errors.push(record_startup_error(&store, error));
                Vec::new()
            }
        };
        let mut game_data = match store.load_game_data() {
            Ok(game_data) => game_data,
            Err(error) => {
                startup_errors.push(record_startup_error(&store, error));
                GameData::default()
            }
        };
        game_data.champions = data::deduplicate_champions(game_data.champions);
        let (auto_launch_enabled, startup_error) = match auto_launch_enabled() {
            Ok(enabled) => (enabled, String::new()),
            Err(error) => (false, format!("Could not inspect startup setting: {error}")),
        };
        if !startup_error.is_empty() {
            startup_errors.push(startup_error);
        }
        let show_initial_lcu_notice = lcu::should_show_initial_lcu_notice(&store.root, &game_data);
        let status = if show_initial_lcu_notice {
            Arc::new(Mutex::new(
                "League of Legends is required for the first data sync".to_owned(),
            ))
        } else {
            lcu::start_monitor(store.root.clone())
        };
        let (update_sender, update_receiver) = mpsc::channel();
        let update_status = if cfg!(windows) {
            update::check_for_updates(update_sender.clone());
            UpdateStatus::Checking
        } else {
            UpdateStatus::Unsupported
        };
        Self {
            store,
            game_data,
            pages,
            draft: new_page(),
            editing_id: None,
            status,
            message: startup_errors.join(" | "),
            textures: HashMap::new(),
            last_data_refresh: Instant::now(),
            auto_launch_enabled,
            champion_search: String::new(),
            show_initial_lcu_notice,
            show_full_log: false,
            show_options: false,
            log_text: String::new(),
            log_error: None,
            update_status,
            update_sender,
            update_receiver,
        }
    }

    fn poll_update_events(&mut self, ctx: &egui::Context) {
        loop {
            match self.update_receiver.try_recv() {
                Ok(UpdateEvent::Checked(Ok(Some(release)))) => {
                    self.update_status = UpdateStatus::Available(release);
                    ctx.request_repaint();
                }
                Ok(UpdateEvent::Checked(Ok(None))) => {
                    self.update_status = UpdateStatus::UpToDate;
                    ctx.request_repaint();
                }
                Ok(UpdateEvent::Checked(Err(error))) => {
                    self.update_status = UpdateStatus::Failed(error);
                    ctx.request_repaint();
                }
                Ok(UpdateEvent::Installed(Ok(()))) => {
                    self.update_status = UpdateStatus::Restarting;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Ok(UpdateEvent::Installed(Err(error))) => {
                    self.update_status = UpdateStatus::Failed(error);
                    ctx.request_repaint();
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.update_status =
                        UpdateStatus::Failed("The update worker stopped unexpectedly.".to_owned());
                    break;
                }
            }
        }
    }

    fn check_for_updates(&mut self) {
        self.update_status = UpdateStatus::Checking;
        update::check_for_updates(self.update_sender.clone());
    }

    fn install_update(&mut self, release: UpdateInfo) {
        self.update_status = UpdateStatus::Downloading;
        update::install_update(release, self.update_sender.clone());
    }

    fn refresh_game_data(&mut self) {
        if self.last_data_refresh.elapsed() < Duration::from_secs(5) {
            return;
        }
        self.last_data_refresh = Instant::now();
        match self.store.load_game_data() {
            Ok(mut data) => {
                data.champions = data::deduplicate_champions(data.champions);
                self.game_data = data;
            }
            Err(error) => {
                self.message = error;
            }
        }
    }

    fn status_text(&self) -> String {
        self.status
            .lock()
            .map(|status| status.clone())
            .unwrap_or_else(|_| "LCU monitor status unavailable".to_owned())
    }

    fn start_new_page(&mut self) {
        self.show_full_log = false;
        self.show_options = false;
        self.draft = new_page();
        self.editing_id = None;
        self.message.clear();
    }

    fn load_page(&mut self, id: &str) {
        self.show_full_log = false;
        self.show_options = false;
        if let Some(page) = self.pages.iter().find(|page| page.id == id) {
            self.draft = page.clone();
            self.editing_id = Some(page.id.clone());
            self.message.clear();
        }
    }

    fn refresh_log(&mut self) {
        match self.store.load_log() {
            Ok(log_text) => {
                self.log_text = log_text;
                self.log_error = None;
            }
            Err(error) => {
                self.log_text.clear();
                self.log_error = Some(error);
            }
        }
    }

    fn save_page(&mut self) {
        self.draft.name = self.draft.name.trim().to_owned();
        if self.draft.name.is_empty() {
            self.message = "Enter a name for this runepage.".to_owned();
            return;
        }
        if !self.game_data.supports_page(&self.draft) {
            self.message =
                "Choose valid runes from each tree, two different secondary rows, and three shards."
                    .to_owned();
            return;
        }

        if self.editing_id.is_none() {
            self.draft.id = new_id();
        }
        let mut updated_pages = self.pages.clone();
        if let Some(index) = updated_pages
            .iter()
            .position(|page| page.id == self.draft.id)
        {
            updated_pages.remove(index);
        }
        updated_pages.push(self.draft.clone());
        match self.store.save_pages(&updated_pages) {
            Ok(()) => {
                self.pages = updated_pages;
                self.editing_id = Some(self.draft.id.clone());
                self.message = format!("Saved '{}'.", self.draft.name);
            }
            Err(error) => self.message = error,
        }
    }

    fn delete_page(&mut self) {
        let Some(id) = self.editing_id.clone() else {
            return;
        };
        let updated_pages = self
            .pages
            .iter()
            .filter(|page| page.id != id)
            .cloned()
            .collect::<Vec<_>>();
        match self.store.save_pages(&updated_pages) {
            Ok(()) => {
                self.pages = updated_pages;
                self.start_new_page();
                self.message = "Runepage deleted.".to_owned();
            }
            Err(error) => self.message = error,
        }
    }

    fn set_auto_launch(&mut self, enabled: bool) {
        match configure_auto_launch(enabled) {
            Ok(()) => {
                self.auto_launch_enabled = enabled;
                self.message = if enabled {
                    "Background helper will start when you sign in.".to_owned()
                } else {
                    "Background helper will no longer start when you sign in.".to_owned()
                };
            }
            Err(error) => self.message = format!("Could not update startup setting: {error}"),
        }
    }

    fn texture(&mut self, ctx: &egui::Context, api_path: &str) -> Option<egui::TextureHandle> {
        if let Some(texture) = self.textures.get(api_path) {
            return Some(texture.clone());
        }
        let path = cached_asset_path(&self.store.root, api_path)?;
        let bytes = std::fs::read(path).ok()?;
        let image = image::load_from_memory(&bytes).ok()?.to_rgba8();
        let size = [image.width() as usize, image.height() as usize];
        let pixels = image.as_raw();
        let color_image = egui::ColorImage::from_rgba_unmultiplied(size, pixels);
        let texture = ctx.load_texture(api_path, color_image, egui::TextureOptions::LINEAR);
        self.textures.insert(api_path.to_owned(), texture.clone());
        Some(texture)
    }
}

impl eframe::App for RunesmithApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_update_events(ctx);
        if self.show_initial_lcu_notice {
            let mut close_app = false;
            egui::Window::new("League of Legends is required")
                .id(egui::Id::new("initial_lcu_notice"))
                .collapsible(false)
                .resizable(false)
                .title_bar(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .show(ctx, |ui| {
                    ui.heading("Runesmith needs League data");
                    ui.add_space(8.0);
                    ui.label(
                        "Runesmith has no cached game data and could not connect to League of \
                         Legends. Start League and reopen Runesmith to perform the first sync.",
                    );
                    ui.add_space(12.0);
                    if ui.button("Acknowledge and close Runesmith").clicked() {
                        close_app = true;
                    }
                });
            if close_app {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            return;
        }

        self.refresh_game_data();
        ctx.request_repaint_after(Duration::from_secs(1));

        egui::TopBottomPanel::top("status_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading(
                    egui::RichText::new("Runesmith")
                        .color(egui::Color32::from_rgb(255, 136, 0))
                        .strong(),
                );
                ui.separator();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("View full log").clicked() {
                        self.show_full_log = true;
                        self.refresh_log();
                    }
                    ui.add_sized(
                        [ui.available_width(), ui.spacing().interact_size.y],
                        egui::Label::new(self.status_text()).truncate(),
                    );
                });
            });
        });

        egui::TopBottomPanel::bottom("navigation_bar").show(ctx, |ui| {
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let options_button = ui
                    .button(egui::RichText::new("⚙").size(20.0))
                    .on_hover_text("Options");
                if matches!(&self.update_status, UpdateStatus::Available(_)) {
                    ui.painter().text(
                        options_button.rect.right_top() + egui::vec2(-3.0, 2.0),
                        egui::Align2::RIGHT_TOP,
                        "↑",
                        egui::FontId::proportional(14.0),
                        egui::Color32::from_rgb(255, 136, 0),
                    );
                }
                if options_button.clicked() {
                    self.show_options = true;
                    self.show_full_log = false;
                }
            });
        });

        egui::SidePanel::left("saved_pages")
            .resizable(true)
            .default_width(250.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("Runepages");
                    if ui.button("+ New").clicked() {
                        self.start_new_page();
                    }
                });
                ui.separator();
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for page in self.pages.clone() {
                        let champion = self
                            .game_data
                            .champions
                            .iter()
                            .find(|champion| champion.id == page.champion_id)
                            .map(|champion| champion.name.as_str())
                            .unwrap_or("Unknown champion");
                        let selected = self.editing_id.as_deref() == Some(&page.id);
                        let response = ui.with_layout(
                            egui::Layout::top_down_justified(egui::Align::Min),
                            |ui| {
                                ui.selectable_label(
                                    selected,
                                    egui::RichText::new(format!("{}\n{champion}", page.name))
                                        .color(dropdown_option_text_color()),
                                )
                            },
                        );
                        if response.inner.clicked() {
                            self.load_page(&page.id);
                        }
                    }
                });
                ui.separator();
                ui.label(format!(
                    "{} champions | {} rune trees | {} items cached",
                    self.game_data.champions.len(),
                    self.game_data.trees.len(),
                    self.game_data.items.len()
                ));
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            if self.show_full_log {
                ui.horizontal(|ui| {
                    if ui.button("Back to runepage").clicked() {
                        self.show_full_log = false;
                    }
                    ui.heading("Full log");
                    if ui.button("Refresh log").clicked() {
                        self.refresh_log();
                    }
                });
                ui.separator();
                ui.label(
                    "Select entries to copy or paste. Changes here do not modify the log file.",
                );
                if let Some(error) = &self.log_error {
                    ui.label(error);
                } else if self.log_text.is_empty() {
                    ui.label("No log entries yet.");
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("full_log_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let width = ui.available_width();
                            ui.add(
                                egui::TextEdit::multiline(&mut self.log_text)
                                    .code_editor()
                                    .background_color(app_background_color())
                                    .text_color(egui::Color32::WHITE)
                                    .desired_width(width)
                                    .desired_rows(30),
                            );
                        });
                }
            } else if self.show_options {
                ui.heading("Options");
                ui.separator();
                ui.heading("Application updates");
                ui.label(format!("Current version: {}", update::VERSION));
                let mut check_for_updates = false;
                let mut install_release = None;
                match &self.update_status {
                    UpdateStatus::Checking => {
                        ui.add_enabled(false, egui::Button::new("Checking for updates..."));
                    }
                    UpdateStatus::UpToDate => {
                        ui.label("Runesmith is up to date.");
                        if ui.button("Check again").clicked() {
                            check_for_updates = true;
                        }
                    }
                    UpdateStatus::Available(release) => {
                        if ui
                            .button(format!("Update to v{}", release.version))
                            .clicked()
                        {
                            install_release = Some(release.clone());
                        }
                    }
                    UpdateStatus::Downloading => {
                        ui.add_enabled(false, egui::Button::new("Downloading update..."));
                    }
                    UpdateStatus::Restarting => {
                        ui.add_enabled(false, egui::Button::new("Restarting to install update..."));
                    }
                    UpdateStatus::Failed(error) => {
                        ui.label(format!("Update failed: {error}"));
                        if ui.button("Retry update check").clicked() {
                            check_for_updates = true;
                        }
                    }
                    UpdateStatus::Unsupported => {
                        ui.label("Automatic updates are currently available on Windows only.");
                    }
                }
                if check_for_updates {
                    self.check_for_updates();
                }
                if let Some(release) = install_release {
                    self.install_update(release);
                }
                ui.add_space(12.0);
                ui.heading("Background helper");
                let mut enabled = self.auto_launch_enabled;
                if ui
                    .checkbox(
                        &mut enabled,
                        egui::RichText::new("Start background helper at login")
                            .color(dropdown_option_text_color()),
                    )
                    .changed()
                {
                    self.set_auto_launch(enabled);
                }
                ui.label("Runesmith will monitor League in the background after you sign in.");
                if !self.message.is_empty() {
                    ui.add_space(8.0);
                    ui.label(&self.message);
                }
            } else {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.heading(if self.editing_id.is_some() {
                            "Edit runepage"
                        } else {
                            "Create runepage"
                        });
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.label("Name");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.draft.name)
                                    .desired_width(300.0)
                                    .hint_text("e.g. Annie - Mid"),
                            );
                        });
                        ui.add_space(8.0);

                        if self.game_data.champions.is_empty() {
                            ui.label(
                            "Champion data is not cached yet. Start League to sync from its LCU.",
                        );
                        } else {
                            let icon_path = self
                                .game_data
                                .champions
                                .iter()
                                .find(|champion| champion.id == self.draft.champion_id)
                                .map(|champion| champion.icon_path.clone());
                            ui.horizontal(|ui| {
                                if let Some(path) = icon_path {
                                    if let Some(texture) = self.texture(ui.ctx(), &path) {
                                        ui.image((texture.id(), egui::vec2(36.0, 36.0)));
                                    }
                                }
                                champion_picker(
                                    ui,
                                    &self.game_data.champions,
                                    &mut self.draft.champion_id,
                                    &mut self.champion_search,
                                );
                            });
                        }
                        ui.add_space(8.0);
                        ui.label("Roles:");
                        ui.horizontal_wrapped(|ui| {
                            for role in Role::ALL {
                                let mut selected = self.draft.roles.contains(&role);
                                if ui
                                    .checkbox(
                                        &mut selected,
                                        egui::RichText::new(role.display_name())
                                            .color(egui::Color32::WHITE),
                                    )
                                    .changed()
                                {
                                    if selected {
                                        self.draft.roles.push(role);
                                    } else {
                                        self.draft
                                            .roles
                                            .retain(|selected_role| *selected_role != role);
                                    }
                                }
                            }
                        });
                        ui.label("Leave all roles unselected to use this runepage in any role.");
                        ui.add_space(8.0);

                        let primary_icon_path =
                            tree_by_id(&self.game_data.trees, self.draft.primary_tree_id)
                                .map(|tree| tree.icon_path.clone());
                        let secondary_icon_path =
                            tree_by_id(&self.game_data.trees, self.draft.secondary_tree_id)
                                .map(|tree| tree.icon_path.clone());
                        let primary_excluded_tree_id = self.draft.secondary_tree_id;
                        let secondary_excluded_tree_id = self.draft.primary_tree_id;
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label("Primary tree");
                                if tree_picker(
                                    ui,
                                    "primary_tree",
                                    &self.game_data.trees,
                                    &mut self.draft.primary_tree_id,
                                    primary_excluded_tree_id,
                                ) {
                                    self.draft.primary_perks.fill(0);
                                }
                                if let Some(path) = &primary_icon_path {
                                    if let Some(texture) = self.texture(ui.ctx(), path) {
                                        ui.image((texture.id(), egui::vec2(32.0, 32.0)));
                                    }
                                }
                            });
                            ui.add_space(24.0);
                            ui.vertical(|ui| {
                                ui.label("Secondary tree");
                                if tree_picker(
                                    ui,
                                    "secondary_tree",
                                    &self.game_data.trees,
                                    &mut self.draft.secondary_tree_id,
                                    secondary_excluded_tree_id,
                                ) {
                                    self.draft.secondary_perks.fill(0);
                                }
                                if let Some(path) = &secondary_icon_path {
                                    if let Some(texture) = self.texture(ui.ctx(), path) {
                                        ui.image((texture.id(), egui::vec2(32.0, 32.0)));
                                    }
                                }
                            });
                        });
                        ui.add_space(12.0);
                        ui.separator();
                        ui.heading("Primary runes");
                        let primary =
                            tree_by_id(&self.game_data.trees, self.draft.primary_tree_id).cloned();
                        if let Some(tree) = primary {
                            for index in 0..self.draft.primary_perks.len() {
                                let options = tree.slots.get(index).cloned().unwrap_or_default();
                                let icon_path = options
                                    .iter()
                                    .find(|rune| rune.id == self.draft.primary_perks[index])
                                    .map(|rune| rune.icon_path.clone());
                                ui.horizontal(|ui| {
                                    if let Some(path) = icon_path {
                                        if let Some(texture) = self.texture(ui.ctx(), &path) {
                                            ui.image((texture.id(), egui::vec2(24.0, 24.0)));
                                        }
                                    }
                                    rune_picker(
                                        ui,
                                        &format!("Primary slot {}", index + 1),
                                        &mut self.draft.primary_perks[index],
                                        &options,
                                    );
                                });
                            }
                        } else {
                            ui.label("Select a primary tree first.");
                        }

                        ui.add_space(8.0);
                        ui.heading("Secondary runes");
                        let secondary =
                            tree_by_id(&self.game_data.trees, self.draft.secondary_tree_id)
                                .cloned();
                        if let Some(tree) = secondary {
                            for index in 0..2 {
                                let other_id = self.draft.secondary_perks[1 - index];
                                let other_slot = tree
                                    .slots
                                    .iter()
                                    .enumerate()
                                    .skip(1)
                                    .take(3)
                                    .find(|(_, slot)| slot.iter().any(|rune| rune.id == other_id))
                                    .map(|(slot_index, _)| slot_index);
                                let mut options = tree
                                    .slots
                                    .iter()
                                    .enumerate()
                                    .skip(1)
                                    .take(3)
                                    .filter(|(slot_index, _)| Some(*slot_index) != other_slot)
                                    .flat_map(|(_, slot)| slot.iter().cloned())
                                    .collect::<Vec<_>>();
                                options.sort_by(|left, right| left.name.cmp(&right.name));
                                let icon_path = options
                                    .iter()
                                    .find(|rune| rune.id == self.draft.secondary_perks[index])
                                    .map(|rune| rune.icon_path.clone());
                                ui.horizontal(|ui| {
                                    if let Some(path) = icon_path {
                                        if let Some(texture) = self.texture(ui.ctx(), &path) {
                                            ui.image((texture.id(), egui::vec2(24.0, 24.0)));
                                        }
                                    }
                                    rune_picker(
                                        ui,
                                        &format!("Secondary rune {}", index + 1),
                                        &mut self.draft.secondary_perks[index],
                                        &options,
                                    );
                                });
                            }
                        } else {
                            ui.label("Select a secondary tree first.");
                        }

                        ui.add_space(8.0);
                        ui.heading("Runeshards");
                        let shard_rows = shard_options(&self.game_data.shards);
                        for index in 0..3 {
                            let icon_path = shard_rows[index]
                                .iter()
                                .find(|rune| rune.id == self.draft.shard_perks[index])
                                .map(|rune| rune.icon_path.clone());
                            ui.horizontal(|ui| {
                                if let Some(path) = icon_path {
                                    if let Some(texture) = self.texture(ui.ctx(), &path) {
                                        ui.image((texture.id(), egui::vec2(24.0, 24.0)));
                                    }
                                }
                                rune_picker(
                                    ui,
                                    ["Offense", "Flex", "Defense"][index],
                                    &mut self.draft.shard_perks[index],
                                    &shard_rows[index],
                                );
                            });
                        }

                        ui.add_space(16.0);
                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui.button("Save runepage").clicked() {
                                self.save_page();
                            }
                            if self.editing_id.is_some() && ui.button("Delete").clicked() {
                                self.delete_page();
                            }
                        });
                        if !self.message.is_empty() {
                            ui.add_space(8.0);
                            ui.label(&self.message);
                        }
                    });
            }
        });
    }
}

fn champion_picker(
    ui: &mut egui::Ui,
    champions: &[Champion],
    selected_id: &mut i32,
    search: &mut String,
) {
    let selected = champions
        .iter()
        .find(|champion| champion.id == *selected_id)
        .map(|champion| champion.name.as_str())
        .unwrap_or("Choose a champion");
    egui::ComboBox::from_id_salt("champion_picker")
        .width(240.0)
        .selected_text(selected)
        .close_behavior(egui::popup::PopupCloseBehavior::CloseOnClickOutside)
        .show_ui(ui, |ui| {
            let search_response = ui.add(
                egui::TextEdit::singleline(search)
                    .id_salt("champion_search")
                    .desired_width(220.0)
                    .hint_text("Search champions"),
            );
            search_response.request_focus();
            ui.separator();
            let query = search.trim().to_lowercase();
            set_dropdown_option_style(ui);
            egui::ScrollArea::vertical()
                .max_height(280.0)
                .show(ui, |ui| {
                    for champion in champions.iter().filter(|champion| {
                        query.is_empty() || champion.name.to_lowercase().contains(&query)
                    }) {
                        let response =
                            ui.selectable_value(selected_id, champion.id, &champion.name);
                        if response.clicked() {
                            search.clear();
                            ui.memory_mut(|memory| memory.close_popup());
                        }
                    }
                });
        });
}

fn set_dropdown_option_style(ui: &mut egui::Ui) {
    let visuals = &mut ui.style_mut().visuals;
    let menu_text = dropdown_option_text_color();
    let control_text = egui::Color32::from_rgb(17, 52, 84);
    let highlight = egui::Color32::from_rgb(137, 199, 242);
    let selected = egui::Color32::from_rgb(96, 168, 224);

    visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.0_f32, menu_text);
    visuals.widgets.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
    visuals.widgets.hovered.bg_fill = highlight;
    visuals.widgets.hovered.weak_bg_fill = highlight;
    visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.0_f32, control_text);
    visuals.widgets.active.bg_fill = selected;
    visuals.widgets.active.weak_bg_fill = selected;
    visuals.widgets.active.fg_stroke = egui::Stroke::new(1.0_f32, control_text);
    visuals.selection.bg_fill = highlight;
}

fn dropdown_option_text_color() -> egui::Color32 {
    egui::Color32::from_rgb(225, 236, 248)
}

fn app_background_color() -> egui::Color32 {
    egui::Color32::from_rgb(12, 16, 36)
}

fn configure_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    let body_text = egui::Color32::from_rgb(225, 236, 248);
    let control_text = egui::Color32::from_rgb(17, 52, 84);
    let light_blue = egui::Color32::from_rgb(104, 178, 232);
    let hover_blue = egui::Color32::from_rgb(137, 199, 242);
    let pressed_blue = egui::Color32::from_rgb(96, 168, 224);
    visuals.panel_fill = app_background_color();
    visuals.window_fill = egui::Color32::from_rgb(17, 24, 50);
    visuals.extreme_bg_color = light_blue;
    visuals.faint_bg_color = egui::Color32::from_rgb(20, 29, 59);
    visuals.hyperlink_color = egui::Color32::from_rgb(255, 136, 0);
    visuals.selection.bg_fill = hover_blue;
    visuals.selection.stroke = egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(255, 136, 0));
    visuals.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0_f32, body_text);
    visuals.widgets.inactive.bg_fill = light_blue;
    visuals.widgets.inactive.weak_bg_fill = light_blue;
    visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.0_f32, control_text);
    visuals.widgets.hovered.bg_fill = hover_blue;
    visuals.widgets.hovered.weak_bg_fill = hover_blue;
    visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.0_f32, control_text);
    visuals.widgets.active.bg_fill = pressed_blue;
    visuals.widgets.active.weak_bg_fill = pressed_blue;
    visuals.widgets.active.fg_stroke = egui::Stroke::new(1.0_f32, control_text);
    visuals.widgets.open.bg_fill = light_blue;
    visuals.widgets.open.weak_bg_fill = light_blue;
    visuals.widgets.open.fg_stroke = egui::Stroke::new(1.0_f32, control_text);
    ctx.set_visuals(visuals);
}

fn record_startup_error(store: &Store, error: String) -> String {
    match append_log(&store.root, &error) {
        Ok(()) => error,
        Err(log_error) => format!("{error}; {log_error}"),
    }
}

fn tree_picker(
    ui: &mut egui::Ui,
    id: &str,
    trees: &[RuneTree],
    selected_id: &mut i32,
    excluded_id: i32,
) -> bool {
    let selected = tree_by_id(trees, *selected_id)
        .map(|tree| tree.name.as_str())
        .unwrap_or("Choose a rune tree");
    let mut changed = false;
    egui::ComboBox::from_id_salt(id)
        .selected_text(selected)
        .show_ui(ui, |ui| {
            set_dropdown_option_style(ui);
            for tree in trees.iter().filter(|tree| tree.id != excluded_id) {
                changed |= ui
                    .selectable_value(selected_id, tree.id, &tree.name)
                    .changed();
            }
        });
    changed
}

fn rune_picker(ui: &mut egui::Ui, label: &str, selected_id: &mut i32, options: &[Rune]) {
    let selected = options
        .iter()
        .find(|rune| rune.id == *selected_id)
        .map(|rune| rune.name.as_str())
        .unwrap_or("Select a rune");
    egui::ComboBox::from_id_salt(label)
        .width(300.0)
        .selected_text(selected)
        .show_ui(ui, |ui| {
            set_dropdown_option_style(ui);
            for rune in options {
                ui.selectable_value(selected_id, rune.id, &rune.name);
            }
        });
}

fn tree_by_id(trees: &[RuneTree], id: i32) -> Option<&RuneTree> {
    trees.iter().find(|tree| tree.id == id)
}

fn shard_options(shards: &[Rune]) -> [Vec<Rune>; 3] {
    let ids = [
        &[5005, 5007, 5008][..],
        &[5002, 5003, 5008, 5010][..],
        &[5001, 5011, 5013][..],
    ];
    std::array::from_fn(|index| {
        ids[index]
            .iter()
            .filter_map(|id| shards.iter().find(|rune| rune.id == *id).cloned())
            .collect()
    })
}

fn new_page() -> RunePage {
    RunePage {
        id: new_id(),
        name: String::new(),
        champion_id: 0,
        roles: Vec::new(),
        primary_tree_id: 0,
        secondary_tree_id: 0,
        primary_perks: vec![0; 4],
        secondary_perks: vec![0; 2],
        shard_perks: [0; 3],
    }
}

fn new_id() -> String {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .to_string()
}

fn auto_launch() -> Result<auto_launch::AutoLaunch, String> {
    let executable = std::env::current_exe()
        .map_err(|error| format!("Could not locate Runesmith executable: {error}"))?;
    let executable = executable
        .to_str()
        .ok_or_else(|| "Runesmith executable path is not valid UTF-8".to_owned())?;
    let mut builder = AutoLaunchBuilder::new();
    builder
        .set_app_name("Runesmith")
        .set_app_path(executable)
        .set_args(&["--background"]);
    builder.build().map_err(|error| error.to_string())
}

fn auto_launch_enabled() -> Result<bool, String> {
    auto_launch()?
        .is_enabled()
        .map_err(|error| error.to_string())
}

fn configure_auto_launch(enabled: bool) -> Result<(), String> {
    let launcher = auto_launch()?;
    if enabled {
        launcher.enable().map_err(|error| error.to_string())
    } else {
        launcher.disable().map_err(|error| error.to_string())
    }
}

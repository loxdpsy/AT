// The helper's window, drawn with egui (a native window, no browser page).
//
// Three tabs: the extension (install or update, browser guides, start at login), offline translation (the engine
// and the language packs), and connections (the browsers the user allowed, see bind.rs). Work that can take a
// while (checking releases, downloading, installing) runs on a background thread and reports back through a channel,
// so the window never freezes. Closing the window hides it; the tray icon brings it back, and Quit stops the helper.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText, ViewportCommand};
use eframe::egui::IconData;
use eframe::icon_data;

use crate::api;
use crate::autostart;
use crate::bind::{self, BindRequest, Shared};
use crate::browsers::{self, Browser};
use crate::engine::{self, Engine};
use crate::i18n::{tr, trf};
use crate::ocr;
use crate::packs::{self, Catalogue, Pack};
use crate::settings::{self, Settings};
use crate::speak;
use crate::store;
use crate::transfer::{self, Transfer};
use crate::tray::{self, Tray, TrayAction};
use crate::voices;

/// The Atlas logo, the same one the extension uses (icons/icon-128.png). The window shows it at the top, and the
/// window and tray icons are made from it.
const LOGO: &[u8] = include_bytes!("../../../icons/icon-128.png");
const BLUE: Color32 = Color32::from_rgb(0x3b, 0x6c, 0xf6);
const RED: Color32 = Color32::from_rgb(0xdc, 0x3e, 0x46);
const GREEN: Color32 = Color32::from_rgb(0x1f, 0x9d, 0x63);
const GREY: Color32 = Color32::from_rgb(0x6b, 0x72, 0x80);
const PAPER: Color32 = Color32::from_rgb(0xf3, 0xf5, 0xf9);
const SIDEBAR: Color32 = Color32::from_rgb(0xff, 0xff, 0xff);
const BORDER: Color32 = Color32::from_rgb(0xe4, 0xe8, 0xf0);
const DARK_PAPER: Color32 = Color32::from_rgb(0x0a, 0x0c, 0x11);
const DARK_CARD: Color32 = Color32::from_rgb(0x13, 0x16, 0x1e);
const DARK_MUTED: Color32 = Color32::from_rgb(0x8d, 0x96, 0xa8);
const DARK_BORDER: Color32 = Color32::from_rgb(0x23, 0x29, 0x35);
const DARK_SIDEBAR: Color32 = Color32::from_rgb(0x0e, 0x11, 0x17);
const DARK_INSET: Color32 = Color32::from_rgb(0x19, 0x1d, 0x26);

/// The filter of the language pack list.
#[derive(Clone, Copy, PartialEq)]
enum PackFilter {
    All,
    Installed,
    NotInstalled,
}

/// The order of the language pack list.
#[derive(Clone, Copy, PartialEq)]
enum PackSort {
    Installed,
    Language,
    Size,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Extension,
    Offline,
    Connections,
    Settings,
    About,
}

/// The helper's web page (GitHub Pages, from the `docs` folder of the repository). The About tab links to it.
pub const WEB_PAGE: &str = "https://loxdpsy.github.io/AT/";
/// The repository, its releases and the third-party notices.
pub const REPOSITORY: &str = "https://github.com/loxdpsy/AT";

/// What the extension folder and the release server say. `installed` is Ok(None) for an empty or new folder.
struct Status {
    latest: Result<String, String>,
    installed: Result<Option<String>, String>,
    /// What is new in the latest release (bullets of its CHANGELOG section).
    notes: Vec<String>,
}

/// Follows the speed of the running transfer, so the progress window can show the time left.
struct Meter {
    progress: Arc<transfer::Progress>,
    at: Instant,
    done: u64,
    /// Bytes a second, smoothed over the last few samples.
    rate: f64,
}

/// Results from background threads.
enum Event {
    Status(Status),
    Catalogue(Result<Catalogue, String>),
    Done { ok: bool, text: String, reload: bool },
}

/// What the user asked for in this frame. They run after the drawing, so the drawing never borrows the helper twice.
enum Action {
    Refresh,
    Install,
    OpenFolder,
    UseDefaultFolder,
    OpenLink(String),
    Autostart(bool),
    SetConnections(usize),
    SetStartWithBrowser(bool),
    InstallEngine,
    InstallPack(usize),
    RemovePack(usize),
    InstallPacks(Vec<usize>),
    /// Installs every read-aloud voice for a language that is not installed yet.
    InstallVoices(String),
    /// Installs the text recognition models (PP-OCRv4).
    InstallOcr,
    InstallOcrs,
    /// Installs the read-aloud runtime (sherpa-onnx) for this computer.
    InstallSpeakRuntime,
    /// Opens the Offline tab with a language's voices ready to confirm (from the welcome page).
    OfferVoices(String),
    RemoveBinding(usize),
    SetupBrowser(String),
    SetupAll,
    FinishWelcome,
    SetExperimental(bool),
    SetTheme(&'static str),
    SetTextSize(&'static str),
    SetAccent(String),
    SetLanguage(String),
    SetKeepInTray(bool),
    ShowSetupAgain,
    OpenDataFolder,
    OpenPacksFolder,
    Quit,
}

pub struct Helper {
    tab: Tab,
    folder: String,
    status: Option<Status>,
    catalogue: Option<Result<Catalogue, String>>,
    catalogue_asked: bool,
    // The packs installed on disk, read once and cleared after each install or removal.
    installed_pairs: Option<HashSet<String>>,
    pack_search: String,
    /// Which packs the list shows: all, installed or not installed.
    pack_filter: PackFilter,
    pack_sort: PackSort,
    /// True for the table view, false for the cards.
    pack_table: bool,
    /// The language chosen in "Install many packs" ("Translate to").
    pack_target: Option<String>,
    /// Packs waiting for the user to confirm a batch install (indices into the catalogue).
    confirm_install: Option<Vec<usize>>,
    /// The read-aloud voices (voices.json), read the first time the Offline tab is shown.
    voices: Option<Result<Vec<voices::Voice>, String>>,
    /// The language chosen in the read-aloud voices card.
    voice_language: Option<String>,
    /// The language whose voices wait for the user to confirm an install.
    confirm_voices: Option<String>,
    /// True when the user has accepted the licence of the voices in that confirmation.
    voice_licence_accepted: bool,
    /// The voices the user has ticked (ids from voices.json), to install together.
    voice_picked: HashSet<String>,
    busy: Option<String>,
    // The progress popup's counters, set while a download or install runs.
    progress: Option<Arc<transfer::Progress>>,
    /// The speed of the running transfer (see Meter).
    meter: Option<Meter>,
    message: Option<(bool, String)>,
    autostart: bool,
    tray: Option<Tray>,
    tray_error: Option<String>,
    api_error: Option<String>,
    bindings: Shared,
    bind_requests: Receiver<BindRequest>,
    /// True when the system language is written right to left: the window then mirrors its layout.
    rtl: bool,
    pending_bind: Option<BindRequest>,
    events_tx: Sender<Event>,
    events: Receiver<Event>,
    logo: egui::TextureHandle,
    quitting: bool,
    /// Browsers found on this computer, with the program that opens each one.
    detected: Vec<Browser>,
    /// True while the first-run question about setting up the browsers is open.
    setup_open: bool,
    settings: Settings,
    applied_look: Option<(bool, String)>,
    /// Kept so the offline service's engine stays alive for the whole run (it is shared with the API thread).
    _engine: Arc<Engine>,
}

/// The seconds left for a transfer going at `rate` bytes a second. None when the size is not known, the transfer is
/// done, or the speed is not measured yet.
fn time_left(done: u64, total: u64, rate: f64) -> Option<u64> {
    if total == 0 || done >= total || rate < 1.0 {
        return None;
    }
    Some(((total - done) as f64 / rate).ceil() as u64)
}

/// Formats a byte count as megabytes for the progress popup.
fn megabytes(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / 1_048_576.0)
}

/// Starts the helper's window, its tray icon, and the offline translation service. When `show_window` is false the
/// helper starts in the tray only.
pub fn run(show_window: bool) -> Result<(), String> {
    let logo = icon_data::from_png_bytes(LOGO).map_err(|e| format!("cannot read the logo: {}", e))?;
    let window_icon = square(&logo, 256);
    let tray_rgba = square(&logo, 64).rgba;

    let engine = Arc::new(Engine::new());
    let bindings = bind::shared();
    let (bind_tx, bind_rx) = mpsc::channel::<BindRequest>();
    let api_error = api::serve(Arc::clone(&engine), Arc::clone(&bindings), bind_tx).err();

    let detected: Vec<Browser> = browsers::detect();
    let saved_settings = settings::load();
    crate::i18n::set_language(&saved_settings.language);
    let setup_open = !saved_settings.welcomed || detected.iter().any(|b| !saved_settings.answered.iter().any(|a| a == &b.id));

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Atlas Helper")
            .with_app_id("atlas-translation-helper")
            .with_inner_size([940.0, 620.0])
            .with_min_inner_size([780.0, 520.0])
            .with_icon(Arc::new(window_icon))
            .with_visible(show_window),
        ..Default::default()
    };

    eframe::run_native(
        "Atlas Helper",
        options,
        Box::new(move |cc| {
            cc.egui_ctx.set_visuals(visuals(false, "blue"));
            cc.egui_ctx.all_styles_mut(|style| {
                style.spacing.item_spacing = egui::vec2(10.0, 9.0);
                style.spacing.button_padding = egui::vec2(14.0, 7.0);
                style.spacing.interact_size.y = 32.0;
                style.text_styles.insert(egui::TextStyle::Heading, egui::FontId::proportional(22.0));
            });
            let texture = cc.egui_ctx.load_texture(
                "atlas-logo",
                egui::ColorImage::from_rgba_unmultiplied([logo.width as usize, logo.height as usize], &logo.rgba),
                egui::TextureOptions::LINEAR,
            );
            let (tray, tray_error) = match tray::create(tray_rgba, 64) {
                Ok(t) => (Some(t), None),
                Err(e) => (None, Some(e)),
            };
            let (events_tx, events) = mpsc::channel();
            // ATLAS_HELPER_START_TAB (extension, offline or connections) picks the tab the window opens on.
            // The screenshot workflow uses it. Normally the window opens on Extension.
            let start_tab = match std::env::var("ATLAS_HELPER_START_TAB").unwrap_or_default().as_str() {
                "offline" => Tab::Offline,
                "connections" => Tab::Connections,
                "settings" => Tab::Settings,
                "about" => Tab::About,
                _ => Tab::Extension,
            };
            let mut helper = Helper {
                tab: start_tab,
                folder: default_folder(),
                status: None,
                catalogue: None,
                catalogue_asked: false,
                installed_pairs: None,
                pack_search: String::new(),
                pack_filter: PackFilter::All,
                pack_sort: PackSort::Installed,
                pack_table: false,
                pack_target: None,
                confirm_install: None,
                voices: None,
                voice_language: None,
                confirm_voices: None,
                voice_licence_accepted: false,
                voice_picked: HashSet::new(),
                busy: None,
                progress: None,
                meter: None,
                message: None,
                autostart: autostart::is_enabled(),
                tray,
                tray_error,
                api_error,
                bindings,
                bind_requests: bind_rx,
                pending_bind: None,
                events_tx,
                events,
                logo: texture,
                rtl: effective_rtl(&saved_settings.language),
                quitting: false,
                detected,
                setup_open,
                settings: saved_settings,
                applied_look: None,
                _engine: engine,
            };
            helper.refresh();
            // Screenshots only: opens the download window with a transfer that moves on its own.
            if std::env::var_os("ATLAS_HELPER_DEMO_PROGRESS").is_some() {
                helper.demo_progress();
            }
            Ok(Box::new(helper) as Box<dyn eframe::App>)
        }),
    )
    .map_err(|e| format!("the helper window could not start: {}", e))
}

impl eframe::App for Helper {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // The look follows the settings: the theme (system, light or dark) and the text size.
        let dark = match self.settings.theme.as_str() {
            "dark" => true,
            "light" => false,
            _ => ctx.system_theme() == Some(egui::Theme::Dark),
        };
        let zoom = if self.settings.text_size == "large" { 1.25 } else { 1.0 };
        let look = (dark, self.settings.accent.clone());
        if self.applied_look.as_ref() != Some(&look) {
            ctx.set_visuals(visuals(dark, &look.1));
            self.applied_look = Some(look);
        }
        if (ctx.zoom_factor() - zoom).abs() > f32::EPSILON {
            ctx.set_zoom_factor(zoom);
        }

        // Tray clicks and menu choices.
        let mut tray_actions = Vec::new();
        if let Some(tray) = &self.tray {
            tray_actions = tray::poll(tray);
        }
        for action in tray_actions {
            match action {
                TrayAction::Show => show(ctx),
                TrayAction::Quit => self.quit(ctx),
            }
        }

        // A close button press hides the window while the tray is there. Without a tray, closing quits.
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting && self.tray.is_some() && self.settings.keep_in_tray {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }

        // A bind request from an extension: bring the window forward and ask the user.
        while let Ok(request) = self.bind_requests.try_recv() {
            if self.pending_bind.is_some() {
                // One question at a time: refuse the newer request so the extension does not wait for nothing.
                let _ = request.reply.send(None);
                continue;
            }
            self.pending_bind = Some(request);
            show(ctx);
        }

        // Background results.
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Status(status) => self.status = Some(status),
                Event::Catalogue(result) => {
                    self.catalogue = Some(result);
                    self.installed_pairs = None;
                }
                Event::Done { ok, text, reload } => {
                    self.busy = None;
                    self.progress = None;
                    self.installed_pairs = None;
                    self.message = Some((ok, text));
                    if reload {
                        self.refresh();
                    }
                }
            }
        }

        // Keep looking at the tray and the channels even while the window is hidden.
        ctx.request_repaint_after(Duration::from_millis(200));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let mut actions: Vec<Action> = Vec::new();
        let dark = ui.visuals().dark_mode;
        // The helper's own update: the newest release is newer than this helper. Set only when there is one.
        let newer_helper: Option<String> = self
            .status
            .as_ref()
            .and_then(|s| s.latest.as_ref().ok())
            .filter(|latest| crate::helper_update_text(latest).is_some())
            .cloned();
        let helper_notes: Vec<String> = self.status.as_ref().map(|s| s.notes.clone()).unwrap_or_default();

        let border = if dark { DARK_BORDER } else { BORDER };
        let accent = ui.visuals().selection.bg_fill;
        // The footer shows the latest release next to the status, like the launcher's "checked" line.
        let latest_text: Option<String> = self
            .status
            .as_ref()
            .and_then(|s| s.latest.as_ref().ok())
            .map(|v| trf!("Latest release: {}", v));

        egui::Panel::top("header")
            .frame(
                egui::Frame::new()
                    .fill(if dark { DARK_SIDEBAR } else { SIDEBAR })
                    .stroke(egui::Stroke::new(1.0, border))
                    .inner_margin(egui::Margin::symmetric(16, 10)),
            )
            .show_inside(ui, |ui| {
                row(ui, self.rtl, |ui| {
                    ui.add(egui::Image::new(&self.logo).fit_to_exact_size(egui::vec2(26.0, 26.0)));
                    ui.add_space(4.0);
                    ui.label(RichText::new("ATLAS").strong().size(15.0));
                    ui.add_space(14.0);
                    for (tab, label) in [
                        (Tab::Extension, tr("Extension")),
                        (Tab::Offline, tr("Offline translation")),
                        (Tab::Connections, tr("Connections")),
                        (Tab::Settings, tr("Settings")),
                        (Tab::About, tr("About")),
                    ] {
                        nav_tab(ui, &mut self.tab, tab, &label);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(egui::Button::new(tr("Quit helper"))).clicked() {
                            actions.push(Action::Quit);
                        }
                        pill(ui, &trf!("Version {}", crate::app_version()), accent);
                    });
                });
                if let Some(latest) = &newer_helper {
                    ui.add_space(6.0);
                    row(ui, self.rtl, |ui| {
                        if let Some(text) = crate::helper_update_text(latest) {
                            ui.label(RichText::new(text).color(RED));
                        }
                        if ui.button(tr("Get the new helper")).clicked() {
                            open_target(&format!("{}/tag/v{}", crate::RELEASES_PAGE, latest));
                        }
                    });
                    // What is new in that release: the bullets of its CHANGELOG section.
                    for note in helper_notes.iter().take(5) {
                        ui.label(RichText::new(format!("- {}", note)).color(muted(ui)).small());
                    }
                }
            });

        egui::Panel::bottom("footer")
            .frame(
                egui::Frame::new()
                    .fill(if dark { DARK_SIDEBAR } else { Color32::WHITE })
                    .stroke(egui::Stroke::new(1.0, border))
                    .inner_margin(egui::Margin::symmetric(16, 8)),
            )
            .show_inside(ui, |ui| {
                row(ui, self.rtl, |ui| {
                    if let Some(label) = &self.busy {
                        ui.spinner();
                        ui.label(label.as_str());
                    } else if let Some((ok, text)) = &self.message {
                        let color = if *ok { GREEN } else { RED };
                        status_dot(ui, color);
                        ui.label(RichText::new(text.as_str()).color(color));
                    } else {
                        let color = muted(ui);
                        status_dot(ui, color);
                        ui.label(RichText::new(tr("Ready.")).color(color));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Some(text) = &latest_text {
                            ui.label(RichText::new(text.as_str()).small().color(muted(ui)));
                        }
                    });
                });
            });

        let idle = self.busy.is_none();
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(if dark { DARK_PAPER } else { PAPER }).inner_margin(egui::Margin::same(18)))
            .show_inside(ui, |ui| {
                let align = if self.rtl { egui::Align::Max } else { egui::Align::Min };
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.with_layout(egui::Layout::top_down(align), |ui| {
                        // One readable column: the text wraps inside it and never runs under the scroll bar.
                        let width = ui.available_width().min(860.0);
                        ui.set_max_width(width);
                        match self.tab {
                            Tab::Extension => self.extension_tab(ui, idle, &mut actions),
                            Tab::Offline => self.offline_tab(ui, idle, &mut actions),
                            Tab::Connections => self.connections_tab(ui, &mut actions),
                            Tab::Settings => self.settings_tab(ui, &mut actions),
                            Tab::About => self.about_tab(ui, &mut actions),
                        }
                    });
                });
            });

        self.bind_dialog(ui.ctx());
        self.setup_dialog(ui.ctx(), &mut actions);
        self.progress_dialog(ui.ctx());
        self.install_confirm_dialog(ui.ctx(), &mut actions);
        self.voice_confirm_dialog(ui.ctx(), &mut actions);

        for action in actions {
            self.perform(action, ui.ctx());
        }
    }
}

impl Helper {
    /// Screenshots only (ATLAS_HELPER_DEMO_PROGRESS): opens the download window with a transfer that moves on its own,
    /// so the window can be seen without a real download.
    fn demo_progress(&mut self) {
        let progress = Arc::new(transfer::Progress::default());
        progress.total.store(131 * 1_048_576, Ordering::Relaxed);
        progress.set_stage("Downloading the offline engine...");
        let feed = Arc::clone(&progress);
        thread::spawn(move || {
            while feed.done.load(Ordering::Relaxed) < feed.total.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(150));
                feed.done.fetch_add(2 * 1_048_576, Ordering::Relaxed);
            }
        });
        self.progress = Some(progress);
    }

    fn extension_tab(&mut self, ui: &mut egui::Ui, idle: bool, actions: &mut Vec<Action>) {
        ui.heading(tr("Atlas Translation extension"));
        ui.label(
            RichText::new(tr("Install or update the extension here. Firefox users get updates from the Add-ons store, so they only need the link below."))
                .color(muted(ui)),
        );
        ui.add_space(14.0);
        let accent = ui.visuals().selection.bg_fill;

        card(ui, |ui| {
            row(ui, self.rtl, |ui| {
                badge(ui, "01", accent);
                ui.label(RichText::new(tr("Folder with the unpacked copy of the extension (Chromium browsers)")).strong());
            });
            ui.add_space(8.0);
            row(ui, self.rtl, |ui| {
                let width = (ui.available_width() - 110.0).max(160.0);
                ui.add(egui::TextEdit::singleline(&mut self.folder).desired_width(width));
                if ui.button(tr("Default")).clicked() {
                    actions.push(Action::UseDefaultFolder);
                }
            });
            ui.add_space(12.0);

            match &self.status {
                None => {
                    ui.label(RichText::new(tr("Checking the latest release...")).color(muted(ui)));
                }
                Some(status) => {
                    let dark = ui.visuals().dark_mode;
                    egui::Frame::new()
                        .fill(if dark { DARK_INSET } else { PAPER })
                        .corner_radius(egui::CornerRadius::same(12))
                        .inner_margin(egui::Margin::same(14))
                        .show(ui, |ui| {
                            let width = ui.available_width();
                            ui.set_width(width);
                            match &status.latest {
                                Ok(v) => ui.label(trf!("Latest release: {}", v)),
                                Err(e) => ui.label(RichText::new(trf!("Latest release: unknown ({})", e)).color(RED)),
                            };
                            match &status.installed {
                                Ok(None) => ui.label(tr("Installed in this folder: nothing yet")),
                                Ok(Some(v)) => ui.label(trf!("Installed in this folder: {}", v)),
                                Err(e) => ui.label(RichText::new(trf!("This folder: {}", e)).color(RED)),
                            };
                            if let (Ok(latest), Ok(installed)) = (&status.latest, &status.installed) {
                                let newer = matches!(installed, Some(v) if crate::is_newer(latest, v));
                                let (text, color) = match installed {
                                    None => (tr("Ready to install."), accent),
                                    Some(_) if newer => (trf!("Please update: version {} is available.", latest), RED),
                                    Some(_) => (tr("You have the latest version."), GREEN),
                                };
                                ui.add_space(8.0);
                                pill(ui, &text, color);
                                if newer && !status.notes.is_empty() {
                                    ui.add_space(6.0);
                                    ui.label(RichText::new(trf!("What is new in {}:", latest)).strong());
                                    for note in &status.notes {
                                        ui.label(format!("•  {}", note));
                                    }
                                }
                            }
                        });
                }
            }

            ui.add_space(14.0);
            let ready = idle && !self.folder.trim().is_empty();
            row(ui, self.rtl, |ui| {
                if primary_button(ui, tr("Install or update"), ready).clicked() {
                    actions.push(Action::Install);
                }
                if ui.add_enabled(idle, egui::Button::new(tr("Check again"))).clicked() {
                    actions.push(Action::Refresh);
                }
                if ui.button(tr("Open folder")).clicked() {
                    actions.push(Action::OpenFolder);
                }
            });
        });

        ui.add_space(20.0);
        ui.label(RichText::new(tr("Browsers")).size(17.0).strong());
        ui.add_space(6.0);
        if self.detected.is_empty() {
            ui.label(RichText::new(tr("No browser was found on this computer. Install one, then open the helper again.")).color(muted(ui)));
        }
        for (index, browser) in self.detected.clone().into_iter().enumerate() {
            let guide = browsers::guide(&browser, &self.folder);
            card(ui, |ui| {
                row(ui, self.rtl, |ui| {
                    badge(ui, &format!("{:02}", index + 2), accent);
                    ui.label(RichText::new(browser.name.as_str()).strong());
                    pill(ui, &tr("Found on this computer"), GREEN);
                });
                egui::CollapsingHeader::new(tr("Steps")).id_salt(browser.id.as_str()).show(ui, |ui| {
                    for (i, step) in guide.steps.iter().enumerate() {
                        ui.label(format!("{}. {}", i + 1, step));
                    }
                    if guide.needs_folder {
                        ui.label(RichText::new(tr("Choose the folder above first.")).color(muted(ui)));
                    }
                    if let Some(link) = &guide.link {
                        if ui.button(trf!("Open the page for {}", guide.name)).clicked() {
                            actions.push(Action::OpenLink(link.clone()));
                        }
                    }
                });
            });
            ui.add_space(8.0);
        }

        if let Some(error) = &self.tray_error {
            ui.add_space(16.0);
            ui.label(RichText::new(trf!("No tray icon: {}. Keep this window open, or start the helper again.", error)).color(RED));
        }
    }

    /// Read-aloud voices: choose a language, see the voices that speak it, and install them all at once.
    /// The read-aloud runtime: the program that speaks the voices. It is one download for the computer, separate from
    /// the voices, and it is checked with SHA-256 like them.
    fn speak_card(&mut self, ui: &mut egui::Ui, idle: bool, actions: &mut Vec<Action>) {
        let root = store::data_dir();
        let ready = speak::runtime_installed(&root);
        card(ui, |ui| {
            ui.label(RichText::new(tr("Read-aloud runtime")).strong());
            ui.label(
                RichText::new(tr("The program that speaks the voices above (sherpa-onnx, Apache-2.0). It is installed once for this computer."))
                    .color(muted(ui))
                    .small(),
            );
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| match speak::RUNTIME {
                None => {
                    ui.label(RichText::new(tr("Not available for this computer.")).color(muted(ui)));
                }
                Some(_) if ready => {
                    ui.label(RichText::new(tr("Installed")).color(GREEN));
                }
                Some(runtime) => {
                    let label = format!("Install (about {:.0} MB)", runtime.bytes as f64 / 1_000_000.0);
                    if ui.add_enabled(idle, egui::Button::new(label)).clicked() {
                        actions.push(Action::InstallSpeakRuntime);
                    }
                }
            });
        });
    }

    /// Text recognition (OCR). The user chooses an engine and installs it. PP-OCRv4 can be installed now; the other
    /// two engines are listed so the choice is clear, and are not available yet.
    fn ocr_card(&mut self, ui: &mut egui::Ui, idle: bool, actions: &mut Vec<Action>) {
        let data = store::data_dir();
        let ready = ocr::installed(&data);
        let ready_ocrs = ocr::ocrs_installed(&data);
        card(ui, |ui| {
            ui.label(RichText::new(tr("Text recognition (OCR)")).strong());
            ui.label(
                RichText::new(tr("Reads the text in scanned pages and pictures on this computer. Choose an engine, then install it. Each download is checked with SHA-256."))
                    .color(muted(ui))
                    .small(),
            );
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("PP-OCRv4").strong());
                ui.label(RichText::new(tr("Chinese and English. Apache-2.0. About 16 MB.")).color(muted(ui)));
                if ready {
                    ui.label(RichText::new(tr("Installed")).color(GREEN));
                } else if ui.add_enabled(idle, egui::Button::new(tr("Install"))).clicked() {
                    actions.push(Action::InstallOcr);
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("ocrs").strong());
                ui.label(RichText::new(tr("English and Latin letters. Models CC BY-SA 4.0. About 12 MB.")).color(muted(ui)));
                if ready_ocrs {
                    ui.label(RichText::new(tr("Installed")).color(GREEN));
                } else if ui.add_enabled(idle, egui::Button::new(tr("Install"))).clicked() {
                    actions.push(Action::InstallOcrs);
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Tesseract").strong());
                ui.label(RichText::new(tr("Many languages. Apache-2.0, needs a native library. Not added yet.")).color(muted(ui)));
                ui.add_enabled(false, egui::Button::new(tr("Coming soon")));
            });
        });
    }

    /// About: the version, the web page, the repository and the licence notices.
    fn about_tab(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.heading(tr("About Atlas Helper"));
        ui.label(RichText::new(format!("{} {}", tr("Version"), env!("CARGO_PKG_VERSION").replace('+', "."))).color(muted(ui)));
        ui.add_space(12.0);
        card(ui, |ui| {
            ui.label(RichText::new(tr("The helper runs offline translation, read-aloud voices and text recognition on this computer, for the Atlas Translation extension.")).color(muted(ui)));
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tr("Web page")).strong());
                ui.label(WEB_PAGE);
                if ui.button(tr("Open the web page")).clicked() {
                    actions.push(Action::OpenLink(WEB_PAGE.to_string()));
                }
            });
            ui.horizontal_wrapped(|ui| {
                if ui.button(tr("Source code on GitHub")).clicked() {
                    actions.push(Action::OpenLink(REPOSITORY.to_string()));
                }
                if ui.button(tr("Releases")).clicked() {
                    actions.push(Action::OpenLink(format!("{}/releases", REPOSITORY)));
                }
                if ui.button(tr("Third-party notices")).clicked() {
                    actions.push(Action::OpenLink(format!("{}/blob/main/NOTICE.md", REPOSITORY)));
                }
            });
            ui.add_space(6.0);
            ui.label(RichText::new(tr("Licence: MPL-2.0 for the helper. The offline models and voices keep their own licences, listed in the notices.")).color(muted(ui)).small());
        });
    }

    fn voices_card(&mut self, ui: &mut egui::Ui, idle: bool) {
        if self.voices.is_none() {
            self.voices = Some(voices::catalogue());
        }
        let list = match &self.voices {
            Some(Ok(list)) => list.clone(),
            Some(Err(e)) => {
                let text = trf!("The read-aloud voices could not be listed: {}", e);
                card(ui, |ui| {
                    ui.label(RichText::new(text).color(RED));
                });
                return;
            }
            None => return,
        };
        let root = store::voices_dir();
        // Every language the voices speak, by name.
        let mut languages: Vec<String> = list.iter().flat_map(|v| v.languages.iter().cloned()).collect();
        languages.sort_by(|a, b| packs::language_name(a).cmp(packs::language_name(b)));
        languages.dedup();
        let chosen: String = self
            .voice_language
            .clone()
            .filter(|c| languages.contains(c))
            .unwrap_or_else(|| "en".to_string());
        let here: Vec<&voices::Voice> = voices::voices_for(&list, &chosen);
        let missing: Vec<&voices::Voice> = here.iter().copied().filter(|v| !voices::is_installed_in(&root, v)).collect();
        let name = packs::language_name(&chosen).to_string();
        let picked_now: usize = missing.iter().filter(|v| self.voice_picked.contains(&v.id)).count();

        card(ui, |ui| {
            ui.label(RichText::new(tr("Read-aloud voices")).strong());
            ui.label(
                RichText::new(tr("Choose a language, tick the voices you want, then install them. Each download is checked with SHA-256 before it is saved."))
                    .color(muted(ui))
                    .small(),
            );
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("Voices for"));
                egui::ComboBox::from_id_salt("voice_language").selected_text(name.clone()).show_ui(ui, |ui| {
                    for code in &languages {
                        let selected = *code == chosen;
                        if ui.selectable_label(selected, packs::language_name(code)).clicked() {
                            self.voice_language = Some(code.clone());
                        }
                    }
                });
                if ui.add_enabled(idle && !missing.is_empty(), egui::Button::new(tr("Select all"))).clicked() {
                    for voice in &missing {
                        self.voice_picked.insert(voice.id.clone());
                    }
                }
                // The recommended choice: every voice for the language, then the same confirmation as a single pick.
                // Each voice can still be unticked by choosing "Install selected" instead.
                let all_label = tr("Install all voices for {} (recommended)").replace("{}", &name);
                if ui.add_enabled(idle && !missing.is_empty(), egui::Button::new(all_label)).clicked() {
                    for voice in &missing {
                        self.voice_picked.insert(voice.id.clone());
                    }
                    self.confirm_voices = Some(chosen.clone());
                    self.voice_licence_accepted = false;
                }
                if ui
                    .add_enabled(
                        idle && picked_now > 0,
                        egui::Button::new(trf!("Install {} selected voice(s) for {}", picked_now, name)),
                    )
                    .clicked()
                {
                    self.confirm_voices = Some(chosen.clone());
                    self.voice_licence_accepted = false;
                }
            });
            ui.add_space(4.0);
            for voice in &here {
                let installed = voices::is_installed_in(&root, voice);
                ui.horizontal_wrapped(|ui| {
                    if installed {
                        ui.label(RichText::new(voice.name.clone()).strong());
                        ui.label(RichText::new(tr("Installed")).color(GREEN));
                    } else {
                        let mut on = self.voice_picked.contains(&voice.id);
                        if ui.add_enabled(idle, egui::Checkbox::new(&mut on, voice.name.clone())).changed() {
                            if on {
                                self.voice_picked.insert(voice.id.clone());
                            } else {
                                self.voice_picked.remove(&voice.id);
                            }
                        }
                    }
                    ui.label(RichText::new(trf!("about {} MB", format!("{:.0}", voice.bytes as f64 / 1_000_000.0))).color(muted(ui)));
                    ui.label(RichText::new(trf!("Licence: {}", voice.licence)).color(muted(ui)));
                });
            }
        });
    }

    /// Asks before the voices of one language are installed. Shows the size, and the licence the user must accept.
    fn voice_confirm_dialog(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let language = match &self.confirm_voices {
            Some(language) => language.clone(),
            None => return,
        };
        let list = match &self.voices {
            Some(Ok(list)) => list.clone(),
            _ => {
                self.confirm_voices = None;
                return;
            }
        };
        let root = store::voices_dir();
        let missing: Vec<voices::Voice> = voices::voices_for(&list, &language)
            .into_iter()
            .filter(|v| !voices::is_installed_in(&root, v) && self.voice_picked.contains(&v.id))
            .cloned()
            .collect();
        let megabytes = missing.iter().map(|v| v.bytes).sum::<u64>() as f64 / 1_000_000.0;
        let needs_licence: Vec<voices::Voice> = missing.iter().filter(|v| v.accept_licence).cloned().collect();
        let name = packs::language_name(&language).to_string();
        let mut open = true;
        let mut decided: Option<bool> = None;
        egui::Window::new(tr("Install these voices?"))
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.label(format!(
                    "{} voice(s) for {}, about {:.0} MB in total. The downloads can take a long time.",
                    missing.len(),
                    name,
                    megabytes
                ));
                for voice in &missing {
                    ui.label(trf!("- {} ({}, about {} MB)", voice.name, voice.licence, format!("{:.0}", voice.bytes as f64 / 1_000_000.0)));
                }
                ui.add_space(8.0);
                for voice in &needs_licence {
                    ui.label(RichText::new(trf!("{} needs you to accept its licence: {}.", voice.name, voice.licence)).color(RED));
                    if ui.button(tr("Read the licence")).clicked() {
                        actions.push(Action::OpenLink(voice.licence_url.clone()));
                    }
                }
                let licence_needed = !needs_licence.is_empty();
                if licence_needed {
                    ui.checkbox(&mut self.voice_licence_accepted, tr("I accept the licence of these voices"));
                }
                ui.label(RichText::new(tr("Each download is checked with SHA-256 before it is saved. You can remove a voice later.")).color(muted(ui)).small());
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let can_install = !missing.is_empty() && (!licence_needed || self.voice_licence_accepted);
                    if ui.add_enabled(can_install, egui::Button::new(tr("Install"))).clicked() {
                        decided = Some(true);
                    }
                    if ui.button(tr("Cancel")).clicked() {
                        decided = Some(false);
                    }
                });
            });
        match decided {
            Some(true) => {
                self.confirm_voices = None;
                self.voice_licence_accepted = false;
                actions.push(Action::InstallVoices(language));
            }
            Some(false) => {
                self.confirm_voices = None;
                self.voice_licence_accepted = false;
            }
            None if !open => {
                self.confirm_voices = None;
                self.voice_licence_accepted = false;
            }
            None => {}
        }
    }

    fn offline_tab(&mut self, ui: &mut egui::Ui, idle: bool, actions: &mut Vec<Action>) {
        ui.heading(tr("Offline translation"));
        ui.label(RichText::new(tr("Translation that runs on this computer. Each language pair is a pack that you install here.")).color(muted(ui)));
        ui.add_space(12.0);

        card(ui, |ui| {
            if let Some(error) = &self.api_error {
                ui.label(RichText::new(trf!("The offline service is not running: {}", error)).color(RED));
            } else {
                ui.label(RichText::new(tr("The offline service runs on this computer (127.0.0.1:47632).")).color(GREEN));
            }
            ui.add_space(6.0);

            let engine_path = engine::find_binary();
            match &engine_path {
                Some(path) => ui.label(trf!("Engine: installed ({})", path.display())),
                None => ui.label(RichText::new(tr("Engine: not installed")).color(RED)),
            };
            if engine_path.is_none() && ui.add_enabled(idle, egui::Button::new(tr("Install the engine"))).clicked() {
                actions.push(Action::InstallEngine);
            }
            ui.add_space(6.0);
            ui.label(RichText::new(trf!("Data folder: {}", store::data_dir().display())).color(muted(ui)));
        });

        self.voices_card(ui, idle);
        ui.add_space(14.0);
        self.ocr_card(ui, idle, actions);
        ui.add_space(14.0);
        self.speak_card(ui, idle, actions);
        ui.add_space(14.0);
        ui.heading(tr("Language packs"));
        if !self.catalogue_asked {
            self.catalogue_asked = true;
            self.load_catalogue();
        }
        let root = store::packs_dir();
        if self.installed_pairs.is_none() {
            if let Some(Ok(catalogue)) = &self.catalogue {
                self.installed_pairs = Some(installed_pairs(&root, catalogue));
            }
        }
        let mut retry = false;
        match &self.catalogue {
            None => {
                ui.label(RichText::new(tr("Loading the list of packs...")).color(muted(ui)));
            }
            Some(Err(e)) => {
                ui.label(RichText::new(trf!("The packs could not be listed: {}", e)).color(RED));
                if ui.add_enabled(idle, egui::Button::new(tr("Try again"))).clicked() {
                    retry = true;
                }
            }
            Some(Ok(catalogue)) => {
                let installed = self.installed_pairs.clone().unwrap_or_default();
                let installed_packs: Vec<&Pack> = catalogue.packs.iter().filter(|p| installed.contains(&p.pair)).collect();
                let installed_mb = installed_packs.iter().map(|p| p.bytes as f64).sum::<f64>() / 1_000_000.0;
                card(ui, |ui| {
                    ui.label(RichText::new(trf!("Installed now: {} pack(s), about {} MB", installed_packs.len(), format!("{:.0}", installed_mb))).strong());
                    ui.label(RichText::new(trf!("Each pack is about 37 MB. {} packs are available.", catalogue.packs.len())).color(muted(ui)));
                    ui.label(RichText::new(trf!("Folder: {}", root.display())).color(muted(ui)));
                    if ui.button(tr("Open the packs folder")).clicked() {
                        actions.push(Action::OpenPacksFolder);
                    }
                });
                ui.add_space(10.0);

                // Install many packs: every pack into one language ("Translate to French"), or every pack at once.
                let mut targets: Vec<String> = catalogue.packs.iter().map(|p| p.to.clone()).collect();
                targets.sort_by(|a, b| packs::language_name(a).cmp(packs::language_name(b)));
                targets.dedup();
                let not_installed: Vec<usize> = (0..catalogue.packs.len()).filter(|&i| !installed.contains(&catalogue.packs[i].pair)).collect();
                let target = self.pack_target.clone();
                let for_target: Vec<usize> = match &target {
                    Some(code) => not_installed.iter().copied().filter(|&i| &catalogue.packs[i].to == code).collect(),
                    None => Vec::new(),
                };
                let target_name = target.as_deref().map(packs::language_name).unwrap_or("a language").to_string();
                ui.add_space(8.0);
                card(ui, |ui| {
                    ui.label(RichText::new(tr("Install many packs")).strong());
                    ui.label(RichText::new(tr("Choose a language to translate to, then install all of its packs at once. Each pack is checked before it is saved.")).color(muted(ui)).small());
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(tr("Translate to"));
                        let current_name = target.as_deref().map(packs::language_name).unwrap_or("Choose a language");
                        egui::ComboBox::from_id_salt("pack_target").selected_text(current_name).show_ui(ui, |ui| {
                            for code in &targets {
                                let selected = target.as_deref() == Some(code.as_str());
                                if ui.selectable_label(selected, packs::language_name(code)).clicked() {
                                    self.pack_target = Some(code.clone());
                                }
                            }
                        });
                        if ui.add_enabled(idle && !for_target.is_empty(), egui::Button::new(trf!("Install all to {}", target_name))).clicked() {
                            self.confirm_install = Some(for_target.clone());
                        }
                        let packs_label = tr("Install all packs (recommended)");
                        if ui.add_enabled(idle && !not_installed.is_empty(), egui::Button::new(packs_label)).clicked() {
                            self.confirm_install = Some(not_installed.clone());
                        }
                    });
                });
                ui.add_space(10.0);

                // The list: a filter (all, installed, not installed), a search, a sort order and a view (table or cards).
                let search = self.pack_search.clone();
                let filter = self.pack_filter;
                let sort = self.pack_sort;
                let table = self.pack_table;
                let accent = ui.visuals().selection.bg_fill;
                let total = catalogue.packs.len();
                let installed_count = installed_packs.len();
                ui.horizontal_wrapped(|ui| {
                    segment(ui, &mut self.pack_filter, PackFilter::All, &format!("{} {}", tr("All"), total));
                    segment(ui, &mut self.pack_filter, PackFilter::Installed, &format!("{} {}", tr("Installed"), installed_count));
                    segment(ui, &mut self.pack_filter, PackFilter::NotInstalled, &format!("{} {}", tr("Not installed"), total - installed_count));
                });
                ui.horizontal_wrapped(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.pack_search)
                            .hint_text("Search a language, for example German or de")
                            .desired_width(300.0),
                    );
                    ui.label(RichText::new(tr("Sort by")).color(muted(ui)).small());
                    egui::ComboBox::from_id_salt("pack_sort").selected_text(sort_label(sort)).show_ui(ui, |ui| {
                        for (value, label) in [(PackSort::Installed, tr("Installed first")), (PackSort::Language, tr("Language")), (PackSort::Size, tr("Size"))] {
                            if ui.selectable_label(sort == value, label).clicked() {
                                self.pack_sort = value;
                            }
                        }
                    });
                    segment(ui, &mut self.pack_table, false, &tr("Cards"));
                    segment(ui, &mut self.pack_table, true, &tr("Table"));
                });
                let mut shown: Vec<usize> = (0..catalogue.packs.len())
                    .filter(|&i| {
                        let pack = &catalogue.packs[i];
                        let is_installed = installed.contains(&pack.pair);
                        packs::matches(pack, &search)
                            && match filter {
                                PackFilter::All => true,
                                PackFilter::Installed => is_installed,
                                PackFilter::NotInstalled => !is_installed,
                            }
                    })
                    .collect();
                shown.sort_by(|&a, &b| {
                    let (pa, pb) = (&catalogue.packs[a], &catalogue.packs[b]);
                    let by_name = || {
                        packs::language_name(&pa.from)
                            .cmp(packs::language_name(&pb.from))
                            .then_with(|| packs::language_name(&pa.to).cmp(packs::language_name(&pb.to)))
                    };
                    match sort {
                        PackSort::Installed => installed.contains(&pb.pair).cmp(&installed.contains(&pa.pair)).then_with(by_name),
                        PackSort::Language => by_name(),
                        PackSort::Size => pa.bytes.cmp(&pb.bytes).then_with(by_name),
                    }
                });
                ui.add_space(4.0);
                ui.label(RichText::new(trf!("Showing {} of {} packs.", shown.len(), total)).color(muted(ui)));
                if shown.is_empty() {
                    ui.label(RichText::new(trf!("No language matches \"{}\".", self.pack_search.trim())).color(muted(ui)));
                }
                ui.add_space(4.0);
                if table {
                    card(ui, |ui| {
                        egui::Grid::new("language_packs")
                            .num_columns(3)
                            .striped(true)
                            .spacing([18.0, 8.0])
                            .min_col_width(170.0)
                            .show(ui, |ui| {
                                ui.label(RichText::new(tr("Language")).color(muted(ui)).small());
                                ui.label(RichText::new(tr("Size")).color(muted(ui)).small());
                                ui.label(RichText::new(tr("Status")).color(muted(ui)).small());
                                ui.end_row();
                                for &index in &shown {
                                    let pack = &catalogue.packs[index];
                                    let is_installed = installed.contains(&pack.pair);
                                    ui.vertical(|ui| {
                                        ui.label(RichText::new(format!("{} to {}", packs::language_name(&pack.from), packs::language_name(&pack.to))).strong());
                                        ui.label(RichText::new(format!("{} to {}", pack.from, pack.to)).color(muted(ui)).small());
                                    });
                                    ui.label(RichText::new(size_text(pack)).color(muted(ui)));
                                    ui.horizontal(|ui| {
                                        if is_installed {
                                            ui.label(RichText::new(tr("installed")).color(GREEN));
                                            if ui.add_enabled(idle, egui::Button::new(tr("Remove"))).clicked() {
                                                actions.push(Action::RemovePack(index));
                                            }
                                        } else if ui.add_enabled(idle, egui::Button::new(tr("Install"))).clicked() {
                                            actions.push(Action::InstallPack(index));
                                        }
                                    });
                                    ui.end_row();
                                }
                            });
                    });
                } else {
                    // Cards: two columns, each pack in its own card with its number, as in the launcher's grid.
                    ui.columns(2, |cols| {
                        for (n, &index) in shown.iter().enumerate() {
                            let pack = &catalogue.packs[index];
                            let is_installed = installed.contains(&pack.pair);
                            let col = &mut cols[n % 2];
                            card(col, |ui| {
                                row(ui, self.rtl, |ui| {
                                    badge(ui, &format!("{:02}", n + 1), accent);
                                    ui.label(RichText::new(format!("{} to {}", packs::language_name(&pack.from), packs::language_name(&pack.to))).strong());
                                });
                                ui.label(RichText::new(format!("{} to {} \u{b7} {}", pack.from, pack.to, size_text(pack))).color(muted(ui)).small());
                                ui.add_space(8.0);
                                row(ui, self.rtl, |ui| {
                                    if is_installed {
                                        pill(ui, &tr("installed"), GREEN);
                                        if ui.add_enabled(idle, egui::Button::new(tr("Remove"))).clicked() {
                                            actions.push(Action::RemovePack(index));
                                        }
                                    } else if ui.add_enabled(idle, egui::Button::new(tr("Install"))).clicked() {
                                        actions.push(Action::InstallPack(index));
                                    }
                                });
                            });
                            col.add_space(8.0);
                        }
                    });
                }
            }
        }
        if retry {
            self.catalogue_asked = false;
            self.catalogue = None;
        }
    }

    /// Asks before a batch install. The packs are large, so the total size is shown first.
    fn install_confirm_dialog(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let indices = match &self.confirm_install {
            Some(list) => list.clone(),
            None => return,
        };
        let (count, megabytes) = match &self.catalogue {
            Some(Ok(c)) => {
                let bytes: u64 = indices.iter().filter_map(|&i| c.packs.get(i)).map(|p| p.bytes).sum();
                (indices.len(), bytes as f64 / 1_000_000.0)
            }
            _ => (indices.len(), 0.0),
        };
        let mut open = true;
        let mut decided: Option<bool> = None;
        egui::Window::new(tr("Install these packs?"))
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.label(trf!("{} pack(s), about {} MB in total. The downloads can take a long time.", count, format!("{:.0}", megabytes)));
                ui.label(RichText::new(tr("Each pack is checked with SHA-256 before it is saved. You can remove any pack later.")).color(muted(ui)).small());
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(tr("Install")).clicked() {
                        decided = Some(true);
                    }
                    if ui.button(tr("Cancel")).clicked() {
                        decided = Some(false);
                    }
                });
            });
        match decided {
            Some(true) => {
                self.confirm_install = None;
                actions.push(Action::InstallPacks(indices));
            }
            Some(false) => self.confirm_install = None,
            None if !open => self.confirm_install = None,
            None => {}
        }
    }

    fn connections_tab(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.heading(tr("Connections"));
        ui.label(RichText::new(tr("Browsers that the helper allowed to use the offline service. Remove one to stop it.")).color(muted(ui)));
        ui.add_space(12.0);
        let items = match self.bindings.lock() {
            Ok(b) => b.items.clone(),
            Err(p) => p.into_inner().items.clone(),
        };
        card(ui, |ui| {
            if items.is_empty() {
                ui.label(RichText::new(tr("No browser is connected yet. Open the Atlas Translation settings in the browser and choose Bind.")).color(muted(ui)));
            }
            for (index, binding) in items.iter().enumerate() {
                row(ui, self.rtl, |ui| {
                    ui.label(RichText::new(&binding.name).strong());
                    if ui.button(tr("Remove")).clicked() {
                        actions.push(Action::RemoveBinding(index));
                    }
                });
            }
        });
    }

    /// The popup for a download or an install: the current step, the size so far, and a Cancel button.
    fn progress_dialog(&mut self, ctx: &egui::Context) {
        let progress = match &self.progress {
            Some(p) => Arc::clone(p),
            None => return,
        };
        let done = progress.done.load(Ordering::Relaxed);
        let total = progress.total.load(Ordering::Relaxed);
        let stage = progress.stage();

        // The speed is measured over half-second samples and smoothed, so the time left does not jump about.
        let now = Instant::now();
        if self.meter.as_ref().map_or(true, |m| !Arc::ptr_eq(&m.progress, &progress)) {
            self.meter = Some(Meter { progress: Arc::clone(&progress), at: now, done, rate: 0.0 });
        }
        let Some(meter) = self.meter.as_mut() else {
            return;
        };
        let elapsed = now.duration_since(meter.at).as_secs_f64();
        if elapsed >= 0.5 {
            let sample = done.saturating_sub(meter.done) as f64 / elapsed;
            meter.rate = if meter.rate <= 0.0 { sample } else { meter.rate * 0.6 + sample * 0.4 };
            meter.at = now;
            meter.done = done;
        }
        let rate = meter.rate;

        let fraction = if total > 0 { (done as f32 / total as f32).clamp(0.0, 1.0) } else { 0.0 };
        let mut parts: Vec<String> = Vec::new();
        if rate >= 1.0 {
            parts.push(format!("{:.1} MB/s", rate / 1_048_576.0));
        }
        match time_left(done, total, rate) {
            Some(secs) if secs < 60 => parts.push(trf!("About {} seconds left", secs)),
            Some(secs) => parts.push(trf!("About {} minutes left", secs.div_ceil(60))),
            None if rate < 1.0 => parts.push(tr("Starting...")),
            None => {}
        }
        let line = parts.join("  \u{b7}  ");
        let mut cancel = false;
        egui::Window::new(tr("Atlas Helper is working"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.set_min_width(400.0);
                let accent = ui.visuals().selection.bg_fill;
                ui.label(RichText::new(stage.as_str()).size(17.0).strong());
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if total > 0 {
                        ui.label(RichText::new(format!("{:.0}%", fraction * 100.0)).size(32.0).strong().color(accent));
                    } else {
                        ui.spinner();
                    }
                    ui.vertical(|ui| {
                        if total > 0 {
                            ui.label(RichText::new(trf!("{} of {} MB", megabytes(done), megabytes(total))).strong());
                        }
                        if !line.is_empty() {
                            ui.label(RichText::new(line.as_str()).color(muted(ui)).small());
                        }
                    });
                });
                ui.add_space(12.0);
                let bar = if total > 0 {
                    egui::ProgressBar::new(fraction)
                } else {
                    egui::ProgressBar::new(0.0).animate(true)
                };
                ui.add(bar.fill(accent).corner_radius(egui::CornerRadius::same(8)).desired_width(400.0));
                ui.add_space(10.0);
                ui.label(
                    RichText::new(tr("This window closes when the step finishes. Nothing is installed until the file checks out."))
                        .color(muted(ui))
                        .small(),
                );
                ui.add_space(8.0);
                if ui.button(tr("Cancel")).clicked() {
                    cancel = true;
                }
            });
        if cancel {
            progress.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// The question shown when an extension asks to bind. Allow gives it a token; Deny (or closing) refuses it.
    fn bind_dialog(&mut self, ctx: &egui::Context) {
        let (name, origin) = match &self.pending_bind {
            Some(request) => (request.name.clone(), request.origin.clone()),
            None => return,
        };
        let mut answer: Option<bool> = None;
        egui::Window::new(tr("Bind a browser"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.label(RichText::new(trf!("\"{}\" wants to use the offline translation.", name)).size(16.0).strong());
                ui.label(tr("Allow it only if you use Atlas Translation in that browser. You can remove it later under Connections."));
                ui.add_space(6.0);
                ui.label(RichText::new(trf!("Requested from: {}", origin)).color(muted(ui)).small());
                ui.add_space(10.0);
                row(ui, self.rtl, |ui| {
                    if ui.button(tr("Allow")).clicked() {
                        answer = Some(true);
                    }
                    if ui.button(tr("Deny")).clicked() {
                        answer = Some(false);
                    }
                });
            });
        if let Some(allow) = answer {
            if let Some(request) = self.pending_bind.take() {
                if allow {
                    // Lets the browser start the helper with itself (native messaging). Failing here does not stop the binding.
                    let _ = crate::native_host::register_origin(&request.origin);
                }
                let token = if allow {
                    match self.bindings.lock() {
                        Ok(mut b) => b.add(&request.name).ok(),
                        Err(p) => p.into_inner().add(&request.name).ok(),
                    }
                } else {
                    None
                };
                let granted = token.is_some();
                let _ = request.reply.send(token);
                self.message = Some(if granted {
                    (true, trf!("{} is now bound to the offline service.", request.name))
                } else {
                    (false, trf!("{} was not bound.", request.name))
                });
            }
        }
    }

    /// The welcome window: first run, and again from Settings. It shows the update state, the browsers found on this
    /// computer, and the steps for each (from `browsers::guide`). It closes only with Done. Chromium browsers do not
    /// allow a silent install of an extension from outside their store, so the user always chooses Load unpacked.
    fn setup_dialog(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        if !self.setup_open || self.settings.welcomed {
            return;
        }
        let pending: Vec<Browser> = self
            .detected
            .iter()
            .filter(|b| !self.settings.answered.iter().any(|a| a == &b.id))
            .cloned()
            .collect();
        let rtl = self.rtl;
        let folder = self.folder.trim().to_string();
        let update = self.update_line();
        egui::Window::new(tr("Welcome to Atlas Helper"))
            .collapsible(false)
            .resizable(false)
            .default_width(440.0)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.label(RichText::new(tr("Welcome to Atlas Helper")).size(16.0).strong());
                ui.label(RichText::new(trf!("Helper version {}.", crate::app_version())).color(muted(ui)));
                if let Some((newer, text)) = &update {
                    ui.label(RichText::new(text.as_str()).color(if *newer { RED } else { ui.visuals().hyperlink_color }));
                }
                ui.add_space(6.0);
                ui.label(tr("The helper runs offline translation on this computer. Text is not sent to a web service."));
                ui.add_space(6.0);
                if pending.is_empty() {
                    ui.label(tr("No browser was found that Atlas Translation is not set up in yet."));
                } else {
                    ui.label(RichText::new(tr("Install Atlas Translation in these browsers?")).strong());
                    ui.label(
                        RichText::new(
                            "Chrome, Edge and other Chromium browsers do not let an app install an extension by itself. \
                             The helper copies the extension to a folder and opens the browser's extensions page. \
                             There you choose Load unpacked.",
                        )
                        .color(muted(ui))
                        .small(),
                    );
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical().max_height(260.0).auto_shrink([false, true]).show(ui, |ui| {
                        let accent = ui.visuals().selection.bg_fill;
                        for browser in &pending {
                            card(ui, |ui| {
                                row(ui, rtl, |ui| {
                                    ui.label(RichText::new(browser.name.as_str()).strong());
                                    let install = egui::Button::new(RichText::new(tr("Install here")).color(Color32::WHITE)).fill(accent);
                                    if ui.add(install).clicked() {
                                        actions.push(Action::SetupBrowser(browser.id.clone()));
                                    }
                                });
                                let guide = browsers::guide(browser, &folder);
                                egui::CollapsingHeader::new(tr("Steps")).id_salt(browser.id.as_str()).show(ui, |ui| {
                                    for (i, step) in guide.steps.iter().enumerate() {
                                        ui.label(RichText::new(format!("{}. {}", i + 1, step)).color(muted(ui)).small());
                                    }
                                });
                            });
                            ui.add_space(6.0);
                        }
                    });
                    if pending.len() > 1 && ui.button(tr("Install in all of them")).clicked() {
                        actions.push(Action::SetupAll);
                    }
                }
                ui.add_space(8.0);
                ui.label(RichText::new(tr("Read-aloud voices (optional)")).strong());
                ui.label(
                    RichText::new(tr("The English voices are large, several hundred MB, so they are not part of this install. Install them now, or later from the Offline tab. The confirmation shows the exact size first."))
                        .color(muted(ui))
                        .small(),
                );
                if ui.button(tr("Show the English voices")).clicked() {
                    actions.push(Action::OfferVoices("en".to_string()));
                }
                ui.add_space(8.0);
                if ui.button(tr("Done")).clicked() {
                    actions.push(Action::FinishWelcome);
                }
            });
    }

    /// The update state shown on the welcome page: the latest release against the copy in this folder.
    fn update_line(&self) -> Option<(bool, String)> {
        let status = self.status.as_ref()?;
        let latest = status.latest.as_ref().ok()?;
        match &status.installed {
            Ok(None) => Some((false, trf!("Atlas Translation {} is available. It is not in this folder yet.", latest))),
            Ok(Some(installed)) if crate::is_newer(latest, installed) => Some((
                true,
                trf!("Please update: Atlas Translation {} is available. Use Install or update in the Extension tab.", latest),
            )),
            Ok(Some(_)) => Some((false, tr("You have the latest Atlas Translation."))),
            Err(_) => None,
        }
    }

    /// Sets one browser up. Firefox opens its add-on page. A Chromium browser gets the unpacked copy in the folder
    /// (when the folder is still empty) and opens its extensions page, where the user chooses Load unpacked.
    fn setup_browser(&mut self, id: String) {
        self.setup_one(&id, true);
    }

    /// Sets every browser still pending up. The unpacked copy is made once, for the first Chromium browser.
    fn setup_all(&mut self) {
        let ids: Vec<String> = self
            .detected
            .iter()
            .filter(|b| !self.settings.answered.iter().any(|a| a == &b.id))
            .map(|b| b.id.clone())
            .collect();
        let mut copy_next = true;
        for id in ids {
            let chromium = self.detected.iter().any(|b| b.id == id && b.kind == browsers::Kind::Chromium);
            self.setup_one(&id, copy_next && chromium);
            if chromium {
                copy_next = false;
            }
        }
    }

    fn setup_one(&mut self, id: &str, copy: bool) {
        let Some(browser) = self.detected.iter().find(|b| b.id == id).cloned() else {
            return;
        };
        self.remember_answer(id);
        match browser.kind {
            browsers::Kind::Firefox => {
                let text = if open_target(browsers::FIREFOX_STORE_URL) {
                    (true, tr("Firefox opened the Atlas Translation add-on page. Click Add to Firefox there."))
                } else {
                    (false, tr("The Firefox add-on page could not be opened."))
                };
                self.message = Some(text);
            }
            browsers::Kind::Chromium => {
                let folder = self.folder.trim().to_string();
                let needs_copy = matches!(self.status.as_ref().map(|s| &s.installed), Some(Ok(None)) | None);
                if copy && needs_copy && !folder.is_empty() {
                    self.start_download("Installing the extension into the folder...", move |transfer| match install_into_folder(&folder, &transfer) {
                        Ok(text) => Event::Done { ok: true, text, reload: true },
                        Err(text) => Event::Done { ok: false, text, reload: false },
                    });
                }
                let text = if browsers::open_in_browser(&browser.program, browser.extensions_url()) {
                    (true, trf!("Opened {}. Turn on Developer mode, choose Load unpacked, and pick {}.", browser.name, self.folder.trim()))
                } else {
                    (false, trf!("{} could not be opened. Open its extensions page by hand.", browser.name))
                };
                self.message = Some(text);
            }
        }
    }

    /// Records that the user answered the setup question for a browser, and saves that.
    fn remember_answer(&mut self, id: &str) {
        if !self.settings.answered.iter().any(|a| a == id) {
            self.settings.answered.push(id.to_string());
        }
        self.save_settings();
    }

    fn save_settings(&mut self) {
        if let Err(e) = settings::save(&self.settings) {
            self.message = Some((false, e));
        }
    }

    fn settings_tab(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.heading(tr("Settings"));
        ui.label(RichText::new(tr("How the helper behaves. Experimental options may change or break.")).color(muted(ui)));
        ui.add_space(12.0);

        card(ui, |ui| {
            ui.label(RichText::new(tr("Look")).strong());
            ui.label(tr("Theme"));
            row(ui, self.rtl, |ui| {
                let current = self.settings.theme.clone();
                for (value, label) in [("system", "Follow the system"), ("light", "Light"), ("dark", "Dark")] {
                    if ui.selectable_label(current == value, label).clicked() && current != value {
                        actions.push(Action::SetTheme(value));
                    }
                }
            });
            ui.add_space(6.0);
            ui.label(tr("Colour"));
            let current_accent = self.settings.accent.clone();
            let mut picked_accent: Option<&str> = None;
            egui::ComboBox::from_id_salt("accent").selected_text(accent_label(&current_accent)).show_ui(ui, |ui| {
                for &(value, label) in ACCENTS {
                    if ui.selectable_label(current_accent == value, label).clicked() {
                        picked_accent = Some(value);
                    }
                }
            });
            if let Some(value) = picked_accent {
                if value != current_accent {
                    actions.push(Action::SetAccent(value.to_string()));
                }
            }
            ui.add_space(6.0);
            ui.label(tr("Language"));
            let current_language = self.settings.language.clone();
            let mut picked_language: Option<&str> = None;
            egui::ComboBox::from_id_salt("language").selected_text(language_label(&current_language)).show_ui(ui, |ui| {
                for &(code, label) in LANGUAGES {
                    if ui.selectable_label(current_language == code, label).clicked() {
                        picked_language = Some(code);
                    }
                }
            });
            if let Some(code) = picked_language {
                if code != current_language {
                    actions.push(Action::SetLanguage(code.to_string()));
                }
            }
            ui.label(RichText::new(tr("The layout follows the language (right to left for Arabic, Hebrew, Persian and Urdu). The helper's text stays English until it is translated.")).color(muted(ui)));
            ui.add_space(6.0);
            ui.label(tr("Text size"));
            row(ui, self.rtl, |ui| {
                let current = self.settings.text_size.clone();
                for (value, label) in [("normal", "Normal"), ("large", "Large")] {
                    if ui.selectable_label(current == value, label).clicked() && current != value {
                        actions.push(Action::SetTextSize(value));
                    }
                }
            });
        });
        ui.add_space(12.0);

        card(ui, |ui| {
            ui.label(RichText::new(tr("Window and tray")).strong());
            let mut keep = self.settings.keep_in_tray;
            if ui.checkbox(&mut keep, tr("Closing the window keeps the helper in the tray")).changed() {
                actions.push(Action::SetKeepInTray(keep));
            }
            ui.label(RichText::new(tr("Off means closing the window quits the helper.")).color(muted(ui)));
            ui.add_space(6.0);
            if cfg!(windows) {
                // Windows keeps this list: the installer makes the Startup shortcut, and Windows Settings changes it.
                let state = if self.autostart { "On: the helper starts when you sign in." } else { "Off: the helper does not start when you sign in." };
                ui.label(state);
                ui.label(RichText::new(tr("To change it, open Windows Settings, under Apps, then Startup.")).color(muted(ui)));
                if ui.button(tr("Open Windows startup settings")).clicked() {
                    actions.push(Action::OpenLink("ms-settings:startupapps".to_string()));
                }
            } else {
                let mut on = self.autostart;
                if ui.checkbox(&mut on, tr("Start the helper when I sign in")).changed() {
                    actions.push(Action::Autostart(on));
                }
            }
            ui.label(RichText::new(tr("It starts minimised to the tray, so it never opens a window by itself.")).color(muted(ui)));
            ui.add_space(6.0);
            let mut with_browser = self.settings.start_with_browser;
            if ui.checkbox(&mut with_browser, tr("Start the helper when the browser starts")).changed() {
                actions.push(Action::SetStartWithBrowser(with_browser));
            }
            ui.label(
                RichText::new(tr("The browser starts the helper in the tray. It works only once this browser is connected to the helper (Options, Services, Offline)."))
                    .color(muted(ui)),
            );
        });
        ui.add_space(12.0);

        card(ui, |ui| {
            ui.label(RichText::new(tr("Downloads")).strong());
            let mut connections = self.settings.download_connections;
            if ui.add(egui::Slider::new(&mut connections, transfer::MIN_CONNECTIONS..=transfer::MAX_CONNECTIONS).text("Connections at once")).changed() {
                actions.push(Action::SetConnections(connections));
            }
            ui.label(
                RichText::new(tr("Each file is split into parts that download together, which is faster on most connections. Use 1 on a slow or metered connection."))
                    .color(muted(ui)),
            );
        });
        ui.add_space(12.0);

        let mut experimental = self.settings.experimental;
        card(ui, |ui| {
            ui.label(RichText::new(tr("Experimental")).strong());
            if ui.checkbox(&mut experimental, tr("Show experimental options and developer tools")).changed() {
                actions.push(Action::SetExperimental(experimental));
            }
            ui.label(RichText::new(tr("Off by default. Nothing here is needed to translate.")).color(muted(ui)));
        });

        if self.settings.experimental {
            ui.add_space(12.0);
            card(ui, |ui| {
                ui.label(RichText::new(tr("Developer")).strong());
                ui.label(trf!("Data folder: {}", store::data_dir().display()));
                ui.label(trf!("Packs folder: {}", store::packs_dir().display()));
                ui.label(trf!("Offline service address: 127.0.0.1:{}", api::PORT));
                ui.label(trf!("Helper version: {}", crate::app_version()));
                row(ui, self.rtl, |ui| {
                    if ui.button(tr("Open the data folder")).clicked() {
                        actions.push(Action::OpenDataFolder);
                    }
                    if ui.button(tr("Show the browser setup again")).clicked() {
                        actions.push(Action::ShowSetupAgain);
                    }
                });
            });
        }
    }

    fn perform(&mut self, action: Action, ctx: &egui::Context) {
        match action {
            Action::Refresh => self.refresh(),
            Action::UseDefaultFolder => self.folder = default_folder(),
            Action::OpenFolder => {
                let folder = self.folder.trim().to_string();
                match self.status.as_ref().map(|s| &s.installed) {
                    Some(Ok(Some(_))) => {
                        if !open_target(&folder) {
                            self.message = Some((false, "The folder could not be opened.".into()));
                        }
                    }
                    _ => self.message = Some((false, "Install the extension in this folder first.".into())),
                }
            }
            Action::OpenLink(url) => {
                if !open_target(&url) {
                    self.message = Some((false, "The page could not be opened in a browser.".into()));
                }
            }
            Action::Install => {
                let folder = self.folder.trim().to_string();
                self.start_download("Installing the extension...", move |transfer| match install_into_folder(&folder, &transfer) {
                    Ok(text) => Event::Done { ok: true, text, reload: true },
                    Err(text) => Event::Done { ok: false, text, reload: false },
                });
            }
            Action::Autostart(on) => {
                self.autostart = on;
                let event = match autostart::set_enabled(on) {
                    Ok(()) => Event::Done {
                        ok: true,
                        text: if on { tr("The helper starts when you sign in.") } else { tr("The helper no longer starts at sign-in.") },
                        reload: false,
                    },
                    Err(e) => Event::Done { ok: false, text: e, reload: false },
                };
                let _ = self.events_tx.send(event);
            }
            Action::InstallEngine => {
                self.start_download("Installing the offline engine...", move |transfer| match engine::install_from_latest_release(&transfer) {
                    Ok(v) => Event::Done { ok: true, text: trf!("Installed the offline engine {}.", v), reload: false },
                    Err(e) => Event::Done { ok: false, text: e, reload: false },
                });
            }
            Action::InstallPack(index) => {
                let picked = match &self.catalogue {
                    Some(Ok(c)) => c.packs.get(index).cloned().map(|p| (p, c.commit.clone())),
                    _ => None,
                };
                if let Some((pack, commit)) = picked {
                    let label = trf!("Installing the {} to {} pack...", pack.from, pack.to);
                    self.start_download(&label, move |transfer| pack_result(packs::install_into(&store::packs_dir(), &pack, &commit, &transfer), &pack, true));
                }
            }
            Action::InstallPacks(indices) => {
                let picked = match &self.catalogue {
                    Some(Ok(c)) => Some((indices.iter().filter_map(|&i| c.packs.get(i).cloned()).collect::<Vec<Pack>>(), c.commit.clone())),
                    _ => None,
                };
                if let Some((list, commit)) = picked {
                    if !list.is_empty() {
                        let label = trf!("Installing {} pack(s). This can take a long time.", list.len());
                        self.start_download(&label, move |transfer| install_many(&store::packs_dir(), &list, &commit, &transfer));
                    }
                }
            }
            Action::InstallVoices(language) => {
                let picked = match &self.voices {
                    Some(Ok(list)) => Some(
                        voices::voices_for(list, &language)
                            .into_iter()
                            .filter(|v| self.voice_picked.contains(&v.id))
                            .cloned()
                            .collect::<Vec<voices::Voice>>(),
                    ),
                    _ => None,
                };
                if let Some(chosen) = picked {
                    if !chosen.is_empty() {
                        let label = trf!(
                            "Installing the read-aloud voices for {}. This can take a long time.",
                            packs::language_name(&language)
                        );
                        let root = store::voices_dir();
                        self.start_download(&label, move |transfer| install_voices(&root, &chosen, &transfer));
                    }
                }
            }
            Action::InstallSpeakRuntime => {
                let root = store::data_dir();
                self.start_download("Installing the read-aloud runtime...", move |transfer| match speak::install_runtime(&root, &transfer) {
                    Ok(()) => Event::Done { ok: true, text: tr("Installed the read-aloud runtime.").to_string(), reload: false },
                    Err(e) => Event::Done { ok: false, text: e, reload: false },
                });
            }
            Action::InstallOcr => {
                let root = store::data_dir();
                self.start_download(&tr("Installing the text recognition models..."), move |transfer| match ocr::install(&root, &transfer) {
                    Ok(()) => Event::Done { ok: true, text: tr("Installed the text recognition models (PP-OCRv4).").to_string(), reload: false },
                    Err(e) => Event::Done { ok: false, text: e, reload: false },
                });
            }
            Action::InstallOcrs => {
                let root = store::data_dir();
                self.start_download(&tr("Installing the text recognition models..."), move |transfer| match ocr::install_ocrs(&root, &transfer) {
                    Ok(()) => Event::Done { ok: true, text: tr("Installed the text recognition models (ocrs).").to_string(), reload: false },
                    Err(e) => Event::Done { ok: false, text: e, reload: false },
                });
            }
            Action::OfferVoices(language) => {
                self.tab = Tab::Offline;
                self.voice_language = Some(language.clone());
                self.voice_licence_accepted = false;
                self.confirm_voices = Some(language);
            }
            Action::RemovePack(index) => {
                let picked = match &self.catalogue {
                    Some(Ok(c)) => c.packs.get(index).cloned().map(|p| (p, c.clone())),
                    _ => None,
                };
                if let Some((pack, catalogue)) = picked {
                    let label = trf!("Removing the {} to {} pack...", pack.from, pack.to);
                    self.start(&label, move || {
                        let result = packs::remove_from(&store::packs_dir(), &catalogue, &pack.pair);
                        pack_result(result, &pack, false)
                    });
                }
            }
            Action::RemoveBinding(index) => {
                let result = match self.bindings.lock() {
                    Ok(mut b) => b.remove(index),
                    Err(p) => p.into_inner().remove(index),
                };
                self.message = Some(match result {
                    Ok(()) => (true, "The browser was removed.".into()),
                    Err(e) => (false, e),
                });
            }
            Action::SetupBrowser(id) => self.setup_browser(id),
            Action::SetupAll => self.setup_all(),
            Action::FinishWelcome => {
                let ids: Vec<String> = self.detected.iter().map(|b| b.id.clone()).collect();
                for id in ids {
                    if !self.settings.answered.iter().any(|a| a == &id) {
                        self.settings.answered.push(id);
                    }
                }
                self.settings.welcomed = true;
                self.setup_open = false;
                self.save_settings();
            }
            Action::SetExperimental(on) => {
                self.settings.experimental = on;
                self.save_settings();
            }
            Action::SetTheme(value) => {
                self.settings.theme = value.to_string();
                self.save_settings();
            }
            Action::SetTextSize(value) => {
                self.settings.text_size = value.to_string();
                self.save_settings();
            }
            Action::SetAccent(value) => {
                self.settings.accent = value;
                self.save_settings();
            }
            Action::SetLanguage(value) => {
                crate::i18n::set_language(&value);
                self.rtl = effective_rtl(&value);
                self.settings.language = value;
                self.save_settings();
            }
            Action::SetKeepInTray(on) => {
                self.settings.keep_in_tray = on;
                self.save_settings();
            }
            Action::SetStartWithBrowser(on) => {
                self.settings.start_with_browser = on;
                self.save_settings();
            }
            Action::SetConnections(n) => {
                self.settings.download_connections = n.clamp(transfer::MIN_CONNECTIONS, transfer::MAX_CONNECTIONS);
                self.save_settings();
            }
            Action::ShowSetupAgain => {
                self.settings.answered.clear();
                self.settings.welcomed = false;
                self.setup_open = true;
                self.save_settings();
                self.message = Some((true, "The browser setup question will show again.".into()));
            }
            Action::OpenDataFolder => {
                let dir = store::data_dir().display().to_string();
                if !open_target(&dir) {
                    self.message = Some((false, "The data folder could not be opened.".into()));
                }
            }
            Action::OpenPacksFolder => {
                let dir = store::packs_dir().display().to_string();
                if !open_target(&dir) {
                    self.message = Some((false, "The packs folder could not be opened.".into()));
                }
            }
            Action::Quit => self.quit(ctx),
        }
    }

    /// Starts a background job. The window shows `label` until the job reports back.
    fn start<F>(&mut self, label: &str, job: F)
    where
        F: FnOnce() -> Event + Send + 'static,
    {
        self.busy = Some(label.to_string());
        self.message = None;
        let tx = self.events_tx.clone();
        thread::spawn(move || {
            let _ = tx.send(job());
        });
    }

    /// Starts a download or install. The job gets a Transfer that counts its bytes for the progress popup and uses the
    /// number of connections from the settings.
    fn start_download<F>(&mut self, label: &str, job: F)
    where
        F: FnOnce(Transfer) -> Event + Send + 'static,
    {
        let progress = Arc::new(transfer::Progress::default());
        progress.set_stage(label);
        let download = Transfer::new(self.settings.download_connections, Arc::clone(&progress));
        self.busy = Some(label.to_string());
        self.progress = Some(progress);
        self.message = None;
        let tx = self.events_tx.clone();
        thread::spawn(move || {
            let _ = tx.send(job(download));
        });
    }

    /// Asks for the status of the extension folder and the latest release.
    fn refresh(&mut self) {
        let folder = self.folder.trim().to_string();
        let tx = self.events_tx.clone();
        thread::spawn(move || {
            let _ = tx.send(Event::Status(load_status(&folder)));
        });
    }

    fn load_catalogue(&mut self) {
        let tx = self.events_tx.clone();
        thread::spawn(move || {
            let _ = tx.send(Event::Catalogue(packs::catalogue()));
        });
    }

    fn quit(&mut self, ctx: &egui::Context) {
        self.quitting = true;
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }
}

/// True for the languages written right to left (the same list the extension uses for its own pages).
/// The colour choices for the window. The first is the default.
const ACCENTS: &[(&str, &str)] = &[("blue", "Blue"), ("teal", "Teal"), ("green", "Green"), ("violet", "Violet"), ("orange", "Orange")];

/// The languages the helper can be set to. "system" uses the language of the computer. The helper's text stays English
/// until it is translated; the language now sets the layout direction (right to left for the languages below).
const LANGUAGES: &[(&str, &str)] = &[
    ("system", "System default"), ("af", "Afrikaans"), ("ar", "العربية"), ("bn", "বাংলা"), ("ca", "Català"),
    ("cs", "Čeština"), ("da", "Dansk"), ("de", "Deutsch"), ("el", "Ελληνικά"), ("en", "English"), ("es", "Español"),
    ("fa", "فارسی"), ("fi", "Suomi"), ("fr", "Français"), ("he", "עברית"), ("hi", "हिन्दी"), ("hr", "Hrvatski"),
    ("hu", "Magyar"), ("is", "Íslenska"), ("it", "Italiano"), ("ja", "日本語"), ("ko", "한국어"), ("lv", "Latviešu"),
    ("nl", "Nederlands"), ("no", "Norsk"), ("pl", "Polski"), ("pt_BR", "Português (Brasil)"), ("pt_PT", "Português (Portugal)"),
    ("ro", "Română"), ("ru", "Русский"), ("sl", "Slovenščina"), ("sr", "Српски"), ("sv", "Svenska"), ("th", "ไทย"),
    ("tr", "Türkçe"), ("ug", "ئۇيغۇرچە"), ("uk", "Українська"), ("vi", "Tiếng Việt"), ("zh_CN", "简体中文"), ("zh_TW", "繁體中文"),
    ("kaa", "Qaraqalpaqsha"), ("sat", "ᱥᱟᱱᱛᱟᱲᱤ"),
];

/// The colour of the window's accent for a choice from ACCENTS.
fn accent_color(name: &str) -> Color32 {
    match name {
        "teal" => Color32::from_rgb(0x0f, 0x76, 0x6e),
        "green" => Color32::from_rgb(0x15, 0x80, 0x3d),
        "violet" => Color32::from_rgb(0x6d, 0x28, 0xd9),
        "orange" => Color32::from_rgb(0xc2, 0x41, 0x0c),
        _ => BLUE,
    }
}

fn accent_label(name: &str) -> &'static str {
    ACCENTS.iter().find(|(value, _)| *value == name).map(|(_, label)| *label).unwrap_or("Blue")
}

fn language_label(code: &str) -> &'static str {
    LANGUAGES.iter().find(|(value, _)| *value == code).map(|(_, label)| *label).unwrap_or("System default")
}

/// True when the layout should mirror: the chosen language, or the computer's language for "system".
fn effective_rtl(language: &str) -> bool {
    if language.is_empty() || language == "system" {
        sys_locale::get_locale().map_or(false, |tag| is_rtl_language(&tag))
    } else {
        is_rtl_language(language)
    }
}

fn is_rtl_language(tag: &str) -> bool {
    let language = tag.split(|c| c == '-' || c == '_').next().unwrap_or("").to_ascii_lowercase();
    matches!(language.as_str(), "ar" | "he" | "iw" | "fa" | "prs" | "ps" | "sd" | "ug" | "ur" | "yi" | "dv" | "ckb")
}

/// A row of widgets: left to right, or right to left when the window is mirrored.
fn row<R>(ui: &mut egui::Ui, rtl: bool, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    if rtl {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), add).inner
    } else {
        ui.horizontal(add).inner
    }
}

/// Shows the window and brings it to the front (from the tray or for a bind request).
fn show(ctx: &egui::Context) {
    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(ViewportCommand::Focus);
}

/// Reads the folder's version and the latest release. Runs on a background thread.
fn load_status(folder: &str) -> Status {
    let (latest, notes) = match crate::fetch_latest_release() {
        Ok(release) => (Ok(release.version), release.notes),
        Err(e) => (Err(e), Vec::new()),
    };
    let installed = if folder.is_empty() || is_fresh_folder(Path::new(folder)) {
        Ok(None)
    } else {
        crate::read_installed_version(Path::new(folder)).map(Some)
    };
    Status { latest, installed, notes }
}

/// Installs or updates the extension in `folder`. Refuses a folder that is not an Atlas Translation copy.
fn install_into_folder(folder: &str, transfer: &Transfer) -> Result<String, String> {
    if folder.is_empty() {
        return Err("Choose a folder first.".into());
    }
    let path = PathBuf::from(folder);
    let fresh = is_fresh_folder(&path);
    let installed = if fresh { None } else { Some(crate::read_installed_version(&path)?) };
    transfer.progress.set_stage("Checking the latest version...");
    let release = crate::fetch_latest_release()?;
    if let Some(v) = &installed {
        if !crate::is_newer(&release.version, v) {
            return Ok(trf!("You already have the latest version ({}).", v));
        }
    }
    if fresh {
        std::fs::create_dir_all(&path).map_err(|e| trf!("cannot create the folder: {}", e))?;
    }
    crate::install(&path, &release, transfer)?;
    Ok(trf!("Installed version {} in {}. Reload Atlas Translation in your browser.", release.version, folder))
}

/// Installs packs one after another in one background job. A pack that fails is reported, and the rest still install.
/// Installs the read-aloud voices of one language that are not installed yet, one after another.
fn install_voices(root: &Path, chosen: &[voices::Voice], transfer: &Transfer) -> Event {
    let pending: Vec<&voices::Voice> = chosen.iter().filter(|v| !voices::is_installed_in(root, v)).collect();
    let total = pending.len();
    let failures = voices::install_all(root, &pending, transfer);
    if failures.is_empty() {
        Event::Done { ok: true, text: trf!("Installed {} voice(s).", total), reload: false }
    } else {
        Event::Done {
            ok: false,
            text: trf!("Installed {} of {} voice(s). Not installed: {}", total - failures.len(), total, failures.join("; ")),
            reload: false,
        }
    }
}

fn install_many(root: &Path, list: &[Pack], commit: &str, transfer: &Transfer) -> Event {
    let total = list.len();
    let mut failed: Vec<String> = Vec::new();
    for (n, pack) in list.iter().enumerate() {
        // Each pack has its own byte counter, so the progress bar starts again for each one.
        transfer.progress.done.store(0, Ordering::Relaxed);
        transfer.progress.set_stage(&trf!(
            "Installing pack {} of {}: {} to {}",
            n + 1,
            total,
            packs::language_name(&pack.from),
            packs::language_name(&pack.to)
        ));
        if let Err(e) = packs::install_into(root, pack, commit, transfer) {
            failed.push(format!("{} to {}: {}", pack.from, pack.to, e));
        }
    }
    let installed = total - failed.len();
    if failed.is_empty() {
        Event::Done { ok: true, text: trf!("Installed {} pack(s).", installed), reload: false }
    } else {
        Event::Done {
            ok: false,
            text: trf!("Installed {} of {} pack(s). Not installed: {}", installed, total, failed.join("; ")),
            reload: false,
        }
    }
}

fn pack_result(result: Result<(), String>, pack: &Pack, installed: bool) -> Event {
    match result {
        Ok(()) if installed => Event::Done { ok: true, text: trf!("The {} to {} pack was installed.", pack.from, pack.to), reload: false },
        Ok(()) => Event::Done { ok: true, text: trf!("The {} to {} pack was removed.", pack.from, pack.to), reload: false },
        Err(e) => Event::Done { ok: false, text: e, reload: false },
    }
}

/// The packs whose three files are all on disk with the catalogue's sizes.
fn installed_pairs(root: &Path, catalogue: &Catalogue) -> HashSet<String> {
    catalogue.packs.iter().filter(|p| packs::is_installed_in(root, p)).map(|p| p.pair.clone()).collect()
}

fn size_text(pack: &Pack) -> String {
    format!("{:.0} MB", pack.bytes as f64 / 1_000_000.0)
}

/// True when the folder is missing or empty, so a fresh copy can be unpacked into it.
fn is_fresh_folder(path: &Path) -> bool {
    match std::fs::read_dir(path) {
        Ok(mut entries) => entries.next().is_none(),
        Err(_) => !path.exists(),
    }
}

/// Documents/Atlas Translation in the user's home folder. The window suggests it, and the user can change it.
fn default_folder() -> String {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join("Documents").join("Atlas Translation").display().to_string()
}

/// Opens a folder or a web page with the system's default program.
fn open_target(target: &str) -> bool {
    let program = if cfg!(target_os = "windows") {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut command = Command::new(program);
    command.arg(target).stdin(std::process::Stdio::null());
    autostart::quiet(command).spawn().is_ok()
}

/// The Atlas look on top of the theme: a calm background, cards with thin borders and soft corners, a soft shadow on
/// the windows, and one accent colour for the open tab, the main button and the progress bars.
fn visuals(dark: bool, accent: &str) -> egui::Visuals {
    let mut visuals = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    let accent = accent_color(accent);
    let border = if dark { DARK_BORDER } else { BORDER };
    visuals.hyperlink_color = accent;
    visuals.selection.bg_fill = accent;
    // The text of a selected item sits on the accent fill, so it is white.
    visuals.selection.stroke = egui::Stroke::new(1.0, Color32::WHITE);
    visuals.panel_fill = if dark { DARK_PAPER } else { PAPER };
    visuals.window_fill = if dark { DARK_CARD } else { Color32::WHITE };
    visuals.window_stroke = egui::Stroke::new(1.0, border);
    visuals.window_corner_radius = egui::CornerRadius::same(16);
    visuals.window_shadow = egui::Shadow {
        offset: [0, 10],
        blur: 30,
        spread: 0,
        color: Color32::from_black_alpha(if dark { 150 } else { 36 }),
    };
    visuals.faint_bg_color = if dark { DARK_INSET } else { Color32::from_rgb(0xf8, 0xf9, 0xfc) };
    visuals.extreme_bg_color = if dark { Color32::from_rgb(0x0c, 0x0e, 0x13) } else { Color32::WHITE };
    let (rest, hover, press) = if dark {
        (Color32::from_rgb(0x1c, 0x21, 0x2b), Color32::from_rgb(0x25, 0x2b, 0x37), Color32::from_rgb(0x2d, 0x34, 0x42))
    } else {
        (Color32::from_rgb(0xf0, 0xf2, 0xf7), Color32::from_rgb(0xe5, 0xe9, 0xf1), Color32::from_rgb(0xd9, 0xdf, 0xea))
    };
    let widgets = &mut visuals.widgets;
    for (widget, fill) in [(&mut widgets.inactive, rest), (&mut widgets.hovered, hover), (&mut widgets.active, press)] {
        widget.weak_bg_fill = fill;
        widget.bg_fill = fill;
        widget.bg_stroke = egui::Stroke::new(1.0, border);
    }
    widgets.hovered.bg_stroke = egui::Stroke::new(1.0, accent.gamma_multiply(0.7));
    for widget in [&mut widgets.noninteractive, &mut widgets.inactive, &mut widgets.hovered, &mut widgets.active] {
        widget.corner_radius = egui::CornerRadius::same(10);
    }
    visuals
}

/// The secondary text colour for the current theme.
fn muted(ui: &egui::Ui) -> Color32 {
    if ui.visuals().dark_mode { DARK_MUTED } else { GREY }
}

/// A card: a white (or dark) panel with a thin border, soft corners and a faint shadow, around related controls.
fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let dark = ui.visuals().dark_mode;
    egui::Frame::new()
        .fill(if dark { DARK_CARD } else { Color32::WHITE })
        .stroke(egui::Stroke::new(1.0, if dark { DARK_BORDER } else { BORDER }))
        .corner_radius(egui::CornerRadius::same(14))
        .inner_margin(egui::Margin::same(18))
        .shadow(egui::Shadow {
            offset: [0, 2],
            blur: 10,
            spread: 0,
            color: Color32::from_black_alpha(if dark { 0 } else { 14 }),
        })
        .show(ui, add)
        .inner
}

/// A small rounded label in one colour: the state of a version, or that a browser was found.
fn pill(ui: &mut egui::Ui, text: &str, color: Color32) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.16))
        .corner_radius(egui::CornerRadius::same(255))
        .inner_margin(egui::Margin::symmetric(10, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(text).color(color).small().strong());
        });
}

/// A round dot that shows the state in the footer.
fn status_dot(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
}

/// A tab in the top bar: a rounded pill, solid (white on dark, black on light) when it is the open tab.
fn nav_tab(ui: &mut egui::Ui, current: &mut Tab, tab: Tab, label: &str) {
    let selected = *current == tab;
    let dark = ui.visuals().dark_mode;
    let solid = if dark { Color32::WHITE } else { Color32::from_rgb(0x0e, 0x11, 0x17) };
    let on_solid = if dark { Color32::from_rgb(0x0e, 0x11, 0x17) } else { Color32::WHITE };
    let (fill, text) = if selected { (solid, on_solid) } else { (Color32::TRANSPARENT, muted(ui)) };
    let button = egui::Button::new(RichText::new(label.to_uppercase()).small().strong().color(text))
        .fill(fill)
        .corner_radius(egui::CornerRadius::same(255))
        .min_size(egui::vec2(0.0, 30.0));
    if ui.add(button).clicked() {
        *current = tab;
    }
}

/// One choice of a segmented control: a rounded pill, solid when it is the chosen one.
fn segment<T: Copy + PartialEq>(ui: &mut egui::Ui, current: &mut T, value: T, label: &str) {
    let dark = ui.visuals().dark_mode;
    let selected = *current == value;
    let solid = if dark { Color32::WHITE } else { Color32::from_rgb(0x0e, 0x11, 0x17) };
    let on_solid = if dark { Color32::from_rgb(0x0e, 0x11, 0x17) } else { Color32::WHITE };
    let (fill, text) = if selected { (solid, on_solid) } else { (Color32::TRANSPARENT, muted(ui)) };
    let button = egui::Button::new(RichText::new(label).small().strong().color(text))
        .fill(fill)
        .corner_radius(egui::CornerRadius::same(255))
        .min_size(egui::vec2(0.0, 28.0));
    if ui.add(button).clicked() {
        *current = value;
    }
}

/// The name of the sort order in the sort menu.
fn sort_label(sort: PackSort) -> String {
    match sort {
        PackSort::Installed => tr("Installed first"),
        PackSort::Language => tr("Language"),
        PackSort::Size => tr("Size"),
    }
}

/// The main action of a card: a solid button in the text colour (white on dark, black on light), as in the launcher.
fn primary_button(ui: &mut egui::Ui, text: String, enabled: bool) -> egui::Response {
    let dark = ui.visuals().dark_mode;
    let (fill, fg) = if dark {
        (Color32::WHITE, Color32::from_rgb(0x0e, 0x11, 0x17))
    } else {
        (Color32::from_rgb(0x0e, 0x11, 0x17), Color32::WHITE)
    };
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(text).strong().color(fg))
            .fill(fill)
            .corner_radius(egui::CornerRadius::same(12))
            .min_size(egui::vec2(170.0, 34.0)),
    )
}

/// A small number in a rounded square, the way the launcher numbers its apps (01, 02 ...).
fn badge(ui: &mut egui::Ui, text: &str, color: Color32) {
    egui::Frame::new()
        .fill(color)
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(text).monospace().small().strong().color(Color32::WHITE));
        });
}

/// Makes a square icon from `icon` (the logo is wide): the logo is centred on a transparent square of `size` pixels.
fn square(icon: &IconData, size: u32) -> IconData {
    let (w, h) = (icon.width as f32, icon.height as f32);
    let s = size as f32;
    let scale = (s / w).min(s / h);
    let (ox, oy) = ((s - w * scale) / 2.0, (s - h * scale) / 2.0);
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let sx = ((x as f32 + 0.5 - ox) / scale).floor() as i64;
            let sy = ((y as f32 + 0.5 - oy) / scale).floor() as i64;
            if sx < 0 || sy < 0 || sx >= icon.width as i64 || sy >= icon.height as i64 {
                continue;
            }
            let src = ((sy as u32 * icon.width + sx as u32) * 4) as usize;
            let dst = ((y * size + x) * 4) as usize;
            rgba[dst..dst + 4].copy_from_slice(&icon.rgba[src..src + 4]);
        }
    }
    IconData { rgba, width: size, height: size }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_left_needs_a_size_and_a_speed() {
        assert_eq!(time_left(0, 100, 10.0), Some(10));
        assert_eq!(time_left(50, 100, 10.0), Some(5));
        assert_eq!(time_left(100, 100, 10.0), None);
        assert_eq!(time_left(0, 0, 10.0), None);
        assert_eq!(time_left(0, 100, 0.0), None);
    }

    #[test]
    fn right_to_left_languages_mirror_the_window() {
        for tag in ["ar", "ar-EG", "he-IL", "iw", "fa_IR", "ur", "ckb", "ps"] {
            assert!(is_rtl_language(tag), "{} should mirror", tag);
        }
        for tag in ["en-US", "fr", "ja-JP", "zh_CN", "", "a"] {
            assert!(!is_rtl_language(tag), "{} should not mirror", tag);
        }
    }
}

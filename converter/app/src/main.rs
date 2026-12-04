#![windows_subsystem = "windows"]

use resynth as engine;

use eframe::egui;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Clone, PartialEq)]
enum State {
    Waiting,
    Working(f32, String),
    Done { score: f32, seconds: f32, stereo: bool, chunks: usize, rbxmx: PathBuf, preview: Option<PathBuf> },
    Failed(String),
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Convert,
    Settings,
}

#[derive(Clone)]
struct Job {
    path: PathBuf,
    name: String,
    state: State,
}

struct App {
    jobs: Arc<Mutex<Vec<Job>>>,
    busy: Arc<Mutex<bool>>,
    stereo: bool,
    preview: bool,
    fast: bool,
    small: bool,
    out_dir: Option<PathBuf>,
    tab: Tab,
}

impl Default for App {
    fn default() -> Self {
        Self { jobs: Arc::new(Mutex::new(Vec::new())), busy: Arc::new(Mutex::new(false)), stereo: true, preview: true, fast: false, small: false, out_dir: None, tab: Tab::Convert }
    }
}

const AUDIO_EXT: [&str; 6] = ["mp3", "wav", "flac", "ogg", "m4a", "aac"];

fn is_audio(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).map(|e| AUDIO_EXT.contains(&e.to_ascii_lowercase().as_str())).unwrap_or(false)
}

fn out_folder_for(job: &Job, chosen: &Option<PathBuf>) -> PathBuf {
    match chosen {
        Some(d) => d.clone(),
        None => job.path.parent().map(|p| p.join("Resynth Output")).unwrap_or_else(|| PathBuf::from("Resynth Output")),
    }
}

fn open_folder(path: &Path) {
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("explorer").arg(path).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(path).spawn();
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open").arg(path).spawn();
}

fn setting(ui: &mut egui::Ui, enabled: bool, value: &mut bool, name: &str, info: &str) {
    ui.add_enabled(enabled, egui::Checkbox::new(value, egui::RichText::new(name).strong()));
    ui.weak(info);
    ui.add_space(6.0);
}

impl App {
    fn settings_tab(&mut self, ui: &mut egui::Ui, busy: bool) {
        setting(ui, !busy, &mut self.stereo, "Stereo", "Keeps left and right separate, so sounds come from the side they were on. Off plays the same in both ears.");
        setting(ui, !busy, &mut self.preview, "Preview WAV", "Also saves the first 30 seconds as a WAV of how it will sound in Roblox, so you can check it without Studio.");
        setting(ui, !busy, &mut self.fast, "Fast mode", "Converts about 40% quicker, with slightly lower quality.");
        setting(ui, !busy, &mut self.small, "Smaller files", "Makes output files about 10% smaller, with very slightly lower quality.");
        ui.label(egui::RichText::new("Save to").strong());
        let text = self.out_dir.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "A \"Resynth Output\" folder next to each file".into());
        ui.weak(text);
        ui.horizontal(|ui| {
            if ui.add_enabled(!busy, egui::Button::new("Change")).clicked() {
                if let Some(d) = rfd::FileDialog::new().pick_folder() {
                    self.out_dir = Some(d);
                }
            }
            if self.out_dir.is_some() && ui.add_enabled(!busy, egui::Button::new("Reset")).clicked() {
                self.out_dir = None;
            }
        });
        ui.add_space(16.0);
        ui.weak(format!("Version {}", env!("CARGO_PKG_VERSION")));
    }

    fn add_files(&mut self, files: Vec<PathBuf>) {
        let mut jobs = self.jobs.lock().unwrap();
        for path in files.into_iter().filter(|p| is_audio(p)) {
            if jobs.iter().any(|j| j.path == path) {
                continue;
            }
            let name = engine::song_name_from(&path);
            jobs.push(Job { path, name, state: State::Waiting });
        }
    }

    fn start(&mut self, ctx: &egui::Context) {
        if *self.busy.lock().unwrap() {
            return;
        }
        *self.busy.lock().unwrap() = true;
        let jobs = Arc::clone(&self.jobs);
        let busy = Arc::clone(&self.busy);
        let stereo = self.stereo;
        let preview = self.preview;
        let fast = self.fast;
        let small = self.small;
        let chosen = self.out_dir.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            loop {
                let next = {
                    let list = jobs.lock().unwrap();
                    list.iter().position(|j| j.state == State::Waiting).map(|i| (i, list[i].clone()))
                };
                let Some((index, job)) = next else { break };
                let name = engine::clean_name(&job.name);
                let out_dir = out_folder_for(&job, &chosen);
                let report = |p: f32, msg: &str| {
                    if let Some(j) = jobs.lock().unwrap().get_mut(index) {
                        j.state = State::Working(p, msg.to_string());
                    }
                    ctx.request_repaint();
                };
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| engine::convert(&job.path, &out_dir, &name, &engine::Settings { stereo, fast, small, ..engine::Settings::default() }, preview, &report)));
                let state = match result {
                    Ok(Ok(r)) => State::Done { score: r.score, seconds: r.seconds, stereo: r.stereo, chunks: r.chunks, rbxmx: r.rbxmx, preview: r.preview },
                    Ok(Err(e)) => State::Failed(e),
                    Err(_) => State::Failed("Crashed while converting this file".into()),
                };
                if let Some(j) = jobs.lock().unwrap().get_mut(index) {
                    j.name = name;
                    j.state = state;
                }
                ctx.request_repaint();
            }
            *busy.lock().unwrap() = false;
            ctx.request_repaint();
        });
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        if !dropped.is_empty() {
            self.add_files(dropped);
        }
        let busy = *self.busy.lock().unwrap();

        egui::TopBottomPanel::top("tabs").show_separator_line(false).show(ctx, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.heading("Resynth Converter");
                ui.add_space(12.0);
                ui.selectable_value(&mut self.tab, Tab::Convert, "Convert");
                ui.selectable_value(&mut self.tab, Tab::Settings, "Settings");
            });
            ui.add_space(4.0);
        });

        if self.tab == Tab::Settings {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.add_space(4.0);
                self.settings_tab(ui, busy);
            });
            return;
        }

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.add_space(4.0);

            let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
            let frame = egui::Frame::none()
                .rounding(6.0)
                .fill(if hovering { ui.visuals().selection.bg_fill } else { ui.visuals().faint_bg_color })
                .inner_margin(egui::Margin::same(18.0));
            frame.show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.label(egui::RichText::new("Drop audio files here").size(18.0));
                    ui.add_space(4.0);
                    if ui.button("Browse").clicked() {
                        if let Some(files) = rfd::FileDialog::new().add_filter("Audio", &AUDIO_EXT).pick_files() {
                            self.add_files(files);
                        }
                    }
                });
            });

            ui.add_space(8.0);

            let mut remove: Option<usize> = None;
            let mut open: Option<PathBuf> = None;
            let mut retry: Option<usize> = None;
            egui::ScrollArea::vertical().auto_shrink([false, true]).max_height(ui.available_height() - 50.0).show(ui, |ui| {
                let mut jobs = self.jobs.lock().unwrap();
                if jobs.is_empty() {
                    ui.weak("Nothing added yet.");
                }
                for (i, job) in jobs.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        let editable = job.state == State::Waiting && !busy;
                        ui.add_enabled(editable, egui::TextEdit::singleline(&mut job.name).desired_width(200.0));
                        match &job.state {
                            State::Waiting => {
                                ui.weak(job.path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default());
                                if !busy && ui.small_button("Remove").on_hover_text("Remove").clicked() {
                                    remove = Some(i);
                                }
                            }
                            State::Working(p, msg) => {
                                ui.add(egui::ProgressBar::new(*p).desired_width(220.0).text(msg.as_str()));
                            }
                            State::Done { score, seconds, stereo, chunks, rbxmx, preview } => {
                                ui.colored_label(egui::Color32::from_rgb(90, 200, 120), format!("Done: {:.1}% match", score));
                                ui.weak(format!("{:.0}s · {} · {} chunks", seconds, if *stereo { "stereo" } else { "mono" }, chunks));
                                if ui.small_button("Show file").clicked() {
                                    open = rbxmx.parent().map(|p| p.to_path_buf());
                                }
                                if let Some(p) = preview {
                                    if ui.small_button("Play preview").on_hover_text("Opens the preview WAV in your audio player").clicked() {
                                        open = Some(p.clone());
                                    }
                                }
                            }
                            State::Failed(e) => {
                                ui.add(egui::Label::new(egui::RichText::new(format!("Failed: {}", e)).color(egui::Color32::from_rgb(230, 90, 90))).wrap(true));
                                if !busy && ui.small_button("Retry").clicked() {
                                    retry = Some(i);
                                }
                            }
                        }
                    });
                }
                if let Some(i) = retry {
                    jobs[i].state = State::Waiting;
                }
                if let Some(i) = remove {
                    jobs.remove(i);
                }
            });
            if let Some(p) = open {
                open_folder(&p);
            }

            ui.add_space(6.0);
            let waiting = self.jobs.lock().unwrap().iter().filter(|j| j.state == State::Waiting).count();
            ui.horizontal(|ui| {
                let label = if busy { "Converting".to_string() } else { format!("Convert {} file{}", waiting, if waiting == 1 { "" } else { "s" }) };
                if ui.add_enabled(!busy && waiting > 0, egui::Button::new(egui::RichText::new(label).size(16.0)).min_size(egui::vec2(180.0, 32.0))).clicked() {
                    self.start(ctx);
                }
                if !busy && ui.button("Clear finished").clicked() {
                    self.jobs.lock().unwrap().retain(|j| !matches!(j.state, State::Done { .. }));
                }
            });
        });
    }
}

fn main() -> Result<(), eframe::Error> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([760.0, 560.0]).with_min_inner_size([560.0, 400.0]).with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native("Resynth Converter", options, Box::new(|cc| {
        let mut visuals = egui::Visuals::dark();
        for widget in [&mut visuals.widgets.noninteractive, &mut visuals.widgets.inactive, &mut visuals.widgets.hovered, &mut visuals.widgets.active, &mut visuals.widgets.open] {
            widget.bg_stroke = egui::Stroke::NONE;
        }
        visuals.window_stroke = egui::Stroke::NONE;
        cc.egui_ctx.set_visuals(visuals);
        Box::new(App::default())
    }))
}

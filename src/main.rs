#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod loader;
mod meta;
mod movie;
mod voice;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, CursorIcon, FontId, Key, Modifiers, Pos2, Rect, Sense, Stroke,
    StrokeKind, TextureHandle, TextureOptions, Vec2, ViewportCommand, pos2, vec2,
};
use loader::Loader;
use movie::Player;
use serde::{Deserialize, Serialize};

const FADE: f32 = 0.6;
/// A movie that takes longer than this to open is skipped.
const MOVIE_PATIENCE: Duration = Duration::from_secs(15);
const CONTROLS_VISIBLE: Duration = Duration::from_millis(2500);
const TITLE_SIZE: std::ops::RangeInclusive<f32> = 0.015..=0.15;
/// A long title shrinks until it covers no more than this much of the screen height.
const MAX_TITLE_HEIGHT: f32 = 0.45;

/// What to write on the pictures.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq)]
enum Text {
    Title,
    Description,
    TitleAndDescription,
    FileName,
    DateTaken,
}

impl Text {
    const ALL: [(Self, &str); 5] = [
        (Self::Title, "Title"),
        (Self::Description, "Description"),
        (Self::TitleAndDescription, "Title + description"),
        (Self::FileName, "File name"),
        (Self::DateTaken, "Date taken"),
    ];

    fn next(self) -> Self {
        let at = Self::ALL.iter().position(|(t, _)| *t == self).unwrap_or(0);
        Self::ALL[(at + 1) % Self::ALL.len()].0
    }

    /// The paragraphs to show, each with its relative text size.
    fn of(self, slide: &Slide) -> Vec<(String, f32)> {
        let t = &slide.texts;
        // Better the other one than nothing.
        let one = |a: &Option<String>, b: &Option<String>| {
            a.iter().chain(b).take(1).map(|s| (s.clone(), 1.0)).collect()
        };
        match self {
            Self::Title => one(&t.title, &t.description),
            Self::Description => one(&t.description, &t.title),
            Self::TitleAndDescription => match (&t.title, &t.description) {
                (Some(a), Some(b)) if a != b => vec![(a.clone(), 1.0), (b.clone(), 0.65)],
                _ => one(&t.title, &t.description),
            },
            Self::FileName => vec![(slide.name.clone(), 1.0)],
            Self::DateTaken => one(&t.date, &None),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
struct Settings {
    text: Text,
    /// Title position: 0 = left/top edge, 1 = right/bottom edge. Being relative to the free
    /// space around the title, any value keeps titles of every length fully on screen.
    title_pos: [f32; 2],
    /// Text height as a fraction of the screen height.
    title_size: f32,
    /// Widest the title may get, as a fraction of the screen width.
    title_width: f32,
    /// Darkness of the box behind the title.
    title_box: f32,
    show_title: bool,
    seconds: f32,
    shuffle: bool,
    folder: Option<PathBuf>,
    monitor: Option<String>,
    voice: bool,
    /// The chosen microphone's id and name; `None` for the system's default.
    microphone: Option<(String, String)>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            text: Text::Title,
            title_pos: [0.5, 0.02],
            title_size: 0.045,
            title_width: 0.9,
            title_box: 0.6,
            show_title: true,
            seconds: 6.0,
            shuffle: false,
            folder: None,
            monitor: None,
            voice: true,
            microphone: None,
        }
    }
}

fn settings_path() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("TitleSlideshow").join("settings.json"))
}

impl Settings {
    fn load() -> Self {
        let mut s: Self = settings_path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        s.title_pos = s.title_pos.map(|v| v.clamp(0.0, 1.0));
        s.title_size = s.title_size.clamp(*TITLE_SIZE.start(), *TITLE_SIZE.end());
        s.title_width = s.title_width.clamp(0.2, 1.0);
        s.seconds = s.seconds.clamp(1.0, 120.0);
        s
    }

    fn save(&self) {
        if let (Some(path), Ok(json)) = (settings_path(), serde_json::to_vec_pretty(self)) {
            let _ = path.parent().map(std::fs::create_dir_all);
            let _ = std::fs::write(path, json);
        }
    }
}

struct Slide {
    texture: TextureHandle,
    /// File name without extension.
    name: String,
    texts: meta::Texts,
    movie: Option<Movie>,
}

struct Movie {
    player: Player,
    /// It has been on screen, so to show it again from the start it must be opened again.
    used: bool,
    /// It stopped working halfway.
    broken: bool,
}

struct Show {
    loader: Loader,
    files: Arc<Vec<PathBuf>>,
    /// Indices into `files` in playing order; unreadable pictures get removed.
    order: Vec<usize>,
    /// Position in `order` we are at, or waiting for.
    pos: usize,
    slides: HashMap<usize, Slide>,
    /// Movies whose first picture hasn't arrived yet, and since when.
    opening: HashMap<usize, (Player, Instant)>,
    shown: Option<usize>,
    previous: Option<usize>,
    shown_at: Instant,
}

impl Show {
    fn open(folder: &Path, start: Option<&Path>, shuffle: bool, ctx: &egui::Context) -> Option<Self> {
        let files = Arc::new(loader::list_files(folder, true));
        if files.is_empty() {
            return None;
        }
        let first = start.and_then(|s| files.iter().position(|f| f == s));
        let mut show = Self {
            loader: Loader::new(files.clone(), ctx.clone()),
            order: (0..files.len()).collect(),
            files,
            pos: first.unwrap_or(0),
            slides: HashMap::new(),
            opening: HashMap::new(),
            shown: None,
            previous: None,
            shown_at: Instant::now(),
        };
        if shuffle {
            show.reorder(true);
            if first.is_none() {
                show.pos = 0;
            }
        }
        Some(show)
    }

    /// Shuffle, or go back to file order, staying on the current picture.
    fn reorder(&mut self, shuffle: bool) {
        let Some(&current) = self.order.get(self.pos) else { return };
        self.order.sort_unstable();
        if shuffle {
            use std::hash::{BuildHasher, RandomState};
            let random = RandomState::new();
            self.order.sort_by_cached_key(|&i| random.hash_one(i));
        }
        self.pos = self.order.iter().position(|&i| i == current).unwrap_or(0);
    }

    fn at(&self, offset: isize) -> usize {
        let len = self.order.len() as isize;
        self.order[(self.pos as isize + offset).rem_euclid(len) as usize]
    }

    fn step(&mut self, offset: isize) {
        let len = self.order.len() as isize;
        if len > 0 {
            self.pos = (self.pos as isize + offset).rem_euclid(len) as usize;
        }
    }

    fn insert(&mut self, ctx: &egui::Context, i: usize, image: egui::ColorImage, texts: meta::Texts, movie: Option<Movie>) {
        let texture = ctx.load_texture("slide", image, TextureOptions::LINEAR);
        let name = self.files[i].file_stem().unwrap_or_default().to_string_lossy().into();
        self.slides.insert(i, Slide { texture, name, texts, movie });
    }

    /// Leave out a file that can't be shown.
    fn skip(&mut self, i: usize, why: &str) {
        eprintln!("Skipping {}: {why}", self.files[i].display());
        if let Some(at) = self.order.iter().position(|&x| x == i) {
            self.order.remove(at);
            if at < self.pos {
                self.pos -= 1;
            }
            if self.pos >= self.order.len() {
                self.pos = 0;
            }
        }
    }

    fn update(&mut self, ctx: &egui::Context, max: [u32; 2], playing: bool) {
        while let Some((i, result)) = self.loader.poll() {
            match result {
                Ok(p) => self.insert(ctx, i, p.image, p.texts, None),
                Err(e) => self.skip(i, &e),
            }
        }
        for i in self.opening.keys().copied().collect::<Vec<_>>() {
            let Some((mut player, since)) = self.opening.remove(&i) else { continue };
            match player.poll() {
                Ok(Some(image)) => {
                    let texts = player.texts();
                    self.insert(ctx, i, image, texts, Some(Movie { player, used: false, broken: false }));
                }
                Ok(None) if since.elapsed() < MOVIE_PATIENCE => _ = self.opening.insert(i, (player, since)),
                Ok(None) => self.skip(i, "it takes too long to open"),
                Err(e) => self.skip(i, &e),
            }
        }
        if self.order.is_empty() {
            return;
        }
        let near = [self.at(0), self.at(1), self.at(2), self.at(-1)];
        // Open movies are heavy, so only the next one is kept ready.
        let near_movies = [near[0], near[1]];
        let (shown, previous) = (self.shown, self.previous);
        self.slides.retain(|i, slide| {
            Some(*i) == shown
                || Some(*i) == previous
                || match &slide.movie {
                    Some(movie) => !movie.used && near_movies.contains(i),
                    None => near.contains(i),
                }
        });
        self.opening.retain(|i, _| near_movies.contains(i));
        for i in near_movies {
            if movie::is_movie(&self.files[i]) && !self.slides.contains_key(&i) && !self.opening.contains_key(&i) {
                match Player::open(&self.files[i], max) {
                    Ok(player) => _ = self.opening.insert(i, (player, Instant::now())),
                    Err(e) => {
                        self.skip(i, &e);
                        ctx.request_repaint();
                        return; // `near` is no longer right
                    }
                }
            }
        }
        self.loader.request(
            near.iter()
                .enumerate()
                .filter(|(n, i)| !near[..*n].contains(i) && !self.slides.contains_key(i))
                .map(|(_, i)| *i)
                .filter(|&i| !movie::is_movie(&self.files[i])),
            max,
        );
        let target = near[0];
        if self.shown != Some(target) && self.slides.contains_key(&target) {
            self.previous = self.shown.replace(target);
            self.shown_at = Instant::now();
        }
        for (i, slide) in &mut self.slides {
            let Some(movie) = &mut slide.movie else { continue };
            let on = self.shown == Some(*i);
            movie.used |= on;
            // Going to another slide silences this one, even while that is still loading.
            movie.player.set_playing(on && playing && *i == target);
            if on && !movie.broken {
                match movie.player.poll() {
                    Ok(Some(image)) => slide.texture.set(image, TextureOptions::LINEAR),
                    Ok(None) => {}
                    Err(e) => {
                        eprintln!("Stopped {}: {e}", self.files[*i].display());
                        movie.broken = true;
                    }
                }
            }
        }
    }

    fn movie(&self) -> Option<&Movie> {
        self.slides.get(&self.shown?)?.movie.as_ref()
    }

    /// Whether it is time for the next slide: movies play to the end.
    fn over(&self, seconds: f32) -> bool {
        match self.movie() {
            Some(movie) => movie.broken || movie.player.ended(),
            None => self.shown_at.elapsed().as_secs_f32() >= seconds,
        }
    }

    fn advance(&mut self) {
        self.step(1);
        // A movie that is all there is plays over and over.
        if self.shown == Some(self.at(0))
            && let Some(movie) = self.shown.and_then(|i| self.slides.get_mut(&i)?.movie.as_mut())
            && !movie.broken
        {
            movie.player.restart();
        }
    }
}

struct App {
    settings: Settings,
    saved: Settings,
    show: Option<Show>,
    message: Option<String>,
    playing: bool,
    dragging: bool,
    last_activity: Instant,
    /// Monitors are only known once the window exists.
    placed: bool,
    last_fit: Instant,
    /// Present while voice commands are on.
    listener: Option<voice::Listener>,
    heard: Option<(voice::Command, Instant)>,
    window_title: &'static str,
    _awake: KeepAwake,
}

impl App {
    fn new(ctx: &egui::Context) -> Self {
        install_font(ctx);
        ctx.set_theme(egui::Theme::Dark);
        let settings = Settings::load();
        let mut app = Self {
            saved: settings.clone(),
            settings,
            show: None,
            message: None,
            playing: true,
            dragging: false,
            last_activity: Instant::now(),
            placed: false,
            last_fit: Instant::now(),
            listener: None,
            heard: None,
            window_title: "",
            _awake: KeepAwake::start(),
        };
        // What to show: something dropped on the program, else the files the
        // program sits next to, else the folder used last time.
        if let Some(arg) = std::env::args_os().nth(1).map(PathBuf::from) {
            app.open(&arg, ctx);
        } else if let Some(dir) = program_folder().filter(|d| !loader::list_files(d, false).is_empty()) {
            app.open(&dir, ctx);
        } else if let Some(dir) = app.settings.folder.clone().filter(|d| d.is_dir()) {
            app.open(&dir, ctx);
        }
        app.restart_listener(ctx);
        app
    }

    fn restart_listener(&mut self, ctx: &egui::Context) {
        let microphone = self.settings.microphone.as_ref().map(|(id, _)| id.clone());
        self.listener = self.settings.voice.then(|| voice::Listener::start(microphone, ctx.clone()));
    }

    fn voice_commands(&mut self) {
        while let Some(command) = self.listener.as_ref().and_then(|l| l.poll()) {
            self.heard = Some((command, Instant::now()));
            match command {
                voice::Command::Pause => self.playing = false,
                voice::Command::Play => self.playing = true,
                voice::Command::Back => self.step(-1),
            }
        }
    }

    fn voice_controls(&mut self, ui: &mut egui::Ui) {
        let before = (self.settings.voice, self.settings.microphone.clone());
        ui.checkbox(&mut self.settings.voice, "Voice commands")
            .on_hover_text("Say “slideshow pause”, “slideshow play” or “slideshow back”");
        if let Some(listener) = &self.listener {
            let status = listener.status();
            let chosen = &mut self.settings.microphone;
            let name = chosen.as_ref().map_or("Default microphone", |(_, name)| name).to_owned();
            egui::ComboBox::from_id_salt("microphone").width(260.0).truncate().selected_text(name).show_ui(ui, |ui| {
                ui.selectable_value(chosen, None, "Default microphone");
                for microphone in status.microphones {
                    let name = microphone.1.clone();
                    ui.selectable_value(chosen, Some(microphone), name);
                }
            });
            match status.error {
                Some(error) => _ = ui.colored_label(Color32::LIGHT_RED, error),
                None => {
                    // Moves with the sound, to show that the right microphone is chosen.
                    ui.add(egui::ProgressBar::new(listener.level()).desired_width(100.0));
                    ui.ctx().request_repaint_after(Duration::from_millis(60));
                    match self.heard {
                        Some((command, at)) if at.elapsed() < Duration::from_secs(4) => {
                            ui.label(format!("Heard “{command:?}”"))
                        }
                        _ => ui.weak("“Slideshow pause / play / back”"),
                    };
                }
            }
        }
        if before != (self.settings.voice, self.settings.microphone.clone()) {
            self.restart_listener(ui.ctx());
        }
    }

    fn open(&mut self, path: &Path, ctx: &egui::Context) {
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
        let (folder, start) = match path.parent() {
            Some(parent) if path.is_file() => (parent, Some(path.as_path())),
            _ => (path.as_path(), None),
        };
        match Show::open(folder, start, self.settings.shuffle, ctx) {
            Some(show) => {
                self.show = Some(show);
                self.message = None;
                self.playing = true;
                self.settings.folder = Some(folder.to_owned());
            }
            None => self.message = Some(format!("No pictures or movies found in {}", folder.display())),
        }
    }

    fn choose_folder(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let mut dialog = rfd::FileDialog::new().set_title("Choose the folder with your pictures and movies");
        if let Some(window) = frame.winit_window() {
            dialog = dialog.set_parent(window.as_ref());
        }
        if let Some(dir) = self.settings.folder.as_ref().filter(|d| d.is_dir()) {
            dialog = dialog.set_directory(dir);
        }
        if let Some(dir) = dialog.pick_folder() {
            self.open(&dir, ctx);
        }
        self.last_activity = Instant::now();
    }

    /// On first run, go to the screen used last time.
    fn place(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some(window) = frame.winit_window() else { return };
        self.placed = true;
        let current = window.current_monitor().and_then(|m| m.name());
        if self.settings.monitor.is_some() && self.settings.monitor != current {
            let mut names = window.available_monitors().map(|m| m.name());
            if let Some(i) = names.position(|n| n == self.settings.monitor) {
                ctx.send_viewport_cmd(ViewportCommand::SetMonitor(i));
            }
        }
    }

    /// Windows leaves a full-screen window at its old size when the display changes,
    /// for example when a projector is plugged in.
    fn refit(&mut self, frame: &eframe::Frame) {
        use winit::window::Fullscreen::Borderless;
        if !cfg!(windows) || self.last_fit.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.last_fit = Instant::now();
        let Some(window) = frame.winit_window() else { return };
        let Some(monitor) = window.current_monitor() else { return };
        if window.fullscreen().is_some()
            && window.is_minimized() != Some(true)
            && window.outer_size() != monitor.size()
        {
            window.set_fullscreen(None);
            window.set_fullscreen(Some(Borderless(Some(monitor))));
        }
    }

    fn next_monitor(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some(window) = frame.winit_window() else { return };
        let monitors: Vec<_> = window.available_monitors().collect();
        let current = window.current_monitor();
        let at = monitors.iter().position(|m| Some(m) == current.as_ref()).unwrap_or(0);
        if monitors.len() > 1 {
            let next = (at + 1) % monitors.len();
            self.settings.monitor = monitors[next].name();
            ctx.send_viewport_cmd(ViewportCommand::SetMonitor(next));
        }
    }

    fn step(&mut self, offset: isize) {
        if let Some(show) = &mut self.show {
            show.step(offset);
        }
    }

    fn keys(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        // Consumed up front, so that a button or slider clicked earlier can't react to them.
        let hit = |keys: &[Key]| {
            ctx.input_mut(|i| keys.iter().any(|&k| i.consume_key(Modifiers::NONE, k)))
        };
        if hit(&[Key::Escape, Key::Q]) {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        if hit(&[Key::Space, Key::P]) {
            self.playing = !self.playing;
            self.last_activity = Instant::now();
        }
        // Page Up/Down are what presentation clickers send.
        if hit(&[Key::ArrowRight, Key::ArrowDown, Key::PageDown, Key::Enter, Key::N]) {
            self.step(1);
        }
        if hit(&[Key::ArrowLeft, Key::ArrowUp, Key::PageUp, Key::Backspace]) {
            self.step(-1);
        }
        if hit(&[Key::Home])
            && let Some(show) = &mut self.show
        {
            show.pos = 0;
        }
        if hit(&[Key::T]) {
            self.settings.show_title = !self.settings.show_title;
        }
        if hit(&[Key::D]) {
            if self.settings.show_title {
                self.settings.text = self.settings.text.next();
            }
            self.settings.show_title = true;
        }
        if hit(&[Key::S]) {
            self.toggle_shuffle();
        }
        if hit(&[Key::F, Key::F11]) {
            let full = frame.winit_window().is_some_and(|w| w.fullscreen().is_some());
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!full));
        }
        if hit(&[Key::M]) {
            self.next_monitor(ctx, frame);
        }
        if hit(&[Key::O]) {
            self.choose_folder(ctx, frame);
        }
    }

    fn toggle_shuffle(&mut self) {
        self.settings.shuffle = !self.settings.shuffle;
        if let Some(show) = &mut self.show {
            show.reorder(self.settings.shuffle);
        }
    }

    fn welcome(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame) {
        let screen = ui.max_rect();
        let text = |ui: &egui::Ui, y: f32, size: f32, s: &str| {
            let at = screen.center() + vec2(0.0, y);
            ui.painter().text(at, Align2::CENTER_CENTER, s, FontId::proportional(size), Color32::WHITE);
        };
        text(ui, -110.0, 44.0, "Title Slideshow");
        let hint = "Choose a folder of pictures and movies, or drop one here.  Esc to quit.";
        text(ui, -50.0, 20.0, self.message.as_deref().unwrap_or(hint));
        let button = egui::Button::new(egui::RichText::new("Choose folder…").size(26.0));
        let rect = Rect::from_center_size(screen.center() + vec2(0.0, 30.0), vec2(260.0, 64.0));
        if ui.put(rect, button).clicked() {
            self.choose_folder(ui.ctx(), frame);
        }
    }

    fn draw_title(&mut self, ui: &mut egui::Ui, text: &[(String, f32)], alpha: f32, interactive: bool) {
        let screen = ui.max_rect();
        let pad = screen.height() * 0.014 * vec2(1.6, 1.0);
        let wrap = screen.width() * self.settings.title_width - 2.0 * pad.x;
        let mut size = self.settings.title_size * screen.height();
        let galley = loop {
            let mut job = egui::text::LayoutJob::default();
            job.wrap.max_width = wrap;
            for (n, (paragraph, scale)) in text.iter().enumerate() {
                let format = egui::TextFormat::simple(FontId::proportional(size * scale), Color32::WHITE);
                if n > 0 {
                    job.append("\n", 0.0, format.clone());
                }
                job.append(paragraph, 0.0, format);
            }
            job.halign = Align::Center;
            let galley = ui.fonts_mut(|f| f.layout_job(job));
            if galley.size().y <= screen.height() * MAX_TITLE_HEIGHT || size < 9.0 {
                break galley;
            }
            size *= 0.92;
        };
        let area = galley.size() + 2.0 * pad;
        let free = (screen.size() - area).max(Vec2::ZERO);
        let [x, y] = self.settings.title_pos;
        let mut rect = Rect::from_min_size(screen.min + free * vec2(x, y), area);

        if interactive {
            let response = ui.interact(rect, ui.scope_id().with("title"), Sense::drag());
            self.dragging = response.dragged();
            if response.dragged() {
                // Work from where the drag began, so that snapping doesn't lose movement.
                let id = response.id;
                let pointer = response.interact_pointer_pos().unwrap_or(rect.center());
                if response.drag_started() {
                    let press = ui.input(|i| i.pointer.press_origin()).unwrap_or(pointer);
                    ui.data_mut(|d| d.insert_temp(id, press - rect.min));
                }
                let grab: Vec2 = ui.data(|d| d.get_temp(id)).unwrap_or(area / 2.0);
                let min = pointer - grab - screen.min;
                if free.x > 1.0 {
                    let x = (min.x / free.x).clamp(0.0, 1.0);
                    let near_center = (min.x - free.x / 2.0).abs() < screen.width() * 0.012;
                    self.settings.title_pos[0] = if near_center { 0.5 } else { x };
                }
                if free.y > 1.0 {
                    self.settings.title_pos[1] = (min.y / free.y).clamp(0.0, 1.0);
                }
                let [x, y] = self.settings.title_pos;
                rect = Rect::from_min_size(screen.min + free * vec2(x, y), area);
                ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            } else if response.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::Grab);
            }
            if response.contains_pointer() {
                let scroll = ui.input(|i| i.smooth_scroll_delta().y);
                self.settings.title_size = (self.settings.title_size * (scroll * 0.002).exp())
                    .clamp(*TITLE_SIZE.start(), *TITLE_SIZE.end());
            }
            if response.dragged() || (response.hovered() && self.controls_visible()) {
                let stroke = Stroke::new(2.0, Color32::from_white_alpha(200));
                ui.painter().rect_stroke(rect, pad.y, stroke, StrokeKind::Outside);
            }
        }

        let painter = ui.painter();
        let fill = Color32::from_black_alpha((self.settings.title_box * 255.0) as u8);
        painter.rect_filled(rect, pad.y, fill.gamma_multiply(alpha));
        let at = rect.min + pad - galley.rect.min.to_vec2();
        // A shadow keeps the text readable on bright pictures without the box.
        let shadow = Color32::from_black_alpha(220).gamma_multiply(alpha);
        let offset = Vec2::splat((size * 0.05).max(1.0));
        painter.galley_with_override_text_color(at + offset, galley.clone(), shadow);
        painter.galley_with_override_text_color(at, galley, Color32::WHITE.gamma_multiply(alpha));
    }

    fn controls_visible(&self) -> bool {
        self.last_activity.elapsed() < CONTROLS_VISIBLE
    }

    fn controls(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some(show) = &self.show else { return };
        let count = format!("{} / {}", show.pos + 1, show.order.len());
        // Stay out of the title's way.
        let (align, y) = if self.settings.show_title && self.settings.title_pos[1] > 0.5 {
            (Align2::CENTER_TOP, 16.0)
        } else {
            (Align2::CENTER_BOTTOM, -16.0)
        };
        let area = egui::Area::new(egui::Id::unique("controls"))
            .order(egui::Order::Foreground)
            .constrain(true)
            .anchor(align, vec2(0.0, y));
        let response = area.show(ctx, |ui| {
            egui::Frame::popup(ui.style()).inner_margin(12.0).show(ui, |ui| {
                ui.style_mut().override_font_id = Some(FontId::proportional(17.0));
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                ui.spacing_mut().button_padding = vec2(10.0, 6.0);
                ui.spacing_mut().slider_width = 120.0;
                ui.horizontal(|ui| {
                    if ui.button("Back").clicked() {
                        self.step(-1);
                    }
                    if ui.button(if self.playing { "Pause" } else { "Play" }).clicked() {
                        self.playing = !self.playing;
                    }
                    if ui.button("Next").clicked() {
                        self.step(1);
                    }
                    ui.label(count);
                    ui.separator();
                    ui.label("Seconds");
                    ui.add(
                        egui::DragValue::new(&mut self.settings.seconds).range(1.0..=120.0).speed(0.1).max_decimals(1),
                    );
                    if ui.selectable_label(self.settings.shuffle, "Shuffle").clicked() {
                        self.toggle_shuffle();
                    }
                    ui.separator();
                    if ui.button("Folder…").clicked() {
                        self.choose_folder(ctx, frame);
                    }
                    let monitors = frame.winit_window().map_or(0, |w| w.available_monitors().count());
                    if monitors > 1 && ui.button("Other screen").clicked() {
                        self.next_monitor(ctx, frame);
                    }
                    if ui.button("Quit").clicked() {
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("Show");
                    let slide = self.show.as_ref().and_then(|s| s.slides.get(&s.shown?));
                    let s = &mut self.settings;
                    for (text, label) in Text::ALL {
                        // Hovering previews what this would say on the current picture.
                        let preview = slide.map_or(Vec::new(), |s| text.of(s));
                        let preview: Vec<_> = preview.into_iter().map(|(t, _)| t).collect();
                        let on = s.show_title && s.text == text;
                        let mut button = ui.selectable_label(on, label);
                        if !preview.is_empty() {
                            button = button.on_hover_text(preview.join("\n"));
                        }
                        if button.clicked() {
                            s.text = text;
                            s.show_title = true;
                        }
                    }
                    if ui.selectable_label(!s.show_title, "Nothing").clicked() {
                        s.show_title = false;
                    }
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let s = &mut self.settings;
                    ui.add_enabled_ui(s.show_title, |ui| {
                        for (label, value, range) in [
                            ("Size", &mut s.title_size, TITLE_SIZE),
                            ("Width", &mut s.title_width, 0.2..=1.0),
                            ("Box", &mut s.title_box, 0.0..=1.0),
                        ] {
                            ui.label(label);
                            ui.add(egui::Slider::new(value, range).show_value(false));
                        }
                        if ui.button("Top").clicked() {
                            s.title_pos = [0.5, 0.02];
                        }
                        if ui.button("Bottom").clicked() {
                            s.title_pos = [0.5, 0.98];
                        }
                        ui.weak("or drag it");
                    });
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| self.voice_controls(ui));
            });
        });
        if response.response.contains_pointer()
            || ctx.egui_is_using_pointer()
            || egui::Popup::is_any_open(ctx)
        {
            self.last_activity = Instant::now();
        }
    }
}

impl eframe::App for App {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 1.0]
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let screen = ctx.content_rect();
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(screen));
        let ui = &mut ui;
        ui.set_clip_rect(screen);
        ui.painter().rect_filled(screen, 0.0, Color32::BLACK);

        if !self.placed {
            self.place(&ctx, frame);
        }
        self.refit(frame);
        if ctx.input(|i| i.pointer.delta() != Vec2::ZERO || i.pointer.any_down()) {
            self.last_activity = Instant::now();
        }
        self.keys(&ctx, frame);
        self.voice_commands();
        let title = if self.playing { "Title Slideshow" } else { "Title Slideshow (paused)" };
        if self.window_title != title {
            self.window_title = title;
            ctx.send_viewport_cmd(ViewportCommand::Title(title.into()));
        }
        if let Some(path) = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_owned())) {
            self.open(&path, &ctx);
        }

        let pixels = screen.size() * ctx.pixels_per_point();
        let max = [pixels.x, pixels.y].map(|v| (v.round() as u32).clamp(640, 8192));
        if let Some(show) = &mut self.show {
            show.update(&ctx, max, self.playing);
            if show.order.is_empty() {
                self.show = None;
                self.message = Some("None of the pictures or movies in that folder could be opened.".into());
            }
        }

        let Some(show) = &mut self.show else {
            self.welcome(ui, frame);
            return;
        };

        let age = show.shown_at.elapsed().as_secs_f32();
        let fade = (age / FADE).min(1.0);
        if fade >= 1.0 {
            show.previous = None;
        }
        let layers = [(show.previous, 1.0 - fade), (show.shown, fade)];
        for (i, alpha) in layers {
            if let Some(slide) = i.and_then(|i| show.slides.get(&i)) {
                draw_picture(ui, screen, &slide.texture, alpha);
            }
        }
        let titles = layers.map(|(i, alpha)| {
            (i.and_then(|i| show.slides.get(&i)).map_or(Vec::new(), |s| self.settings.text.of(s)), alpha)
        });

        // Move on, unless someone is busy with the title.
        let waiting = show.shown != Some(show.at(0));
        if self.dragging {
            show.shown_at = show.shown_at.max(Instant::now() - Duration::from_secs_f32(FADE));
        } else if self.playing && !waiting && show.over(self.settings.seconds) {
            show.advance();
            ctx.request_repaint();
        }

        let (movie, opening) = (show.movie().is_some(), !show.opening.is_empty());

        let had_title = !titles[1].0.is_empty();
        if self.settings.show_title {
            for (n, (title, alpha)) in titles.into_iter().enumerate() {
                if !title.is_empty() {
                    self.draw_title(ui, &title, alpha, n == 1);
                }
            }
        }
        if !had_title || !self.settings.show_title {
            self.dragging = false;
        }
        if self.controls_visible() {
            if !self.dragging {
                self.controls(&ctx, frame);
            }
        } else {
            ctx.set_cursor_icon(CursorIcon::None);
        }

        // Save once a change is finished rather than on every mouse move.
        if self.settings != self.saved && !ctx.input(|i| i.pointer.any_down()) {
            self.settings.save();
            self.saved = self.settings.clone();
        }

        // Sleep until something is due to change.
        let until = |t: f32| Duration::from_secs_f32(t.max(0.0));
        if opening {
            ctx.request_repaint_after(Duration::from_millis(20));
        }
        if fade < 1.0 {
            ctx.request_repaint();
        } else {
            if movie && self.playing {
                ctx.request_repaint();
            } else if self.playing && !waiting {
                ctx.request_repaint_after(until(self.settings.seconds - age));
            }
            if self.controls_visible() {
                ctx.request_repaint_after(CONTROLS_VISIBLE.saturating_sub(self.last_activity.elapsed()));
            }
        }
    }

    fn on_exit(&mut self) {
        self.settings.save();
    }
}

fn draw_picture(ui: &egui::Ui, screen: Rect, texture: &TextureHandle, alpha: f32) {
    let size = texture.resolution_vec2();
    let scale = (screen.size() / size).min_elem();
    let rect = Rect::from_center_size(screen.center(), size * scale);
    let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
    ui.painter().image(texture.id(), rect, uv, Color32::WHITE.gamma_multiply(alpha));
}

/// The folder the program is in, unless that is a place programs just happen to land.
fn program_folder() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    // On a Mac, step out of Title Slideshow.app/Contents/MacOS.
    let exe = exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app")).unwrap_or(&exe);
    let dir = exe.parent()?.to_owned();
    let skip = [dirs::download_dir(), dirs::desktop_dir(), dirs::home_dir()];
    (!skip.contains(&Some(dir.clone()))).then_some(dir)
}

/// Use a sturdier font than egui's default, for reading from across a room.
fn install_font(ctx: &egui::Context) {
    let windows = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    let candidates = [
        format!("{windows}\\Fonts\\seguisb.ttf"),
        format!("{windows}\\Fonts\\arialbd.ttf"),
        "/System/Library/Fonts/Supplemental/Arial Bold.ttf".into(),
    ];
    if let Some(bytes) = candidates.iter().find_map(|p| std::fs::read(p).ok()) {
        let mut fonts = egui::FontDefinitions::default();
        fonts.font_data.insert("system".into(), Arc::new(egui::FontData::from_owned(bytes)));
        fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "system".into());
        ctx.set_fonts(fonts);
    }
}

/// Stops the screen from going to sleep while the program runs.
struct KeepAwake {
    #[cfg(target_os = "macos")]
    _caffeinate: Option<std::process::Child>,
}

impl KeepAwake {
    #[cfg(target_os = "macos")]
    fn start() -> Self {
        let pid = std::process::id().to_string();
        Self { _caffeinate: std::process::Command::new("caffeinate").args(["-d", "-w", &pid]).spawn().ok() }
    }

    #[cfg(windows)]
    fn start() -> Self {
        use windows_sys::Win32::System::Power::*;
        // SAFETY: plain system call; lasts until this (the main) thread ends.
        unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED) };
        Self {}
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    fn start() -> Self {
        Self {}
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Title Slideshow")
            // No inner size: on Windows it would be applied after, and undo, full screen.
            .with_fullscreen(true),
        ..Default::default()
    };
    eframe::run_native("Title Slideshow", options, Box::new(|cc| Ok(Box::new(App::new(&cc.egui_ctx)))))
}

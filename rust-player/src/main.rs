use std::{
    env, fs,
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};

#[cfg(unix)]
use std::os::unix::net::UnixStream;

#[cfg(unix)]
type MpvIpcStream = UnixStream;
#[cfg(windows)]
type MpvIpcStream = fs::File;

use anyhow::{anyhow, Context, Result};
use crossterm::{
    event::{
        self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyModifiers,
        MouseButton, MouseEvent, MouseEventKind,
    },
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use image::{imageops::FilterType, RgbImage};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Alignment, Constraint, Direction, Layout, Position, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Tabs, Wrap},
    Frame, Terminal,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const BUILD_COMMIT: &str = env!("TUNE_TUI_BUILD_COMMIT");
const UPDATE_CHECK_INTERVAL: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Theme {
    #[default]
    RosePine,
    Catppuccin,
    TokyoNight,
    Green,
}

#[derive(Clone, Copy)]
struct Palette {
    accent: Color,
    text: Color,
    muted: Color,
    border: Color,
    background: Color,
    selected_text: Color,
}

impl Theme {
    fn next(self) -> Self {
        match self {
            Self::RosePine => Self::Catppuccin,
            Self::Catppuccin => Self::TokyoNight,
            Self::TokyoNight => Self::Green,
            Self::Green => Self::RosePine,
        }
    }

    fn previous(self) -> Self {
        match self {
            Self::RosePine => Self::Green,
            Self::Catppuccin => Self::RosePine,
            Self::TokyoNight => Self::Catppuccin,
            Self::Green => Self::TokyoNight,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::RosePine => "Rose Pine",
            Self::Catppuccin => "Catppuccin Mocha",
            Self::TokyoNight => "Tokyo Night",
            Self::Green => "Green",
        }
    }

    fn palette(self) -> Palette {
        match self {
            Self::RosePine => Palette {
                accent: Color::Rgb(196, 167, 231),
                text: Color::Rgb(224, 222, 244),
                muted: Color::Rgb(144, 140, 170),
                border: Color::Rgb(82, 79, 103),
                background: Color::Rgb(25, 23, 36),
                selected_text: Color::Rgb(25, 23, 36),
            },
            Self::Catppuccin => Palette {
                accent: Color::Rgb(203, 166, 247),
                text: Color::Rgb(205, 214, 244),
                muted: Color::Rgb(166, 173, 200),
                border: Color::Rgb(88, 91, 112),
                background: Color::Rgb(30, 30, 46),
                selected_text: Color::Rgb(30, 30, 46),
            },
            Self::TokyoNight => Palette {
                accent: Color::Rgb(122, 162, 247),
                text: Color::Rgb(192, 202, 245),
                muted: Color::Rgb(169, 177, 214),
                border: Color::Rgb(59, 66, 97),
                background: Color::Rgb(26, 27, 38),
                selected_text: Color::Rgb(26, 27, 38),
            },
            Self::Green => Palette {
                accent: Color::Rgb(130, 220, 145),
                text: Color::Rgb(216, 240, 220),
                muted: Color::Rgb(143, 191, 150),
                border: Color::Rgb(57, 91, 63),
                background: Color::Rgb(17, 30, 20),
                selected_text: Color::Rgb(17, 30, 20),
            },
        }
    }
}

#[cfg(windows)]
fn app_data_dir() -> PathBuf {
    env::var_os("LOCALAPPDATA")
        .or_else(|| env::var_os("APPDATA"))
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("USERPROFILE")
                .map(|home| PathBuf::from(home).join("AppData/Local"))
        })
        .unwrap_or_else(|| PathBuf::from("."))
        .join("tune-tui")
}

#[cfg(not(windows))]
fn app_data_dir() -> PathBuf {
    env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("tune-tui")
}

#[cfg(windows)]
fn mpv_ipc_path() -> PathBuf {
    PathBuf::from(format!(r"\\.\pipe\tune-tui-{}", std::process::id()))
}

#[cfg(unix)]
fn mpv_ipc_path() -> PathBuf {
    env::temp_dir().join(format!("tune-tui-{}.sock", std::process::id()))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Track {
    id: String,
    title: String,
    uploader: String,
    duration: Option<f64>,
    url: String,
    #[serde(default)]
    thumbnail_url: Option<String>,
}

impl Track {
    fn from_entry(value: &Value) -> Option<Self> {
        let id = value.get("id")?.as_str()?.to_owned();
        let url = value
            .get("webpage_url")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| format!("https://www.youtube.com/watch?v={id}"));
        let thumbnail_url = value
            .get("thumbnails")
            .and_then(Value::as_array)
            .and_then(|thumbnails| {
                thumbnails.iter().max_by_key(|thumbnail| {
                    thumbnail.get("width").and_then(Value::as_u64).unwrap_or(0)
                        * thumbnail.get("height").and_then(Value::as_u64).unwrap_or(0)
                })
            })
            .and_then(|thumbnail| thumbnail.get("url"))
            .and_then(Value::as_str)
            .or_else(|| value.get("thumbnail").and_then(Value::as_str))
            .map(str::to_owned)
            .or_else(|| Some(format!("https://i.ytimg.com/vi/{id}/maxresdefault.jpg")));
        Some(Self {
            id,
            title: value.get("title")?.as_str()?.to_owned(),
            uploader: value
                .get("channel")
                .or_else(|| value.get("uploader"))
                .and_then(Value::as_str)
                .unwrap_or("Unknown channel")
                .to_owned(),
            duration: value.get("duration").and_then(Value::as_f64),
            url,
            thumbnail_url,
        })
    }

    fn thumbnail_urls(&self) -> Vec<String> {
        let mut urls = vec![format!(
            "https://i.ytimg.com/vi/{}/maxresdefault.jpg",
            self.id
        )];
        if let Some(url) = &self.thumbnail_url {
            urls.push(url.clone());
        }
        for quality in ["sddefault", "hq720", "hqdefault"] {
            urls.push(format!(
                "https://i.ytimg.com/vi/{}/{quality}.jpg",
                self.id
            ));
        }
        let mut unique = Vec::with_capacity(urls.len());
        for url in urls {
            if !unique.contains(&url) {
                unique.push(url);
            }
        }
        unique
    }
}

fn download_best_thumbnail(urls: &[String]) -> (Option<Vec<u8>>, Option<RgbImage>) {
    let mut best: Option<(u64, Vec<u8>, RgbImage)> = None;
    for url in urls {
        let Some(bytes) = Command::new("curl")
            .args([
                "--location",
                "--fail",
                "--silent",
                "--show-error",
                "--connect-timeout",
                "3",
                "--max-time",
                "8",
                url.as_str(),
            ])
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| output.stdout)
        else {
            continue;
        };
        let Ok(decoded) = image::load_from_memory(&bytes) else {
            continue;
        };
        let image = decoded.to_rgb8();
        let pixels = u64::from(image.width()) * u64::from(image.height());
        if best.as_ref().map_or(true, |(best_pixels, _, _)| pixels > *best_pixels) {
            best = Some((pixels, bytes, image));
        }
        if pixels >= 640 * 360 {
            break;
        }
    }
    best.map_or((None, None), |(_, bytes, image)| (Some(bytes), Some(image)))
}

enum SearchMessage {
    Finished(Result<Vec<Track>, String>),
}

enum UpdateMessage {
    Checked(Option<bool>),
}

struct ThumbnailMessage {
    track_id: String,
    image: Option<RgbImage>,
    bytes: Option<Vec<u8>>,
}

struct App {
    query: String,
    input_active: bool,
    tab: usize,
    results: Vec<Track>,
    history: Vec<Track>,
    selected: usize,
    list_offset: usize,
    last_click: Option<(usize, Instant)>,
    status: String,
    current: Option<Track>,
    queue: Vec<Track>,
    queue_index: usize,
    ipc_path: PathBuf,
    mpv: Option<Child>,
    mpv_log_path: PathBuf,
    load_started: Option<Instant>,
    search_tx: Sender<SearchMessage>,
    search_rx: Receiver<SearchMessage>,
    searching: bool,
    update_tx: Sender<UpdateMessage>,
    update_rx: Receiver<UpdateMessage>,
    update_checking: bool,
    update_available: bool,
    last_update_check: Option<Instant>,
    update_requested: bool,
    thumbnail_tx: Sender<ThumbnailMessage>,
    thumbnail_rx: Receiver<ThumbnailMessage>,
    requested_thumbnail_id: Option<String>,
    thumbnail: Option<RgbImage>,
    thumbnail_bytes: Option<Vec<u8>>,
    thumbnail_failed: bool,
    kitty_graphics: bool,
    chafa_available: bool,
    kitty_rendered: Option<(String, Rect)>,
    chafa_rendered: Option<(String, Rect)>,
    paused: bool,
    looping: bool,
    volume: f64,
    position: f64,
    duration: f64,
    last_poll: Instant,
    history_path: PathBuf,
    theme_path: PathBuf,
    theme: Theme,
}

impl App {
    fn new() -> Self {
        let (search_tx, search_rx) = mpsc::channel();
        let (update_tx, update_rx) = mpsc::channel();
        let (thumbnail_tx, thumbnail_rx) = mpsc::channel();
        let data_dir = app_data_dir();
        let history_path = data_dir.join("history.json");
        let mpv_log_path = data_dir.join("mpv.log");
        let theme_path = data_dir.join("theme.json");
        let theme = fs::read(&theme_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Theme>(&bytes).ok())
            .unwrap_or_default();
        let history = fs::read(&history_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Vec<Track>>(&bytes).ok())
            .unwrap_or_default();
        let has_history = !history.is_empty();
        let kitty_graphics = env::var_os("KITTY_WINDOW_ID").is_some()
            && Command::new("kitten")
                .arg("--version")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok();
        let chafa_available = Command::new("chafa")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok();
        let ipc_path = mpv_ipc_path();
        Self {
            query: String::new(),
            input_active: !has_history,
            tab: usize::from(has_history),
            results: Vec::new(),
            history,
            selected: 0,
            list_offset: 0,
            last_click: None,
            status: "Search YouTube uploads to get started".into(),
            current: None,
            queue: Vec::new(),
            queue_index: 0,
            ipc_path,
            mpv: None,
            mpv_log_path,
            load_started: None,
            search_tx,
            search_rx,
            searching: false,
            update_tx,
            update_rx,
            update_checking: false,
            update_available: false,
            last_update_check: None,
            update_requested: false,
            thumbnail_tx,
            thumbnail_rx,
            requested_thumbnail_id: None,
            thumbnail: None,
            thumbnail_bytes: None,
            thumbnail_failed: false,
            kitty_graphics,
            chafa_available,
            kitty_rendered: None,
            chafa_rendered: None,
            paused: false,
            looping: false,
            volume: 80.0,
            position: 0.0,
            duration: 0.0,
            last_poll: Instant::now(),
            history_path,
            theme_path,
            theme,
        }
    }

    fn sync_update_check(&mut self) {
        while let Ok(UpdateMessage::Checked(latest)) = self.update_rx.try_recv() {
            self.update_checking = false;
            self.update_available = latest.unwrap_or(false);
        }

        if BUILD_COMMIT == "unknown" || self.update_available || self.update_checking {
            return;
        }
        let check_due = self
            .last_update_check
            .map_or(true, |last_check| last_check.elapsed() >= UPDATE_CHECK_INTERVAL);
        if !check_due {
            return;
        }

        self.last_update_check = Some(Instant::now());
        self.update_checking = true;
        let tx = self.update_tx.clone();
        thread::spawn(move || {
            let _ = tx.send(UpdateMessage::Checked(remote_update_available()));
        });
    }

    fn start_search(&mut self) {
        let query = self.query.trim().to_owned();
        if query.is_empty() || self.searching {
            return;
        }
        self.searching = true;
        self.input_active = false;
        self.status = format!("Searching YouTube for: {query}");
        let tx = self.search_tx.clone();
        thread::spawn(move || {
            let result = search_youtube(&query).map_err(|e| format!("Search failed: {e:#}"));
            let _ = tx.send(SearchMessage::Finished(result));
        });
    }

    fn receive_search(&mut self) {
        if let Ok(SearchMessage::Finished(result)) = self.search_rx.try_recv() {
            self.searching = false;
            match result {
                Ok(tracks) if tracks.is_empty() => {
                    self.results.clear();
                    self.status = "No matching videos found".into();
                }
                Ok(tracks) => {
                    self.results = tracks;
                    self.selected = 0;
                    self.tab = 0;
                    self.status = format!(
                        "Found {} uploads · Enter plays · ↑/↓ selects",
                        self.results.len()
                    );
                }
                Err(error) => self.status = error,
            }
        }
    }

    fn sync_thumbnail(&mut self) {
        if let Ok(message) = self.thumbnail_rx.try_recv() {
            if self.requested_thumbnail_id.as_deref() == Some(message.track_id.as_str()) {
                self.thumbnail_failed = message.image.is_none();
                self.thumbnail = message.image;
                self.thumbnail_bytes = message.bytes;
            }
        }
        let selected = self.visible_tracks().get(self.selected).cloned();
        let next_id = selected.as_ref().map(|track| track.id.clone());
        if next_id == self.requested_thumbnail_id {
            return;
        }
        self.requested_thumbnail_id = next_id.clone();
        self.thumbnail = None;
        self.thumbnail_bytes = None;
        self.thumbnail_failed = false;
        let (Some(track), Some(track_id)) = (selected, next_id) else {
            return;
        };
        let urls = track.thumbnail_urls();
        let tx = self.thumbnail_tx.clone();
        thread::spawn(move || {
            let (bytes, image) = download_best_thumbnail(&urls);
            let _ = tx.send(ThumbnailMessage {
                track_id,
                image,
                bytes,
            });
        });
    }

    fn visible_tracks(&self) -> &[Track] {
        if self.tab == 0 {
            &self.results
        } else {
            &self.history
        }
    }

    fn play_selected(&mut self) {
        let list = self.visible_tracks();
        if list.is_empty() {
            self.status = "Nothing to play in this list".into();
            return;
        }
        let index = self.selected.min(list.len() - 1);
        let queue = list.to_vec();
        self.queue_index = index;
        self.queue = queue;
        let track = self.queue[index].clone();
        if let Err(error) = self.play_track(track) {
            self.status = format!("Could not start playback: {error:#}");
        }
    }

    fn play_track(&mut self, track: Track) -> Result<()> {
        self.ensure_mpv()?;
        mpv_command(&self.ipc_path, json!(["loadfile", track.url, "replace"]))?;
        self.current = Some(track.clone());
        self.position = 0.0;
        self.duration = track.duration.unwrap_or(0.0);
        self.paused = false;
        self.load_started = Some(Instant::now());
        self.status = format!("Loading: {}", track.title);
        self.history.retain(|item| item.id != track.id);
        self.history.insert(0, track);
        self.history.truncate(100);
        if let Some(parent) = self.history_path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(
            &self.history_path,
            serde_json::to_vec_pretty(&self.history)?,
        )?;
        Ok(())
    }

    fn ensure_mpv(&mut self) -> Result<()> {
        let running = self
            .mpv
            .as_mut()
            .is_some_and(|child| child.try_wait().is_ok_and(|status| status.is_none()));
        if running && mpv_ipc_available(&self.ipc_path) {
            return Ok(());
        }
        if running {
            if let Some(child) = self.mpv.as_mut() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        self.mpv = None;
        remove_mpv_ipc_endpoint(&self.ipc_path);
        if let Some(parent) = self.mpv_log_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let _ = fs::remove_file(&self.mpv_log_path);
        let child = Command::new("mpv")
            .arg("--no-terminal")
            .arg("--idle=yes")
            .arg("--force-window=yes")
            .arg("--vid=auto")
            .arg("--ytdl=yes")
            .arg("--ytdl-format=bestvideo*+bestaudio/best")
            .arg(format!("--log-file={}", self.mpv_log_path.display()))
            .arg(format!("--input-ipc-server={}", self.ipc_path.display()))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("mpv is required (install mpv and yt-dlp)")?;
        self.mpv = Some(child);
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if mpv_ipc_available(&self.ipc_path) {
                return Ok(());
            }
            let exited = self
                .mpv
                .as_mut()
                .and_then(|child| child.try_wait().ok())
                .flatten();
            if let Some(status) = exited {
                let detail = mpv_log_error(&self.mpv_log_path)
                    .unwrap_or_else(|| "no MPV error details were logged".into());
                return Err(anyhow!("mpv exited with {status}: {detail}"));
            }
            thread::sleep(Duration::from_millis(30));
        }
        let detail = mpv_log_error(&self.mpv_log_path)
            .map(|message| format!(": {message}"))
            .unwrap_or_default();
        Err(anyhow!("mpv did not create its IPC socket{detail}"))
    }

    fn send(&mut self, command: Value) {
        if let Err(error) = mpv_command(&self.ipc_path, command) {
            self.status = format!("Player command failed: {error}");
        }
    }

    fn toggle_pause(&mut self) {
        self.paused = !self.paused;
        self.send(json!(["set_property", "pause", self.paused]));
        self.status = if self.paused { "Paused" } else { "Playing" }.into();
    }

    fn stop(&mut self) {
        if self.current.is_some() {
            self.send(json!(["stop"]));
            self.current = None;
            self.position = 0.0;
            self.duration = 0.0;
            self.paused = false;
            self.status = "Playback stopped".into();
        }
    }

    fn open_external(&mut self) {
        let track = self
            .current
            .clone()
            .or_else(|| self.visible_tracks().get(self.selected).cloned());
        let Some(track) = track else {
            self.status = "Search for or select a track before opening an external player".into();
            return;
        };
        let player = env::var("TUNE_TUI_EXTERNAL_PLAYER").unwrap_or_else(|_| "vlc".into());
        self.status = format!("Resolving a stream for {player}…");
        let result = external_stream_url(&track.url).and_then(|url| {
            Command::new(&player)
                .arg(url)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .with_context(|| format!("could not start external player '{player}'"))
        });
        self.status = match result {
            Ok(_) => format!("Opened in {player} · TUNE_TUI_EXTERNAL_PLAYER selects the player"),
            Err(error) => format!("External player failed: {error:#}"),
        };
    }

    fn seek(&mut self, delta: f64) {
        self.send(json!(["seek", delta, "relative"]));
        self.position = (self.position + delta).clamp(0.0, self.duration.max(0.0));
    }

    fn seek_to_ratio(&mut self, ratio: f64) {
        if self.current.is_none() || self.duration <= 0.0 {
            return;
        }
        self.position = (self.duration * ratio.clamp(0.0, 1.0)).clamp(0.0, self.duration);
        self.send(json!(["set_property", "time-pos", self.position]));
    }

    fn change_volume(&mut self, delta: f64) {
        self.volume = (self.volume + delta).clamp(0.0, 100.0);
        self.send(json!(["set_property", "volume", self.volume]));
        self.status = format!("Volume: {:.0}%", self.volume);
    }

    fn toggle_loop(&mut self) {
        self.looping = !self.looping;
        self.send(json!([
            "set_property",
            "loop-file",
            if self.looping { "inf" } else { "no" }
        ]));
        self.status = if self.looping {
            "Looping current track"
        } else {
            "Looping off"
        }
        .into();
    }

    fn cycle_theme(&mut self, reverse: bool) {
        self.theme = if reverse {
            self.theme.previous()
        } else {
            self.theme.next()
        };
        self.status = format!("Theme: {}", self.theme.name());
        if let Some(parent) = self.theme_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(bytes) = serde_json::to_vec_pretty(&self.theme) {
            let _ = fs::write(&self.theme_path, bytes);
        }
    }

    fn step_queue(&mut self, step: isize) {
        if self.queue.is_empty() {
            return;
        }
        let len = self.queue.len() as isize;
        self.queue_index = (self.queue_index as isize + step).rem_euclid(len) as usize;
        let track = self.queue[self.queue_index].clone();
        if let Err(error) = self.play_track(track) {
            self.status = format!("Could not play track: {error:#}");
        }
    }

    fn poll_player(&mut self) {
        if self.last_poll.elapsed() < Duration::from_millis(500) {
            return;
        }
        self.last_poll = Instant::now();
        if self.current.is_none() {
            return;
        }
        if let Some(value) = mpv_get(&self.ipc_path, "time-pos").and_then(|v| v.as_f64()) {
            self.position = value;
        }
        if let Some(value) = mpv_get(&self.ipc_path, "duration").and_then(|v| v.as_f64()) {
            self.duration = value;
        }
        if let Some(value) = mpv_get(&self.ipc_path, "pause").and_then(|v| v.as_bool()) {
            self.paused = value;
        }
        if let Some(value) = mpv_get(&self.ipc_path, "volume").and_then(|v| v.as_f64()) {
            self.volume = value;
        }
        if let Some(started) = self.load_started {
            if let Some(idle) = mpv_get(&self.ipc_path, "idle-active").and_then(|v| v.as_bool()) {
                if !idle {
                    self.load_started = None;
                    if let Some(error) = mpv_log_error(&self.mpv_log_path).filter(|line| {
                        line.contains("Error opening/initializing the VO window")
                            || line.contains("Could not initialize video output")
                    }) {
                        self.status = format!("Video output failed: {error}");
                    } else if let Some(track) = &self.current {
                        self.status = format!("Playing: {}", track.title);
                    }
                } else if started.elapsed() > Duration::from_secs(4) {
                    let reason = mpv_log_error(&self.mpv_log_path)
                        .unwrap_or_else(|| "MPV could not load this video".into());
                    self.status = format!("Playback failed: {reason}");
                    self.load_started = None;
                }
            }
        }
    }
}

fn mpv_log_error(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().and_then(|log| {
        log.lines()
            .rev()
            .find(|line| line.contains("][e]") || line.contains("][f]"))
            .map(str::trim)
            .map(str::to_owned)
    })
}

fn search_youtube(query: &str) -> Result<Vec<Track>> {
    let search = format!("ytsearch50:{query}");
    let output = Command::new("yt-dlp")
        .args([
            "--flat-playlist",
            "--dump-single-json",
            "--no-warnings",
            "--skip-download",
            &search,
        ])
        .output()
        .context("yt-dlp is required (install yt-dlp)")?;
    if !output.status.success() {
        return Err(anyhow!(String::from_utf8_lossy(&output.stderr)
            .trim()
            .to_owned()));
    }
    let data: Value =
        serde_json::from_slice(&output.stdout).context("yt-dlp returned invalid JSON")?;
    Ok(data
        .get("entries")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Track::from_entry)
        .collect())
}

fn external_stream_url(video_url: &str) -> Result<String> {
    let output = Command::new("yt-dlp")
        .args([
            "--no-warnings",
            "--no-playlist",
            "--format",
            "best",
            "--get-url",
            video_url,
        ])
        .output()
        .context("yt-dlp is required to resolve an external-player stream")?;
    if !output.status.success() {
        return Err(anyhow!(String::from_utf8_lossy(&output.stderr)
            .trim()
            .to_owned()));
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find(|line| !line.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| anyhow!("yt-dlp did not return a playable stream URL"))
}

fn mpv_command(path: &Path, command: Value) -> Result<()> {
    let mut stream = connect_mpv(path)?;
    set_ipc_read_timeout(&stream, Some(Duration::from_millis(500)))?;
    serde_json::to_writer(&mut stream, &json!({"command": command}))?;
    stream.write_all(b"\n")?;
    stream.flush()?;
    let mut response = String::new();
    BufReader::new(stream).read_line(&mut response)?;
    let response: Value = serde_json::from_str(&response).context("invalid MPV IPC response")?;
    let error = response
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or("unknown error");
    if error != "success" {
        return Err(anyhow!("MPV rejected command: {error}"));
    }
    Ok(())
}

fn mpv_get(path: &Path, property: &str) -> Option<Value> {
    let mut stream = connect_mpv(path).ok()?;
    set_ipc_read_timeout(&stream, Some(Duration::from_millis(250))).ok()?;
    serde_json::to_writer(&mut stream, &json!({"command": ["get_property", property]})).ok()?;
    stream.write_all(b"\n").ok()?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).ok()?;
    serde_json::from_str::<Value>(&line)
        .ok()?
        .get("data")
        .cloned()
}

fn connect_mpv(path: &Path) -> Result<MpvIpcStream> {
    let mut last_error = None;
    for _ in 0..5 {
        match open_mpv_ipc(path) {
            Ok(stream) => return Ok(stream),
            Err(error) => {
                last_error = Some(error);
                thread::sleep(Duration::from_millis(40));
            }
        }
    }
    Err(last_error
        .unwrap_or_else(|| io::Error::new(io::ErrorKind::NotFound, "MPV IPC socket unavailable"))
        .into())
}

fn mpv_ipc_available(path: &Path) -> bool {
    connect_mpv(path).is_ok()
}

#[cfg(unix)]
fn open_mpv_ipc(path: &Path) -> io::Result<MpvIpcStream> {
    UnixStream::connect(path)
}

#[cfg(windows)]
fn open_mpv_ipc(path: &Path) -> io::Result<MpvIpcStream> {
    fs::OpenOptions::new().read(true).write(true).open(path)
}

#[cfg(unix)]
fn set_ipc_read_timeout(stream: &MpvIpcStream, timeout: Option<Duration>) -> io::Result<()> {
    stream.set_read_timeout(timeout)
}

#[cfg(windows)]
fn set_ipc_read_timeout(_stream: &MpvIpcStream, _timeout: Option<Duration>) -> io::Result<()> {
    // std::fs::File does not expose a read timeout for named pipes.
    Ok(())
}

#[cfg(unix)]
fn remove_mpv_ipc_endpoint(path: &Path) {
    let _ = fs::remove_file(path);
}

#[cfg(windows)]
fn remove_mpv_ipc_endpoint(_path: &Path) {}

fn remote_update_available() -> Option<bool> {
    let compare_url = format!(
        "https://api.github.com/repos/hxrshu0/tune-tui/compare/{BUILD_COMMIT}...main?per_page=1"
    );
    #[cfg(windows)]
    let powershell_command = format!(
        "$compare = Invoke-RestMethod -Uri '{compare_url}' -Headers @{{ Accept = 'application/vnd.github+json' }}; $compare | Select-Object status,ahead_by,behind_by | ConvertTo-Json -Compress"
    );
    #[cfg(unix)]
    let output = Command::new("curl")
        .args([
            "--fail",
            "--location",
            "--silent",
            "--show-error",
            "--connect-timeout",
            "3",
            "--max-time",
            "8",
            "--header",
            "Accept: application/vnd.github+json",
            compare_url.as_str(),
        ])
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    #[cfg(unix)]
    let data: Value = serde_json::from_slice(&output.stdout).ok()?;
    #[cfg(windows)]
    let output = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            powershell_command.as_str(),
        ])
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    #[cfg(windows)]
    let data: Value = serde_json::from_slice(&output.stdout).ok()?;
    let ahead_by = data.get("ahead_by")?.as_u64()?;
    let behind_by = data.get("behind_by")?.as_u64()?;
    Some(ahead_by > 0 && behind_by == 0)
}

#[cfg(unix)]
fn run_update_script() -> Result<()> {
    let status = Command::new("sh")
        .args([
            "-c",
            r#"set -eu; update_script="$(mktemp "${TMPDIR:-/tmp}/tune-tui-update.XXXXXX")"; trap 'rm -f "$update_script"' EXIT; curl --fail --location --silent --show-error --retry 3 'https://raw.githubusercontent.com/hxrshu0/tune-tui/main/update.sh' -o "$update_script"; sh "$update_script""#,
        ])
        .status()
        .context("could not start the Tune TUI updater")?;
    if !status.success() {
        return Err(anyhow!("Tune TUI updater exited with {status}"));
    }
    Ok(())
}

#[cfg(windows)]
fn run_update_script() -> Result<()> {
    let status = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            "$ErrorActionPreference='Stop'; Invoke-RestMethod -Uri 'https://raw.githubusercontent.com/hxrshu0/tune-tui/main/update.ps1' | Invoke-Expression",
        ])
        .status()
        .context("could not start PowerShell for the Tune TUI updater")?;
    if !status.success() {
        return Err(anyhow!("Tune TUI updater exited with {status}"));
    }
    Ok(())
}

fn format_time(seconds: f64) -> String {
    let seconds = seconds.max(0.0) as u64;
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            (seconds / 60) % 60,
            seconds % 60
        )
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

fn main() -> Result<()> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    let mut app = App::new();
    let result = run(&mut terminal, &mut app);
    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        DisableMouseCapture,
        LeaveAlternateScreen
    )?;
    terminal.show_cursor()?;
    if let Some(mut child) = app.mpv.take() {
        let _ = child.kill();
    }
    clear_kitty_image(app.kitty_graphics);
    remove_mpv_ipc_endpoint(&app.ipc_path);
    if app.update_requested {
        if let Err(error) = run_update_script() {
            eprintln!("Tune TUI update failed: {error:#}");
        }
    }
    result
}

fn run(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>, app: &mut App) -> Result<()> {
    loop {
        app.sync_update_check();
        app.receive_search();
        app.sync_thumbnail();
        app.poll_player();
        terminal.draw(|frame| draw(frame, app))?;
        render_kitty_thumbnail(terminal, app);
        if event::poll(Duration::from_millis(100))? {
            match event::read()? {
                Event::Key(key) => {
                    if handle_key(key, app) {
                        return Ok(());
                    }
                }
                Event::Mouse(mouse) => handle_mouse(mouse, app, terminal.size()?),
                _ => {}
            }
        }
    }
}

fn handle_key(key: KeyEvent, app: &mut App) -> bool {
    if app.update_available
        && key.code == KeyCode::Char('u')
        && (!app.input_active || app.query.is_empty())
    {
        app.update_requested = true;
        return true;
    }
    if app.input_active {
        match key.code {
            KeyCode::Esc => app.input_active = false,
            KeyCode::Enter => app.start_search(),
            KeyCode::Backspace => {
                app.query.pop();
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => app.query.push(c),
            _ => {}
        }
        return false;
    }
    match key.code {
        KeyCode::Char('q') => return true,
        KeyCode::Char('/') => app.input_active = true,
        KeyCode::Char('t') => app.cycle_theme(false),
        KeyCode::Char('T') => app.cycle_theme(true),
        KeyCode::Tab | KeyCode::Char('l') => {
            app.tab = (app.tab + 1) % 2;
            app.selected = 0;
            app.list_offset = 0;
        }
        KeyCode::Char('h') => {
            app.tab = app.tab.saturating_sub(1);
            app.selected = 0;
            app.list_offset = 0;
        }
        KeyCode::Char('1') => {
            app.tab = 0;
            app.selected = 0;
            app.list_offset = 0;
        }
        KeyCode::Char('2') => {
            app.tab = 1;
            app.selected = 0;
            app.list_offset = 0;
        }
        KeyCode::Up | KeyCode::Char('k') => app.selected = app.selected.saturating_sub(1),
        KeyCode::Down | KeyCode::Char('j') => {
            let len = app.visible_tracks().len();
            if len > 0 {
                app.selected = (app.selected + 1).min(len - 1);
            }
        }
        KeyCode::Char('g') => {
            app.selected = 0;
            app.list_offset = 0;
        }
        KeyCode::Char('G') => {
            app.selected = app.visible_tracks().len().saturating_sub(1);
        }
        KeyCode::Enter => app.play_selected(),
        KeyCode::Char(' ') => {
            if app.current.is_some() {
                app.toggle_pause();
            }
        }
        KeyCode::Char('s') => app.stop(),
        KeyCode::Char('o') => app.open_external(),
        KeyCode::Left => app.seek(-5.0),
        KeyCode::Right => app.seek(5.0),
        KeyCode::Char('[') => app.seek(-15.0),
        KeyCode::Char(']') => app.seek(15.0),
        KeyCode::Char('+') | KeyCode::Char('=') => app.change_volume(5.0),
        KeyCode::Char('-') => app.change_volume(-5.0),
        KeyCode::Char('r') => app.toggle_loop(),
        KeyCode::Char('n') => app.step_queue(1),
        KeyCode::Char('p') => app.step_queue(-1),
        _ => {}
    }
    false
}

fn library_columns(area: Rect) -> [Rect; 2] {
    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(65), Constraint::Percentage(35)])
        .split(area);
    [columns[0], columns[1]]
}

fn sidebar_content_areas(area: Rect) -> [Rect; 2] {
    let inner = Block::default().borders(Borders::ALL).inner(area);
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(3)])
        .split(inner);
    [chunks[0], chunks[1]]
}

fn handle_mouse(mouse: MouseEvent, app: &mut App, size: Rect) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Min(5),
            Constraint::Length(5),
            Constraint::Length(2),
        ])
        .split(size);
    let list_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(2)])
        .split(rows[2]);
    let content_chunks = library_columns(list_chunks[1]);
    let player_rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .margin(1)
        .split(rows[3]);

    match mouse.kind {
        MouseEventKind::ScrollUp => {
            if content_chunks[0].contains(Position::new(mouse.column, mouse.row)) {
                app.selected = app.selected.saturating_sub(1);
            } else if rows[3].contains(Position::new(mouse.column, mouse.row)) {
                app.change_volume(5.0);
            }
        }
        MouseEventKind::ScrollDown => {
            if content_chunks[0].contains(Position::new(mouse.column, mouse.row)) {
                let len = app.visible_tracks().len();
                if len > 0 {
                    app.selected = (app.selected + 1).min(len - 1);
                }
            } else if rows[3].contains(Position::new(mouse.column, mouse.row)) {
                app.change_volume(-5.0);
            }
        }
        MouseEventKind::Down(MouseButton::Left) => {
            let point = (mouse.column, mouse.row);
            if rows[1].contains(Position::new(point.0, point.1)) {
                app.input_active = true;
            } else if list_chunks[0].contains(Position::new(point.0, point.1)) {
                // Tabs begin with a two-column inset. The History label starts
                // after "Search results" and its two-column divider.
                let history_start = list_chunks[0].x.saturating_add(20);
                app.tab = usize::from(point.0 >= history_start);
                app.selected = 0;
                app.list_offset = 0;
                app.input_active = false;
            } else if content_chunks[0].contains(Position::new(point.0, point.1)) {
                let row = point.1.saturating_sub(content_chunks[0].y) as usize;
                let index = app.list_offset + row;
                if index < app.visible_tracks().len() {
                    let now = Instant::now();
                    let double_click = app.last_click.is_some_and(|(previous, when)| {
                        previous == index && now.duration_since(when) < Duration::from_millis(450)
                    });
                    app.selected = index;
                    app.input_active = false;
                    app.last_click = Some((index, now));
                    if double_click {
                        app.play_selected();
                    }
                }
            } else if rows[3].contains(Position::new(point.0, point.1)) {
                app.input_active = false;
                if player_rows[0].contains(Position::new(point.0, point.1)) && app.current.is_some()
                {
                    app.toggle_pause();
                } else if player_rows[1].contains(Position::new(point.0, point.1)) {
                    let bar_start = rows[3].x.saturating_add(1);
                    let bar_width = rows[3].width.saturating_sub(18).max(1);
                    let offset = point.0.saturating_sub(bar_start).min(bar_width) as f64;
                    app.seek_to_ratio(offset / bar_width as f64);
                }
            }
        }
        _ => {}
    }
}

fn draw(frame: &mut Frame, app: &mut App) {
    let area = frame.size();
    let palette = app.theme.palette();
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Min(5),
            Constraint::Length(5),
            Constraint::Length(2),
        ])
        .split(area);
    frame.render_widget(
        Block::default().style(Style::default().bg(palette.background)),
        area,
    );
    let subtitle = if app.update_available {
        if app.input_active && !app.query.is_empty() {
            Line::from(Span::styled(
                "  ↑ UPDATE AVAILABLE · ESC, THEN U  ",
                Style::default()
                    .fg(palette.selected_text)
                    .bg(palette.accent)
                    .add_modifier(Modifier::BOLD),
            ))
        } else {
            Line::from(Span::styled(
                "  ↑ UPDATE AVAILABLE · PRESS U TO UPDATE  ",
                Style::default()
                    .fg(palette.selected_text)
                    .bg(palette.accent)
                    .add_modifier(Modifier::BOLD),
            ))
        }
    } else if app.update_checking {
        Line::from(Span::styled(
            format!("{} · checking for updates…", app.theme.name()),
            Style::default().fg(palette.muted),
        ))
    } else {
        Line::from(Span::styled(
            format!("{} · YouTube music in your terminal", app.theme.name()),
            Style::default().fg(palette.muted),
        ))
    };
    let title = Paragraph::new(Text::from(vec![
        Line::from(Span::styled(
            "TUNE TUI",
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD),
        )),
        subtitle,
    ]))
    .alignment(Alignment::Center)
    .style(Style::default().bg(palette.background))
    .block(
        Block::default()
            .borders(Borders::BOTTOM)
            .border_style(Style::default().fg(palette.border)),
    );
    frame.render_widget(title, rows[0]);

    let search = Paragraph::new(app.query.as_str())
        .style(if app.input_active {
            Style::default().fg(palette.text).bg(palette.background)
        } else {
            Style::default().fg(palette.muted).bg(palette.background)
        })
        .block(
            Block::default()
                .title(if app.input_active {
                    " Search  [type and Enter] ".to_owned()
                } else {
                    " Search  [/] ".to_owned()
                })
                .borders(Borders::ALL)
                .border_style(Style::default().fg(if app.input_active {
                    palette.accent
                } else {
                    palette.border
                }))
                .style(Style::default().bg(palette.background)),
        );
    frame.render_widget(search, rows[1]);
    if app.input_active {
        frame.set_cursor(
            rows[1].x + app.query.chars().count() as u16 + 1,
            rows[1].y + 1,
        );
    }

    let list_area = rows[2];
    let list_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(2)])
        .split(list_area);
    let content_chunks = library_columns(list_chunks[1]);
    let tabs = Tabs::new(vec![
        Line::from("Search results"),
        Line::from(format!("History ({})", app.history.len())),
    ])
    .select(app.tab)
    .highlight_style(
        Style::default()
            .fg(palette.accent)
            .add_modifier(Modifier::BOLD),
    )
    .divider("  ")
    .style(Style::default().fg(palette.text).bg(palette.background))
    .block(
        Block::default()
            .borders(Borders::ALL)
            .title(" Library ")
            .border_style(Style::default().fg(palette.border))
            .style(Style::default().bg(palette.background)),
    );
    frame.render_widget(tabs, list_chunks[0]);
    let tracks = app.visible_tracks();
    let track_count = tracks.len();
    let items: Vec<ListItem> = tracks
        .iter()
        .enumerate()
        .map(|(index, track)| {
            let selected = index == app.selected;
            let title_color = if selected {
                palette.selected_text
            } else {
                palette.accent
            };
            let detail_color = if selected {
                palette.selected_text
            } else {
                palette.muted
            };
            ListItem::new(Text::from(vec![
                Line::from(Span::styled(
                    track.title.as_str(),
                    Style::default()
                        .fg(title_color)
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(
                    format!(
                        "{}  ·  {}",
                        track.uploader,
                        format_time(track.duration.unwrap_or(0.0))
                    ),
                    Style::default().fg(detail_color),
                )),
            ]))
        })
        .collect();
    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::LEFT | Borders::RIGHT | Borders::BOTTOM)
                .border_style(Style::default().fg(palette.border))
                .style(Style::default().bg(palette.background)),
        )
        .style(Style::default().fg(palette.text).bg(palette.background))
        .highlight_style(
            Style::default()
                .fg(palette.selected_text)
                .bg(palette.accent)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▶ ");
    let mut state = ListState::default().with_offset(app.list_offset);
    if track_count > 0 {
        state.select(Some(app.selected.min(track_count - 1)));
    }
    frame.render_stateful_widget(list, content_chunks[0], &mut state);
    app.list_offset = state.offset();
    draw_sidebar(frame, content_chunks[1], app);

    draw_player(frame, rows[3], app);
    let footer = Paragraph::new(app.status.as_str())
        .style(Style::default().fg(palette.muted).bg(palette.background))
        .wrap(Wrap { trim: true });
    frame.render_widget(footer, rows[4]);
}

fn kitty_preview_area(size: Rect) -> Rect {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Min(5),
            Constraint::Length(5),
            Constraint::Length(2),
        ])
        .split(size);
    let library = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(2)])
        .split(rows[2]);
    let columns = library_columns(library[1]);
    sidebar_content_areas(columns[1])[0]
}

fn render_kitty_thumbnail(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>, app: &mut App) {
    if app.kitty_graphics {
        render_kitty_graphics(terminal, app);
    } else if app.chafa_available {
        render_chafa_thumbnail(terminal, app);
    }
}

fn render_kitty_graphics(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>, app: &mut App) {
    if !app.kitty_graphics {
        return;
    }
    let selected_id = app
        .visible_tracks()
        .get(app.selected)
        .map(|track| track.id.clone());
    let Some(track_id) = selected_id else {
        if app.kitty_rendered.take().is_some() {
            clear_kitty_image(true);
        }
        return;
    };
    let Some(bytes) = app.thumbnail_bytes.as_deref() else {
        if app.kitty_rendered.take().is_some() {
            clear_kitty_image(true);
        }
        return;
    };
    let Ok(size) = terminal.size() else { return };
    let area = kitty_preview_area(size);
    let key = (track_id, area);
    if app.kitty_rendered.as_ref() == Some(&key) {
        return;
    }

    clear_kitty_image(true);
    let placement = format!("{}x{}@{}x{}", area.width, area.height, area.x, area.y);
    let result = Command::new("kitten")
        .args([
            "icat",
            "--stdin=yes",
            "--scale-up",
            "--place",
            placement.as_str(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::null())
        .spawn()
        .and_then(|mut child| {
            if let Some(mut stdin) = child.stdin.take() {
                stdin.write_all(bytes)?;
            }
            child.wait()
        });
    if result.is_ok_and(|status| status.success()) {
        app.kitty_rendered = Some(key);
    } else {
        app.kitty_graphics = false;
        app.status = "Kitty image display failed; using terminal-color fallback".into();
    }
}

fn render_chafa_thumbnail(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>, app: &mut App) {
    let selected_id = app
        .visible_tracks()
        .get(app.selected)
        .map(|track| track.id.clone());
    let Some(track_id) = selected_id else {
        app.chafa_rendered = None;
        return;
    };
    let Some(bytes) = app.thumbnail_bytes.as_deref() else {
        return;
    };
    let Ok(size) = terminal.size() else { return };
    let area = kitty_preview_area(size);
    let key = (track_id, area);
    if app.chafa_rendered.as_ref() == Some(&key) {
        return;
    }

    let dimensions = format!("{}x{}", area.width, area.height);
    let view_size = format!("{}x{}", size.width, size.height);
    let thumbnail_path = env::temp_dir().join(format!(
        "tune-tui-thumbnail-{}.img",
        std::process::id()
    ));
    if fs::write(&thumbnail_path, bytes).is_err()
        || execute!(terminal.backend_mut(), crossterm::cursor::MoveTo(area.x, area.y)).is_err()
    {
        app.chafa_available = false;
        let _ = fs::remove_file(thumbnail_path);
        return;
    }
    let rendered = Command::new("chafa")
        .args([
            "--probe=off",
            "--relative=on",
            "--scale=max",
            "--size",
            dimensions.as_str(),
            "--view-size",
            view_size.as_str(),
        ])
        .arg(&thumbnail_path)
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::null())
        .status();
    let _ = fs::remove_file(thumbnail_path);

    if rendered.is_ok_and(|status| status.success()) {
        app.chafa_rendered = Some(key);
    } else {
        app.chafa_available = false;
    }
}

fn clear_kitty_image(enabled: bool) {
    if enabled {
        let _ = Command::new("kitten")
            .args(["icat", "--clear"])
            .stdout(Stdio::inherit())
            .stderr(Stdio::null())
            .status();
    }
}

fn draw_sidebar(frame: &mut Frame, area: Rect, app: &App) {
    let palette = app.theme.palette();
    let selected = app.visible_tracks().get(app.selected);
    let border = Block::default()
        .borders(Borders::ALL)
        .title(" Selected video ")
        .border_style(Style::default().fg(palette.border))
        .style(Style::default().bg(palette.background));
    let chunks = sidebar_content_areas(area);
    frame.render_widget(border, area);

    if let Some(image) = &app.thumbnail {
        if app.kitty_graphics || app.chafa_available {
            frame.render_widget(Paragraph::new(""), chunks[0]);
        } else {
            frame.render_widget(Paragraph::new(thumbnail_text(image, chunks[0])), chunks[0]);
        }
    } else {
        frame.render_widget(
            Paragraph::new(if selected.is_some() && app.thumbnail_failed {
                "Thumbnail unavailable"
            } else if selected.is_some() {
                "Loading thumbnail…"
            } else {
                "Select a video to preview its thumbnail"
            })
            .style(Style::default().fg(palette.muted).bg(palette.background))
            .wrap(Wrap { trim: true }),
            chunks[0],
        );
    }

    let details = selected
        .map(|track| {
            vec![
                Line::from(Span::styled(
                    track.title.as_str(),
                    Style::default()
                        .fg(palette.accent)
                        .bg(palette.background)
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(
                    track.uploader.as_str(),
                    Style::default().fg(palette.muted).bg(palette.background),
                )),
            ]
        })
        .unwrap_or_else(|| vec![Line::from("No video selected")]);
    frame.render_widget(
        Paragraph::new(details)
            .style(Style::default().bg(palette.background))
            .wrap(Wrap { trim: true }),
        chunks[1],
    );
}

fn thumbnail_text(image: &RgbImage, area: Rect) -> Text<'static> {
    // A Braille character can represent eight pixels (2 wide by 4 tall),
    // giving the ANSI fallback substantially more detail than half-blocks.
    let width = area.width as u32 * 2;
    let height = area.height as u32 * 4;
    if width == 0 || height == 0 {
        return Text::default();
    }
    let resized = image::DynamicImage::ImageRgb8(image.clone())
        .resize(width, height, FilterType::Lanczos3)
        .to_rgb8();
    let x_offset = (width - resized.width()) / 2;
    let y_offset = (height - resized.height()) / 2;
    let mut lines = Vec::with_capacity(area.height as usize);
    for cell_y in 0..area.height as u32 {
        let mut spans = Vec::with_capacity(area.width as usize);
        for cell_x in 0..area.width as u32 {
            const DOT_BITS: [u8; 8] = [0x01, 0x08, 0x02, 0x10, 0x04, 0x20, 0x40, 0x80];
            let mut pixels = [[0u8; 3]; 8];
            let mut brightness = [0.0f32; 8];
            let mut brightness_sum = 0.0;
            for index in 0..8 {
                let x = cell_x * 2 + index % 2;
                let y = cell_y * 4 + index / 2;
                if x >= x_offset
                    && x < x_offset + resized.width()
                    && y >= y_offset
                    && y < y_offset + resized.height()
                {
                    pixels[index as usize] = resized.get_pixel(x - x_offset, y - y_offset).0;
                }
                let pixel = pixels[index as usize];
                brightness[index as usize] =
                    0.2126 * pixel[0] as f32 + 0.7152 * pixel[1] as f32 + 0.0722 * pixel[2] as f32;
                brightness_sum += brightness[index as usize];
            }

            let threshold = brightness_sum / 8.0;
            let mut mask = 0u8;
            let (mut on_sum, mut off_sum) = ([0u32; 3], [0u32; 3]);
            let (mut on_count, mut off_count) = (0u32, 0u32);
            for index in 0..8 {
                let pixel = pixels[index as usize];
                if brightness[index as usize] > threshold {
                    mask |= DOT_BITS[index as usize];
                    for channel in 0..3 {
                        on_sum[channel] += pixel[channel] as u32;
                    }
                    on_count += 1;
                } else {
                    for channel in 0..3 {
                        off_sum[channel] += pixel[channel] as u32;
                    }
                    off_count += 1;
                }
            }

            let average = |sum: [u32; 3], count: u32| -> Color {
                Color::Rgb(
                    (sum[0] / count) as u8,
                    (sum[1] / count) as u8,
                    (sum[2] / count) as u8,
                )
            };
            if mask == 0 {
                spans.push(Span::styled(" ", Style::default().bg(average(off_sum, off_count))));
            } else {
                let glyph = char::from_u32(0x2800 + mask as u32).unwrap_or(' ');
                let mut style = Style::default().fg(average(on_sum, on_count));
                if off_count > 0 {
                    style = style.bg(average(off_sum, off_count));
                }
                spans.push(Span::styled(glyph.to_string(), style));
            }
        }
        lines.push(Line::from(spans));
    }
    Text::from(lines)
}

fn draw_player(frame: &mut Frame, area: Rect, app: &App) {
    let palette = app.theme.palette();
    let current = app
        .current
        .as_ref()
        .map(|track| track.title.as_str())
        .unwrap_or("Nothing playing");
    let progress_width = area.width.saturating_sub(18) as usize;
    let ratio = if app.duration > 0.0 {
        (app.position / app.duration).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let filled = (ratio * progress_width as f64) as usize;
    let bar = format!(
        "{}{}",
        "━".repeat(filled),
        "─".repeat(progress_width.saturating_sub(filled))
    );
    let player = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .margin(1)
        .split(area);
    let headline = Paragraph::new(Line::from(vec![
        Span::styled(
            if app.paused { "Ⅱ " } else { "▶ " },
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            current,
            Style::default()
                .fg(palette.text)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(format!(
            "    {}  {}  {}%  {}",
            format_time(app.position),
            if app.paused { "PAUSED" } else { "PLAYING" },
            app.volume as u8,
            if app.looping { "LOOP" } else { "" }
        )),
    ]))
    .style(Style::default().bg(palette.background))
    .wrap(Wrap { trim: true });
    frame.render_widget(headline, player[0]);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(bar, Style::default().fg(palette.accent)),
            Span::raw(format!("  {}", format_time(app.duration))),
        ]))
        .style(Style::default().bg(palette.background)),
        player[1],
    );
    frame.render_widget(
        Paragraph::new("t theme · h/l tabs · j/k select · Enter play · / search · Space pause · r repeat · ←/→ seek · +/- volume")
            .style(Style::default().fg(palette.muted).bg(palette.background)),
        player[2],
    );
    frame.render_widget(
        Block::default()
            .borders(Borders::ALL)
            .title(" Player ")
            .border_style(Style::default().fg(palette.border))
            .style(Style::default().bg(palette.background)),
        area,
    );
}

mod parser;
mod subtitle;

use notify::{Config, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use subtitle::{OpenSubtitlesConfig, Session};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::{Mutex, RwLock};
use tracing::{error, info, warn};

/// Load `.env` from the repo root and/or `src-tauri/` (depending on process cwd during `tauri dev`).
/// Does not override variables already set in the real environment.
fn load_dotenv_files() {
    for path in ["../.env", ".env"] {
        let _ = dotenvy::from_filename(path);
    }
}

const VIDEO_EXT: &[&str] = &["mp4", "mkv", "avi"];

#[derive(Clone, Serialize)]
struct LogPayload {
    message: String,
    level: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusPayload {
    pub folder: Option<String>,
    pub watching: bool,
    pub recent_logs: Vec<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct UserConfig {
    watch_folder: Option<String>,
}

fn config_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_config_dir()
        .map_err(|e| e.to_string())
        .map(|p| p.join("sub-dock"))
}

fn load_config(app: &AppHandle) -> UserConfig {
    let Ok(dir) = config_dir(app) else {
        return UserConfig::default();
    };
    let path = dir.join("config.json");
    std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_config(app: &AppHandle, cfg: &UserConfig) -> Result<(), String> {
    let dir = config_dir(app)?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("config.json");
    let data = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    std::fs::write(&path, data).map_err(|e| e.to_string())
}

async fn emit_line(app: &AppHandle, state: &AppState, level: &str, msg: impl Into<String>) {
    let msg = msg.into();
    match level {
        "error" => error!("{msg}"),
        "warn" => warn!("{msg}"),
        _ => info!("{msg}"),
    }
    {
        let mut g = state.recent_logs.lock().await;
        g.push(format!("[{level}] {msg}"));
        if g.len() > 250 {
            let drain = g.len() - 250;
            g.drain(0..drain);
        }
    }
    if let Ok(mut f) = state.log_file.lock() {
        if let Some(file) = f.as_mut() {
            let _ = writeln!(file, "[{level}] {msg}");
            let _ = file.flush();
        }
    }
    let _ = app.emit(
        "app-log",
        LogPayload {
            message: msg,
            level: level.to_string(),
        },
    );
}

#[derive(Clone)]
pub struct AppState {
    folder: Arc<RwLock<Option<PathBuf>>>,
    watch_task: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
    watching: Arc<AtomicBool>,
    http: reqwest::Client,
    in_flight: Arc<Mutex<HashSet<String>>>,
    recent_logs: Arc<Mutex<Vec<String>>>,
    log_file: Arc<StdMutex<Option<std::fs::File>>>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            folder: Arc::new(RwLock::new(None)),
            watch_task: Arc::new(Mutex::new(None)),
            watching: Arc::new(AtomicBool::new(false)),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(120))
                .build()
                .expect("reqwest client"),
            in_flight: Arc::new(Mutex::new(HashSet::new())),
            recent_logs: Arc::new(Mutex::new(Vec::new())),
            log_file: Arc::new(StdMutex::new(None)),
        }
    }
}

fn is_video_path(path: &Path) -> bool {
    path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            let e = e.to_ascii_lowercase();
            VIDEO_EXT.iter().any(|v| *v == e.as_str())
        })
        .unwrap_or(false)
}

async fn srt_exists_for(video: &Path) -> bool {
    let stem = match video.file_stem() {
        Some(s) => s.to_string_lossy(),
        None => return false,
    };
    let parent = video.parent().unwrap_or_else(|| Path::new("."));
    let srt = parent.join(format!("{stem}.srt"));
    tokio::fs::metadata(&srt).await.is_ok()
}

async fn process_video(app: AppHandle, state: AppState, path: PathBuf) {
    let canon = match path.canonicalize() {
        Ok(p) => p,
        Err(_) => path.clone(),
    };
    let key = canon.to_string_lossy().to_string();

    {
        let mut g = state.in_flight.lock().await;
        if g.contains(&key) {
            return;
        }
        g.insert(key.clone());
    }

    tokio::time::sleep(Duration::from_millis(750)).await;

    if !canon.exists() {
        state.in_flight.lock().await.remove(&key);
        return;
    }

    if !is_video_path(&canon) {
        state.in_flight.lock().await.remove(&key);
        return;
    }

    if srt_exists_for(&canon).await {
        emit_line(
            &app,
            &state,
            "info",
            format!("skip (subtitle exists): {}", canon.display()),
        )
        .await;
        state.in_flight.lock().await.remove(&key);
        return;
    }

    emit_line(
        &app,
        &state,
        "info",
        format!("detected video: {}", canon.display()),
    )
    .await;

    let parsed = match parser::parse_video_filename(&canon) {
        Some(p) => p,
        None => {
            emit_line(
                &app,
                &state,
                "warn",
                format!("could not parse filename: {}", canon.display()),
            )
            .await;
            state.in_flight.lock().await.remove(&key);
            return;
        }
    };

    let Some(cfg) = OpenSubtitlesConfig::from_env() else {
        emit_line(
            &app,
            &state,
            "warn",
            "OPENSUBTITLES_API_KEY not set; skipping subtitle fetch",
        )
        .await;
        state.in_flight.lock().await.remove(&key);
        return;
    };

    let query = subtitle::build_search_query(&parsed.title, parsed.year);
    emit_line(
        &app,
        &state,
        "info",
        format!("searching subtitles for: {query}"),
    )
    .await;

    let search_res = subtitle::search_best_file_id(&state.http, &cfg, &query).await;
    let (file_id, sub_name) = match search_res {
        Ok(x) => x,
        Err(e) => {
            emit_line(
                &app,
                &state,
                "error",
                format!("search failed: {e:#}"),
            )
            .await;
            state.in_flight.lock().await.remove(&key);
            return;
        }
    };

    let mut session = Session::default();
    if let Err(e) = subtitle::login(&state.http, &cfg, &mut session).await {
        emit_line(
            &app,
            &state,
            "error",
            format!("login failed: {e:#}"),
        )
        .await;
        state.in_flight.lock().await.remove(&key);
        return;
    }

    match subtitle::download_subtitle_srt(&state.http, &cfg, &mut session, file_id, &canon).await {
        Ok(out) => {
            emit_line(
                &app,
                &state,
                "info",
                format!("downloaded ({sub_name}) -> {}", out.display()),
            )
            .await;
        }
        Err(e) => {
            emit_line(
                &app,
                &state,
                "error",
                format!("download failed: {e:#}"),
            )
            .await;
        }
    }

    state.in_flight.lock().await.remove(&key);
}

async fn run_watch_loop(app: AppHandle, state: AppState, folder: PathBuf) {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<PathBuf>();
    let rt_handle = tokio::runtime::Handle::current();

    let mut watcher = match RecommendedWatcher::new(
        move |res: Result<notify::Event, notify::Error>| {
            if let Ok(event) = res {
                if matches!(
                    event.kind,
                    EventKind::Create(_) | EventKind::Modify(_) | EventKind::Any
                ) {
                    for p in event.paths {
                        let tx = tx.clone();
                        let h = rt_handle.clone();
                        h.spawn(async move {
                            let _ = tx.send(p);
                        });
                    }
                }
            }
        },
        Config::default(),
    ) {
        Ok(w) => w,
        Err(e) => {
            emit_line(&app, &state, "error", format!("notify init failed: {e}")).await;
            state.watching.store(false, Ordering::SeqCst);
            return;
        }
    };

    if let Err(e) = watcher.watch(&folder, RecursiveMode::Recursive) {
        emit_line(&app, &state, "error", format!("watch failed: {e}")).await;
        state.watching.store(false, Ordering::SeqCst);
        return;
    }

    emit_line(
        &app,
        &state,
        "info",
        format!("watching: {}", folder.display()),
    )
    .await;

    let mut pending: HashSet<PathBuf> = HashSet::new();
    let mut debounce: Option<tokio::time::Instant> = None;

    loop {
        tokio::select! {
            _ = async {
                match debounce {
                    Some(t) => tokio::time::sleep_until(t).await,
                    None => std::future::pending().await,
                }
            }, if debounce.is_some() => {
                let batch: Vec<PathBuf> = pending.drain().collect();
                debounce = None;
                for p in batch {
                    if is_video_path(&p) {
                        let app2 = app.clone();
                        let st2 = state.clone();
                        tokio::spawn(async move {
                            process_video(app2, st2, p).await;
                        });
                    }
                }
            }
            msg = rx.recv() => {
                match msg {
                    Some(p) => {
                        pending.insert(p);
                        debounce = Some(tokio::time::Instant::now() + Duration::from_millis(650));
                    }
                    None => break,
                }
            }
        }
    }

    drop(watcher);
    state.watching.store(false, Ordering::SeqCst);
}

#[tauri::command]
async fn select_folder(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    use tauri_plugin_dialog::DialogExt;
    let app_c = app.clone();
    let picked = tokio::task::spawn_blocking(move || {
        app_c
            .dialog()
            .file()
            .set_title("Choose folder to watch")
            .blocking_pick_folder()
    })
    .await
    .map_err(|e| e.to_string())?;
    let Some(picked) = picked else {
        return Ok(());
    };
    let path: PathBuf = picked.into_path().map_err(|e| e.to_string())?;
    *state.folder.write().await = Some(path.clone());
    save_config(
        &app,
        &UserConfig {
            watch_folder: Some(path.to_string_lossy().to_string()),
        },
    )?;
    emit_line(
        &app,
        &state,
        "info",
        format!("folder selected: {}", path.display()),
    )
    .await;
    Ok(())
}

#[tauri::command]
async fn start_watching(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    if state.watching.load(Ordering::SeqCst) {
        return Err("already watching".into());
    }
    let folder = state
        .folder
        .read()
        .await
        .clone()
        .ok_or_else(|| "no folder selected".to_string())?;
    if !folder.is_dir() {
        return Err("selected path is not a directory".into());
    }

    {
        let mut g = state.watch_task.lock().await;
        if let Some(h) = g.as_ref() {
            if !h.is_finished() {
                return Err("watch task still running".into());
            }
        }
        *g = None;
    }

    state.watching.store(true, Ordering::SeqCst);
    let app2 = app.clone();
    let st = (*state).clone();
    let folder_clone = folder.clone();
    let handle = tokio::spawn(async move {
        run_watch_loop(app2, st, folder_clone).await;
    });

    *state.watch_task.lock().await = Some(handle);
    emit_line(&app, &state, "info", "watch started").await;
    Ok(())
}

#[tauri::command]
async fn stop_watching(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    if let Some(h) = state.watch_task.lock().await.take() {
        h.abort();
    }
    state.watching.store(false, Ordering::SeqCst);
    emit_line(&app, &state, "info", "watch stopped").await;
    Ok(())
}

#[tauri::command]
async fn get_status(state: State<'_, AppState>) -> Result<StatusPayload, String> {
    let folder = state
        .folder
        .read()
        .await
        .as_ref()
        .map(|p| p.to_string_lossy().to_string());
    let watching = state.watching.load(Ordering::SeqCst);
    let recent_logs = state.recent_logs.lock().await.clone();
    Ok(StatusPayload {
        folder,
        watching,
        recent_logs,
    })
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    load_dotenv_files();
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init();

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::default())
        .setup(|app| {
            let handle = app.handle().clone();
            let state: tauri::State<AppState> = handle.state();
            if let Ok(dir) = handle.path().app_log_dir() {
                let _ = std::fs::create_dir_all(&dir);
                let path = dir.join("sub-dock.log");
                if let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
                    if let Ok(mut g) = state.log_file.lock() {
                        *g = Some(f);
                    }
                }
            }
            let cfg = load_config(&handle);
            if let Some(p) = cfg.watch_folder {
                let pb = PathBuf::from(p);
                if pb.is_dir() {
                    tauri::async_runtime::block_on(async {
                        *state.folder.write().await = Some(pb);
                    });
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            select_folder,
            start_watching,
            stop_watching,
            get_status
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

mod store;

use serde_json::{json, Value};
use std::{env, fs, io::Write, path::PathBuf, sync::Mutex};
use tauri::{AppHandle, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

struct Local {
    db: Mutex<Option<rusqlite::Connection>>,
    file: PathBuf,
    testing: bool,
}

fn local(url: &tauri::Url) -> bool {
    url.scheme() == "tauri"
        && url.host_str() == Some("localhost")
        && matches!(url.path(), "/" | "/index.html")
        && url.query().is_none()
        && url.fragment().is_none()
}

fn access(window: WebviewWindow, state: State<Local>, change: Option<Value>) -> Value {
    if window.label() != "main" || !window.url().is_ok_and(|url| local(&url)) {
        return json!({"error": "sender"});
    }
    let result = (|| {
        let mut guard = state.db.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        if guard.is_none() {
            *guard = Some(store::open(&state.file)?);
        }
        let db = guard.as_ref().ok_or(rusqlite::Error::InvalidQuery)?;
        match change {
            Some(change) => store::save(db, change),
            None => store::read(db),
        }
    })();
    result.unwrap_or_else(|_| json!({"error":"storage"}))
}

#[tauri::command]
fn read(window: WebviewWindow, state: State<Local>) -> Value {
    access(window, state, None)
}

#[tauri::command]
fn save(window: WebviewWindow, state: State<Local>, change: Value) -> Value {
    access(window, state, Some(change))
}

// Only the isolated test process may emit a fixed milestone or exit.
#[tauri::command]
fn report(window: WebviewWindow, state: State<Local>, app: AppHandle, event: String) {
    if !state.testing || window.label() != "main" {
        return;
    }
    if window.is_visible().unwrap_or(true) || window.is_focused().unwrap_or(true) {
        app.exit(2);
        return;
    }
    match event.as_str() {
        "ready" | "done" | "failed" => {
            println!("WORK {event}");
            let _ = std::io::stdout().flush();
            if event != "ready" {
                app.exit(if event == "done" { 0 } else { 1 });
            }
        }
        _ => (),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let name = env::var("WORK_A_PROFILE").unwrap_or_else(|_| "manual".into());
    let testing = name
        .strip_prefix("check-")
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|c| c.is_ascii_alphanumeric()));
    if !testing && (name != "manual" || env::var_os("WORK_QUIET").is_some()) {
        return Err("Invalid or missing test profile".into());
    }
    let mode = env::var("WORK_A_MODE").unwrap_or_default();
    let root = env::current_exe()?
        .ancestors()
        .nth(5)
        .ok_or("Missing local bundle")?
        .to_owned();
    let profile = root.join(".local/tauri").join(name);
    fs::create_dir_all(&profile)?;
    let lock = fs::File::create(profile.join("owner.lock"))?;
    match lock.try_lock() {
        Ok(()) => (),
        Err(fs::TryLockError::WouldBlock) => return Ok(()),
        Err(e) => return Err(e.into()),
    }
    let mut app = tauri::Builder::default()
        .activate_ignoring_other_apps(!testing)
        .manage(Local {
            db: Mutex::new(None),
            file: profile.join("draft.sqlite"),
            testing,
        })
        .invoke_handler(tauri::generate_handler![read, save, report])
        .setup(move |app| {
            let mut window = WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
                .title("Work · 本地草稿 (Tauri)")
                .visible(false)
                .focused(false)
                .focusable(!testing)
                .incognito(true)
                .inner_size(if mode == "reopen" { 360. } else { 590. }, 548.)
                .min_inner_size(360., 468.)
                .on_navigation(local)
                .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny);
            if testing {
                if !matches!(mode.as_str(), "save" | "reopen" | "bench" | "locked") {
                    return Err("Invalid mode".into());
                }
                window = window.initialization_script(format!("window.workMode = '{mode}'"));
            }
            let win = window.build()?;
            if !testing {
                win.show()?;
                win.set_focus()?;
            }
            Ok(())
        })
        .build(tauri::generate_context!())?;
    if testing {
        app.set_activation_policy(tauri::ActivationPolicy::Prohibited);
    }
    app.run(|_, _| {});
    Ok(())
}

use anyhow::{ensure, Result};
use handoff::{FinishArgs, IpcError, NoArgs, Reading, SaveArgs, Selection, Snapshot};
use std::{env, fs, sync::Mutex};
use tauri::ipc::{InvokeBody, Request};
use tauri::{
    AppHandle, Manager, RunEvent, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    WindowEvent,
};

struct Local {
    db: Mutex<rusqlite::Connection>,
    testing: bool,
}
fn local(url: &tauri::Url) -> bool {
    url.scheme() == "tauri"
        && url.host_str() == Some("localhost")
        && matches!(url.path(), "/" | "/index.html")
        && url.query().is_none()
        && url.fragment().is_none()
}
fn trusted(w: &WebviewWindow) -> Result<(), IpcError> {
    if w.label() == "main" && w.url().is_ok_and(|u| local(&u)) {
        Ok(())
    } else {
        Err(IpcError::Sender)
    }
}
// Native registration, parameter decoding and return types all follow the
// same command table as the renderer. Only the private test probe is extra.
macro_rules! bind {
    ($( $cmd:ident($input:ident) -> $output:ty, $doc:literal, [$($error:ident),*]; )*) => {
        $(
            #[tauri::command]
            fn $cmd(window: WebviewWindow, app: AppHandle, state: State<Local>, request: Request<'_>) -> Result<$output, IpcError> {
                trusted(&window)?;
                let InvokeBody::Json(body) = request.body() else { return Err(IpcError::Invalid) };
                let args: $input = handoff::decode(body)?;
                Host { window: &window, app: &app, state: &state }.$cmd(args)
            }
        )*
        macro_rules! handlers {
            () => { tauri::generate_handler![$($cmd,)* probe] }
        }
    };
}
handoff::desktop_commands!(bind);

struct Host<'a> {
    window: &'a WebviewWindow,
    app: &'a AppHandle,
    state: &'a Local,
}
impl Host<'_> {
    fn read(&self, _: NoArgs) -> Result<Reading, IpcError> {
        let db = self.state.db.lock().map_err(|_| IpcError::Locked)?;
        let snapshot = records::read(&db).map_err(|_| IpcError::Unavailable)?;
        Ok(Reading {
            snapshot,
            protocol: handoff::PROTOCOL,
            paper: handoff::sample().paper,
        })
    }
    fn select_report(&self, input: Selection) -> Result<Snapshot, IpcError> {
        let mut db = self.state.db.lock().map_err(|_| IpcError::Locked)?;
        records::select(&mut db, input.expected, &input.event).map_err(|_| IpcError::StaleSelection)
    }
    fn save(&self, args: SaveArgs) -> Result<i64, IpcError> {
        let input = args.change;
        let mut db = self.state.db.lock().map_err(|_| IpcError::Locked)?;
        records::save(
            &mut db,
            input.expected,
            &input.scene,
            input.decision.as_ref(),
        )
        .map_err(|_| IpcError::InvalidChange)
    }
    fn finish(&self, args: FinishArgs) -> Result<(), IpcError> {
        if self.state.testing
            && (self.window.is_visible().unwrap_or(true)
                || self.window.is_focused().unwrap_or(true))
        {
            self.app.exit(2);
            return Err(IpcError::Hide);
        }
        if args.quit {
            self.app.exit(0)
        } else {
            self.window.hide().map_err(|_| IpcError::Hide)?
        }
        Ok(())
    }
}
#[tauri::command]
fn probe(window: WebviewWindow, state: State<Local>, app: AppHandle, passed: bool, stage: String) {
    if !state.testing || trusted(&window).is_err() {
        return;
    }
    if !passed || window.is_visible().unwrap_or(true) || window.is_focused().unwrap_or(true) {
        if matches!(
            stage.as_str(),
            "read"
                | "stale"
                | "held"
                | "reject"
                | "choose"
                | "switch"
                | "paper"
                | "draft"
                | "restore"
                | "saved"
                | "text"
                | "range"
                | "direction"
                | "focus"
                | "scroll"
        ) {
            eprintln!("probe failed at {stage}");
        }
        app.exit(2)
    } else {
        println!("PASS hidden WebView");
    }
}
pub fn run() -> Result<()> {
    let mode = env::var("WORK_PROBE").unwrap_or_default();
    let testing = matches!(mode.as_str(), "write" | "verify" | "stale" | "held");
    let root = if testing {
        ensure!(env::var("WORK_QUIET").as_deref() == Ok("1"), "quiet only");
        std::path::PathBuf::from(
            env::var_os("WORK_TEST_ROOT")
                .ok_or_else(|| anyhow::anyhow!("missing test directory"))?,
        )
        .join("desktop")
    } else {
        ensure!(
            mode.is_empty()
                && env::var("WORK_PREVIEW").as_deref() == Ok("1")
                && env::var_os("WORK_QUIET").is_none()
                && env::var_os("CI").is_none(),
            "Use the explicit manual preview"
        );
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.local/preview")
    };
    fs::create_dir_all(&root)?;
    let owner = fs::File::options()
        .create(true)
        .write(true)
        .truncate(false)
        .open(root.join("owner.lock"))?;
    owner
        .try_lock()
        .map_err(|_| anyhow::anyhow!("This profile is already open"))?;
    let db = records::open(&root.join("work.sqlite"))?;
    let mut app = tauri::Builder::default()
        .activate_ignoring_other_apps(!testing)
        .manage(Local {
            db: Mutex::new(db),
            testing,
        })
        .invoke_handler(handlers!())
        .setup(move |app| {
            let mut builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
                .visible(false)
                .focused(false)
                .focusable(!testing)
                .incognito(true)
                .title("Work · 本地工作台")
                .inner_size(820., 720.)
                .min_inner_size(340., 460.)
                .on_navigation(local)
                .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny);
            if testing {
                builder = builder.initialization_script(format!(
                    "window.checkMode='{mode}';\n{}",
                    include_str!("../probe.js")
                ));
            }
            let window = builder.build()?;
            if !testing {
                window.show()?;
                window.set_focus()?
            }
            Ok(())
        })
        .build(tauri::generate_context!())?;
    if testing {
        app.set_activation_policy(tauri::ActivationPolicy::Prohibited)
    }
    app.run(move |app, event| {
        let Some(w) = app.get_webview_window("main") else { return };
        match event {
            RunEvent::WindowEvent { event: WindowEvent::CloseRequested { api, .. }, .. } => {
                api.prevent_close();
                let _ = w.eval("window.finishWork?.(false)");
            }
            RunEvent::ExitRequested { code: None, api, .. } => {
                api.prevent_exit();
                let _ = w.eval("window.finishWork ? window.finishWork(true) : window.__TAURI__.core.invoke('finish',{quit:true})");
            }
            RunEvent::Reopen { .. } if !testing => {
                let _ = w.show();
                let _ = w.set_focus();
            }
            _ => ()
        }
    });
    Ok(())
}

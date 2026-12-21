// A real, never visible Tauri client. Separate control socket for the test driver.
mod runtime;

use serde_json::{json, Value};
use std::{env, io::Write, os::unix::net::UnixStream, sync::Mutex, thread, time::Duration};
use tauri::{AppHandle, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

type View = Mutex<Value>;

fn core(op: &str) -> Value {
    let mut socket = UnixStream::connect("core.sock").unwrap();
    writeln!(socket, "{}", json!({"op":op})).unwrap();
    runtime::read_request(&socket)
}

fn quiet(win: &WebviewWindow) {
    assert!(!win.is_visible().unwrap() && !win.is_focused().unwrap());
}

#[tauri::command]
fn snapshot(window: WebviewWindow) -> Value {
    quiet(&window);
    let state = core("status");
    json!({"host":state["host"], "done":state["done"], "active":state["active"], "unknown":state["unknown"]})
}

#[tauri::command]
fn rendered(window: WebviewWindow, view: State<View>, state: Value) {
    quiet(&window);
    *view.lock().unwrap() = state;
}

fn open(app: &AppHandle) {
    let win = WebviewWindowBuilder::new(app, "monitor", WebviewUrl::default())
        .visible(false)
        .focused(false)
        .focusable(false)
        .incognito(true)
        .on_navigation(|url| url.scheme() == "tauri" && url.host_str() == Some("localhost"))
        .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
        .build()
        .unwrap();
    quiet(&win);
    let handle = app.clone();
    win.on_window_event(move |event| match event {
        tauri::WindowEvent::Destroyed => *handle.state::<View>().lock().unwrap() = Value::Null,
        tauri::WindowEvent::Focused(true) => handle.exit(3),
        _ => (),
    });
}

fn main() {
    runtime::check_profile();
    let embedded = match env::args().nth(1).as_deref() {
        Some("shared") => true,
        Some("client") => false,
        _ => panic!("invalid host mode"),
    };
    let owner = embedded.then(|| thread::spawn(|| runtime::serve(true)));
    for _ in 0..200 {
        if std::path::Path::new("core.sock").exists() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    let lock = std::fs::File::create("view.lock").unwrap();
    lock.try_lock().unwrap();
    let mut app = tauri::Builder::default()
        .activate_ignoring_other_apps(false)
        .manage(View::new(Value::Null))
        .invoke_handler(tauri::generate_handler![snapshot, rendered])
        .setup(move |app| {
            open(app.handle());
            let handle = app.handle().clone();
            thread::spawn(move || {
                let listener = runtime::listen("view.sock");
                for mut stream in listener.incoming().map_while(Result::ok) {
                    let req = runtime::read_request(&stream);
                    let win = handle.get_webview_window("monitor");
                    match req["op"].as_str() {
                        Some("close") => win.unwrap().destroy().unwrap(),
                        Some("open") if win.is_none() => open(&handle),
                        Some("quit") => {
                            if let Some(owner) = owner {
                                core("quit");
                                owner.join().unwrap();
                            }
                            let _ = std::fs::remove_file("view.sock");
                            let _ = writeln!(stream, "{{}}");
                            handle.exit(0);
                            return;
                        }
                        _ => (),
                    }
                    let view = handle.state::<View>().lock().unwrap().clone();
                    let _ = writeln!(
                        stream,
                        "{}",
                        json!({"view":view,"exists":handle.get_webview_window("monitor").is_some()})
                    );
                }
            });
            Ok(())
        })
        .build(tauri::generate_context!("a3/tauri.conf.json"))
        .unwrap();
    app.set_activation_policy(tauri::ActivationPolicy::Prohibited);
    app.run(|_, event| {
        if let tauri::RunEvent::ExitRequested {
            code: None, api, ..
        } = event
        {
            api.prevent_exit()
        }
    });
}

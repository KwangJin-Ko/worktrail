//! The window (Windows only): WebView2 showing the server, the address form when the server
//! does not answer, links to other sites handed to the default browser, and the update check.
use crate::settings::{self, Settings, clean_server};
use crate::update;
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::WindowBuilder;
use wry::{NewWindowResponse, WebContext, WebViewBuilder};

enum AppEvent {
    /// The address form was answered.
    Server(String),
    /// A newer program is in place; it runs from the next start.
    Updated(String),
    /// F11 was pressed in the page: switch between a full screen and a normal window.
    Fullscreen,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn alert(text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONWARNING, MB_OK, MessageBoxW};
    unsafe { MessageBoxW(std::ptr::null_mut(), wide(text).as_ptr(), wide("kjko's workspace").as_ptr(), MB_OK | MB_ICONWARNING) };
}

fn ask(text: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IDYES, MB_ICONINFORMATION, MB_YESNO, MessageBoxW};
    unsafe { MessageBoxW(std::ptr::null_mut(), wide(text).as_ptr(), wide("kjko's workspace").as_ptr(), MB_YESNO | MB_ICONINFORMATION) == IDYES }
}

/// Opens an address with whatever Windows uses for it (the default browser for http).
fn open_outside(url: &str) {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    if !(url.starts_with("http://") || url.starts_with("https://") || url.starts_with("mailto:")) {
        return;
    }
    unsafe {
        ShellExecuteW(std::ptr::null_mut(), wide("open").as_ptr(), wide(url).as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
    }
}

/// Whether `url` is a page of `server` (or one of the browser's own pages).
fn inside(server: &str, url: &str) -> bool {
    url == server
        || url.strip_prefix(server).is_some_and(|rest| rest.starts_with(['/', '?', '#']))
        || !(url.starts_with("http://") || url.starts_with("https://"))
}

/// Puts the WebView2 loader (carried inside this program) on disk and loads it, so the program
/// is one file that can replace itself.
fn prepare_loader() -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;
    const DLL: &[u8] = include_bytes!("../assets/WebView2Loader.dll");
    let dir = settings::local_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join("WebView2Loader.dll");
    if std::fs::read(&path).map(|b| b != DLL).unwrap_or(true) {
        // A second window of the app may hold the file; an identical copy is then already there.
        if let Err(e) = std::fs::write(&path, DLL) {
            settings::log(&format!("WebView2Loader.dll 쓰기: {e}"));
        }
    }
    let name: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    if unsafe { LoadLibraryW(name.as_ptr()) }.is_null() {
        return Err(format!("WebView2Loader.dll을 열지 못했어요 ({})", path.display()));
    }
    Ok(())
}

fn form_page(server: &str, problem: bool) -> String {
    let esc = server.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;");
    let note = if problem {
        "서버가 응답하지 않아요. 서버가 켜져 있는지 확인하고, 주소가 다르면 고쳐 주세요."
    } else {
        "열 서버 주소를 적어 주세요."
    };
    format!(
        r#"<!doctype html><html lang="ko"><meta charset="utf-8"><title>kjko's workspace</title>
<style>
body{{margin:0;height:100vh;display:grid;place-items:center;background:#f6f5f1;color:#1f1e1b;font:15px/1.6 "Malgun Gothic","Segoe UI",sans-serif}}
main{{width:min(440px,86vw)}} h1{{margin:0 0 6px;font-size:20px}} p{{margin:0 0 16px;color:#5c5a55}}
input{{box-sizing:border-box;width:100%;padding:9px 11px;border:1px solid #c9c6bd;border-radius:6px;font:inherit;background:#fff}}
div{{display:flex;gap:8px;margin-top:12px}} button{{padding:8px 16px;border:1px solid #1f1e1b;border-radius:6px;background:#1f1e1b;color:#fff;font:inherit;cursor:pointer}}
small{{display:block;margin-top:18px;color:#8a877f}}
</style>
<main><h1>kjko's workspace</h1><p>{note}</p>
<form id="f"><input id="s" value="{esc}" spellcheck="false" autofocus>
<div><button type="submit">연결</button></div></form>
<small>앱 버전 {version}</small></main>
<script>document.getElementById('f').addEventListener('submit',function(e){{e.preventDefault();window.ipc.postMessage('server:'+document.getElementById('s').value)}})</script></html>"#,
        version = update::VERSION
    )
}

pub fn run() -> Result<(), String> {
    prepare_loader()?;
    let mut settings = Settings::load();
    // No server yet (a build without a default, started for the first time): the form asks for it.
    let chosen = settings.server();
    let server = Rc::new(std::cell::RefCell::new(chosen.clone().unwrap_or_default()));
    // The same address for the update check, which runs on its own thread.
    let update_server = std::sync::Arc::new(std::sync::Mutex::new(server.borrow().clone()));

    let event_loop = EventLoopBuilder::<AppEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    // The icon carried in the program file (resource 1), for the title bar and the taskbar.
    #[cfg(has_icon)]
    let icon = {
        use tao::platform::windows::IconExtWindows;
        tao::window::Icon::from_resource(1, None).ok()
    };
    #[cfg(not(has_icon))]
    let icon = None;
    let window = WindowBuilder::new()
        .with_window_icon(icon)
        .with_title(format!("kjko's workspace {}", update::VERSION))
        .with_inner_size(LogicalSize::new(1360.0, 880.0))
        .with_min_inner_size(LogicalSize::new(640.0, 480.0))
        .build(&event_loop)
        .map_err(|e| e.to_string())?;

    // The login and other browser data live with the user's local app data, not beside the program.
    let mut context = WebContext::new(Some(settings::local_dir().join("webview")));
    // Only the address form may tell the app where to go; pages of the server may not.
    let on_form = Rc::new(Cell::new(false));

    let start_ok = chosen.as_deref().is_some_and(update::reachable);
    on_form.set(!start_ok);
    let builder = WebViewBuilder::new_with_web_context(&mut context);
    let builder = if start_ok { builder.with_url(server.borrow().as_str()) } else { builder.with_html(form_page(&server.borrow(), chosen.is_some())) };
    let webview = builder
        // Lets the pages know they run inside the app (the web UI then hides "앱 받기").
        .with_initialization_script(format!("window.kjkoApp = Object.freeze({{ version: {:?} }});", update::VERSION))
        // Keys go to the page, not to the window, so the page passes F11 on.
        .with_initialization_script(
            "window.addEventListener('keydown', function (e) { if (e.key === 'F11' && !e.repeat) { e.preventDefault(); window.ipc.postMessage('fullscreen'); } }, true);",
        )
        .with_ipc_handler({
            let (proxy, on_form) = (proxy.clone(), on_form.clone());
            move |req| {
                if req.body() == "fullscreen" {
                    let _ = proxy.send_event(AppEvent::Fullscreen);
                    return;
                }
                if let Some(addr) = req.body().strip_prefix("server:").filter(|_| on_form.get()) {
                    let _ = proxy.send_event(AppEvent::Server(addr.to_string()));
                }
            }
        })
        .with_navigation_handler({
            let server = server.clone();
            move |url| {
                if inside(&server.borrow(), &url) {
                    return true;
                }
                open_outside(&url);
                false
            }
        })
        .with_new_window_req_handler({
            let server = server.clone();
            move |url, _features| {
                if inside(&server.borrow(), &url) {
                    return NewWindowResponse::Allow;
                }
                open_outside(&url);
                NewWindowResponse::Deny
            }
        })
        .build(&window)
        .map_err(|e| format!("WebView2: {e}"))?;

    // The update check: shortly after the start, then every six hours while the app stays open.
    {
        let (proxy, update_server) = (proxy.clone(), update_server.clone());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(8));
            loop {
                let server = update_server.lock().map(|s| s.clone()).unwrap_or_default();
                if server.is_empty() {
                    // No server chosen yet: look again shortly.
                    std::thread::sleep(Duration::from_secs(30));
                    continue;
                }
                match update::run(&server) {
                    Ok(Some(version)) => {
                        settings::log(&format!("업데이트 받음: {} -> {version}", update::VERSION));
                        let _ = proxy.send_event(AppEvent::Updated(version));
                        return;
                    }
                    Ok(None) => {}
                    Err(e) => settings::log(&format!("업데이트 확인 실패: {e}")),
                }
                std::thread::sleep(Duration::from_secs(6 * 60 * 60));
            }
        });
    }

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => *control_flow = ControlFlow::Exit,
            Event::UserEvent(AppEvent::Server(input)) => match clean_server(&input) {
                Some(addr) if update::reachable(&addr) => {
                    settings.server = Some(addr.clone());
                    if let Err(e) = settings.save() {
                        settings::log(&format!("설정 저장 실패: {e}"));
                    }
                    *server.borrow_mut() = addr.clone();
                    if let Ok(mut s) = update_server.lock() {
                        *s = addr.clone();
                    }
                    on_form.set(false);
                    let _ = webview.load_url(&addr);
                }
                Some(addr) => {
                    let _ = webview.load_html(&form_page(&addr, true));
                }
                None => {
                    let _ = webview.load_html(&form_page(&input, false));
                }
            },
            Event::UserEvent(AppEvent::Fullscreen) => {
                let next = if window.fullscreen().is_some() { None } else { Some(tao::window::Fullscreen::Borderless(None)) };
                window.set_fullscreen(next);
            }
            Event::UserEvent(AppEvent::Updated(version)) => {
                if ask(&format!("새 버전 {version}을 받았어요.\n지금 다시 시작할까요?\n\n'아니요'를 누르면 다음에 켤 때 새 버전으로 열려요.")) {
                    if let Ok(exe) = std::env::current_exe() {
                        let _ = std::process::Command::new(exe).spawn();
                    }
                    *control_flow = ControlFlow::Exit;
                }
            }
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::inside;

    #[test]
    fn only_the_servers_own_pages_stay_in_the_window() {
        let s = "http://192.0.2.10:8787";
        assert!(inside(s, "http://192.0.2.10:8787"));
        assert!(inside(s, "http://192.0.2.10:8787/pages?x=1"));
        assert!(inside(s, "about:blank"));
        assert!(!inside(s, "http://192.0.2.10:87870/"));
        assert!(!inside(s, "https://drive.google.com/file/d/1"));
    }
}

//! kjko's workspace for Windows: one window that shows the server's pages, and a background
//! check that fetches a newer version of this program from the same server.
#![cfg_attr(windows, windows_subsystem = "windows")]
// Off Windows only the update check is used; the rest is there for the tests.
#![cfg_attr(not(windows), allow(dead_code))]

mod settings;
mod update;
#[cfg(windows)]
mod window;

#[cfg(windows)]
fn main() {
    if let Err(e) = window::run() {
        settings::log(&format!("창을 열지 못했어요: {e}"));
        window::alert(&format!("창을 열지 못했어요.\n{e}"));
    }
}

#[cfg(not(windows))]
fn main() {
    // The window exists on Windows only; elsewhere this answers what an update check would do.
    let Some(server) = std::env::args().nth(1).and_then(|a| settings::clean_server(&a)).or_else(|| settings::Settings::load().server()) else {
        println!("서버 주소가 없습니다. 주소를 인자로 주세요: kjko-workspace-app http://host:8787");
        return;
    };
    println!("kjko-workspace-app {} (Windows 전용 창 프로그램)", update::VERSION);
    println!("서버 {server}: 응답 {}", if update::reachable(&server) { "있음" } else { "없음" });
    match update::wanted(&server) {
        Ok(Some(r)) => {
            println!("새 버전 {} ({}, {} bytes)", r.version, r.file, r.size);
            // The same fetch and check the Windows app does, without replacing anything.
            match update::download(&server, &r) {
                Ok(bytes) => println!("받아서 확인함: {} bytes, 서명 맞음", bytes.len()),
                Err(e) => println!("받기 실패: {e}"),
            }
        }
        Ok(None) => println!("새 버전 없음"),
        Err(e) => println!("확인 실패: {e}"),
    }
}

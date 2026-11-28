#![cfg_attr(not(test), windows_subsystem = "windows")]

mod appver;
mod cli;
mod config;
mod copy;
mod desktop;
mod extras;
mod gui;
mod official;
mod ops;
mod paths;
mod printers;
mod profiles;
#[cfg(any(test, feature = "selftest"))]
mod selftest;
mod storage;
mod style;
mod util;

/// Plantage : avec `panic = "abort"` le programme se fermerait sans rien dire. On écrit d'abord un
/// `crash.txt` (à côté de l'exe, sinon dans %LOCALAPPDATA%\WinBackup) et on prévient l'utilisateur.
fn install_crash_report() {
    std::panic::set_hook(Box::new(|info| {
        let location = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        let what = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "erreur inconnue".into());
        let text = format!(
            "\u{feff}WinBackup {} — plantage le {}\r\nPoste : {}\r\nErreur : {what}\r\nEmplacement : {location}\r\nArguments : {:?}\r\n",
            env!("CARGO_PKG_VERSION"),
            util::now_stamp(),
            util::machine_name(),
            std::env::args().skip(1).collect::<Vec<_>>(),
        );
        let beside_exe = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("crash.txt")));
        let local = paths::local_app_data().join("WinBackup").join("crash.txt");
        let written = beside_exe.into_iter().chain(std::iter::once(local)).find(|p| {
            let _ = p.parent().map(std::fs::create_dir_all);
            std::fs::write(p, &text).is_ok()
        });
        let msg = format!(
            "WinBackup s'est arrêté à cause d'une erreur interne :\n{what}\n\nDétails : {}",
            written.map(|p| p.display().to_string()).unwrap_or_else(|| "non enregistrés".into())
        );
        eprintln!("{msg}");
        // Mode console (scripts) : pas de fenêtre bloquante, le message en console suffit
        if std::env::args().count() > 1 {
            return;
        }
        let title = util::wide(std::ffi::OsStr::new("WinBackup"));
        let body = util::wide(std::ffi::OsStr::new(&msg));
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW(
                std::ptr::null_mut(),
                body.as_ptr(),
                title.as_ptr(),
                windows_sys::Win32::UI::WindowsAndMessaging::MB_ICONERROR,
            )
        };
    }));
}

fn main() {
    install_crash_report();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        gui::run();
    } else {
        std::process::exit(cli::run(&args));
    }
}

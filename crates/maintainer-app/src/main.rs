use iced::Size;
use maintainer_app::application::APP_NAME;
use maintainer_app::ui::theme::INTER;
use maintainer_app::ui::{INITIAL_WINDOW_SIZE, MaintainerApp, Message};

fn main() -> iced::Result {
    // `geteuid` takes no pointers or other caller-controlled values.
    if is_root(unsafe { libc::geteuid() }) {
        eprintln!(
            "Maintainer must run as a normal user. Install packages with sudo, then launch Maintainer from your desktop session."
        );
        std::process::exit(1);
    }

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        const M_ARENA_MAX: libc::c_int = -8;
        unsafe extern "C" {
            fn mallopt(param: libc::c_int, value: libc::c_int) -> libc::c_int;
        }
        // Cap glibc per-thread malloc arenas at single-threaded startup to
        // reduce idle PSS across tokio and Mesa worker threads.
        // SAFETY: mallopt with an integer parameter is safe before spawning threads.
        unsafe {
            let _ = mallopt(M_ARENA_MAX, 2);
        }
    }

    maintainer_app::probe::mark_once("process-start");

    // Default to wgpu's OpenGL/EGL backend on Linux unless the caller already
    // selected a backend. Vulkan's loader dlopens every installed Mesa ICD
    // (including lavapipe/radeon/nouveau) during enumeration, adding ~13 MiB
    // of unused shared libraries to PSS, whereas EGL binds only the active GPU.
    // SAFETY: called at process startup before spawning any threads.
    if std::env::var_os("WGPU_BACKEND").is_none() && std::env::var_os("ICED_BACKEND").is_none() {
        unsafe {
            std::env::set_var("WGPU_BACKEND", "gl");
        }
    }

    iced::application(APP_NAME, MaintainerApp::update, MaintainerApp::view)
        .font(include_bytes!("../../../data/fonts/Inter-Regular.otf").as_slice())
        .font(include_bytes!("../../../data/fonts/Nunito-Bold.ttf").as_slice())
        .default_font(INTER)
        .theme(MaintainerApp::theme)
        .subscription(MaintainerApp::subscription)
        .window(iced::window::Settings {
            size: INITIAL_WINDOW_SIZE,
            min_size: Some(Size::new(640.0, 480.0)),
            ..Default::default()
        })
        .run_with(|| {
            let (app, task) = MaintainerApp::new();
            maintainer_app::probe::mark_once("mapped");
            let renderer_event = match std::env::var("ICED_BACKEND").as_deref() {
                Ok("tiny-skia") | Ok("tiny_skia") => "renderer:IcedTinySkia",
                _ => "renderer:IcedWgpu",
            };
            maintainer_app::probe::mark_once(renderer_event);
            maintainer_app::probe::mark_once("usable");
            (app, task.map(Message::from))
        })
}

fn is_root(effective_uid: libc::uid_t) -> bool {
    effective_uid == 0
}

#[cfg(test)]
mod tests {
    use super::is_root;

    #[test]
    fn launch_identity_check_rejects_root_and_accepts_regular_users() {
        assert!(is_root(0));
        assert!(!is_root(1));
        assert!(!is_root(1000));
    }
}

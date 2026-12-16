//! One ordinary game client per machine.
//!
//! On Windows the mutex is in the global namespace, so it covers every
//! desktop session on this machine, every executable path, and both the
//! debug and shipping binaries. The operating system releases it when the
//! process exits, including an unexpected termination. There is no
//! environment bypass.

use single_instance::SingleInstance;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::window::{Window, WindowId};

const LOCK_NAME: &str = r"Global\Purgatory.GameClient";
const ALREADY_RUNNING: &str = "PURGATORY is already running.";

/// `true` when this process holds the single-instance lock.
/// A second ordinary launch shows a message and returns `false`.
pub(crate) fn acquire_game_client() -> bool {
    let guard = match SingleInstance::new(LOCK_NAME) {
        Ok(guard) => guard,
        Err(err) => {
            eprintln!("PURGATORY could not take its single-instance lock: {err}");
            return false;
        }
    };
    if guard.is_single() {
        Box::leak(Box::new(guard));
        return true;
    }
    show_already_running();
    false
}

fn show_already_running() {
    eprintln!("{ALREADY_RUNNING}");
    let Ok(event_loop) = EventLoop::new() else {
        return;
    };
    let mut notice = AlreadyRunning { window: None };
    let _ = event_loop.run_app(&mut notice);
}

struct AlreadyRunning {
    window: Option<Window>,
}

impl ApplicationHandler for AlreadyRunning {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        self.window = event_loop
            .create_window(
                Window::default_attributes()
                    .with_title(ALREADY_RUNNING)
                    .with_inner_size(winit::dpi::LogicalSize::new(420.0, 120.0)),
            )
            .ok();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        if matches!(
            event,
            WindowEvent::CloseRequested | WindowEvent::KeyboardInput { .. }
        ) {
            event_loop.exit();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_lock_sees_the_first() {
        let name = format!(r"Global\Purgatory.GameClient.Test.{}", std::process::id());
        let first = SingleInstance::new(&name).unwrap();
        let second = SingleInstance::new(&name).unwrap();
        assert!(first.is_single());
        assert!(!second.is_single());
    }
}

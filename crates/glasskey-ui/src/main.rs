mod atspi;
mod backdrop;
mod cli;
mod fcitx;
mod glass;
mod gamepad;
mod icons;
mod io;
mod layer_host;
mod message;
mod preview;
mod preview_bridge;
mod repeat;
mod single;
mod surface;
mod theme;
mod ui;

use cli::{Cli, ResolvedBackend, resolve_backend};
use single::{AcquireOutcome, UiControl};

fn main() {
    let cli = match Cli::parse(std::env::args().skip(1)) {
        Ok(cli) => cli,
        Err(err) => {
            eprintln!("glasskey-ui: {err}");
            eprintln!("{}", cli::help_text());
            std::process::exit(2);
        }
    };

    if cli.help {
        print!("{}", cli::help_text());
        return;
    }

    let control = UiControl::new();
    let _single_guard = match single::acquire(cli.mode, control.clone()) {
        AcquireOutcome::Primary { _connection } => Some(_connection),
        AcquireOutcome::Standalone => None,
        AcquireOutcome::ExitEarly => return,
    };

    let backend = resolve_backend(cli.backend, &|key| std::env::var(key).ok());
    let _io = io::init(cli.no_daemon, control);

    let result = match backend {
        ResolvedBackend::LayerShell => ui::run_layer_shell(cli.output),
        ResolvedBackend::Floating => ui::run_floating(),
    };

    // Always call daemon.release_all() before exiting so no modifier can ever stick.
    io::shutdown_sync();

    if let Err(err) = result {
        eprintln!("glasskey-ui: {err}");
        std::process::exit(1);
    }
}

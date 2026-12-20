mod daemon;
mod intercept;
mod polkit;
mod service;
mod signals;
mod traits;
mod uinput;

use std::{error::Error, future::Future, pin::Pin, sync::Arc};

use daemon::DaemonInterface;
use futures_util::future::select_all;
use glasskey_ipc::{BUS_NAME, OBJECT_PATH};
use intercept::{InputPlumberIntercept, NoopIntercept};
use polkit::{AllowAllAuth, PolkitAuth};
use service::Service;
use traits::{AuthBackend, InterceptBackend, KeyDevice};
use uinput::{FakeKeyDevice, UinputKeyDevice};
use zbus::Connection;

const USAGE: &str = "\
Usage: glasskeyd [--session-bus] [--no-polkit]

  --session-bus       connect to the session bus instead of the system bus (testing)
  --no-polkit         skip authorization; only allowed together with --session-bus";

#[derive(Debug, Clone, PartialEq, Eq)]
struct Args {
    session_bus: bool,
    no_polkit: bool,
}

fn parse_args<I>(args: I) -> Result<Args, String>
where
    I: IntoIterator<Item = String>,
{
    let mut parsed = Args {
        session_bus: false,
        no_polkit: false,
    };
    for arg in args {
        match arg.as_str() {
            "--session-bus" => parsed.session_bus = true,
            "--no-polkit" => parsed.no_polkit = true,
            "--help" | "-h" => return Err("help".into()),
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    if parsed.no_polkit && !parsed.session_bus {
        return Err("--no-polkit is only allowed together with --session-bus".into());
    }
    Ok(parsed)
}

fn main() {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(msg) => {
            if msg != "help" {
                eprintln!("glasskeyd: {msg}");
            }
            eprintln!("{USAGE}");
            if msg == "help" {
                std::process::exit(0);
            }
            std::process::exit(2);
        }
    };
    if let Err(err) = signals::block_shutdown_signals() {
        eprintln!("glasskeyd: cannot block signals: {err}");
        std::process::exit(1);
    }
    if let Err(err) = zbus::block_on(run(args)) {
        eprintln!("glasskeyd: {err}");
        std::process::exit(1);
    }
}

async fn run(args: Args) -> Result<(), Box<dyn Error>> {
    let conn = if args.session_bus {
        Connection::session().await?
    } else {
        Connection::system().await?
    };

    let auth: Box<dyn AuthBackend> = if args.no_polkit {
        Box::new(AllowAllAuth)
    } else {
        Box::new(PolkitAuth::new(conn.clone()))
    };
    let device: Box<dyn KeyDevice> = if args.session_bus {
        Box::new(FakeKeyDevice)
    } else {
        Box::new(UinputKeyDevice::new())
    };
    let intercept: Box<dyn InterceptBackend> = if args.session_bus {
        Box::new(NoopIntercept)
    } else {
        Box::new(InputPlumberIntercept::new(conn.clone()))
    };
    let service = Arc::new(Service::new(auth, device, intercept));

    let existing = conn
        .object_server()
        .at(
            OBJECT_PATH,
            DaemonInterface {
                service: service.clone(),
            },
        )
        .await?;
    if existing.is_some() {
        return Err(format!("object already registered at {OBJECT_PATH}").into());
    }
    conn.request_name(BUS_NAME).await?;

    if let Err(err) = service.recover_intercept_on_startup().await {
        eprintln!("glasskeyd: startup intercept recovery failed: {err}");
    }

    let tasks: Vec<Pin<Box<dyn Future<Output = ()> + Send>>> = vec![
        Box::pin(signals::watch_name_owner_changed(
            service.clone(),
            conn.clone(),
        )),
        Box::pin(signals::shutdown_signal()),
    ];
    select_all(tasks).await;

    if let Err(err) = service.shutdown() {
        eprintln!("glasskeyd: shutdown key release failed: {err}");
    }
    if let Err(err) = service.restore_intercept_on_shutdown().await {
        eprintln!("glasskeyd: shutdown intercept restore failed: {err}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Args, String> {
        parse_args(args.iter().map(|s| (*s).to_owned()))
    }

    #[test]
    fn defaults_use_system_bus_with_polkit() {
        let args = parse(&[]).unwrap();
        assert!(!args.session_bus);
        assert!(!args.no_polkit);
    }

    #[test]
    fn session_bus_and_no_polkit_are_parsed() {
        let args = parse(&["--session-bus", "--no-polkit"]).unwrap();
        assert!(args.session_bus);
        assert!(args.no_polkit);
    }

    #[test]
    fn no_polkit_requires_session_bus() {
        assert!(parse(&["--no-polkit"]).is_err());
    }

    #[test]
    fn unknown_flag_is_rejected() {
        assert!(parse(&["--bogus"]).is_err());
    }
}

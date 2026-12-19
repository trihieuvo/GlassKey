//! Command-line parsing and display backend resolution for `glasskey-ui`.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BackendChoice {
    #[default]
    Auto,
    LayerShell,
    Floating,
}

impl BackendChoice {
    fn parse(value: &str) -> Result<Self, String> {
        match value {
            "auto" => Ok(Self::Auto),
            "layer-shell" => Ok(Self::LayerShell),
            "floating" => Ok(Self::Floating),
            other => Err(format!(
                "invalid --backend value: {other} (use auto|layer-shell|floating)"
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LaunchMode {
    #[default]
    Toggle,
    Show,
    Hide,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedBackend {
    LayerShell,
    Floating,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum OutputTarget {
    #[default]
    Handheld,
    Active,
    Connector(String),
}

impl OutputTarget {
    fn parse(value: &str) -> Result<Self, String> {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return Err("invalid --output value: must not be empty".to_owned());
        }
        if trimmed.eq_ignore_ascii_case("handheld") {
            Ok(Self::Handheld)
        } else if trimmed.eq_ignore_ascii_case("active") {
            Ok(Self::Active)
        } else {
            Ok(Self::Connector(trimmed.to_owned()))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Cli {
    pub backend: BackendChoice,
    pub output: OutputTarget,
    pub mode: LaunchMode,
    pub no_daemon: bool,
    pub help: bool,
}

impl Cli {
    /// Parses arguments without the program name.
    pub fn parse<I>(args: I) -> Result<Self, String>
    where
        I: IntoIterator<Item = String>,
    {
        let mut cli = Self::default();
        let mut explicit_mode: Option<LaunchMode> = None;
        let mut args = args.into_iter();

        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--help" | "-h" => cli.help = true,
                "--no-daemon" => cli.no_daemon = true,
                "--toggle" => {
                    set_mode(&mut explicit_mode, LaunchMode::Toggle)?;
                    cli.mode = LaunchMode::Toggle;
                }
                "--show" => {
                    set_mode(&mut explicit_mode, LaunchMode::Show)?;
                    cli.mode = LaunchMode::Show;
                }
                "--hide" => {
                    set_mode(&mut explicit_mode, LaunchMode::Hide)?;
                    cli.mode = LaunchMode::Hide;
                }
                "--backend" => {
                    let value = args
                        .next()
                        .ok_or_else(|| "missing value for --backend".to_owned())?;
                    cli.backend = BackendChoice::parse(&value)?;
                }
                "--output" => {
                    let value = args
                        .next()
                        .ok_or_else(|| "missing value for --output".to_owned())?;
                    cli.output = OutputTarget::parse(&value)?;
                }
                other => {
                    if let Some(value) = other.strip_prefix("--backend=") {
                        cli.backend = BackendChoice::parse(value)?;
                    } else if let Some(value) = other.strip_prefix("--output=") {
                        cli.output = OutputTarget::parse(value)?;
                    } else {
                        return Err(format!("unrecognized argument: {other}"));
                    }
                }
            }
        }

        Ok(cli)
    }
}

fn set_mode(slot: &mut Option<LaunchMode>, mode: LaunchMode) -> Result<(), String> {
    if let Some(prev) = *slot
        && prev != mode
    {
        return Err("conflicting mode flags (use only one of --toggle, --show, --hide)".to_owned());
    }
    *slot = Some(mode);
    Ok(())
}

pub fn help_text() -> &'static str {
    "glasskey-ui - Optical Liquid Glass virtual keyboard for Linux\n\
     \n\
     Usage: glasskey-ui [--toggle|--show|--hide] [--backend auto|layer-shell|floating] [--output handheld|active|<connector>] [--no-daemon]\n\
     \n\
       --toggle               show if hidden, hide if visible (default)\n\
       --show                 show keyboard (no-op if already visible)\n\
       --hide                 hide running keyboard and exit\n\
       --backend auto         layer-shell on Wayland except GNOME, otherwise floating (default)\n\
       --backend layer-shell  always use wlr-layer-shell\n\
       --backend floating     always use a regular window\n\
       --output <target>      target monitor: handheld (default; built-in eDP-/DSI-/LVDS-, else active), active, or Wayland connector (e.g. eDP-1)\n\
       --no-daemon            run UI preview without connecting to glasskeyd\n\
       -h, --help             print this help message\n"
}

/// `auto` chooses layer-shell on Wayland except GNOME, otherwise a floating window.
pub fn resolve_backend(
    choice: BackendChoice,
    env: &dyn Fn(&str) -> Option<String>,
) -> ResolvedBackend {
    match choice {
        BackendChoice::LayerShell => ResolvedBackend::LayerShell,
        BackendChoice::Floating => ResolvedBackend::Floating,
        BackendChoice::Auto => {
            let wayland = env("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
                || env("XDG_SESSION_TYPE").is_some_and(|v| v.eq_ignore_ascii_case("wayland"));
            let gnome = [
                "XDG_CURRENT_DESKTOP",
                "XDG_SESSION_DESKTOP",
                "DESKTOP_SESSION",
            ]
            .into_iter()
            .any(|key| env(key).is_some_and(|v| v.to_ascii_lowercase().contains("gnome")))
                || env("GNOME_DESKTOP_SESSION_ID").is_some_and(|v| !v.is_empty());
            if wayland && !gnome {
                ResolvedBackend::LayerShell
            } else {
                ResolvedBackend::Floating
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_from(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + use<> {
        let map: std::collections::HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |key| map.get(key).cloned()
    }

    #[test]
    fn parse_defaults() {
        let cli = Cli::parse(Vec::<String>::new()).unwrap();
        assert_eq!(cli, Cli::default());
        assert_eq!(cli.mode, LaunchMode::Toggle);
        assert_eq!(cli.backend, BackendChoice::Auto);
        assert_eq!(cli.output, OutputTarget::Handheld);
        assert!(!cli.no_daemon);
        assert!(!cli.help);
    }

    #[test]
    fn parse_output_targets() {
        let handheld = Cli::parse(["--output", "handheld"].into_iter().map(str::to_owned)).unwrap();
        assert_eq!(handheld.output, OutputTarget::Handheld);

        let handheld_ci = Cli::parse(["--output=HANDHELD"].into_iter().map(str::to_owned)).unwrap();
        assert_eq!(handheld_ci.output, OutputTarget::Handheld);

        let active = Cli::parse(["--output", "active"].into_iter().map(str::to_owned)).unwrap();
        assert_eq!(active.output, OutputTarget::Active);

        let active_ci = Cli::parse(["--output=ACTIVE"].into_iter().map(str::to_owned)).unwrap();
        assert_eq!(active_ci.output, OutputTarget::Active);

        let edp = Cli::parse(["--output", "eDP-1"].into_iter().map(str::to_owned)).unwrap();
        assert_eq!(edp.output, OutputTarget::Connector("eDP-1".to_owned()));

        let dp = Cli::parse(["--output=DP-1"].into_iter().map(str::to_owned)).unwrap();
        assert_eq!(dp.output, OutputTarget::Connector("DP-1".to_owned()));

        assert!(Cli::parse(["--output".to_owned()]).is_err());
        assert!(Cli::parse(["--output=".to_owned()]).is_err());
        assert!(Cli::parse(["--output".to_owned(), "   ".to_owned()]).is_err());
    }

    #[test]
    fn help_text_mentions_handheld_output_default() {
        let text = help_text();
        assert!(text.contains("[--output handheld|active|<connector>]"));
        assert!(text.contains("handheld (default"));
    }

    #[test]
    fn parse_modes_and_flags() {
        let cli = Cli::parse(
            ["--show", "--backend", "floating", "--no-daemon"]
                .into_iter()
                .map(str::to_owned),
        )
        .unwrap();
        assert_eq!(cli.mode, LaunchMode::Show);
        assert_eq!(cli.backend, BackendChoice::Floating);
        assert!(cli.no_daemon);

        let cli = Cli::parse(
            ["--hide", "--backend=layer-shell"]
                .into_iter()
                .map(str::to_owned),
        )
        .unwrap();
        assert_eq!(cli.mode, LaunchMode::Hide);
        assert_eq!(cli.backend, BackendChoice::LayerShell);
        assert!(!cli.no_daemon);

        let cli = Cli::parse(["--toggle", "--toggle"].into_iter().map(str::to_owned)).unwrap();
        assert_eq!(cli.mode, LaunchMode::Toggle);
    }

    #[test]
    fn parse_rejects_invalid_and_conflicting_flags() {
        assert!(Cli::parse(["--backend".to_owned()]).is_err());
        assert!(Cli::parse(["--backend=invalid".to_owned()]).is_err());
        assert!(Cli::parse(["--show".to_owned(), "--hide".to_owned()]).is_err());
        assert!(Cli::parse(["--toggle".to_owned(), "--show".to_owned()]).is_err());
        assert!(Cli::parse(["--unknown".to_owned()]).is_err());
    }

    #[test]
    fn auto_backend_selection() {
        let kde = env_from(&[
            ("WAYLAND_DISPLAY", "wayland-0"),
            ("XDG_CURRENT_DESKTOP", "KDE"),
        ]);
        assert_eq!(
            resolve_backend(BackendChoice::Auto, &kde),
            ResolvedBackend::LayerShell
        );

        let hyprland = env_from(&[
            ("WAYLAND_DISPLAY", "wayland-1"),
            ("XDG_CURRENT_DESKTOP", "Hyprland"),
        ]);
        assert_eq!(
            resolve_backend(BackendChoice::Auto, &hyprland),
            ResolvedBackend::LayerShell
        );

        let gnome = env_from(&[
            ("WAYLAND_DISPLAY", "wayland-0"),
            ("XDG_CURRENT_DESKTOP", "ubuntu:GNOME"),
        ]);
        assert_eq!(
            resolve_backend(BackendChoice::Auto, &gnome),
            ResolvedBackend::Floating
        );

        let gnome_deprecated = env_from(&[
            ("XDG_SESSION_TYPE", "wayland"),
            ("GNOME_DESKTOP_SESSION_ID", "this-is-deprecated"),
        ]);
        assert_eq!(
            resolve_backend(BackendChoice::Auto, &gnome_deprecated),
            ResolvedBackend::Floating
        );

        let x11 = env_from(&[("XDG_SESSION_TYPE", "x11"), ("XDG_CURRENT_DESKTOP", "KDE")]);
        assert_eq!(
            resolve_backend(BackendChoice::Auto, &x11),
            ResolvedBackend::Floating
        );
    }

    #[test]
    fn explicit_backend_overrides_environment() {
        let wayland = env_from(&[("WAYLAND_DISPLAY", "wayland-0")]);
        assert_eq!(
            resolve_backend(BackendChoice::Floating, &wayland),
            ResolvedBackend::Floating
        );
        let empty = env_from(&[]);
        assert_eq!(
            resolve_backend(BackendChoice::LayerShell, &empty),
            ResolvedBackend::LayerShell
        );
    }
}

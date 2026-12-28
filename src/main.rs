#![forbid(unsafe_code)]

use std::error::Error;
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};

use softbuffer::Context;
use vexterm::app::{VextermApp, WindowOptions};
use vexterm::config;
use vexterm::config_file::{self, LoadedConfig};
use vexterm::pty::{PtySession, UiEvent};
use vexterm::render::Renderer;
use vexterm::terminal::Terminal;
use winit::event_loop::EventLoop;

/// Everything st's command line can set (`st -h` in suckless st 0.9).
#[derive(Debug)]
struct Options {
    /// Command to run instead of `$SHELL` (`-e` or trailing arguments).
    command: Option<(OsString, Vec<OsString>)>,
    cols: usize,
    rows: usize,
    position: Option<(i32, i32)>,
    title: Option<String>,
    class: Option<String>,
    name: Option<String>,
    font: Option<String>,
    embed: Option<u32>,
    io_file: Option<String>,
    allow_alt_screen: bool,
    /// Whether `-g` carried an explicit size (config window dimensions
    /// only apply when it did not).
    size_explicit: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            command: None,
            cols: config::DEFAULT_COLS,
            rows: config::DEFAULT_ROWS,
            position: None,
            title: None,
            class: None,
            name: None,
            font: None,
            embed: None,
            io_file: None,
            allow_alt_screen: true,
            size_explicit: false,
        }
    }
}

#[derive(Debug)]
enum Parsed {
    Run(Box<Options>),
    Help,
    Version,
}

fn main() -> Result<(), Box<dyn Error + Send + Sync>> {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let options = match parse_args(args) {
        Ok(Parsed::Run(options)) => *options,
        Ok(Parsed::Help) => {
            print_help();
            return Ok(());
        }
        Ok(Parsed::Version) => {
            println!("{} {}", config::APP_NAME, env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Err(message) => {
            eprintln!("vexterm: {message}");
            print_help();
            std::process::exit(2);
        }
    };

    // Persistent configuration: missing file = defaults; invalid or
    // unsafe file = defaults plus a warning (never partially applied).
    let config_path = config_file::config_path();
    let loaded_config = match config_file::load_from(&config_path) {
        Ok(loaded) => loaded,
        Err(error) => {
            eprintln!(
                "vexterm: ignoring config {}: {error}",
                config_path.display()
            );
            LoadedConfig {
                path: config_path.clone(),
                config: Default::default(),
                modified: None,
            }
        }
    };
    let cfg = &loaded_config.config;

    // Font resolution precedence: `-f` > VEXTERM_FONT (handled inside
    // Renderer::new) > config font.family. Size: `-f` spec > config.
    let (font_path, font_size) = match options.font.as_deref() {
        Some(spec) => apply_font_spec(spec),
        None if std::env::var_os("VEXTERM_FONT").is_none() => cfg
            .font
            .family
            .as_deref()
            .map(apply_font_spec)
            .unwrap_or((None, None)),
        None => (None, None),
    };
    let mut renderer = Renderer::new(font_path.as_deref())?;
    let wanted_size = font_size.unwrap_or(cfg.font.size);
    if (wanted_size - renderer.font_size()).abs() > f32::EPSILON {
        if let Err(error) = renderer.set_font_size(wanted_size) {
            eprintln!("vexterm: could not apply font size {wanted_size}: {error}");
        }
    }
    if let Some(bold) = cfg.font.bold.as_deref() {
        let (bold_path, _) = apply_font_spec(bold);
        if let Some(bold_path) = bold_path {
            if !renderer.set_bold_font(&bold_path) {
                eprintln!(
                    "vexterm: could not load configured bold font {}",
                    bold_path.display()
                );
            }
        }
    }

    // Shell precedence: -e/args > VEXTERM_SHELL > config > $SHELL > /bin/sh.
    let (program, args) = options.command.clone().unwrap_or_else(|| {
        let shell = shell_from_candidates(&[
            std::env::var_os("VEXTERM_SHELL"),
            cfg.terminal.shell.clone().map(OsString::from),
            std::env::var_os("SHELL"),
        ]);
        (shell, Vec::new())
    });
    // Window pixel dimensions from config apply only without `-g` size.
    let (mut cols, mut rows) = (options.cols, options.rows);
    if !options.size_explicit {
        let (cell_w, cell_h) = renderer.cell_size();
        let border = config::BORDER_PX.saturating_mul(2);
        if let Some(width) = cfg.window.width {
            cols = ((width as usize).saturating_sub(border) / cell_w.max(1))
                .clamp(2, config::MAX_COLS);
        }
        if let Some(height) = cfg.window.height {
            rows = ((height as usize).saturating_sub(border) / cell_h.max(1))
                .clamp(2, config::MAX_ROWS);
        }
    }
    let cols = cols.clamp(2, config::MAX_COLS);
    let rows = rows.clamp(2, config::MAX_ROWS);

    let io_log: Option<Box<dyn Write + Send>> = match options.io_file.as_deref() {
        None => None,
        Some("-") => Some(Box::new(std::io::stdout())),
        Some(path) => Some(Box::new(vexterm::app::open_private_log_file(
            std::path::Path::new(path),
        )?)),
    };

    let event_loop = EventLoop::<UiEvent>::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    // softbuffer's platform error may contain raw Wayland/X11 handles and is
    // therefore not necessarily Send + Sync. Convert it to an owned I/O error
    // at this single-threaded initialization boundary; the rest of the app can
    // keep a Send + Sync error type for its worker-thread-facing APIs.
    let context = Context::new(event_loop.owned_display_handle())
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    let pty = PtySession::spawn(program, args, cols, rows, proxy, io_log)?;
    let mut terminal = Terminal::new(cols, rows);
    terminal.set_allow_alt_screen(options.allow_alt_screen);
    if let (Some(fg), Some(bg)) = (cfg.foreground_rgb(), cfg.background_rgb()) {
        terminal.set_default_colors(fg, bg);
    } else if let Some(fg) = cfg.foreground_rgb() {
        terminal.set_default_colors(fg, terminal.default_bg());
    } else if let Some(bg) = cfg.background_rgb() {
        terminal.set_default_colors(terminal.default_fg(), bg);
    }
    terminal.set_cursor_defaults(
        vexterm::app::cursor_shape_from_name(&cfg.terminal.cursor_style),
        cfg.terminal.cursor_blink,
    );
    terminal.set_history_line_limit(cfg.terminal.scrollback);
    if let Some(title) = options.title.as_deref() {
        terminal.set_title(title);
    }
    let mut app = VextermApp::new(context, renderer, terminal, pty);
    app.set_loaded_config(loaded_config);
    app.set_window_options(WindowOptions {
        class: options.class,
        name: options.name,
        position: options.position,
        embed: options.embed,
    });

    event_loop.run_app(&mut app)?;
    Ok(())
}

/// Validates a `$SHELL` candidate: it must be an absolute path to an
/// existing file. A relative value (e.g. `./sh` planted in the launch
/// directory, or a bare name resolved through a hostile PATH) is never
/// executed.
/// Returns the first candidate that is an absolute path to an existing
/// file, else the built-in default shell.
fn shell_from_candidates(candidates: &[Option<OsString>]) -> OsString {
    candidates
        .iter()
        .filter_map(|candidate| candidate.as_ref())
        .find(|path| {
            let path = Path::new(path);
            path.is_absolute() && path.is_file()
        })
        .cloned()
        .unwrap_or_else(|| OsString::from(config::DEFAULT_SHELL))
}

/// Absolute `fc-match` locations tried before giving up: resolving the
/// helper through the ambient PATH would execute whatever binary a
/// hostile PATH entry planted there.
const FC_MATCH_CANDIDATES: &[&str] = &[
    "/usr/bin/fc-match",
    "/usr/local/bin/fc-match",
    "/bin/fc-match",
];

/// Parses st's command line:
/// `st [-aiv] [-c class] [-f font] [-g geometry] [-n name] [-o iofile]
///     [-T title] [-t title] [-w windowid] [[-e] command [args ...]]`.
/// Flags may be clustered (`-ai`) and values may be attached (`-cname`).
/// Only options before the command are parsed; arguments after the command
/// belong to the child.
fn parse_args(args: Vec<OsString>) -> Result<Parsed, String> {
    let mut options = Options::default();
    let mut index = 0;
    let mut execute = false;
    while index < args.len() {
        let Some(arg) = args[index].to_str() else {
            break;
        };
        match arg {
            "--help" => return Ok(Parsed::Help),
            "--version" => return Ok(Parsed::Version),
            "--execute" | "-e" => {
                execute = true;
                index += 1;
                break;
            }
            "--" => {
                index += 1;
                break;
            }
            _ => {}
        }
        if !arg.starts_with('-') || arg == "-" || arg.starts_with("--") {
            break;
        }
        let cluster = &arg[1..];
        for (offset, flag) in cluster.char_indices() {
            match flag {
                'a' => options.allow_alt_screen = false,
                'i' => {
                    // Fixed window position: accepted for compatibility with
                    // st command lines, but not honored — say so out loud
                    // instead of silently doing nothing.
                    eprintln!("vexterm: warning: -i (fixed window position) is not supported and will be ignored");
                }
                'v' => return Ok(Parsed::Version),
                'h' => return Ok(Parsed::Help),
                'c' | 'f' | 'g' | 'n' | 'o' | 't' | 'T' | 'w' | 'l' => {
                    let attached = &cluster[offset + flag.len_utf8()..];
                    let value = if attached.is_empty() {
                        index += 1;
                        args.get(index)
                            .and_then(|value| value.to_str())
                            .ok_or_else(|| format!("-{flag} requires an argument"))?
                            .to_owned()
                    } else {
                        attached.to_owned()
                    };
                    match flag {
                        'c' => options.class = Some(value),
                        'n' => options.name = Some(value),
                        'f' => options.font = Some(value),
                        'o' => options.io_file = Some(value),
                        't' | 'T' => options.title = Some(value),
                        'g' => {
                            let geometry = parse_geometry(&value)
                                .ok_or_else(|| format!("invalid geometry {value:?}"))?;
                            if let Some((cols, rows)) = geometry.size {
                                options.cols = cols;
                                options.rows = rows;
                                options.size_explicit = true;
                            }
                            if geometry.position.is_some() {
                                options.position = geometry.position;
                            }
                        }
                        'w' => {
                            options.embed = Some(
                                parse_window_id(&value)
                                    .ok_or_else(|| format!("invalid window id {value:?}"))?,
                            );
                        }
                        _ => return Err("-l (serial line) is not supported".to_owned()),
                    }
                    break; // the rest of the cluster was the value
                }
                other => return Err(format!("unknown option -{other}")),
            }
        }
        index += 1;
    }

    let rest = args.get(index..).unwrap_or_default();
    if let Some((program, arguments)) = rest.split_first() {
        options.command = Some((program.clone(), arguments.to_vec()));
    } else if execute {
        return Err("-e requires a program".to_owned());
    }
    Ok(Parsed::Run(Box::new(options)))
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Geometry {
    size: Option<(usize, usize)>,
    position: Option<(i32, i32)>,
}

/// X11 geometry string: `[=][<cols>x<rows>][{+-}<x>{+-}<y>]`. Negative offsets
/// are used as given (they are not measured from the right/bottom edge).
fn parse_geometry(spec: &str) -> Option<Geometry> {
    let spec = spec.strip_prefix('=').unwrap_or(spec);
    let (size_part, position_part) = match spec.find(['+', '-']) {
        Some(index) => (&spec[..index], &spec[index..]),
        None => (spec, ""),
    };
    let size = if size_part.is_empty() {
        None
    } else {
        let (cols, rows) = size_part.split_once(['x', 'X'])?;
        let (cols, rows) = (cols.parse::<usize>().ok()?, rows.parse::<usize>().ok()?);
        if cols == 0 || rows == 0 {
            return None;
        }
        Some((cols, rows))
    };
    let position = if position_part.is_empty() {
        None
    } else {
        let split = position_part.get(1..)?.find(['+', '-'])? + 1;
        let (x, y) = position_part.split_at(split);
        Some((x.parse::<i32>().ok()?, y.parse::<i32>().ok()?))
    };
    if size.is_none() && position.is_none() {
        return None;
    }
    Some(Geometry { size, position })
}

fn parse_window_id(value: &str) -> Option<u32> {
    match value.strip_prefix("0x") {
        Some(hex) => u32::from_str_radix(hex, 16).ok(),
        None => value.parse().ok(),
    }
}

/// Pixel size requested by a fontconfig-style spec (`family:pixelsize=14`,
/// `family:size=11` where size is in points at 96 dpi).
fn font_size_from_spec(spec: &str) -> Option<f32> {
    spec.split(':').skip(1).find_map(|part| {
        let (key, value) = part.split_once('=')?;
        let value: f32 = value.trim().parse().ok()?;
        if !value.is_finite() || value <= 0.0 {
            return None;
        }
        match key.trim() {
            "pixelsize" => Some(value),
            "size" => Some((value * 96.0 / 72.0).round()),
            _ => None,
        }
    })
}

/// Resolves `-f` to a font file (a path, or a fontconfig pattern through
/// `fc-match`). Returns the resolved path (passed directly to the renderer,
/// no environment round-trip) and the requested pixel size, if any.
fn apply_font_spec(spec: &str) -> (Option<PathBuf>, Option<f32>) {
    let size = font_size_from_spec(spec);
    let family = spec.split(':').next().unwrap_or("").trim();
    let path = if family.contains('/') {
        Some(PathBuf::from(family))
    } else {
        let binary = FC_MATCH_CANDIDATES
            .iter()
            .find(|candidate| Path::new(candidate).is_file());
        binary.and_then(|binary| {
            std::process::Command::new(binary)
                .arg("-f")
                .arg("%{file}")
                .arg(spec)
                .output()
                .ok()
                .filter(|output| output.status.success())
                .and_then(|output| String::from_utf8(output.stdout).ok())
                .map(|text| PathBuf::from(text.trim()))
        })
    };
    let resolved = match path.filter(|path| path.is_file()) {
        Some(path) => Some(path),
        None => {
            eprintln!("vexterm: could not resolve font {spec:?}; using the default font");
            None
        }
    };
    (resolved, size)
}

fn print_help() {
    println!("{} - small Rust terminal emulator", config::APP_NAME);
    println!(
        "Usage: vexterm [-aiv] [-c class] [-f font] [-g geometry] [-n name] [-o iofile]\n\
         \x20              [-T title] [-t title] [-w windowid] [[-e] command [args ...]]"
    );
    println!("       vexterm --help | --version");
    println!();
    println!("  -a  disable the alternate screen      -i  fixed window position (ignored)");
    println!("  -c  window class                      -n  window instance name");
    println!("  -f  font file or fontconfig pattern   -g  geometry, e.g. 100x30+20+20");
    println!("  -o  write all output to a file (- = stdout)");
    println!("  -t, -T  window title                  -w  X11 window id to embed in");
    println!("  -l  serial line (not supported)       -v  print version");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Options {
        let args = args.iter().map(OsString::from).collect();
        match parse_args(args).expect("arguments parse") {
            Parsed::Run(options) => *options,
            other => panic!("expected a run request, got {other:?}"),
        }
    }

    #[test]
    fn plain_command_and_dash_e_both_start_the_child() {
        assert!(run(&[]).command.is_none());
        let options = run(&["-e", "vim", "-R", "file"]);
        let (program, args) = options.command.unwrap();
        assert_eq!(program, OsString::from("vim"));
        assert_eq!(args, vec![OsString::from("-R"), OsString::from("file")]);
        let options = run(&["htop", "-d", "5"]);
        assert_eq!(options.command.unwrap().0, OsString::from("htop"));
    }

    #[test]
    fn clustered_flags_attached_values_and_geometry() {
        let options = run(&[
            "-ac",
            "Term",
            "-nmain",
            "-t",
            "hello",
            "-g",
            "100x30+20+40",
            "-e",
            "sh",
        ]);
        assert!(!options.allow_alt_screen);
        assert_eq!(options.class.as_deref(), Some("Term"));
        assert_eq!(options.name.as_deref(), Some("main"));
        assert_eq!(options.title.as_deref(), Some("hello"));
        assert_eq!((options.cols, options.rows), (100, 30));
        assert_eq!(options.position, Some((20, 40)));
    }

    #[test]
    fn invalid_arguments_are_reported() {
        let parse = |args: &[&str]| parse_args(args.iter().map(OsString::from).collect());
        assert!(parse(&["-z"]).is_err());
        assert!(parse(&["-c"]).is_err());
        assert!(parse(&["-g", "banana"]).is_err());
        assert!(parse(&["-e"]).is_err());
        assert!(parse(&["-l", "/dev/ttyS0"]).is_err());
        assert!(matches!(parse(&["-v"]), Ok(Parsed::Version)));
        assert!(matches!(parse(&["--help"]), Ok(Parsed::Help)));
    }

    #[test]
    fn shell_candidate_must_be_an_absolute_existing_file() {
        let exe = std::env::current_exe().expect("current exe");
        assert_eq!(
            shell_from_candidates(&[Some(exe.clone().into_os_string())]),
            exe.into_os_string()
        );
        // Relative and bare-name candidates are never executed.
        assert_eq!(
            shell_from_candidates(&[Some(OsString::from("./sh"))]),
            OsString::from(config::DEFAULT_SHELL)
        );
        assert_eq!(
            shell_from_candidates(&[Some(OsString::from("sh"))]),
            OsString::from(config::DEFAULT_SHELL)
        );
        assert_eq!(
            shell_from_candidates(&[Some(OsString::from("/nonexistent/vexterm-sh"))]),
            OsString::from(config::DEFAULT_SHELL)
        );
        assert_eq!(
            shell_from_candidates(&[None]),
            OsString::from(config::DEFAULT_SHELL)
        );
        // Precedence: first valid candidate wins (env > config > $SHELL).
        let exe = std::env::current_exe().expect("current exe");
        let exe_os = exe.into_os_string();
        assert_eq!(
            shell_from_candidates(&[
                Some(OsString::from("relative-sh")),
                Some(exe_os.clone()),
                Some(OsString::from("/bin/sh")),
            ]),
            exe_os
        );
    }

    #[test]
    fn geometry_and_font_specs() {
        assert_eq!(
            parse_geometry("=80x24"),
            Some(Geometry {
                size: Some((80, 24)),
                position: None
            })
        );
        assert_eq!(
            parse_geometry("+10-20"),
            Some(Geometry {
                size: None,
                position: Some((10, -20))
            })
        );
        assert_eq!(parse_geometry("0x24"), None);
        assert_eq!(parse_window_id("0x1a00004"), Some(0x1a0_0004));
        assert_eq!(parse_window_id("1234"), Some(1234));
        assert_eq!(
            font_size_from_spec("Mono:pixelsize=14:antialias=true"),
            Some(14.0)
        );
        assert_eq!(font_size_from_spec("Mono:size=12"), Some(16.0));
        assert_eq!(font_size_from_spec("Mono"), None);
    }
}

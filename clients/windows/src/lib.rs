pub mod background;
pub mod frame;
pub mod hooks;
pub mod keys;
pub mod uia;
pub mod winlist;

#[cfg(windows)]
pub mod win;

use std::io::{BufRead, Write};

pub fn shown_in_recordings() -> bool {
    std::env::var_os("OPENDIVE_SHOW_IN_RECORDINGS").is_some_and(|v| v == "1")
}

use opendive_client_core::fakes;
use opendive_client_core::protocol::{CAPABILITIES, DisplayInfo, Mode, platform_of};
use opendive_client_core::runner::{self, Args, FAKE_TARGET, RunHooks};

pub const CLIENT_NAME: &str = "opendive-windows/0.1";

pub fn disclosure(a: &Args) -> String {
    let what = match &a.private {
        Some(name) => format!("only the windows of {name} (Private mode)"),
        None => "your full screen (display 1)".into(),
    };
    let control = match a.mode {
        Mode::Drive => "It will move your mouse and press keys; move the mouse or press a key to take over. ",
        _ => "",
    };
    format!(
        "OpenDive is sharing {what} with the brain at {} until this run ends. {control}\
         Windows draws a yellow border around what is shared. Press Esc twice to stop everything. \
         Esc twice may not reach OpenDive while a window running as administrator has focus; \
         click another window first, or close this terminal to stop.",
        a.brain
    )
}

fn ask(question: &str, input: &mut impl BufRead) -> String {
    eprint!("{question} ");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    let _ = input.read_line(&mut line);
    line.trim().to_lowercase()
}

fn allows_drive(input: &mut impl BufRead) -> bool {
    ask("Type yes to let OpenDive use your mouse and keyboard:", input) == "yes"
}

fn approves(summary: &str, input: &mut impl BufRead) -> bool {
    matches!(ask(&format!("{summary}. Allow? [y/N]"), input).as_str(), "y" | "yes")
}

fn capabilities(capture: Result<Vec<DisplayInfo>, String>, ax: Result<(), String>) -> String {
    let yes = |r: Result<(), &String>| r.map_or_else(|why| format!("no ({why})"), |()| "yes".into());
    let mut lines = vec![
        format!("client: {CLIENT_NAME}"),
        format!("platform: {}", platform_of(CLIENT_NAME).unwrap_or("unknown")),
        format!("capabilities: {}", CAPABILITIES.join(", ")),
        "modes: dry-run, background, guide, drive".into(),
        format!("accessibility: {}", yes(ax.as_ref().copied())),
        format!("screen capture: {}", yes(capture.as_ref().map(|_| ()))),
    ];
    for d in capture.unwrap_or_default() {
        let [x, y] = d.origin;
        lines.push(format!("display {}: {}x{} at {x},{y}", d.id, d.width_pt, d.height_pt));
    }
    lines.join("\n")
}

#[cfg(windows)]
fn probe() -> Result<(), String> {
    use opendive_client_core::backend::Capture;
    win::init()?;
    let capture = win::capture::WinCapture::new(None).map(|c| c.displays());
    let ax = win::ax::WinAx::new().map(|_| ());
    println!("{}", capabilities(capture, ax));
    Ok(())
}

#[cfg(not(windows))]
fn probe() -> Result<(), String> {
    Err("probe reads Windows, so it runs on Windows only".into())
}

const SHOWN: usize = 40;

fn clip(s: &str) -> String {
    let flat: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    match flat.char_indices().nth(SHOWN) {
        Some((at, _)) => format!("{}...", &flat[..at]),
        None => flat,
    }
}

/// One line per element, depth-first: index, indent by depth, role, name, value, rect.
/// A password field shows no name or value, and its children are not listed.
pub fn element_lines(nodes: &[opendive_client_core::privacy::AxNode]) -> Vec<String> {
    fn walk(n: &opendive_client_core::privacy::AxNode, depth: usize, out: &mut Vec<String>) {
        let mut line = format!("{:>4} {}{}", out.len(), "  ".repeat(depth), n.role);
        if n.secure {
            line.push_str(" [password]");
        } else {
            if let Some(t) = n.title.as_deref().filter(|t| !t.is_empty()) {
                line.push_str(&format!(" \"{}\"", clip(t)));
            }
            if let Some(v) = &n.value {
                line.push_str(&format!(" value=\"{}\"", clip(v)));
            }
        }
        let [x, y, w, h] = n.rect;
        line.push_str(&format!(" [{x},{y} {w}x{h}]"));
        out.push(line);
        if !n.secure {
            for c in &n.children {
                walk(c, depth + 1, out);
            }
        }
    }
    let mut out = Vec::new();
    for n in nodes {
        walk(n, 0, &mut out);
    }
    out
}

#[cfg(windows)]
fn elements(which: &[String]) -> Result<(), String> {
    use opendive_client_core::backend::Accessibility;
    win::init()?;
    let target = match which {
        [app] => win::find_target(app)?,
        [flag, pid] if flag == "--pid" => {
            let pid = pid.parse().map_err(|_| format!("{pid:?} is not a process id"))?;
            let start_time = win::probe::start_time(pid).ok_or(format!("no running process {pid}"))?;
            opendive_client_core::privacy::TargetBinding { pid, start_time }
        }
        _ => return Err("usage: elements <app name> | elements --pid <pid>".into()),
    };
    // Region 0,0,1x1 into a 1x1 frame keeps the rects in screen pixels.
    let tree = win::ax::WinAx::new()?.tree(target, [0.0, 0.0, 1.0, 1.0], [1, 1])?;
    for line in element_lines(&tree) {
        println!("{line}");
    }
    Ok(())
}

#[cfg(not(windows))]
fn elements(_: &[String]) -> Result<(), String> {
    Err("elements reads Windows, so it runs on Windows only".into())
}

pub fn main() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "elements") {
        return runner::exit_code(elements(&args[1..]));
    }
    if args == ["probe"] {
        return runner::exit_code(probe());
    }
    let a = match runner::parse_args(&args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    let print = |line: String| println!("{line}");
    let result = if a.fake {
        let backends = fakes::backends(a.private.as_ref().map(|_| FAKE_TARGET)).0;
        runner::run_with_output(CLIENT_NAME, &a, backends, RunHooks::fake(), print)
    } else {
        eprintln!("{}", disclosure(&a));
        real(&a, print)
    };
    runner::exit_code(result)
}

#[cfg(windows)]
fn real(a: &Args, output: impl FnMut(String)) -> Result<(), String> {
    win::init()?;
    let target = a.private.as_deref().map(win::find_target).transpose()?;
    let backends = win::backends(target)?;
    let monitor = win::monitor::Monitor::start()?;
    let hooks = RunHooks {
        target: target.unwrap_or(FAKE_TARGET),
        user_events: Box::new(move || monitor.drain()),
        consent: Box::new(|| allows_drive(&mut std::io::stdin().lock())),
        confirm: Box::new(|r| approves(&r.summary, &mut std::io::stdin().lock())),
    };
    runner::run_with_output(CLIENT_NAME, a, backends, hooks, output)
}

#[cfg(not(windows))]
fn real(_: &Args, _: impl FnMut(String)) -> Result<(), String> {
    Err("the real Windows backends run on Windows only; use --fake here".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_disclosure_names_what_is_shared() {
        let full = runner::parse_args(&["--fake".to_string()]).unwrap();
        assert!(disclosure(&full).contains("full screen"));
        assert!(disclosure(&full).contains("Esc twice"));
        assert!(
            disclosure(&full).contains("running as administrator has focus"),
            "the hooks' known gap is said"
        );
        let private = runner::parse_args(&["--private".to_string(), "notepad".to_string()]).unwrap();
        assert!(disclosure(&private).contains("only the windows of notepad"));
    }

    #[test]
    fn drive_is_disclosed_and_only_a_clear_yes_counts() {
        let drive = runner::parse_args(&["--mode".to_string(), "drive".to_string()]).unwrap();
        assert!(disclosure(&drive).contains("move your mouse"));
        assert!(allows_drive(&mut "Yes\n".as_bytes()));
        for no in ["", "\n", "y\n", "no\n"] {
            assert!(!allows_drive(&mut no.as_bytes()), "{no:?}");
        }
        assert!(approves("Send the email", &mut "y\n".as_bytes()));
        assert!(!approves("Send the email", &mut "\n".as_bytes()));
    }

    #[test]
    fn probe_prints_what_works_and_why_the_rest_does_not() {
        let display = DisplayInfo {
            id: 1,
            width_pt: 2560.0,
            height_pt: 1440.0,
            scale: 1.0,
            origin: [-2560.0, 0.0],
        };
        let all = capabilities(Ok(vec![display]), Ok(()));
        assert!(all.contains("platform: windows\ncapabilities: ax.query, ax.elements\n"));
        assert!(all.contains("accessibility: yes\nscreen capture: yes\ndisplay 1: 2560x1440 at -2560,0"));
        let none = capabilities(Err("no monitor".into()), Err("COM".into()));
        assert!(none.ends_with("accessibility: no (COM)\nscreen capture: no (no monitor)"));
    }

    #[test]
    fn element_lines_mask_passwords_and_clip_long_text() {
        use opendive_client_core::privacy::AxNode;
        let node = |role: &str, title: &str| AxNode {
            role: role.into(),
            title: Some(title.into()),
            rect: [1, 2, 30, 40],
            ..Default::default()
        };
        let secret = AxNode {
            secure: true,
            value: Some("hunter2".into()),
            children: vec![node("text", "leak")],
            ..node("edit", "Password")
        };
        let mut long = node("edit", &"n".repeat(60));
        long.value = Some("a\nb".into());
        let mut window = node("window", "Main");
        window.children = vec![long, secret];
        let lines = element_lines(&[window]);
        assert_eq!(lines[0], "   0 window \"Main\" [1,2 30x40]");
        assert_eq!(
            lines[1],
            format!("   1   edit \"{}...\" value=\"a b\" [1,2 30x40]", "n".repeat(40))
        );
        assert_eq!(lines[2], "   2   edit [password] [1,2 30x40]");
        assert_eq!(lines.len(), 3);
    }

    #[test]
    fn real_backends_say_where_they_run() {
        #[cfg(not(windows))]
        assert!(
            real(&runner::parse_args(&[]).unwrap(), |_| {})
                .unwrap_err()
                .contains("Windows only")
        );
    }
}

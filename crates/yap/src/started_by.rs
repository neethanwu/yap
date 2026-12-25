//! Whether the agent that started `yap mcp` was itself started by another agent, as when
//! Claude Code runs `codex exec`. Only the agent the user talks to should speak.
//!
//! Agents mark the commands they run with a variable of their own, and those commands pass
//! it on, even to what they leave running in the background. So the mark is looked for on
//! the agent's process: a session the user started has none. When it isn't clear, the agent
//! may speak.

use std::path::Path;
use std::process::Command;

/// The variable each agent sets for the commands it runs, and the name of its program.
const MARKS: &[(&str, &str)] = &[
    ("CLAUDECODE", "claude"),
    ("CODEX_THREAD_ID", "codex"),
    ("GEMINI_CLI", "gemini"),
];

struct Process {
    parent: u32,
    terminal: bool,
    args: String,
}

pub fn another_agent() -> bool {
    // Inside the sandbox Codex puts around the commands it runs, `ps` isn't allowed. An MCP
    // server Codex starts itself isn't in there.
    if std::env::var_os("CODEX_SANDBOX").is_some() {
        return true;
    }
    let agent = std::os::unix::process::parent_id();
    let Some(marks) = marks_on(agent) else {
        return false;
    };
    judge(agent, &marks, process)
}

/// The programs whose mark is on `pid`. None when there are none, as for most sessions.
fn marks_on(pid: u32) -> Option<Vec<&'static str>> {
    let with_env = ps(&["-Eww", "-o", "args="], pid)?;
    let args = ps(&["-ww", "-o", "args="], pid)?;
    // What was typed after the program's name could hold anything.
    let env = with_env.strip_prefix(args.as_str())?;
    let marks = marks_in(env);
    (!marks.is_empty()).then_some(marks)
}

fn marks_in(env: &str) -> Vec<&'static str> {
    MARKS
        .iter()
        .filter(|(var, _)| {
            env.split_whitespace()
                .any(|v| v.split_once('=').is_some_and(|(k, _)| k == *var))
        })
        .map(|(_, program)| *program)
        .collect()
}

fn judge(agent: u32, marks: &[&str], look: impl Fn(u32) -> Option<Process>) -> bool {
    let Some(me) = look(agent) else {
        return false;
    };
    // A service many sessions share, whoever happened to start it.
    if me.args.split_whitespace().any(|a| a == "--listen") {
        return false;
    }
    let mut pid = me.parent;
    // Deeper than any real chain, in case a process id is reused into a loop.
    for _ in 0..64 {
        if pid <= 1 {
            break;
        }
        let Some(p) = look(pid) else { break };
        if marks.iter().any(|m| is_program(&p.args, m)) {
            return true;
        }
        // The mark came along when an agent opened this app, and the user works in it.
        if p.args.contains(".app/Contents/") {
            return false;
        }
        pid = p.parent;
    }
    // Whoever started it is gone. In a terminal (a tmux an agent once opened, say) it could
    // be the user's; without one, it was left running in the background.
    !me.terminal
}

/// Whether `args` run `name`, directly or as a script: `node /opt/homebrew/bin/gemini`.
fn is_program(args: &str, name: &str) -> bool {
    args.split_whitespace().take(2).any(|a| {
        Path::new(a)
            .file_name()
            .is_some_and(|f| f.to_string_lossy().trim_end_matches(".js") == name)
    })
}

fn process(pid: u32) -> Option<Process> {
    parse(&ps(&["-ww", "-o", "ppid=,tty=,args="], pid)?)
}

fn parse(line: &str) -> Option<Process> {
    let (parent, rest) = line.trim_start().split_once(' ')?;
    let (tty, args) = rest.trim_start().split_once(' ')?;
    Some(Process {
        parent: parent.parse().ok()?,
        terminal: !tty.starts_with('?'),
        args: args.trim_start().to_string(),
    })
}

fn ps(what: &[&str], pid: u32) -> Option<String> {
    let out = Command::new("/bin/ps")
        .args(what)
        .args(["-p", &pid.to_string()])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout).trim_end().to_string();
    (out.status.success() && !text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each process's parent is the next one; the first is the agent.
    fn judged(marks: &[&str], chain: &[(&str, &str)]) -> bool {
        judge(10, marks, |pid| {
            let i = pid.checked_sub(10)? as usize;
            let (tty, args) = chain.get(i)?;
            let parent = if i + 1 < chain.len() { pid + 1 } else { 1 };
            parse(&format!("{parent:>5} {tty:<8} {args}"))
        })
    }

    const CLAUDE: &[&str] = &["claude"];

    #[test]
    fn an_agent_run_by_another_is_told_apart() {
        // Claude Code runs `codex exec`.
        assert!(judged(
            CLAUDE,
            &[
                ("??", "codex exec fix it"),
                ("??", "/bin/zsh -c codex exec fix it"),
                ("ttys001", "claude --continue"),
                ("ttys001", "-zsh"),
            ]
        ));
        // Codex runs `claude -p` in a terminal of its own.
        assert!(judged(
            &["codex"],
            &[
                ("ttys009", "claude -p hi"),
                (
                    "ttys001",
                    "/Applications/X.app/Contents/Resources/C.app/Contents/MacOS/codex app-server"
                ),
            ]
        ));
        assert!(judged(
            &["gemini"],
            &[
                ("ttys009", "codex"),
                ("ttys001", "node /opt/homebrew/bin/gemini"),
            ]
        ));
        // Left running in the background, as Claude Code's Codex plugin does.
        assert!(judged(
            CLAUDE,
            &[
                ("??", "codex app-server"),
                ("??", "node app-server-broker.mjs serve"),
            ]
        ));
    }

    #[test]
    fn the_users_own_session_may_speak_even_with_a_mark() {
        // In a tmux that Claude Code once started.
        assert!(!judged(
            CLAUDE,
            &[("ttys003", "codex"), ("ttys003", "-zsh"), ("??", "tmux")]
        ));
        // In an app an agent opened, whose folder may even be named after one.
        assert!(!judged(
            CLAUDE,
            &[
                ("??", "/Users/me/.vscode/extensions/claude/claude"),
                ("??", "/Applications/Code.app/Contents/MacOS/Electron"),
            ]
        ));
        // A Codex service that every session shares.
        assert!(!judged(
            CLAUDE,
            &[("??", "codex app-server --listen unix://")]
        ));
        // Nothing known about it.
        assert!(!judged(CLAUDE, &[]));
    }

    #[test]
    fn only_a_variable_of_that_name_is_a_mark() {
        assert_eq!(marks_in(" HOME=/Users/me CLAUDECODE=1"), ["claude"]);
        assert_eq!(marks_in(" CODEX_THREAD_ID=x GEMINI_CLI=1").len(), 2);
        assert!(marks_in(" CLAUDECODES=1 NOTE=CLAUDECODE CODEX_HOME=/x").is_empty());
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn a_real_process_shows_its_marks_and_not_its_arguments() {
        let me = std::env::current_exe().unwrap();
        let run = |marked: bool| {
            // This test binary itself: macOS hides the environment of its own programs.
            let mut cmd = Command::new(&me);
            cmd.args(["--ignored", "--exact", "started_by::tests::wait"])
                .args(["--skip", "CLAUDECODE=1"])
                .env_remove("CLAUDECODE")
                .env_remove("CODEX_THREAD_ID")
                .env_remove("GEMINI_CLI")
                .stdout(std::process::Stdio::null());
            if marked {
                cmd.env("GEMINI_CLI", "1");
            }
            let mut child = cmd.spawn().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(200));
            let marks = marks_on(child.id());
            let _ = child.kill();
            let _ = child.wait();
            marks
        };
        assert_eq!(run(false), None);
        assert_eq!(run(true), Some(vec!["gemini"]));
    }

    #[test]
    #[ignore = "started by the test above"]
    fn wait() {
        std::thread::sleep(std::time::Duration::from_secs(5));
    }
}

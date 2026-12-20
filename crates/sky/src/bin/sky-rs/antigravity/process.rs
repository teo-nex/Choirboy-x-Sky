// Sky by NEXCORE · Created by Teo
// Copyright (c) 2026 Teo
// SPDX-License-Identifier: MPL-2.0

use super::{Report, events};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

const IO_ERROR: &str = "AGY_IO_FAILED";
const PROMPT: &str = "Read SKY-BRIEF.md in this directory and complete that task here. Edit only the granted files. Do not run commands, access other directories, use a browser, MCP, or delegate. Sky will run the acceptance checks.";

fn capture(
    pipe: impl Read + Send + 'static,
    limit: u64,
) -> Receiver<Result<Vec<u8>, &'static str>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = pipe
            .take(limit + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| IO_ERROR)
            .and({
                if bytes.len() as u64 > limit {
                    Err("AGY_OUTPUT_LIMIT")
                } else {
                    Ok(bytes)
                }
            });
        let _ = tx.send(result);
    });
    rx
}

fn stop(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        use rustix::process::{Pid, Signal, kill_process_group};
        let _ = kill_process_group(Pid::from_child(child), Signal::KILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

const UNSUPPORTED: &str = "AGY_SETTINGS_UNSUPPORTED";
const NO_CREDITS: &str = r#"{"useG1Credits":false}"#;

fn command(exe: &Path, cwd: &Path) -> Command {
    let mut command = Command::new(exe);
    command
        .current_dir(cwd)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for name in [
        "HOME",
        "USER",
        "LOGNAME",
        "LANG",
        "PATH",
        "TMPDIR",
        "XDG_RUNTIME_DIR",
    ] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    #[cfg(windows)]
    {
        for name in [
            "SystemRoot",
            "WINDIR",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "TEMP",
            "TMP",
            "USERNAME",
            "PATHEXT",
            "ComSpec",
        ] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            command.env("HOME", profile);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    command
}

// Help gets neither a task nor the project as its working directory. Reject
// unsupported CLIs before sending a prompt, even on profiles with explicit false.
pub(crate) fn probe_settings(
    exe: &Path,
    deadline: Instant,
    cancelled: impl Fn() -> bool,
) -> Result<(), String> {
    let work = super::util::TempDir::new()?;
    let mut help = command(exe, work.path());
    help.arg("--help");
    let probe_limit = Instant::now() + Duration::from_secs(8);
    let output = run_cli(help, deadline.min(probe_limit), cancelled, None)?;
    let supported = [&output.stdout, &output.stderr].into_iter().any(|bytes| {
        String::from_utf8_lossy(bytes).lines().any(|line| {
            let option = line.trim_start();
            let option = option
                .split_once(", ")
                .filter(|(short, _)| short.len() == 2 && short.starts_with('-'))
                .map_or(option, |(_, long)| long.trim_start());
            option.split([' ', '=', '\t']).next() == Some("--settings")
        })
    });
    if !output.status.success() || !supported {
        return Err(UNSUPPORTED.into());
    }
    super::check_credits()
}

struct Output {
    status: std::process::ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

fn run_cli(
    mut command: Command,
    deadline: Instant,
    cancelled: impl Fn() -> bool,
    started: Option<&mut bool>,
) -> Result<Output, String> {
    let check = || {
        if cancelled() {
            Err("CANCELLED")
        } else if Instant::now() >= deadline {
            Err("DEADLINE_EXCEEDED")
        } else {
            Ok(())
        }
    };
    check()?;
    #[cfg(windows)]
    let (mut child, _job) =
        sky::command::spawn_in_job(&mut command).map_err(|_| "AGY_LAUNCH_FAILED")?;
    #[cfg(not(windows))]
    let mut child = command.spawn().map_err(|_| "AGY_LAUNCH_FAILED")?;
    let limit = if let Some(started) = started {
        *started = true;
        8 << 20
    } else {
        256 << 10
    };
    let stdout = capture(child.stdout.take().ok_or(IO_ERROR)?, limit);
    let stderr = capture(child.stderr.take().ok_or(IO_ERROR)?, 256 << 10);
    let mut streams = [None, None];
    let status = loop {
        if let Err(e) = check() {
            stop(&mut child);
            return Err(e.into());
        }
        for (slot, reader) in streams.iter_mut().zip([&stdout, &stderr]) {
            if slot.is_none()
                && let Ok(data) = reader.try_recv()
            {
                match data {
                    Ok(bytes) => *slot = Some(bytes),
                    Err(e) => {
                        stop(&mut child);
                        return Err(e.into());
                    }
                }
            }
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(_) => {
                stop(&mut child);
                return Err(IO_ERROR.into());
            }
        }
    };
    let finish =
        |cached: Option<Vec<u8>>, reader: Receiver<Result<Vec<u8>, &'static str>>| match cached {
            Some(data) => Ok(data),
            None => reader
                .recv_timeout(Duration::from_secs(1))
                .map_err(|_| IO_ERROR)?,
        };
    let [out, err] = streams;
    let out = finish(out, stdout)?;
    let err = finish(err, stderr)?;
    Ok(Output {
        status,
        stdout: out,
        stderr: err,
    })
}

pub(crate) fn invoke(
    exe: &Path,
    cwd: &Path,
    model: &str,
    max_changed_files: Option<usize>,
    report: &mut Report,
    deadline: Instant,
    cancelled: impl Fn() -> bool,
) -> Result<(), String> {
    probe_settings(exe, deadline, &cancelled)?;
    let mut prompt = PROMPT.to_owned();
    if let Some(limit) = max_changed_files {
        let unit = if limit == 1 { "file" } else { "files" };
        prompt.push_str(&format!(
            " Change at most {limit} {unit} in total, including new files."
        ));
    }
    let mut task = command(exe, cwd);
    task.args([
        "--model",
        model,
        "--settings",
        NO_CREDITS,
        "--mode",
        "accept-edits",
        "--sandbox",
        "--output-format",
        "stream-json",
        "--print",
        &prompt,
    ]);
    let Output {
        status,
        stdout: out,
        stderr: err,
    } = run_cli(task, deadline, cancelled, Some(&mut report.started))?;
    let parsed = events::parse(&out, cwd, model, report);
    if (!status.success() || parsed.is_err()) && events::quota(&err) {
        return Err("AGY_QUOTA_EXHAUSTED".into());
    }
    parsed?;
    if !status.success() {
        return Err("AGY_AGENT_FAILED".into());
    }
    report.success = true;
    Ok(())
}

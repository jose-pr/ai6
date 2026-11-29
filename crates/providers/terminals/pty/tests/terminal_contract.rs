use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::time::{Duration, Instant};

use ai6::directorates::q::terminal::{
    ExitInfo, JsonLines, STREAM_COLS, Spec, StreamLine, Terminal, TerminalRun,
};
use ai6::guatiao::{FromValue, ToValue, library::Object};
use ai6_terminal_pty::{Pty, PtyConfig};

/// A provider that may start programs whoever runs the tests: as root a default one refuses.
fn allowed() -> Pty {
    Pty::new(allowed_config())
}

fn allowed_config() -> PtyConfig {
    PtyConfig {
        allow_root: true,
        ..PtyConfig::default()
    }
}

fn spec(argv: Vec<String>) -> Spec {
    Spec {
        argv,
        cwd: None,
        env: None,
        rows: 24,
        cols: 80,
    }
}

fn start(argv: Vec<String>) -> Object<dyn TerminalRun> {
    allowed().spawn(&spec(argv).to_value().unwrap()).unwrap()
}

fn read_until(run: &Object<dyn TerminalRun>, marker: &[u8]) -> Vec<u8> {
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut output = Vec::new();
    let mut buffer = [0; 1024];
    while !output.windows(marker.len()).any(|window| window == marker) {
        let count = run.read(&mut buffer, 100).unwrap();
        if count > 0 {
            output.extend_from_slice(&buffer[..count as usize]);
        }
        assert!(
            Instant::now() < deadline,
            "PTY output did not contain marker: {}",
            String::from_utf8_lossy(&output)
        );
    }
    output
}

fn wait_for_exit(run: &Object<dyn TerminalRun>) -> ExitInfo {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let value = run.exit_status(0).unwrap();
        let status = ExitInfo::from_value(&value).unwrap();
        if !status.running {
            return status;
        }
        assert!(Instant::now() < deadline, "PTY child did not exit");
        let mut byte = [0];
        let _ = run.read(&mut byte, 20).unwrap();
    }
}

#[test]
fn a_pty_child_emits_output_and_reports_exit() {
    #[cfg(windows)]
    let argv = vec![
        "cmd.exe".to_owned(),
        "/D".to_owned(),
        "/C".to_owned(),
        "echo AI6_PTY_READY".to_owned(),
    ];
    #[cfg(unix)]
    let argv = vec![
        "sh".to_owned(),
        "-c".to_owned(),
        "printf AI6_PTY_READY".to_owned(),
    ];

    let run = start(argv);
    let output = read_until(&run, b"AI6_PTY_READY");
    assert!(output.windows(13).any(|window| window == b"AI6_PTY_READY"));
    let status = wait_for_exit(&run);
    assert_eq!(status.code, Some(0));
    assert_eq!(status.signal, None);
}

/// The child of [`a_child_waiting_for_its_input_answers_without_help`]: this test binary run
/// again with `AI6_PTY_CHILD` set. It waits for one line, then writes one JSON line per
/// length in `AI6_PTY_LINES`, each holding the length of what it read.
#[test]
fn pty_child() {
    let Ok(lengths) = std::env::var("AI6_PTY_LINES") else {
        return;
    };
    let mut input = String::new();
    std::io::stdin().lock().read_line(&mut input).unwrap();
    let read = input.trim_end().len();
    let mut out = std::io::stdout().lock();
    for (n, length) in lengths.split(',').enumerate() {
        let text = format!(
            "{}  {}",
            "x".repeat(length.parse().unwrap()),
            "\u{e9}\u{4e2d}"
        );
        writeln!(out, "{{\"n\":{n},\"read\":{read},\"text\":\"{text}\"}}").unwrap();
    }
    out.flush().unwrap();
}

/// A program that reads its input before writing anything, as Claude Code and Codex do,
/// answers with no help from the caller: nobody here answers a cursor position query, which
/// ConPTY sends at start and waits on. It reads an input line far longer than a Unix
/// terminal's canonical-mode limit whole, and its JSON lines arrive whole through
/// [`JsonLines`] on the widest terminal, including one longer than that.
#[test]
fn a_child_waiting_for_its_input_answers_without_help() {
    const INPUT: usize = 70_000;
    let lengths = [300, 70_000, 1_000];
    let mut env: BTreeMap<String, String> = std::env::vars().collect();
    env.insert(
        "AI6_PTY_LINES".to_owned(),
        lengths.map(|n| n.to_string()).join(","),
    );
    let argv = [
        std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
        "--exact".to_owned(),
        "pty_child".to_owned(),
        "--nocapture".to_owned(),
    ];
    let run = allowed()
        .spawn(
            &Spec {
                argv: argv.to_vec(),
                cwd: None,
                env: Some(env),
                rows: 24,
                cols: STREAM_COLS,
            }
            .to_value()
            .unwrap(),
        )
        .unwrap();
    run.write(format!("{}\n", "i".repeat(INPUT)).as_bytes())
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(20);
    let mut lines = JsonLines::new(&Default::default());
    let mut raw = Vec::new();
    let mut values = Vec::new();
    let mut buffer = vec![0; 65536];
    while values.len() < lengths.len() {
        assert!(
            Instant::now() < deadline,
            "the child never answered; it wrote {:?}",
            String::from_utf8_lossy(&raw[..raw.len().min(400)])
        );
        let count = run.read(&mut buffer, 100).unwrap();
        if count > 0 {
            raw.extend_from_slice(&buffer[..count as usize]);
            lines.push(&buffer[..count as usize]);
        }
        while let Some(line) = lines.next_line() {
            if let StreamLine::Json { value, .. } = line {
                values.push(value);
            }
        }
    }
    for (n, (value, length)) in values.iter().zip(lengths).enumerate() {
        assert_eq!(value.get("n").and_then(|n| n.as_u64()), Some(n as u64));
        assert_eq!(
            value.get("read").and_then(|n| n.as_u64()),
            Some(INPUT as u64)
        );
        let text = format!("{}  {}", "x".repeat(length), "\u{e9}\u{4e2d}");
        assert_eq!(value.get("text").and_then(|t| t.as_str()), Some(&*text));
    }
    assert!(
        !raw.windows(4).any(|window| window == b"\x1b[6n"),
        "the query was answered and removed"
    );
    assert_eq!(wait_for_exit(&run).code, Some(0));
}

/// Input written to the program does not come back in its output.
#[cfg(unix)]
#[test]
fn written_input_is_not_echoed() {
    let run = start(vec![
        "sh".to_owned(),
        "-c".to_owned(),
        "IFS= read -r line; printf 'AI6_READ_%s.' \"${#line}\"".to_owned(),
    ]);
    run.write(b"AI6_SECRET_INPUT\n").unwrap();
    let output = read_until(&run, b"AI6_READ_16.");
    assert!(
        !output.windows(10).any(|window| window == b"AI6_SECRET"),
        "the input was echoed: {}",
        String::from_utf8_lossy(&output)
    );
    assert_eq!(wait_for_exit(&run).code, Some(0));
}

/// A ^C written to the terminal interrupts its program, which is how the Claude Code handler
/// interrupts a turn.
#[cfg(unix)]
#[test]
fn a_written_ctrl_c_interrupts_the_program() {
    let run = start(vec![
        "sh".to_owned(),
        "-c".to_owned(),
        "exec sleep 30".to_owned(),
    ]);
    run.write(&[3]).unwrap();
    let status = wait_for_exit(&run);
    assert!(status.signal.is_some(), "it exited with {status:?}");
}

/// Reads until the run reports the end of its output; fails if that takes 10 seconds.
fn read_to_end(run: &Object<dyn TerminalRun>) -> Vec<u8> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut output = Vec::new();
    let mut buffer = [0; 1024];
    loop {
        let count = run.read(&mut buffer, 100).unwrap();
        if count == 0 {
            return output;
        }
        if count > 0 {
            output.extend_from_slice(&buffer[..count as usize]);
        }
        assert!(
            Instant::now() < deadline,
            "the output never ended after the child exited: {}",
            String::from_utf8_lossy(&output)
        );
    }
}

/// The child of [`a_child_that_exits_early_ends_its_output`]: a harness that writes an error
/// line and exits with code 3 before reading any input.
#[test]
fn pty_exit_child() {
    if std::env::var_os("AI6_PTY_EXIT").is_none() {
        return;
    }
    println!("AI6_PTY_FATAL: the harness gave up");
    std::io::stdout().flush().unwrap();
    std::process::exit(3);
}

/// A harness that exits on its own ends the output once what it wrote has been read, although
/// ConPTY keeps the output open until the pseudo-console is closed.
#[test]
fn a_child_that_exits_early_ends_its_output() {
    let mut env: BTreeMap<String, String> = std::env::vars().collect();
    env.insert("AI6_PTY_EXIT".to_owned(), "1".to_owned());
    let argv = vec![
        std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
        "--exact".to_owned(),
        "pty_exit_child".to_owned(),
        "--nocapture".to_owned(),
    ];
    let run = allowed()
        .spawn(
            &Spec {
                env: Some(env),
                cols: STREAM_COLS,
                ..spec(argv)
            }
            .to_value()
            .unwrap(),
        )
        .unwrap();
    let output = read_to_end(&run);
    assert!(
        output.windows(13).any(|window| window == b"AI6_PTY_FATAL"),
        "the last line is read before the end: {}",
        String::from_utf8_lossy(&output)
    );
    let status = ExitInfo::from_value(&run.exit_status(0).unwrap()).unwrap();
    assert_eq!(status.code, Some(3));
    let mut byte = [0];
    assert_eq!(run.read(&mut byte, 100).unwrap(), 0, "the end is final");
}

/// A process the child left running keeps a Unix terminal open after the child has exited,
/// as ConPTY does on Windows; the output still ends.
#[cfg(unix)]
#[test]
fn a_child_that_exits_leaving_a_process_behind_ends_its_output() {
    let run = start(vec![
        "sh".to_owned(),
        "-c".to_owned(),
        "sleep 30 & printf AI6_PTY_LEFT; exit 4".to_owned(),
    ]);
    let output = read_to_end(&run);
    assert!(output.windows(12).any(|window| window == b"AI6_PTY_LEFT"));
    let status = ExitInfo::from_value(&run.exit_status(0).unwrap()).unwrap();
    assert_eq!(status.code, Some(4));
}

/// `kill` returns once the child has exited, not when it was only told to.
#[test]
fn kill_returns_once_the_child_has_exited() {
    #[cfg(windows)]
    let argv = vec![
        "ping.exe".to_owned(),
        "-n".to_owned(),
        "30".to_owned(),
        "127.0.0.1".to_owned(),
    ];
    #[cfg(unix)]
    let argv = vec!["sh".to_owned(), "-c".to_owned(), "exec sleep 30".to_owned()];
    let run = start(argv);
    let mut byte = [0];
    let _ = run.read(&mut byte, 500).unwrap();
    run.kill().unwrap();
    let status = ExitInfo::from_value(&run.exit_status(0).unwrap()).unwrap();
    assert!(!status.running, "kill returned before the child exited");
}

#[test]
fn kill_ends_a_running_pty_process() {
    #[cfg(windows)]
    let argv = vec![
        "ping.exe".to_owned(),
        "-t".to_owned(),
        "127.0.0.1".to_owned(),
    ];
    #[cfg(unix)]
    let argv = vec!["sh".to_owned(), "-c".to_owned(), "exec sleep 30".to_owned()];

    let run = start(argv);
    run.resize(40, 120).unwrap();
    let value = run.exit_status(0).unwrap();
    assert!(ExitInfo::from_value(&value).unwrap().running);
    run.kill().unwrap();
    assert!(!wait_for_exit(&run).running);
}

/// A grandchild: appends a byte to the file `AI6_PTY_BEAT` names every 20 ms, for at most 30 s.
#[test]
fn pty_grandchild() {
    let Some(beat) = std::env::var_os("AI6_PTY_BEAT") else {
        return;
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&beat)
            .unwrap();
        file.write_all(b".").unwrap();
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A child that starts [`pty_grandchild`] outside its own run and process group
/// (`setsid`), or on Windows detached in a process group of its own, says so, and waits for it.
#[test]
fn pty_detacher() {
    if std::env::var_os("AI6_PTY_DETACH").is_none() {
        return;
    }
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", "pty_grandchild", "--nocapture"]);
    command.env_remove("AI6_PTY_DETACH");
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    detach(&mut command);
    let mut grandchild = command.spawn().unwrap();
    println!("AI6_PTY_SPAWNED");
    std::io::stdout().flush().unwrap();
    let _ = grandchild.wait();
}

#[cfg(unix)]
fn detach(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: setsid is async-signal-safe and touches no memory of the parent.
    unsafe {
        command.pre_exec(|| match libc::setsid() {
            -1 => Err(std::io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
}

#[cfg(windows)]
fn detach(command: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
}

/// `kill` ends a grandchild that left the program's run and process group.
#[test]
fn kill_ends_a_grandchild_that_left_the_process_group() {
    let dir = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .join("pty-scratch")
        .join(format!("detach-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let beat = dir.join("beat");
    let mut env: BTreeMap<String, String> = std::env::vars().collect();
    env.insert("AI6_PTY_DETACH".to_owned(), "1".to_owned());
    env.insert(
        "AI6_PTY_BEAT".to_owned(),
        beat.to_string_lossy().into_owned(),
    );
    let argv = vec![
        std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
        "--exact".to_owned(),
        "pty_detacher".to_owned(),
        "--nocapture".to_owned(),
    ];
    let run = allowed()
        .spawn(
            &Spec {
                env: Some(env),
                ..spec(argv)
            }
            .to_value()
            .unwrap(),
        )
        .unwrap();
    read_until(&run, b"AI6_PTY_SPAWNED");
    let size = || std::fs::metadata(&beat).map_or(0, |meta| meta.len());
    let deadline = Instant::now() + Duration::from_secs(20);
    while size() < 3 {
        assert!(Instant::now() < deadline, "the grandchild never beat");
        std::thread::sleep(Duration::from_millis(20));
    }
    run.kill().unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let after_kill = size();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(size(), after_kill, "the grandchild still runs");
    let _ = std::fs::remove_dir_all(dir);
}

/// The configured read chunk and waits are the ones used: a one-byte chunk still delivers the
/// whole output, and a read of no bytes is refused.
#[test]
fn the_configured_chunk_and_waits_are_observed() {
    let mut env: BTreeMap<String, String> = std::env::vars().collect();
    env.insert("AI6_PTY_EXIT".to_owned(), "1".to_owned());
    let argv = vec![
        std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
        "--exact".to_owned(),
        "pty_exit_child".to_owned(),
        "--nocapture".to_owned(),
    ];
    let pty = Pty::try_from(PtyConfig {
        read_chunk_bytes: 1,
        drain_quiet_ms: 50,
        kill_wait_ms: 500,
        ..allowed_config()
    })
    .unwrap();
    let run = pty
        .spawn(
            &Spec {
                env: Some(env),
                cols: STREAM_COLS,
                ..spec(argv)
            }
            .to_value()
            .unwrap(),
        )
        .unwrap();
    let output = read_to_end(&run);
    assert!(
        output.windows(13).any(|window| window == b"AI6_PTY_FATAL"),
        "{}",
        String::from_utf8_lossy(&output)
    );
    assert!(
        Pty::try_from(PtyConfig {
            read_chunk_bytes: 0,
            ..allowed_config()
        })
        .is_err()
    );
    assert_eq!(
        PtyConfig::from_value(&BTreeMap::<String, String>::new().to_value().unwrap()).unwrap(),
        PtyConfig::default()
    );
}

/// The child of [`a_program_that_asks_for_a_signal_when_its_parent_ends_outlives_the_calling_thread`]:
/// it asks Linux to kill it when the thread that started it ends, as the Grok CLI does.
#[cfg(target_os = "linux")]
#[test]
fn pty_parent_death_child() {
    if std::env::var_os("AI6_PTY_PDEATHSIG").is_none() {
        return;
    }
    // SAFETY: prctl with PR_SET_PDEATHSIG takes a signal number and touches no memory.
    assert_eq!(
        unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) },
        0
    );
    std::thread::sleep(Duration::from_millis(1500));
    println!("AI6_PTY_STILL_HERE");
    std::io::stdout().flush().unwrap();
}

/// A program may ask to be signalled when the thread that started it ends, and a caller's
/// thread (the AcpFacade's start) can end at once: the program lives as long as its run.
#[cfg(target_os = "linux")]
#[test]
fn a_program_that_asks_for_a_signal_when_its_parent_ends_outlives_the_calling_thread() {
    let mut env: BTreeMap<String, String> = std::env::vars().collect();
    env.insert("AI6_PTY_PDEATHSIG".to_owned(), "1".to_owned());
    let argv = vec![
        std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
        "--exact".to_owned(),
        "pty_parent_death_child".to_owned(),
        "--nocapture".to_owned(),
    ];
    let value = Spec {
        env: Some(env),
        ..spec(argv)
    }
    .to_value()
    .unwrap();
    let run = std::thread::spawn(move || {
        let run = allowed().spawn(&value).unwrap();
        // The program sets its request within moments; the thread then ends.
        std::thread::sleep(Duration::from_millis(600));
        run
    })
    .join()
    .unwrap();
    let output = read_to_end(&run);
    assert!(
        output
            .windows(18)
            .any(|window| window == b"AI6_PTY_STILL_HERE"),
        "{}",
        String::from_utf8_lossy(&output)
    );
}

/// Terminals started at the same moment each start: opening a pty and forking the program that
/// holds it must not interfere across threads (FreeBSD answered `EPERM` and `EISDIR`).
#[cfg(unix)]
#[test]
fn terminals_started_at_the_same_moment_all_start_and_read() {
    let threads: Vec<_> = (0..8)
        .map(|_| {
            std::thread::spawn(|| {
                for _ in 0..10 {
                    let run = start(vec![
                        "sh".to_owned(),
                        "-c".to_owned(),
                        "sleep 0.2; printf AI6_PTY_AT_ONCE".to_owned(),
                    ]);
                    let output = read_until(&run, b"AI6_PTY_AT_ONCE");
                    assert!(
                        output
                            .windows(15)
                            .any(|window| window == b"AI6_PTY_AT_ONCE")
                    );
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
}

#[cfg(unix)]
#[test]
fn a_station_running_as_root_refuses_to_start_a_harness_without_allow_root() {
    let root = std::process::Command::new("id")
        .arg("-u")
        .output()
        .is_ok_and(|output| output.stdout.trim_ascii() == b"0");
    if !root {
        eprintln!("skipped (1 skipped): this test runs as root only");
        return;
    }
    let value = spec(vec!["true".to_owned()]).to_value().unwrap();
    let Err(refused) = Pty::default().spawn(&value) else {
        panic!("a root Station is refused");
    };
    let said = refused.message().to_owned();
    assert!(
        said.contains("runs as root") && said.contains("allow_root"),
        "{said}"
    );
    assert!(allowed().spawn(&value).is_ok());
}

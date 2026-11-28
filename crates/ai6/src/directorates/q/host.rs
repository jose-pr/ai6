// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A Theater's host as one `agentic-host` environment, and the [`Transport`] the Station asks of it.
//!
//! The commands, files and terminals of a Theater come from `agentic-host` sources: the Station's
//! own machine, ssh, adb, a container, a QEMU guest or WSL. [`TheaterEnvironment`] puts the
//! sources a Theater's provider offers behind the shared `environment` kind, which is what an
//! agent's tools act on in remote-hands mode, and [`HostTransport`] answers the Station's own
//! asks (run a command, read and write a file, list a directory, open a terminal) over it. Paths
//! are the Theater's own and absolute; paths are never taken apart on the Station's rules.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agentic_host::environment::State;
use agentic_host::exec_spawner::ExecSpawner;
use agentic_host::files::{WriteOptions, list};
use agentic_host::path::{Rules, Syntax};
use agentic_host::{
    Directory, EnvVar, Environment, EnvironmentInfo, ExecSource, ExecStart, FilesSource, OpenModel,
    Process, ProcessSpawner, ProgramSpec, SourceInfo, Terminal, TerminalOpen, TerminalSource,
};
use agentic_host_child::{Child, Pump, capture, posix, start_failure};
use guatiao::library::{Object, ProviderError};
use guatiao::{Bytes, Status, ToValue, Value};

use crate::directorates::q::terminal::{ExitInfo, READ_TIMED_OUT, Spec, TerminalRun};
use crate::directorates::q::transport::{
    Capabilities, DirEntry, DirListing, FileData, Forward, ForwardSpec, Output, ReadSpec, RunSpec,
    Transport, WriteSpec, describe, unsupported,
};

#[cfg(feature = "host-providers")]
pub mod ssh;

/// Entries one read of a directory asks for.
const LISTING_PAGE: u64 = 256;

/// How long the `uname` that names a host's system may take.
const UNAME_TIMEOUT: Duration = Duration::from_secs(10);

/// Feeds `stdin` to `process`, closes its input and reads it to its end: at most `max_output` bytes of each stream,
/// and `timeout_ms` (`0` waits for it) before it is ended.
fn finish(
    process: Object<dyn Process>,
    stdin: Option<&[u8]>,
    timeout_ms: u64,
    max_output: u64,
) -> Result<Output, ProviderError> {
    if let Some(input) = stdin {
        let mut sent = 0;
        while sent < input.len() {
            let wrote = process.write(&input[sent..])?;
            if wrote == 0 {
                break;
            }
            sent += usize::try_from(wrote).unwrap_or(input.len());
        }
        process.close_input()?;
    }
    let timeout = (timeout_ms > 0).then(|| Duration::from_millis(timeout_ms));
    let captured = capture(
        &*process,
        timeout,
        usize::try_from(max_output).unwrap_or(usize::MAX),
    )?;
    Ok(Output {
        code: captured.exit.as_ref().and_then(|exit| exit.code),
        signal: captured.exit.as_ref().and_then(|exit| exit.signal),
        stdout: Bytes(captured.stdout),
        stderr: Bytes(captured.stderr),
        timed_out: captured.exit.is_none(),
        truncated: captured.truncated,
    })
}

/// Runs a program of this machine to its end, in a process tree of its own that a timeout ends whole. A program that
/// cannot be started is an error (`GONE` when it does not exist); one that fails is a normal [`Output`].
///
/// # Errors
///
/// The program could not be started, or its output could not be read.
pub fn run_command(
    command: std::process::Command,
    stdin: Option<&[u8]>,
    timeout_ms: u64,
    max_output: u64,
) -> Result<Output, ProviderError> {
    let program = command.get_program().to_string_lossy().into_owned();
    let process = Child::spawn(command, stdin.is_some(), true, Pump::default())
        .map_err(|error| start_failure(&program, &error))?
        .into_process();
    finish(process, stdin, timeout_ms, max_output)
}
/// What the sources of one Theater are, taken from its provider.
#[derive(Clone, Default)]
pub struct Sources {
    /// The provider's id, as the Theater's access names it.
    pub provider: String,
    /// Programs.
    pub exec: Option<Arc<dyn ExecSource>>,
    /// Files.
    pub files: Option<Arc<dyn FilesSource>>,
    /// Terminals.
    pub terminal: Option<Arc<dyn TerminalSource>>,
}

/// How a host with no `uname` of its own is asked for its system: the connection that knows it.
pub type PlatformProbe =
    Box<dyn Fn() -> Result<(Option<String>, Option<String>), ProviderError> + Send + Sync>;

/// The sources of one Theater, as an `agentic-host` environment.
pub struct TheaterEnvironment {
    title: String,
    sources: Sources,
    local: bool,
    platform: Mutex<Option<(String, String)>>,
    probe: Option<PlatformProbe>,
    /// Where programs start and relative paths begin, when a Mission has a directory on the Theater.
    cwd: Option<String>,
}

/// An exec source that starts every program in `cwd` unless the request names a directory, with `env` set first
/// (the request's own changes come after and win).
struct Scoped {
    inner: Arc<dyn ExecSource>,
    cwd: Option<String>,
    env: Vec<(String, String)>,
}

impl ExecSource for Scoped {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        self.inner.describe()
    }

    fn start(&self, mut request: ExecStart) -> Result<Object<dyn Process>, ProviderError> {
        if request.cwd.is_none() {
            request.cwd.clone_from(&self.cwd);
        }
        request.env.splice(
            0..0,
            self.env
                .iter()
                .map(|(name, value)| EnvVar::set(name.clone(), value.clone())),
        );
        self.inner.start(request)
    }
}

impl std::fmt::Debug for TheaterEnvironment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TheaterEnvironment")
            .field("title", &self.title)
            .field("provider", &self.sources.provider)
            .finish_non_exhaustive()
    }
}

impl TheaterEnvironment {
    /// The environment of Theater `title` made of `sources`; `local` says it is the Station's own machine,
    /// whose system is then known.
    pub fn new(title: impl Into<String>, sources: Sources, local: bool) -> Self {
        let platform = local.then(|| {
            (
                std::env::consts::OS.to_owned(),
                std::env::consts::ARCH.to_owned(),
            )
        });
        Self {
            title: title.into(),
            sources,
            local,
            platform: Mutex::new(platform),
            probe: None,
            cwd: None,
        }
    }

    /// The same host for a Mission: programs start in `cwd` (and relative paths of an agent's tools begin there) and
    /// get `env` added. The host's system is asked first, so the copy needs no probe of its own.
    #[must_use]
    pub fn scoped(
        &self,
        cwd: Option<&str>,
        env: &std::collections::BTreeMap<String, String>,
    ) -> Self {
        let platform = self.platform();
        let mut sources = self.sources.clone();
        if let Some(exec) = &self.sources.exec
            && (cwd.is_some() || !env.is_empty())
        {
            sources.exec = Some(Arc::new(Scoped {
                inner: exec.clone(),
                cwd: cwd.map(str::to_owned),
                env: env.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            }));
        }
        Self {
            title: self.title.clone(),
            sources,
            local: self.local,
            platform: Mutex::new(platform),
            probe: None,
            cwd: cwd.map(str::to_owned).or_else(|| self.cwd.clone()),
        }
    }

    /// Asks `probe` for the host's system instead of running `uname -sm` there.
    #[must_use]
    pub fn with_platform_probe(mut self, probe: PlatformProbe) -> Self {
        self.probe = Some(probe);
        self
    }

    /// The system the host runs, as `std::env::consts` spells `os` and `arch`; asked of the host the first time and
    /// remembered, `None` while it cannot say.
    pub fn platform(&self) -> Option<(String, String)> {
        let mut known = lock(&self.platform);
        if known.is_none() {
            *known = self.ask_platform();
        }
        known.clone()
    }

    fn ask_platform(&self) -> Option<(String, String)> {
        let (os, arch) = match &self.probe {
            Some(probe) => probe().ok()?,
            None => self.uname()?,
        };
        Some((os?, arch?))
    }

    /// `uname -sm` on the host through its programs.
    fn uname(&self) -> Option<(Option<String>, Option<String>)> {
        let exec = self.sources.exec.as_ref()?;
        let process = exec.start(ExecStart::argv(["uname", "-sm"])).ok()?;
        let captured = capture(&*process, Some(UNAME_TIMEOUT), 1024).ok()?;
        captured
            .succeeded()
            .then(|| parse_uname(&String::from_utf8_lossy(&captured.stdout)))
    }

    /// The syntax of the host's paths: the system's when known, else POSIX.
    fn rules(&self) -> Rules {
        match self.platform() {
            Some((os, _)) => Rules::for_os(&os),
            None => Rules::posix(),
        }
    }

    fn exec(&self) -> Result<&Arc<dyn ExecSource>, ProviderError> {
        self.sources
            .exec
            .as_ref()
            .ok_or_else(|| unsupported("running a command"))
    }

    fn files(&self) -> Result<&Arc<dyn FilesSource>, ProviderError> {
        self.sources
            .files
            .as_ref()
            .ok_or_else(|| unsupported("files"))
    }

    fn terminals(&self) -> Result<&Arc<dyn TerminalSource>, ProviderError> {
        self.sources
            .terminal
            .as_ref()
            .ok_or_else(|| unsupported("a terminal"))
    }

    fn spawner_over(&self, exec: &Arc<dyn ExecSource>) -> ExecSpawner {
        let (os, arch) = self
            .platform()
            .unwrap_or_else(|| ("unknown".to_owned(), "unknown".to_owned()));
        let mut spawner = ExecSpawner::new(exec.clone(), &os, &arch, self.local);
        if let Some(terminal) = &self.sources.terminal {
            spawner = spawner.terminal(terminal.clone());
        }
        spawner
    }

    /// The handle on the root a path lies under, and the path below it in the names a directory handle takes.
    fn locate(&self, path: &str) -> Result<(Object<dyn Directory>, String), ProviderError> {
        let rules = self.rules();
        let root = absolute_root(rules.syntax, path)?;
        let located = rules
            .locate(&[root.as_str()], path)
            .map_err(|error| bad(format!("{path:?}: {error}")))?;
        let handle = self.files()?.open_dir(&root)?;
        Ok((handle, located.relative()))
    }
}

/// The root of the absolute `path`: `/`, or a drive.
fn absolute_root(syntax: Syntax, path: &str) -> Result<String, ProviderError> {
    match syntax {
        Syntax::Windows => {
            let bytes = path.as_bytes();
            if bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && matches!(bytes[2], b'\\' | b'/')
            {
                Ok(format!("{}:\\", &path[..1]))
            } else {
                Err(bad(format!(
                    "{path:?} is not a path on a drive: a Theater's paths are absolute"
                )))
            }
        }
        _ => {
            if path.starts_with('/') {
                Ok("/".to_owned())
            } else {
                Err(bad(format!(
                    "{path:?} is not an absolute path: a Theater's paths are absolute"
                )))
            }
        }
    }
}

fn bad(text: impl std::fmt::Display) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, &text.to_string())
}

fn internal(text: impl std::fmt::Display) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_INTERNAL, &text.to_string())
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The system `uname -sm` printed, as `std::env::consts` names the operating system and the processor.
pub fn parse_uname(text: &str) -> (Option<String>, Option<String>) {
    let mut words = text.split_whitespace();
    let os = words
        .next()
        .map(|os| match os.to_ascii_lowercase().as_str() {
            "darwin" => "macos".to_owned(),
            other => other.to_owned(),
        });
    let arch = words.next().map(|arch| match arch {
        "arm64" => "aarch64".to_owned(),
        "amd64" | "x64" => "x86_64".to_owned(),
        "i386" | "i686" => "x86".to_owned(),
        other => other.to_ascii_lowercase(),
    });
    (os, arch)
}

fn part(source: &Result<SourceInfo, ProviderError>, provider: &str) -> SourceInfo {
    match source {
        Ok(info) => info.clone(),
        Err(error) => SourceInfo::new(provider, &[], &[]).unavailable(&describe(error)),
    }
}

impl Environment for TheaterEnvironment {
    fn describe(&self) -> Result<EnvironmentInfo, ProviderError> {
        let provider = self.sources.provider.as_str();
        let (os, arch) = self
            .platform()
            .unwrap_or_else(|| ("unknown".to_owned(), "unknown".to_owned()));
        let mut info = EnvironmentInfo::new(&self.title, os, arch);
        info.local = self.local;
        info.cwd.clone_from(&self.cwd);
        info.shells = if info.paths == agentic_host::environment::paths::WINDOWS {
            vec!["powershell".to_owned(), "cmd".to_owned()]
        } else {
            vec!["sh".to_owned()]
        };
        info.exec = self
            .sources
            .exec
            .as_ref()
            .map(|source| part(&source.describe(), provider));
        info.files = self
            .sources
            .files
            .as_ref()
            .map(|source| part(&source.describe(), provider));
        info.terminal = self
            .sources
            .terminal
            .as_ref()
            .map(|source| part(&source.describe(), provider));
        if info.exec.as_ref().is_some_and(|exec| exec.available)
            && let Some(exec) = &self.sources.exec
        {
            info.spawner = self.spawner_over(exec).describe().ok();
        }
        let parts = [&info.exec, &info.files, &info.terminal];
        let declared = parts.iter().filter_map(|part| part.as_ref()).count();
        let usable = parts
            .iter()
            .filter_map(|part| part.as_ref())
            .filter(|part| part.available)
            .count();
        if declared > 0 && usable == 0 {
            info.state = State::Down;
            info.detail = parts
                .iter()
                .filter_map(|part| part.as_ref())
                .find_map(|part| part.reason.clone());
        }
        Ok(info)
    }

    fn spawner(&self) -> Result<Object<dyn ProcessSpawner>, ProviderError> {
        Ok(self.spawner_over(self.exec()?).into_object())
    }

    fn start(&self, request: ExecStart) -> Result<Object<dyn Process>, ProviderError> {
        self.exec()?.start(request)
    }

    fn open_dir(&self, path: &str) -> Result<Object<dyn Directory>, ProviderError> {
        self.files()?.open_dir(path)
    }

    fn open_terminal(&self, request: TerminalOpen) -> Result<Object<dyn Terminal>, ProviderError> {
        self.terminals()?.open(request)
    }
}

/// What a host's connection gives besides its sources: the reverse forward, and the key it trusted. Only an ssh
/// connection has them (`ssh::SshReach`).
pub trait Reach: Send + Sync {
    /// Whether the connection can open a reverse forward.
    fn forwards(&self) -> bool;
    /// Opens one: a port on the host that reaches `spec.target` on the Station.
    fn forward(&self, spec: &ForwardSpec) -> Result<Forward, ProviderError>;
    /// A note for the operator about the key the host showed at first contact, once there is one.
    fn trusted_key_note(&self) -> Option<String>;
}

/// The Station's asks of a Theater, over its [`TheaterEnvironment`].
pub struct HostTransport {
    environment: Arc<TheaterEnvironment>,
    reach: Option<Arc<dyn Reach>>,
}

impl HostTransport {
    /// A transport over `environment`; `reach` gives it a reverse forward.
    pub fn new(environment: Arc<TheaterEnvironment>, reach: Option<Arc<dyn Reach>>) -> Self {
        Self { environment, reach }
    }

    fn declared(&self) -> Capabilities {
        let sources = &self.environment.sources;
        Capabilities {
            terminal: sources.terminal.is_some(),
            run: sources.exec.is_some(),
            files: sources.files.is_some(),
            forward: self.reach.as_ref().is_some_and(|reach| reach.forwards()),
            ..Capabilities::default()
        }
    }
}

impl Transport for HostTransport {
    fn capabilities(&self) -> Result<Capabilities, ProviderError> {
        let mut capabilities = self.declared();
        if let Some(note) = self.trusted_key_note() {
            capabilities.notes.push(note);
        }
        Ok(capabilities)
    }

    fn probe(&self) -> Result<Capabilities, ProviderError> {
        let info = self.environment.describe()?;
        let mut capabilities = self.declared();
        let usable = |part: &Option<SourceInfo>| part.as_ref().is_some_and(|part| part.available);
        capabilities.run &= usable(&info.exec);
        capabilities.files &= usable(&info.files);
        capabilities.terminal &= usable(&info.terminal);
        for (what, part) in [
            ("programs", &info.exec),
            ("files", &info.files),
            ("terminals", &info.terminal),
        ] {
            if let Some(part) = part
                && !part.available
            {
                capabilities.notes.push(format!(
                    "{what} are unavailable: {}",
                    part.reason.as_deref().unwrap_or("no reason given")
                ));
            }
        }
        if let Some((os, arch)) = self.environment.platform() {
            capabilities.os = Some(os);
            capabilities.arch = Some(arch);
        }
        if let Some(note) = self.trusted_key_note() {
            capabilities.notes.push(note);
        }
        Ok(capabilities)
    }

    fn open_terminal(&self, spec: &Spec) -> Result<Object<dyn TerminalRun>, ProviderError> {
        let mut open = TerminalOpen::default()
            .program(ProgramSpec::argv(spec.argv.clone()))
            .size(spec.cols, spec.rows);
        if let Some(cwd) = &spec.cwd {
            open = open.cwd(cwd.clone());
        }
        if let Some(env) = &spec.env {
            open = open.clear_env(true);
            for (name, value) in env {
                open = open.env(EnvVar::set(name.clone(), value.clone()));
            }
        }
        let terminal = self.environment.terminals()?.open(open)?;
        Ok(HostTerminal(terminal).into_object())
    }

    fn run(&self, spec: &RunSpec) -> Result<Output, ProviderError> {
        if spec.argv.is_empty() {
            return Err(bad("a command needs a program"));
        }
        let mut start = ExecStart::argv(spec.argv.clone()).stdin(spec.stdin.is_some());
        if let Some(cwd) = &spec.cwd {
            start = start.cwd(cwd.clone());
        }
        for (name, value) in spec.env.iter().flatten() {
            if !posix::is_name(name) {
                return Err(bad(format!("{name:?} cannot name an environment variable")));
            }
            start = start.env(EnvVar::set(name.clone(), value.clone()));
        }
        let process = self.environment.exec()?.start(start)?;
        finish(
            process,
            spec.stdin.as_ref().map(|input| input.0.as_slice()),
            spec.timeout_ms,
            spec.max_output,
        )
    }

    fn read_file(&self, spec: &ReadSpec) -> Result<FileData, ProviderError> {
        let (root, relative) = self.environment.locate(&spec.path)?;
        let file = root.open_file(&relative, OpenModel::read_only())?;
        let size = file.stat()?.size;
        let wanted = spec.limit.min(size.saturating_sub(spec.offset));
        let mut data = vec![0_u8; usize::try_from(wanted).map_err(internal)?];
        let mut filled = 0;
        while filled < data.len() {
            let read = file.read_at(spec.offset + filled as u64, &mut data[filled..])?;
            if read == 0 {
                break;
            }
            filled += usize::try_from(read).map_err(internal)?;
        }
        data.truncate(filled);
        Ok(FileData {
            data: Bytes(data),
            size,
        })
    }

    fn write_file(&self, spec: &WriteSpec) -> Result<(), ProviderError> {
        let (root, relative) = self.environment.locate(&spec.path)?;
        let info = self.environment.files()?.describe()?;
        if spec.append {
            if spec.create_dirs
                && let Some((parent, _)) = relative.rsplit_once('/')
            {
                root.create_dir(parent, None, true)?;
            }
            let file = root.open_file(
                &relative,
                OpenModel::default().write(true).create(true).append(true),
            )?;
            let mut at = file.stat()?.size;
            let mut sent = 0;
            while sent < spec.data.0.len() {
                let wrote = file.write_at(at, &spec.data.0[sent..])?;
                if wrote == 0 {
                    return Err(internal("a write made no progress"));
                }
                sent += usize::try_from(wrote).map_err(internal)?;
                at += wrote;
            }
            return Ok(());
        }
        agentic_host::files::write_replacing(
            &*root,
            &relative,
            &spec.data.0,
            WriteOptions::default()
                .atomic(info.offers(agentic_host::vocab::files::ATOMIC_REPLACE))
                .parents(spec.create_dirs),
        )
    }

    fn list_dir(&self, path: &str) -> Result<DirListing, ProviderError> {
        let (root, relative) = self.environment.locate(path)?;
        let entries = list(&*root, &relative, LISTING_PAGE)?;
        Ok(DirListing {
            entries: entries
                .into_iter()
                .map(|entry| {
                    let (kind, size) = match &entry.stat {
                        Some(stat) => (
                            match stat.kind.as_str() {
                                "file" => "file",
                                "dir" => "dir",
                                "symlink" => "link",
                                _ => "other",
                            },
                            if stat.kind == "dir" { 0 } else { stat.size },
                        ),
                        None => ("other", 0),
                    };
                    DirEntry {
                        name: entry.name,
                        kind: kind.to_owned(),
                        size,
                    }
                })
                .collect(),
        })
    }

    fn forward(&self, spec: &ForwardSpec) -> Result<Forward, ProviderError> {
        match self.reach.as_ref().filter(|reach| reach.forwards()) {
            Some(reach) => reach.forward(spec),
            None => Err(unsupported("a forward")),
        }
    }

    fn environment(&self) -> Option<Arc<dyn Environment>> {
        Some(self.environment.clone())
    }

    fn environment_in(
        &self,
        cwd: Option<&str>,
        env: &std::collections::BTreeMap<String, String>,
    ) -> Option<Arc<dyn Environment>> {
        Some(Arc::new(self.environment.scoped(cwd, env)))
    }
}

impl HostTransport {
    /// A host key trusted at first contact, shown so it can be pinned.
    fn trusted_key_note(&self) -> Option<String> {
        self.reach.as_ref()?.trusted_key_note()
    }
}

/// A terminal of a host, as the Terminal kind's run of a program.
struct HostTerminal(Object<dyn Terminal>);

impl TerminalRun for HostTerminal {
    fn pid(&self) -> i64 {
        self.0
            .pid()
            .ok()
            .flatten()
            .and_then(|pid| i64::try_from(pid).ok())
            .unwrap_or(0)
    }

    fn read(&self, dst: &mut [u8], timeout_ms: i64) -> Result<i64, ProviderError> {
        let wait = u64::try_from(timeout_ms).unwrap_or(0);
        match self.0.read(dst, wait)? {
            0 => Ok(READ_TIMED_OUT),
            -1 => Ok(0),
            count => Ok(count),
        }
    }

    fn write(&self, data: &[u8]) -> Result<(), ProviderError> {
        let mut sent = 0;
        while sent < data.len() {
            let wrote = self.0.write(&data[sent..])?;
            if wrote == 0 {
                return Err(internal("a write to the terminal made no progress"));
            }
            sent += usize::try_from(wrote).map_err(internal)?;
        }
        Ok(())
    }

    fn resize(&self, rows: i64, cols: i64) -> Result<(), ProviderError> {
        let size =
            |value: i64| u16::try_from(value).map_err(|_| bad("a terminal size is 1 to 65535"));
        self.0.resize(size(cols)?, size(rows)?)
    }

    fn kill(&self) -> Result<(), ProviderError> {
        self.0.kill().map(drop)
    }

    fn exit_status(&self, timeout_ms: i64) -> Result<Value, ProviderError> {
        let until = Instant::now() + Duration::from_millis(u64::try_from(timeout_ms).unwrap_or(0));
        loop {
            if let Some(exit) = self.0.exit()? {
                return ExitInfo {
                    running: false,
                    code: exit.code,
                    signal: exit.signal,
                }
                .to_value()
                .map_err(internal);
            }
            if Instant::now() >= until {
                return ExitInfo {
                    running: true,
                    ..ExitInfo::default()
                }
                .to_value()
                .map_err(internal);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uname_names_the_system_as_rust_does() {
        assert_eq!(
            parse_uname("Linux x86_64\n"),
            (Some("linux".to_owned()), Some("x86_64".to_owned()))
        );
        assert_eq!(
            parse_uname("Darwin arm64"),
            (Some("macos".to_owned()), Some("aarch64".to_owned()))
        );
        assert_eq!(
            parse_uname("FreeBSD amd64"),
            (Some("freebsd".to_owned()), Some("x86_64".to_owned()))
        );
        assert_eq!(parse_uname(""), (None, None));
    }

    #[test]
    fn a_path_is_absolute_on_a_drive_or_at_the_root() {
        assert_eq!(absolute_root(Syntax::Posix, "/a/b").unwrap(), "/");
        assert!(absolute_root(Syntax::Posix, "a/b").is_err());
        assert_eq!(absolute_root(Syntax::Windows, "C:\\a").unwrap(), "C:\\");
        assert!(absolute_root(Syntax::Windows, "a\\b").is_err());
    }
}

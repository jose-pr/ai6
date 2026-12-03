// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The models that cross the kinds.
//!
//! A model grows by fields that default, never by a required field. Every model is `#[non_exhaustive]`, so a field
//! added later breaks no caller: outside this crate a model is made with its constructor and setters, never a struct
//! literal.
//!
//! ```compile_fail
//! let _ = agentic_host::model::TimeModel { secs: 0, nanos: 0 };
//! ```
//!
//! Vocabularies (what a source `offers` and `lacks`, a signal, a file kind) are text, spelled as [`crate::vocab`]
//! names them, so a provider in another language sends the same strings and a host meets a word it does not know
//! without failing.

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

use guatiao::{FromValue, Schema, Secret, ToValue};

/// What a source says about itself, asked at every `info` and never cached.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct SourceInfo {
    /// The provider's id.
    pub provider: String,
    /// What this source can do, in its kind's vocabulary ([`crate::vocab`]).
    #[map(default)]
    pub offers: Vec<String>,
    /// What this source cannot do, in the kind's vocabulary: the limits a caller should know before it asks.
    #[map(default)]
    pub lacks: Vec<String>,
    /// Whether the source can be used now.
    #[map(default)]
    pub available: bool,
    /// Why it cannot, when `available` is false.
    pub reason: Option<String>,
}

impl SourceInfo {
    /// An available source of `provider` offering `offers` and lacking `lacks`.
    #[must_use]
    pub fn new(provider: &str, offers: &[&str], lacks: &[&str]) -> Self {
        Self {
            provider: provider.to_owned(),
            offers: offers.iter().map(|word| (*word).to_owned()).collect(),
            lacks: lacks.iter().map(|word| (*word).to_owned()).collect(),
            available: true,
            reason: None,
        }
    }

    /// The same source, unavailable for `reason`.
    #[must_use]
    pub fn unavailable(mut self, reason: &str) -> Self {
        self.available = false;
        self.reason = Some(reason.to_owned());
        self
    }

    /// Whether the source says it lacks `word`.
    #[must_use]
    pub fn lacks(&self, word: &str) -> bool {
        self.lacks.iter().any(|lacking| lacking == word)
    }

    /// Whether the source says it offers `word`.
    #[must_use]
    pub fn offers(&self, word: &str) -> bool {
        self.offers.iter().any(|offered| offered == word)
    }
}

/// One environment change of a program's start. The value may be a credential: it is held as a [`Secret`], wiped
/// when dropped and shown as `[redacted]`, and its schema marks it sensitive.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct EnvVar {
    /// The variable.
    pub name: String,
    /// Its new value; absent removes it.
    pub value: Option<Secret<String>>,
}

impl EnvVar {
    /// Sets `name` to `value`.
    #[must_use]
    pub fn set(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: Some(Secret::new(value.into())),
        }
    }

    /// Removes `name`.
    #[must_use]
    pub fn remove(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: None,
        }
    }
}

/// Words a person may need to see shown by count only: they may hold a credential.
struct Counted<'a>(&'a [String]);

impl fmt::Debug for Counted<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{} words]", self.0.len())
    }
}

/// A program a terminal starts, already decided by the host: the grant's checks are made before a source sees it.
/// `Debug` shows how many arguments it has, never what they are.
#[derive(ToValue, FromValue, Schema, Clone, Default, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct ProgramSpec {
    /// A shell kind (`"sh"`, `"bash"`, `"powershell"`, `"cmd"`...) the source finds itself; empty when `argv` names
    /// the program.
    pub kind: Option<String>,
    /// The program and its arguments.
    #[map(default)]
    pub argv: Vec<String>,
    /// The grant lists programs: the program is the one found at that name on `path`, never what the request's
    /// environment would find.
    #[map(default)]
    pub listed: bool,
}

impl fmt::Debug for ProgramSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProgramSpec")
            .field("kind", &self.kind)
            .field("argv", &Counted(&self.argv))
            .field("listed", &self.listed)
            .finish()
    }
}

impl ProgramSpec {
    /// The program `argv[0]` with the rest of `argv` as its arguments.
    #[must_use]
    pub fn argv<I: IntoIterator<Item = S>, S: Into<String>>(argv: I) -> Self {
        Self {
            argv: argv.into_iter().map(Into::into).collect(),
            ..Self::default()
        }
    }

    /// The shell of `kind` (the source finds it), with `argv` as its arguments.
    #[must_use]
    pub fn shell(mut self, kind: impl Into<String>) -> Self {
        self.kind = Some(kind.into());
        self
    }

    /// Whether the program is the one found at its name on the host's `PATH`.
    #[must_use]
    pub fn listed(mut self, listed: bool) -> Self {
        self.listed = listed;
        self
    }
}

/// What a terminal source is asked to open. Made with [`TerminalOpen::default`] (80 by 24, no program) and the
/// setters.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct TerminalOpen {
    /// The program to start. A console source starts none and refuses a request that names one.
    pub program: Option<ProgramSpec>,
    /// The working directory.
    pub cwd: Option<String>,
    /// Start from an empty environment.
    #[map(default)]
    pub clear_env: bool,
    /// Changes to the environment, in order.
    #[map(default)]
    pub env: Vec<EnvVar>,
    /// The host's own `PATH`, where a program without a directory is looked for.
    pub path: Option<String>,
    /// What happens to the program's tree if the host dies without ending it: `kill`, `term` or `leave`. Absent is
    /// `kill`.
    pub on_host_death: Option<String>,
    /// Columns.
    pub cols: u16,
    /// Rows.
    pub rows: u16,
}

impl Default for TerminalOpen {
    fn default() -> Self {
        Self {
            program: None,
            cwd: None,
            clear_env: false,
            env: Vec::new(),
            path: None,
            on_host_death: None,
            cols: 80,
            rows: 24,
        }
    }
}

impl TerminalOpen {
    /// The program to start.
    #[must_use]
    pub fn program(mut self, program: ProgramSpec) -> Self {
        self.program = Some(program);
        self
    }

    /// The working directory.
    #[must_use]
    pub fn cwd(mut self, cwd: impl Into<String>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    /// Start from an empty environment.
    #[must_use]
    pub fn clear_env(mut self, clear: bool) -> Self {
        self.clear_env = clear;
        self
    }

    /// One more change to the environment.
    #[must_use]
    pub fn env(mut self, change: EnvVar) -> Self {
        self.env.push(change);
        self
    }

    /// The host's own `PATH`.
    #[must_use]
    pub fn path(mut self, path: impl Into<String>) -> Self {
        self.path = Some(path.into());
        self
    }

    /// What happens to the tree if the host dies: `kill`, `term` or `leave`.
    #[must_use]
    pub fn on_host_death(mut self, word: impl Into<String>) -> Self {
        self.on_host_death = Some(word.into());
        self
    }

    /// The size: `cols` columns by `rows` rows, the order [`crate::Terminal::resize`] takes them in.
    #[must_use]
    pub fn size(mut self, cols: u16, rows: u16) -> Self {
        self.cols = cols;
        self.rows = rows;
        self
    }
}

/// The `signal` of an exit that a signal ended and the source could not name: a machine reached over SSH reports a
/// signal OpenSSH has no name for (`BUS`, `SYS`, `TRAP`, `XCPU`) without saying which.
pub const UNNAMED_SIGNAL: i64 = -1;

/// How a terminal's program, or a process, ended.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct TerminalExit {
    /// The exit code, when the source knows one.
    pub code: Option<i64>,
    /// The signal number that ended it, when one did: the numbering of the machine the program ran on, or
    /// [`UNNAMED_SIGNAL`] when the source knows a signal ended it and not which.
    pub signal: Option<i64>,
}

impl TerminalExit {
    /// Ended with `code`, or by `signal`.
    #[must_use]
    pub const fn new(code: Option<i64>, signal: Option<i64>) -> Self {
        Self { code, signal }
    }
}

/// What a signal request came to.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct Delivery {
    /// The signal reached the program.
    #[map(default)]
    pub delivered: bool,
    /// Delivering it meant ending the program.
    #[map(default)]
    pub ended: bool,
    /// Something a person should know: why it was not delivered, or what was done instead.
    pub message: Option<String>,
}

impl Delivery {
    /// Whether it was delivered, whether that ended the program, and what a person should know.
    #[must_use]
    pub fn new(delivered: bool, ended: bool, message: Option<&str>) -> Self {
        Self {
            delivered,
            ended,
            message: message.map(ToString::to_string),
        }
    }
}

/// What an exec source is asked to start. The host has decided the grant: a program list, the environment an agent
/// may change and whether a script may run are checked before a source sees this. `Debug` shows how many words
/// `argv` has and how long `script` is, never what they say: either may hold a credential.
#[derive(ToValue, FromValue, Schema, Clone, Default, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct ExecStart {
    /// The program and its arguments, never run through a shell. Empty when `script` is set.
    #[map(default)]
    pub argv: Vec<String>,
    /// A shell kind (`sh`, `bash`, `zsh`, `powershell`, `pwsh`, `cmd`) that runs `script`; the source finds the shell.
    pub shell: Option<String>,
    /// The script `shell` runs.
    pub script: Option<String>,
    /// The working directory, in the source's own syntax.
    pub cwd: Option<String>,
    /// Start from an empty environment.
    #[map(default)]
    pub clear_env: bool,
    /// Changes to the environment, in order.
    #[map(default)]
    pub env: Vec<EnvVar>,
    /// Whether standard input is a pipe; otherwise it is empty.
    #[map(default)]
    pub stdin: bool,
    /// The host's own `PATH`, where a listed program is looked for.
    pub path: Option<String>,
    /// The grant lists programs: `argv[0]` is the one found at that name on `path`, never what the request's
    /// environment would find.
    #[map(default)]
    pub listed: bool,
    /// What happens to the program's tree if the host dies without ending it: `kill`, `term` or `leave`. Absent is
    /// `kill`.
    pub on_host_death: Option<String>,
    /// Whether the program starts with SIGINT, SIGQUIT and SIGHUP at their default action instead of what the host
    /// inherited (Unix; a host started with `&` or `nohup` has them ignored, and its programs would never see an
    /// `interrupt`). Absent is `true`.
    pub reset_signals: Option<bool>,
    /// Whether the program starts in a cgroup of its own that ends with its tree, so a process that left the program's
    /// group is ended with it (Linux, cgroup v2). Absent is `false`. A source that cannot (one reached over SSH) ignores it.
    pub cgroup: Option<bool>,
}

impl fmt::Debug for ExecStart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExecStart")
            .field("argv", &Counted(&self.argv))
            .field("shell", &self.shell)
            .field(
                "script",
                &self
                    .script
                    .as_ref()
                    .map(|script| alloc::format!("[{} bytes]", script.len())),
            )
            .field("cwd", &self.cwd)
            .field("clear_env", &self.clear_env)
            .field("env", &self.env)
            .field("stdin", &self.stdin)
            .field("path", &self.path)
            .field("listed", &self.listed)
            .field("on_host_death", &self.on_host_death)
            .field("reset_signals", &self.reset_signals)
            .field("cgroup", &self.cgroup)
            .finish()
    }
}

impl ExecStart {
    /// The program `argv[0]` with the rest as its arguments, never run through a shell.
    #[must_use]
    pub fn argv<I: IntoIterator<Item = S>, S: Into<String>>(argv: I) -> Self {
        Self {
            argv: argv.into_iter().map(Into::into).collect(),
            ..Self::default()
        }
    }

    /// `script` run by the shell of `kind` (`sh`, `bash`, `powershell`, `cmd`...), which the source finds.
    #[must_use]
    pub fn script(kind: impl Into<String>, script: impl Into<String>) -> Self {
        Self {
            shell: Some(kind.into()),
            script: Some(script.into()),
            ..Self::default()
        }
    }

    /// The working directory, in the source's own syntax.
    #[must_use]
    pub fn cwd(mut self, cwd: impl Into<String>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    /// Start from an empty environment.
    #[must_use]
    pub fn clear_env(mut self, clear: bool) -> Self {
        self.clear_env = clear;
        self
    }

    /// One more change to the environment.
    #[must_use]
    pub fn env(mut self, change: EnvVar) -> Self {
        self.env.push(change);
        self
    }

    /// Whether standard input is a pipe.
    #[must_use]
    pub fn stdin(mut self, piped: bool) -> Self {
        self.stdin = piped;
        self
    }

    /// The host's own `PATH`, where a listed program is looked for.
    #[must_use]
    pub fn path(mut self, path: impl Into<String>) -> Self {
        self.path = Some(path.into());
        self
    }

    /// Whether `argv[0]` is the one found at that name on `path`.
    #[must_use]
    pub fn listed(mut self, listed: bool) -> Self {
        self.listed = listed;
        self
    }

    /// What happens to the tree if the host dies: `kill`, `term` or `leave`.
    #[must_use]
    pub fn on_host_death(mut self, word: impl Into<String>) -> Self {
        self.on_host_death = Some(word.into());
        self
    }

    /// Whether SIGINT, SIGQUIT and SIGHUP start at their default action.
    #[must_use]
    pub fn reset_signals(mut self, reset: bool) -> Self {
        self.reset_signals = Some(reset);
        self
    }

    /// Whether the program starts in a cgroup of its own that ends with its tree.
    #[must_use]
    pub fn cgroup(mut self, cgroup: bool) -> Self {
        self.cgroup = Some(cgroup);
        self
    }
}

/// A moment, as seconds and nanoseconds from the Unix epoch (a time before it has negative seconds and nanoseconds
/// counted forward).
#[derive(ToValue, FromValue, Schema, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct TimeModel {
    /// Whole seconds.
    pub secs: i64,
    /// Nanoseconds after `secs`, below one billion.
    pub nanos: u32,
}

impl TimeModel {
    /// `secs` seconds and `nanos` nanoseconds from the Unix epoch.
    #[must_use]
    pub const fn new(secs: i64, nanos: u32) -> Self {
        Self { secs, nanos }
    }
}

/// What a file is, as the source reports it. The fields a system does not have are absent. Made with
/// [`FileStat::new`] and the setters.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct FileStat {
    /// `file`, `dir`, `symlink` or `other` ([`crate::vocab::file_kind`]).
    pub kind: String,
    /// Size in bytes.
    #[map(default)]
    pub size: u64,
    /// Last modified.
    pub modified: Option<TimeModel>,
    /// Last accessed.
    pub accessed: Option<TimeModel>,
    /// Created.
    pub created: Option<TimeModel>,
    /// Permission bits.
    pub mode: Option<u32>,
    /// The read-only attribute.
    #[map(default)]
    pub readonly: bool,
    /// Windows file attributes.
    pub attributes: Option<u32>,
    /// The device the file is on.
    pub device: Option<u64>,
    /// The file's number on it.
    pub inode: Option<u64>,
    /// Names the file has.
    pub links: Option<u64>,
    /// The account that owns the file, as the system numbers it (a user id on Unix); absent where the system has
    /// none.
    pub owner: Option<u64>,
}

impl FileStat {
    /// A file of `kind` ([`crate::vocab::file_kind`]) and `size` bytes, nothing else known.
    #[must_use]
    pub fn new(kind: &str, size: u64) -> Self {
        Self {
            kind: kind.to_string(),
            size,
            ..Self::default()
        }
    }

    /// Last modified.
    #[must_use]
    pub fn modified(mut self, time: Option<TimeModel>) -> Self {
        self.modified = time;
        self
    }

    /// Last accessed.
    #[must_use]
    pub fn accessed(mut self, time: Option<TimeModel>) -> Self {
        self.accessed = time;
        self
    }

    /// Created.
    #[must_use]
    pub fn created(mut self, time: Option<TimeModel>) -> Self {
        self.created = time;
        self
    }

    /// Permission bits.
    #[must_use]
    pub fn mode(mut self, mode: Option<u32>) -> Self {
        self.mode = mode;
        self
    }

    /// The read-only attribute.
    #[must_use]
    pub fn readonly(mut self, readonly: bool) -> Self {
        self.readonly = readonly;
        self
    }

    /// Windows file attributes.
    #[must_use]
    pub fn attributes(mut self, attributes: Option<u32>) -> Self {
        self.attributes = attributes;
        self
    }

    /// The device and the file's number on it.
    #[must_use]
    pub fn identity(mut self, device: Option<u64>, inode: Option<u64>) -> Self {
        self.device = device;
        self.inode = inode;
        self
    }

    /// Names the file has.
    #[must_use]
    pub fn links(mut self, links: Option<u64>) -> Self {
        self.links = links;
        self
    }

    /// The account that owns the file.
    #[must_use]
    pub fn owner(mut self, owner: Option<u64>) -> Self {
        self.owner = owner;
        self
    }
}

/// One entry of a listing.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct DirEntryModel {
    /// The name, without a directory.
    pub name: String,
    /// What the entry is (a link is not followed), when the listing carried it; absent, the host asks.
    pub stat: Option<FileStat>,
    /// The name is not text: `name` is a lossy rendering the host cannot use to reach the entry, and it skips it.
    #[map(default)]
    pub unnamed: bool,
}

impl DirEntryModel {
    /// The entry `name`, with its attributes when the listing carried them.
    #[must_use]
    pub fn new(name: impl Into<String>, stat: Option<FileStat>) -> Self {
        Self {
            name: name.into(),
            stat,
            unnamed: false,
        }
    }

    /// An entry whose name is not text, shown as `lossy`.
    #[must_use]
    pub fn unnamed(lossy: impl Into<String>, stat: Option<FileStat>) -> Self {
        Self {
            name: lossy.into(),
            stat,
            unnamed: true,
        }
    }
}

/// How a file is opened. Made with [`OpenModel::read_only`], [`OpenModel::write_new`] or [`OpenModel::default`]
/// (nothing asked) and the setters.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct OpenModel {
    /// Read.
    #[map(default)]
    pub read: bool,
    /// Write.
    #[map(default)]
    pub write: bool,
    /// Make the file when it is not there.
    #[map(default)]
    pub create: bool,
    /// Make the file and fail with `exists` when it is there.
    #[map(default)]
    pub create_new: bool,
    /// Cut the file to nothing.
    #[map(default)]
    pub truncate: bool,
    /// Every write goes to the end of the file, whatever offset it names.
    #[map(default)]
    pub append: bool,
    /// Permission bits of a file made, where the system has them.
    pub mode: Option<u32>,
}

impl OpenModel {
    /// Read an existing file.
    #[must_use]
    pub fn read_only() -> Self {
        Self::default().read(true)
    }

    /// Write a file that must not exist yet.
    #[must_use]
    pub fn write_new() -> Self {
        Self::default().write(true).create_new(true)
    }

    /// Read.
    #[must_use]
    pub fn read(mut self, yes: bool) -> Self {
        self.read = yes;
        self
    }

    /// Write.
    #[must_use]
    pub fn write(mut self, yes: bool) -> Self {
        self.write = yes;
        self
    }

    /// Make the file when it is not there.
    #[must_use]
    pub fn create(mut self, yes: bool) -> Self {
        self.create = yes;
        self
    }

    /// Make the file, failing with `exists` when it is there.
    #[must_use]
    pub fn create_new(mut self, yes: bool) -> Self {
        self.create_new = yes;
        self
    }

    /// Cut the file to nothing.
    #[must_use]
    pub fn truncate(mut self, yes: bool) -> Self {
        self.truncate = yes;
        self
    }

    /// Every write goes to the end.
    #[must_use]
    pub fn append(mut self, yes: bool) -> Self {
        self.append = yes;
        self
    }

    /// Permission bits of a file made.
    #[must_use]
    pub fn mode(mut self, mode: Option<u32>) -> Self {
        self.mode = mode;
        self
    }
}

/// The space of a file system.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct VfsStat {
    /// Bytes in a block.
    pub block_size: u64,
    /// Blocks.
    pub blocks: u64,
    /// Free blocks.
    pub blocks_free: u64,
    /// Free blocks for an unprivileged account.
    pub blocks_avail: u64,
    /// Files the system can hold, when it counts them.
    pub files: Option<u64>,
    /// Files it can still make.
    pub files_free: Option<u64>,
    /// The longest name, when known.
    pub name_max: Option<u64>,
}

impl VfsStat {
    /// `blocks` of `block_size` bytes, `blocks_free` of them free and `blocks_avail` free to an unprivileged
    /// account.
    #[must_use]
    pub const fn new(block_size: u64, blocks: u64, blocks_free: u64, blocks_avail: u64) -> Self {
        Self {
            block_size,
            blocks,
            blocks_free,
            blocks_avail,
            files: None,
            files_free: None,
            name_max: None,
        }
    }

    /// Files the system can hold and can still make.
    #[must_use]
    pub const fn files(mut self, files: Option<u64>, free: Option<u64>) -> Self {
        self.files = files;
        self.files_free = free;
        self
    }

    /// The longest name.
    #[must_use]
    pub const fn name_max(mut self, max: Option<u64>) -> Self {
        self.name_max = max;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_never_shows_what_may_be_a_credential() {
        let start = ExecStart::argv(["tool", "--token", "hunter2"])
            .env(EnvVar::set("API_KEY", "s3cret"))
            .env(EnvVar::remove("OLD"));
        let text = alloc::format!("{start:?}");
        assert!(
            !text.contains("hunter2") && !text.contains("s3cret") && !text.contains("tool"),
            "{text}"
        );
        assert!(
            text.contains("[3 words]") && text.contains("API_KEY") && text.contains("[redacted]"),
            "{text}"
        );
        let script = alloc::format!(
            "{:?}",
            ExecStart::script("sh", "curl -H 'Authorization: x'")
        );
        assert!(
            !script.contains("Authorization") && script.contains("bytes"),
            "{script}"
        );
        let program = alloc::format!(
            "{:?}",
            ProgramSpec::argv(["ssh", "-i", "key"]).shell("bash")
        );
        assert!(
            !program.contains("key") && program.contains("[3 words]"),
            "{program}"
        );
    }

    #[test]
    fn the_builders_set_what_they_name() {
        let open = TerminalOpen::default()
            .size(120, 40)
            .cwd("/w")
            .program(ProgramSpec::argv(["sh"]));
        assert_eq!(
            (open.cols, open.rows, open.cwd.as_deref()),
            (120, 40, Some("/w"))
        );
        let stat = FileStat::new("file", 3)
            .mode(Some(0o644))
            .links(Some(1))
            .identity(Some(2), Some(9));
        assert_eq!(
            (stat.size, stat.mode, stat.inode),
            (3, Some(0o644), Some(9))
        );
        assert!(OpenModel::write_new().create_new && !OpenModel::read_only().write);
        assert_eq!(
            EnvVar::set("A", "b")
                .value
                .map(Secret::into_inner)
                .as_deref(),
            Some("b")
        );
        assert!(DirEntryModel::unnamed("?", None).unnamed);
        assert_eq!(
            VfsStat::new(4096, 10, 5, 4).files(Some(1), None).files,
            Some(1)
        );
    }
}

// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Files over any exec source (feature `emulate`), for a system that offers nothing but a way to run programs: a
//! device over `adb shell`, a container through `exec`, a guest agent.
//!
//! [`ShellFiles`] is a files source whose every call runs one POSIX shell script (`sh -c`) through the exec source,
//! with the tools every such system has (`test`, `cat`, `dd`, `tail`, `head`, `mkdir`, `mv`, `rm`, `ln`, `chmod`,
//! `stat` or `wc`). It says what that costs in `describe`: names are resolved by path on each call, so it lacks
//! `confined`; a rename that replaces its target, setting times, flushing and the space of a file system are not
//! offered.

use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::time::Duration;
use std::sync::Mutex;
use std::time::Instant;

use guatiao::library::{Object, ProviderError};
use guatiao::{FromValue, Schema, ToValue};

use crate::exec::{ExecSource, Process, STDERR, STDOUT};
use crate::files::{DirReader, Directory, File, FilesSource, failure, word};
use crate::model::{DirEntryModel, ExecStart, FileStat, OpenModel, SourceInfo, TimeModel, VfsStat};
use crate::vocab;

/// The exit status a script uses for each failure word.
const EXIT_NOT_FOUND: i64 = 44;
const EXIT_EXISTS: i64 = 45;
const EXIT_NOT_EMPTY: i64 = 46;
const EXIT_NOT_A_DIRECTORY: i64 = 47;
const EXIT_IS_A_DIRECTORY: i64 = 48;

/// What [`ShellFiles`] waits for and keeps. Every bound has a default and no floor.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Copy, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct ShellFilesSettings {
    /// Milliseconds one script may run before it is killed and the call fails. Default 60 000.
    #[map(default = 60_000)]
    pub deadline_ms: u64,
    /// The most bytes of output one script may give (a read, a listing) before the call fails. Default 64 MiB.
    #[map(default = 67_108_864)]
    pub max_output: u64,
    /// The shell's program, found on the system's own `PATH`. Default `sh`.
    #[map(default)]
    pub shell: ShellProgram,
}

impl Default for ShellFilesSettings {
    fn default() -> Self {
        Self {
            deadline_ms: 60_000,
            max_output: 64 * 1024 * 1024,
            shell: ShellProgram::Sh,
        }
    }
}

/// The POSIX shell scripts run with.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[map(crate = ::guatiao, rename_all = "snake_case")]
#[non_exhaustive]
pub enum ShellProgram {
    /// `sh`.
    #[default]
    Sh,
    /// `/system/bin/sh`, Android's.
    SystemBinSh,
    /// `/bin/sh`.
    BinSh,
}

impl ShellProgram {
    fn program(self) -> &'static str {
        match self {
            Self::Sh => "sh",
            Self::SystemBinSh => "/system/bin/sh",
            Self::BinSh => "/bin/sh",
        }
    }
}

/// Quotes `word` so a POSIX shell reads it back as exactly one word.
#[must_use]
pub fn quote(word: &str) -> String {
    let mut quoted = String::with_capacity(word.len() + 2);
    quoted.push('\'');
    for ch in word.chars() {
        if ch == '\'' {
            quoted.push_str("'\\''");
        } else {
            quoted.push(ch);
        }
    }
    quoted.push('\'');
    quoted
}

/// What a script printed and how it ended.
struct Ran {
    code: Option<i64>,
    stdout: Vec<u8>,
}

/// A files source over an exec source.
pub struct ShellFiles {
    exec: Arc<dyn ExecSource>,
    settings: ShellFilesSettings,
    provider: String,
}

impl core::fmt::Debug for ShellFiles {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ShellFiles")
            .field("provider", &self.provider)
            .field("settings", &self.settings)
            .finish_non_exhaustive()
    }
}

impl ShellFiles {
    /// Files on the system `exec` runs programs on, described as `provider`.
    #[must_use]
    pub fn new(exec: Arc<dyn ExecSource>, provider: &str, settings: ShellFilesSettings) -> Self {
        Self {
            exec,
            settings,
            provider: provider.to_string(),
        }
    }
}

struct Shell {
    exec: Arc<dyn ExecSource>,
    settings: ShellFilesSettings,
}

impl Shell {
    /// Runs `script`, feeding it `stdin`, and answers its output once it has ended.
    fn run(&self, script: &str, stdin: Option<&[u8]>) -> Result<Ran, ProviderError> {
        let process = self.exec.start(ExecStart {
            argv: alloc::vec![
                self.settings.shell.program().to_string(),
                "-c".to_string(),
                script.to_string()
            ],
            stdin: stdin.is_some(),
            ..ExecStart::default()
        })?;
        let ran = self.drive(&*process, stdin);
        if ran.is_err() {
            let _ = process.kill();
        }
        ran
    }

    fn drive(&self, process: &dyn Process, stdin: Option<&[u8]>) -> Result<Ran, ProviderError> {
        if let Some(data) = stdin {
            let mut at = 0;
            while at < data.len() {
                let took = usize::try_from(process.write(&data[at..])?).unwrap_or(0);
                if took == 0 {
                    break;
                }
                at += took;
            }
            process.close_input()?;
        }
        let deadline = Instant::now() + Duration::from_millis(self.settings.deadline_ms);
        let mut stdout = Vec::new();
        let mut buffer = alloc::vec![0_u8; 64 * 1024];
        let (mut out_ended, mut err_ended) = (false, false);
        while !(out_ended && err_ended) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(failure(word::IO, "the shell did not finish in time"));
            }
            let wait = u64::try_from(left.as_millis().min(50)).unwrap_or(50);
            if !out_ended {
                match process.read(STDOUT, &mut buffer, wait)? {
                    -1 => out_ended = true,
                    count => {
                        let count = usize::try_from(count).unwrap_or(0).min(buffer.len());
                        if (stdout.len() + count) as u64 > self.settings.max_output {
                            return Err(failure(
                                word::IO,
                                "the shell's output is longer than max_output",
                            ));
                        }
                        stdout.extend_from_slice(&buffer[..count]);
                    }
                }
            }
            if !err_ended && process.read(STDERR, &mut buffer, 0)? == -1 {
                err_ended = true;
            }
        }
        let left = deadline.saturating_duration_since(Instant::now());
        let exit = process.wait(u64::try_from(left.as_millis()).unwrap_or(u64::MAX))?;
        let exit = exit.ok_or_else(|| failure(word::IO, "the shell did not finish in time"))?;
        Ok(Ran {
            code: exit.code,
            stdout,
        })
    }

    /// Runs `script` and answers its output, or the failure its exit status stands for.
    fn ok(&self, script: &str, stdin: Option<&[u8]>) -> Result<Vec<u8>, ProviderError> {
        let ran = self.run(script, stdin)?;
        match ran.code {
            Some(0) => Ok(ran.stdout),
            Some(EXIT_NOT_FOUND) => Err(failure(word::NOT_FOUND, "no such file or directory")),
            Some(EXIT_EXISTS) => Err(failure(word::EXISTS, "the name exists")),
            Some(EXIT_NOT_EMPTY) => Err(failure(word::NOT_EMPTY, "the directory is not empty")),
            Some(EXIT_NOT_A_DIRECTORY) => Err(failure(
                word::NOT_A_DIRECTORY,
                "a name on the path is not a directory",
            )),
            Some(EXIT_IS_A_DIRECTORY) => {
                Err(failure(word::IS_A_DIRECTORY, "the name is a directory"))
            }
            Some(code) => Err(failure(
                word::IO,
                &alloc::format!("the shell failed with exit status {code}"),
            )),
            None => Err(failure(word::IO, "the shell was ended by a signal")),
        }
    }

    fn stat(&self, path: &str, follow: bool) -> Result<FileStat, ProviderError> {
        let link_test = if follow { "false" } else { "[ -L \"$f\" ]" };
        let stat_l = if follow { "-L " } else { "" };
        let script = alloc::format!(
            "f={path}; if {link_test}; then k=symlink; elif [ -d \"$f\" ]; then k=dir; elif [ -f \"$f\" ]; then k=file; \
             elif [ -e \"$f\" ]; then k=other; else exit {EXIT_NOT_FOUND}; fi; \
             s=$(stat {stat_l}-c '%s %Y %a %h %u %i %d' -- \"$f\" 2>/dev/null) || \
             s=$(stat {stat_l}-f '%z %m %Lp %l %u %i %d' \"$f\" 2>/dev/null) || \
             s=\"$( [ -f \"$f\" ] && wc -c < \"$f\" || echo 0) $(date -r \"$f\" +%s 2>/dev/null || echo -) - - - - -\"; \
             printf '%s %s\\n' \"$k\" \"$s\"",
            path = quote(path),
        );
        let out = self.ok(&script, None)?;
        parse_stat(&String::from_utf8_lossy(&out))
    }
}

fn parse_stat(line: &str) -> Result<FileStat, ProviderError> {
    let mut fields = line.split_whitespace();
    let kind = fields
        .next()
        .ok_or_else(|| failure(word::IO, "the system reported no file kind"))?;
    let number = |text: Option<&str>| text.and_then(|text| text.parse::<u64>().ok());
    let size = number(fields.next()).unwrap_or(0);
    let modified = fields
        .next()
        .and_then(|text| text.parse::<i64>().ok())
        .map(|secs| TimeModel { secs, nanos: 0 });
    let mode = fields
        .next()
        .and_then(|text| u32::from_str_radix(text, 8).ok());
    let links = number(fields.next());
    let owner = number(fields.next());
    let inode = number(fields.next());
    let device = number(fields.next());
    Ok(FileStat {
        kind: kind.to_string(),
        size,
        modified,
        mode,
        readonly: mode.is_some_and(|mode| mode & 0o222 == 0),
        links,
        owner,
        inode,
        device,
        ..FileStat::default()
    })
}

fn join(base: &str, relative: &str) -> Result<String, ProviderError> {
    if relative.starts_with('/') {
        return Err(failure(
            word::INVALID,
            "a name below a directory is not absolute",
        ));
    }
    if relative.contains('\0') {
        return Err(failure(word::INVALID, "a name holds a NUL"));
    }
    if relative.is_empty() || relative == "." {
        return Ok(base.to_string());
    }
    let mut path = base.trim_end_matches('/').to_string();
    path.push('/');
    path.push_str(relative.trim_start_matches("./"));
    Ok(path)
}

impl FilesSource for ShellFiles {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        use vocab::files::{
            ATOMIC_REPLACE, CONFINED, HARD_LINK, LIST_STATS, POSIX_PATHS, READ, SET_MODE,
            SET_READONLY, SET_TIMES, STATVFS, SYMLINK, SYNC, WRITE,
        };
        let exec = self.exec.describe()?;
        let info = SourceInfo::new(
            &self.provider,
            &[
                READ,
                WRITE,
                SYMLINK,
                HARD_LINK,
                SET_MODE,
                SET_READONLY,
                POSIX_PATHS,
            ],
            &[
                CONFINED,
                ATOMIC_REPLACE,
                SET_TIMES,
                SYNC,
                STATVFS,
                LIST_STATS,
            ],
        );
        Ok(if exec.available {
            info
        } else {
            info.unavailable(
                exec.reason
                    .as_deref()
                    .unwrap_or("the exec source is unavailable"),
            )
        })
    }

    fn open_dir(&self, path: &str) -> Result<Object<dyn Directory>, ProviderError> {
        if !path.starts_with('/') {
            return Err(failure(
                word::INVALID,
                "a directory is opened by its absolute POSIX path",
            ));
        }
        let shell = Arc::new(Shell {
            exec: Arc::clone(&self.exec),
            settings: self.settings,
        });
        let stat = shell.stat(path, true)?;
        if stat.kind != vocab::file_kind::DIR {
            return Err(failure(
                word::NOT_A_DIRECTORY,
                "the path is not a directory",
            ));
        }
        Ok(ShellDirectory {
            shell,
            path: path.to_string(),
        }
        .into_object())
    }
}

struct ShellDirectory {
    shell: Arc<Shell>,
    path: String,
}

impl ShellDirectory {
    fn at(&self, relative: &str) -> Result<String, ProviderError> {
        join(&self.path, relative)
    }
}

impl Directory for ShellDirectory {
    fn open_dir(&self, relative: &str) -> Result<Object<dyn Directory>, ProviderError> {
        let path = self.at(relative)?;
        if self.shell.stat(&path, true)?.kind != vocab::file_kind::DIR {
            return Err(failure(
                word::NOT_A_DIRECTORY,
                "the name is not a directory",
            ));
        }
        Ok(ShellDirectory {
            shell: Arc::clone(&self.shell),
            path,
        }
        .into_object())
    }

    fn stat(&self, relative: &str, follow: bool) -> Result<FileStat, ProviderError> {
        self.shell.stat(&self.at(relative)?, follow)
    }

    fn read_dir(&self, relative: &str) -> Result<Object<dyn DirReader>, ProviderError> {
        let script = alloc::format!(
            "d={path}; [ -e \"$d\" ] || exit {EXIT_NOT_FOUND}; [ -d \"$d\" ] || exit {EXIT_NOT_A_DIRECTORY}; \
             for f in \"$d\"/* \"$d\"/.[!.]* \"$d\"/..?*; do [ -e \"$f\" ] || [ -L \"$f\" ] || continue; \
             printf '%s\\0' \"${{f##*/}}\"; done",
            path = quote(&self.at(relative)?),
        );
        let out = self.shell.ok(&script, None)?;
        let names: Vec<DirEntryModel> = out
            .split(|byte| *byte == 0)
            .filter(|name| !name.is_empty())
            .map(|name| match core::str::from_utf8(name) {
                Ok(text) => DirEntryModel {
                    name: text.to_string(),
                    stat: None,
                    unnamed: false,
                },
                Err(_) => DirEntryModel {
                    name: String::from_utf8_lossy(name).into_owned(),
                    stat: None,
                    unnamed: true,
                },
            })
            .collect();
        Ok(ShellListing {
            left: Mutex::new(names),
        }
        .into_object())
    }

    fn open_file(
        &self,
        relative: &str,
        options: OpenModel,
    ) -> Result<Object<dyn File>, ProviderError> {
        let path = self.at(relative)?;
        let mut script = alloc::format!("f={}; ", quote(&path));
        script.push_str(&alloc::format!(
            "if [ -d \"$f\" ]; then exit {EXIT_IS_A_DIRECTORY}; fi; "
        ));
        if options.create_new {
            script.push_str(&alloc::format!("if [ -e \"$f\" ] || [ -L \"$f\" ]; then exit {EXIT_EXISTS}; fi; : > \"$f\" || exit 1; "));
        } else if options.create {
            script.push_str("[ -e \"$f\" ] || : > \"$f\" || exit 1; ");
        } else {
            script.push_str(&alloc::format!("[ -e \"$f\" ] || exit {EXIT_NOT_FOUND}; "));
        }
        if options.truncate {
            script.push_str(": > \"$f\" || exit 1; ");
        }
        if let Some(mode) = options
            .mode
            .filter(|_| options.create || options.create_new)
        {
            script.push_str(&alloc::format!("chmod {mode:o} \"$f\" || exit 1; "));
        }
        script.push(':');
        self.shell.ok(&script, None)?;
        Ok(ShellFile {
            shell: Arc::clone(&self.shell),
            path,
            append: options.append,
        }
        .into_object())
    }

    fn create_dir(
        &self,
        relative: &str,
        mode: Option<u32>,
        parents: bool,
    ) -> Result<(), ProviderError> {
        let mode = mode
            .map(|mode| alloc::format!("-m {mode:o} "))
            .unwrap_or_default();
        let script = if parents {
            alloc::format!(
                "d={}; mkdir -p {mode}\"$d\" 2>/dev/null || exit 1",
                quote(&self.at(relative)?)
            )
        } else {
            alloc::format!(
                "d={}; if [ -e \"$d\" ] || [ -L \"$d\" ]; then exit {EXIT_EXISTS}; fi; \
                 [ -d \"$(dirname \"$d\")\" ] || exit {EXIT_NOT_FOUND}; mkdir {mode}\"$d\"",
                quote(&self.at(relative)?)
            )
        };
        self.shell.ok(&script, None).map(drop)
    }

    fn remove_dir(&self, relative: &str) -> Result<(), ProviderError> {
        let script = alloc::format!(
            "d={}; [ -e \"$d\" ] || exit {EXIT_NOT_FOUND}; [ -d \"$d\" ] && [ ! -L \"$d\" ] || exit {EXIT_NOT_A_DIRECTORY}; \
             [ -z \"$(ls -A \"$d\")\" ] || exit {EXIT_NOT_EMPTY}; rmdir \"$d\"",
            quote(&self.at(relative)?)
        );
        self.shell.ok(&script, None).map(drop)
    }

    fn remove_dir_all(&self, relative: &str) -> Result<(), ProviderError> {
        let script = alloc::format!(
            "d={}; [ -e \"$d\" ] || [ -L \"$d\" ] || exit {EXIT_NOT_FOUND}; \
             [ -d \"$d\" ] && [ ! -L \"$d\" ] || exit {EXIT_NOT_A_DIRECTORY}; rm -rf -- \"$d\"",
            quote(&self.at(relative)?)
        );
        self.shell.ok(&script, None).map(drop)
    }

    fn remove_file(&self, relative: &str) -> Result<(), ProviderError> {
        let script = alloc::format!(
            "f={}; [ -e \"$f\" ] || [ -L \"$f\" ] || exit {EXIT_NOT_FOUND}; \
             if [ -d \"$f\" ] && [ ! -L \"$f\" ]; then exit {EXIT_IS_A_DIRECTORY}; fi; rm -f -- \"$f\"",
            quote(&self.at(relative)?)
        );
        self.shell.ok(&script, None).map(drop)
    }

    fn rename(&self, from: &str, to: &str, overwrite: bool) -> Result<(), ProviderError> {
        if overwrite {
            return Err(failure(
                word::UNSUPPORTED,
                "this source cannot replace a name in one step",
            ));
        }
        let script = alloc::format!(
            "a={}; b={}; [ -e \"$a\" ] || [ -L \"$a\" ] || exit {EXIT_NOT_FOUND}; \
             if [ -e \"$b\" ] || [ -L \"$b\" ]; then exit {EXIT_EXISTS}; fi; mv -- \"$a\" \"$b\"",
            quote(&self.at(from)?),
            quote(&self.at(to)?)
        );
        self.shell.ok(&script, None).map(drop)
    }

    fn hard_link(&self, from: &str, to: &str) -> Result<(), ProviderError> {
        let script = alloc::format!(
            "a={}; b={}; [ -e \"$a\" ] || exit {EXIT_NOT_FOUND}; if [ -e \"$b\" ] || [ -L \"$b\" ]; then exit {EXIT_EXISTS}; fi; \
             ln -- \"$a\" \"$b\"",
            quote(&self.at(from)?),
            quote(&self.at(to)?)
        );
        self.shell.ok(&script, None).map(drop)
    }

    fn symlink(&self, target: &str, link: &str, to_directory: bool) -> Result<(), ProviderError> {
        let _ = to_directory;
        let script = alloc::format!(
            "b={}; if [ -e \"$b\" ] || [ -L \"$b\" ]; then exit {EXIT_EXISTS}; fi; ln -s -- {} \"$b\"",
            quote(&self.at(link)?),
            quote(target)
        );
        self.shell.ok(&script, None).map(drop)
    }

    fn read_link(&self, relative: &str) -> Result<String, ProviderError> {
        let script = alloc::format!(
            "f={}; [ -L \"$f\" ] || exit {EXIT_NOT_FOUND}; readlink -- \"$f\"",
            quote(&self.at(relative)?)
        );
        let out = self.shell.ok(&script, None)?;
        let text = String::from_utf8(out)
            .map_err(|_| failure(word::INVALID, "the link's text is not UTF-8"))?;
        Ok(text.strip_suffix('\n').unwrap_or(&text).to_string())
    }

    fn set_times(
        &self,
        relative: &str,
        accessed: Option<TimeModel>,
        modified: Option<TimeModel>,
    ) -> Result<(), ProviderError> {
        let _ = (relative, accessed, modified);
        Err(failure(word::UNSUPPORTED, "this source cannot set times"))
    }

    fn set_mode(&self, relative: &str, mode: u32) -> Result<(), ProviderError> {
        let script = alloc::format!(
            "f={}; [ -e \"$f\" ] || exit {EXIT_NOT_FOUND}; chmod {mode:o} \"$f\"",
            quote(&self.at(relative)?)
        );
        self.shell.ok(&script, None).map(drop)
    }

    fn set_readonly(&self, relative: &str, readonly: bool) -> Result<(), ProviderError> {
        let change = if readonly { "a-w" } else { "u+w" };
        let script = alloc::format!(
            "f={}; [ -e \"$f\" ] || exit {EXIT_NOT_FOUND}; chmod {change} \"$f\"",
            quote(&self.at(relative)?)
        );
        self.shell.ok(&script, None).map(drop)
    }

    fn statvfs(&self, relative: &str) -> Result<VfsStat, ProviderError> {
        let _ = relative;
        Err(crate::unsupported(
            "this source cannot tell the space of a file system",
        ))
    }
}

struct ShellListing {
    left: Mutex<Vec<DirEntryModel>>,
}

impl DirReader for ShellListing {
    fn next(&self, max: u64) -> Result<Vec<DirEntryModel>, ProviderError> {
        let mut left = self
            .left
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let take = usize::try_from(max).unwrap_or(usize::MAX).min(left.len());
        Ok(left.drain(..take).collect())
    }
}

struct ShellFile {
    shell: Arc<Shell>,
    path: String,
    append: bool,
}

/// The largest power of two up to 64 KiB that divides `offset`: the block size `dd` can seek to it by.
fn block_for(offset: u64) -> u64 {
    let mut block = 64 * 1024;
    while block > 1 && !offset.is_multiple_of(block) {
        block /= 2;
    }
    block
}

impl File for ShellFile {
    fn read_at(&self, offset: u64, dst: &mut [u8]) -> Result<u64, ProviderError> {
        if dst.is_empty() {
            return Ok(0);
        }
        let script = alloc::format!(
            "f={}; [ -f \"$f\" ] || exit {EXIT_NOT_FOUND}; tail -c +{} \"$f\" | head -c {}",
            quote(&self.path),
            offset.saturating_add(1),
            dst.len()
        );
        let out = self.shell.ok(&script, None)?;
        let count = out.len().min(dst.len());
        dst[..count].copy_from_slice(&out[..count]);
        Ok(count as u64)
    }

    fn write_at(&self, offset: u64, data: &[u8]) -> Result<u64, ProviderError> {
        if data.is_empty() {
            return Ok(0);
        }
        let script = if self.append {
            alloc::format!(
                "f={}; [ -f \"$f\" ] || exit {EXIT_NOT_FOUND}; cat >> \"$f\"",
                quote(&self.path)
            )
        } else {
            let block = block_for(offset);
            alloc::format!(
                "f={}; [ -f \"$f\" ] || exit {EXIT_NOT_FOUND}; dd of=\"$f\" bs={block} seek={} conv=notrunc 2>/dev/null",
                quote(&self.path),
                offset / block
            )
        };
        self.shell.ok(&script, Some(data))?;
        Ok(data.len() as u64)
    }

    fn set_len(&self, len: u64) -> Result<(), ProviderError> {
        let script = alloc::format!(
            "f={}; [ -f \"$f\" ] || exit {EXIT_NOT_FOUND}; dd if=/dev/null of=\"$f\" bs=1 seek={len} 2>/dev/null",
            quote(&self.path)
        );
        self.shell.ok(&script, None).map(drop)
    }

    fn sync(&self) -> Result<(), ProviderError> {
        Err(failure(
            word::UNSUPPORTED,
            "this source cannot flush a file",
        ))
    }

    fn stat(&self) -> Result<FileStat, ProviderError> {
        self.shell.stat(&self.path, true)
    }

    fn set_modified(&self, time: TimeModel) -> Result<(), ProviderError> {
        let _ = time;
        Err(failure(word::UNSUPPORTED, "this source cannot set times"))
    }

    fn set_mode(&self, mode: u32) -> Result<(), ProviderError> {
        let script = alloc::format!("chmod {mode:o} {}", quote(&self.path));
        self.shell.ok(&script, None).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_survive_the_shell_unchanged() {
        assert_eq!(quote("plain"), "'plain'");
        assert_eq!(quote("it's"), "'it'\\''s'");
        assert_eq!(quote("a b; rm -rf *"), "'a b; rm -rf *'");
        assert_eq!(quote(""), "''");
    }

    #[test]
    fn a_seek_uses_the_largest_block_that_divides_it() {
        assert_eq!(block_for(0), 65_536);
        assert_eq!(block_for(7), 1);
        assert_eq!(block_for(4096 * 3), 4096);
        assert_eq!(block_for(65_536 * 5), 65_536);
    }

    #[test]
    fn a_stat_line_is_read_whatever_the_system_knew() {
        let full = parse_stat("file 12 1700000000 644 1 1000 99 2049").unwrap();
        assert_eq!(
            (full.kind.as_str(), full.size, full.mode, full.links),
            ("file", 12, Some(0o644), Some(1))
        );
        assert_eq!(full.modified.map(|time| time.secs), Some(1_700_000_000));
        let bare = parse_stat("dir 0 - - - - - -").unwrap();
        assert_eq!(
            (bare.kind.as_str(), bare.modified, bare.mode),
            ("dir", None, None)
        );
        assert!(parse_stat("").is_err());
    }

    #[test]
    fn a_name_joins_below_its_directory() {
        assert_eq!(join("/srv/", "a/b").unwrap(), "/srv/a/b");
        assert_eq!(join("/srv", ".").unwrap(), "/srv");
        assert!(join("/srv", "/etc").is_err());
    }
}

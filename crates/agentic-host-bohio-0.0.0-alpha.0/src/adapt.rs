// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Any Bohío exec, files or terminal source as the matching host kind.
//!
//! Bohío's `bohio_exec`, `bohio_files` and `bohio_terminal` kinds and agentic-host's `host_exec`, `host_files` and
//! `host_terminal` have the same slots and the same models (their table hashes are equal, which `tests/kinds.rs`
//! holds), so an adapter forwards every call and converts each model through its guatiao value. A word a source
//! offers or lacks, a status and an error message pass through unchanged.
//!
//! The adapters take what a host already holds: a source Bohío built, one loaded from a Bohío provider library, or
//! an embedder's own. The providers of this crate's features are these adapters over Bohío's providers.

use std::fmt;
use std::sync::Arc;

use agentic_host::guatiao::library::{Object, ProviderError};
use agentic_host::guatiao::{FromValue, Status, ToValue};
use agentic_host::model as host;
use bohio_api::model as bohio;

/// A model of one contract as the same model of the other.
///
/// An environment change's value is a [`agentic_host::guatiao::Secret`] here and plain text in Bohío's model: past this
/// call it is held, and dropped, as Bohío holds it, unwiped.
pub(crate) fn convert<A: ToValue, B: FromValue>(model: &A) -> Result<B, ProviderError> {
    let value = model.to_value().map_err(|_| {
        ProviderError::new(
            Status::GUATIAO_ERR_INTERNAL,
            "a Bohío model could not be written as a value",
        )
    })?;
    B::from_value(&value).map_err(|_| {
        ProviderError::new(
            Status::GUATIAO_ERR_INTERNAL,
            "a Bohío model does not read as the host kind's model",
        )
    })
}

/// Keeps only the last change of each variable, where it stood. Changes applied in order leave each name as its last
/// change says, which this keeps; Bohío's native sources apply every set before every removal, so a name both removed
/// and set would otherwise end removed whatever the order.
fn last_change_of_each(env: &mut Vec<host::EnvVar>) {
    let mut seen = std::collections::HashSet::new();
    let mut kept: Vec<host::EnvVar> = env
        .drain(..)
        .rev()
        .filter(|change| seen.insert(change.name.clone()))
        .collect();
    kept.reverse();
    *env = kept;
}

fn convert_all<A: ToValue, B: FromValue>(models: &[A]) -> Result<Vec<B>, ProviderError> {
    models.iter().map(convert).collect()
}

fn convert_some<A: ToValue, B: FromValue>(model: Option<&A>) -> Result<Option<B>, ProviderError> {
    model.map(convert).transpose()
}

/// A Bohío exec source (`bohio_exec`) as a `host_exec` source.
#[derive(Clone)]
pub struct ExecBridge(Arc<dyn bohio_api::ExecSource>);

impl ExecBridge {
    /// The host kind over `source`.
    #[must_use]
    pub fn new(source: Arc<dyn bohio_api::ExecSource>) -> Self {
        Self(source)
    }
}

impl fmt::Debug for ExecBridge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ExecBridge")
    }
}

impl agentic_host::ExecSource for ExecBridge {
    fn describe(&self) -> Result<host::SourceInfo, ProviderError> {
        convert(&self.0.describe()?)
    }

    fn start(
        &self,
        mut request: host::ExecStart,
    ) -> Result<Object<dyn agentic_host::Process>, ProviderError> {
        last_change_of_each(&mut request.env);
        let process = self.0.start(convert(&request)?)?;
        Ok(agentic_host::Process::into_object(ProcessBridge(process)))
    }
}

struct ProcessBridge(Object<dyn bohio_api::Process>);

impl agentic_host::Process for ProcessBridge {
    fn read(&self, stream: u8, dst: &mut [u8], wait_ms: u64) -> Result<i64, ProviderError> {
        self.0.read(stream, dst, wait_ms)
    }

    fn write(&self, data: &[u8]) -> Result<u64, ProviderError> {
        self.0.write(data)
    }

    fn close_input(&self) -> Result<(), ProviderError> {
        self.0.close_input()
    }

    fn wait(&self, wait_ms: u64) -> Result<Option<host::TerminalExit>, ProviderError> {
        convert_some(self.0.wait(wait_ms)?.as_ref())
    }

    fn kill(&self) -> Result<host::TerminalExit, ProviderError> {
        convert(&self.0.kill()?)
    }

    fn pid(&self) -> Result<Option<u64>, ProviderError> {
        self.0.pid()
    }

    fn signal(&self, name: &str) -> Result<host::Delivery, ProviderError> {
        convert(&self.0.signal(name)?)
    }
}

/// A Bohío files source (`bohio_files`) as a `host_files` source.
#[derive(Clone)]
pub struct FilesBridge(Arc<dyn bohio_api::FilesSource>);

impl FilesBridge {
    /// The host kind over `source`.
    #[must_use]
    pub fn new(source: Arc<dyn bohio_api::FilesSource>) -> Self {
        Self(source)
    }
}

impl fmt::Debug for FilesBridge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FilesBridge")
    }
}

fn directory(dir: Object<dyn bohio_api::Directory>) -> Object<dyn agentic_host::Directory> {
    agentic_host::Directory::into_object(DirectoryBridge(dir))
}

impl agentic_host::FilesSource for FilesBridge {
    fn describe(&self) -> Result<host::SourceInfo, ProviderError> {
        convert(&self.0.describe()?)
    }

    fn open_dir(&self, path: &str) -> Result<Object<dyn agentic_host::Directory>, ProviderError> {
        Ok(directory(self.0.open_dir(path)?))
    }

    fn rename_across(
        &self,
        from_root: &str,
        from: &str,
        to_root: &str,
        to: &str,
        overwrite: bool,
    ) -> Result<(), ProviderError> {
        self.0
            .rename_across(from_root, from, to_root, to, overwrite)
    }
}

struct DirectoryBridge(Object<dyn bohio_api::Directory>);

impl agentic_host::Directory for DirectoryBridge {
    fn open_dir(
        &self,
        relative: &str,
    ) -> Result<Object<dyn agentic_host::Directory>, ProviderError> {
        Ok(directory(self.0.open_dir(relative)?))
    }

    fn stat(&self, relative: &str, follow: bool) -> Result<host::FileStat, ProviderError> {
        convert(&self.0.stat(relative, follow)?)
    }

    fn read_dir(
        &self,
        relative: &str,
    ) -> Result<Object<dyn agentic_host::DirReader>, ProviderError> {
        let reader = self.0.read_dir(relative)?;
        Ok(agentic_host::DirReader::into_object(DirReaderBridge(
            reader,
        )))
    }

    fn open_file(
        &self,
        relative: &str,
        options: host::OpenModel,
    ) -> Result<Object<dyn agentic_host::File>, ProviderError> {
        let file = self.0.open_file(relative, convert(&options)?)?;
        Ok(agentic_host::File::into_object(FileBridge(file)))
    }

    fn create_dir(
        &self,
        relative: &str,
        mode: Option<u32>,
        parents: bool,
    ) -> Result<(), ProviderError> {
        self.0.create_dir(relative, mode, parents)
    }

    fn remove_dir(&self, relative: &str) -> Result<(), ProviderError> {
        self.0.remove_dir(relative)
    }

    fn remove_dir_all(&self, relative: &str) -> Result<(), ProviderError> {
        self.0.remove_dir_all(relative)
    }

    fn remove_file(&self, relative: &str) -> Result<(), ProviderError> {
        self.0.remove_file(relative)
    }

    fn rename(&self, from: &str, to: &str, overwrite: bool) -> Result<(), ProviderError> {
        self.0.rename(from, to, overwrite)
    }

    fn hard_link(&self, from: &str, to: &str) -> Result<(), ProviderError> {
        self.0.hard_link(from, to)
    }

    fn symlink(&self, target: &str, link: &str, to_directory: bool) -> Result<(), ProviderError> {
        self.0.symlink(target, link, to_directory)
    }

    fn read_link(&self, relative: &str) -> Result<String, ProviderError> {
        self.0.read_link(relative)
    }

    fn set_times(
        &self,
        relative: &str,
        accessed: Option<host::TimeModel>,
        modified: Option<host::TimeModel>,
    ) -> Result<(), ProviderError> {
        self.0.set_times(
            relative,
            convert_some::<_, bohio::TimeModel>(accessed.as_ref())?,
            convert_some::<_, bohio::TimeModel>(modified.as_ref())?,
        )
    }

    fn set_mode(&self, relative: &str, mode: u32) -> Result<(), ProviderError> {
        self.0.set_mode(relative, mode)
    }

    fn set_readonly(&self, relative: &str, readonly: bool) -> Result<(), ProviderError> {
        self.0.set_readonly(relative, readonly)
    }

    fn statvfs(&self, relative: &str) -> Result<host::VfsStat, ProviderError> {
        convert(&self.0.statvfs(relative)?)
    }
}

struct DirReaderBridge(Object<dyn bohio_api::DirReader>);

impl agentic_host::DirReader for DirReaderBridge {
    fn next(&self, max: u64) -> Result<Vec<host::DirEntryModel>, ProviderError> {
        convert_all(&self.0.next(max)?)
    }
}

struct FileBridge(Object<dyn bohio_api::File>);

impl agentic_host::File for FileBridge {
    fn read_at(&self, offset: u64, dst: &mut [u8]) -> Result<u64, ProviderError> {
        self.0.read_at(offset, dst)
    }

    fn write_at(&self, offset: u64, data: &[u8]) -> Result<u64, ProviderError> {
        self.0.write_at(offset, data)
    }

    fn set_len(&self, len: u64) -> Result<(), ProviderError> {
        self.0.set_len(len)
    }

    fn sync(&self) -> Result<(), ProviderError> {
        self.0.sync()
    }

    fn stat(&self) -> Result<host::FileStat, ProviderError> {
        convert(&self.0.stat()?)
    }

    fn set_modified(&self, time: host::TimeModel) -> Result<(), ProviderError> {
        self.0.set_modified(convert(&time)?)
    }

    fn set_mode(&self, mode: u32) -> Result<(), ProviderError> {
        self.0.set_mode(mode)
    }
}

/// A Bohío terminal source (`bohio_terminal`) as a `host_terminal` source.
#[derive(Clone)]
pub struct TerminalBridge(Arc<dyn bohio_api::TerminalSource>);

impl TerminalBridge {
    /// The host kind over `source`.
    #[must_use]
    pub fn new(source: Arc<dyn bohio_api::TerminalSource>) -> Self {
        Self(source)
    }
}

impl fmt::Debug for TerminalBridge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TerminalBridge")
    }
}

impl agentic_host::TerminalSource for TerminalBridge {
    fn describe(&self) -> Result<host::SourceInfo, ProviderError> {
        convert(&self.0.describe()?)
    }

    fn open(
        &self,
        mut request: host::TerminalOpen,
    ) -> Result<Object<dyn agentic_host::Terminal>, ProviderError> {
        last_change_of_each(&mut request.env);
        let terminal = self.0.open(convert(&request)?)?;
        Ok(agentic_host::Terminal::into_object(TerminalSessionBridge(
            terminal,
        )))
    }
}

struct TerminalSessionBridge(Object<dyn bohio_api::Terminal>);

impl agentic_host::Terminal for TerminalSessionBridge {
    fn read(&self, dst: &mut [u8], wait_ms: u64) -> Result<i64, ProviderError> {
        self.0.read(dst, wait_ms)
    }

    fn write(&self, data: &[u8]) -> Result<u64, ProviderError> {
        self.0.write(data)
    }

    fn kill(&self) -> Result<host::TerminalExit, ProviderError> {
        convert(&self.0.kill()?)
    }

    fn exit(&self) -> Result<Option<host::TerminalExit>, ProviderError> {
        convert_some(self.0.exit()?.as_ref())
    }

    fn pid(&self) -> Result<Option<u64>, ProviderError> {
        self.0.pid()
    }

    fn resize(&self, cols: u16, rows: u16) -> Result<(), ProviderError> {
        self.0.resize(cols, rows)
    }

    fn signal(&self, name: &str) -> Result<host::Delivery, ProviderError> {
        convert(&self.0.signal(name)?)
    }
}

/// The three bridges over one Bohío source that is all three kinds, which the providers of this crate hold.
#[cfg(any(feature = "native", feature = "ssh"))]
#[derive(Clone)]
pub(crate) struct Kinds {
    pub(crate) exec: ExecBridge,
    pub(crate) files: FilesBridge,
    pub(crate) terminal: TerminalBridge,
}

#[cfg(any(feature = "native", feature = "ssh"))]
impl Kinds {
    pub(crate) fn of<S>(source: Arc<S>) -> Self
    where
        S: bohio_api::ExecSource + bohio_api::FilesSource + bohio_api::TerminalSource + 'static,
    {
        Self {
            exec: ExecBridge::new(Arc::clone(&source) as Arc<dyn bohio_api::ExecSource>),
            files: FilesBridge::new(Arc::clone(&source) as Arc<dyn bohio_api::FilesSource>),
            terminal: TerminalBridge::new(source as Arc<dyn bohio_api::TerminalSource>),
        }
    }
}

/// Writes the host kinds of a provider that holds [`Kinds`] in a field `kinds`.
#[cfg(any(feature = "native", feature = "ssh"))]
macro_rules! forward_kinds {
    ($provider:ty) => {
        impl ::agentic_host::ExecSource for $provider {
            fn describe(
                &self,
            ) -> Result<
                ::agentic_host::model::SourceInfo,
                ::agentic_host::guatiao::library::ProviderError,
            > {
                ::agentic_host::ExecSource::describe(&self.kinds.exec)
            }

            fn start(
                &self,
                request: ::agentic_host::model::ExecStart,
            ) -> Result<
                ::agentic_host::guatiao::library::Object<dyn ::agentic_host::Process>,
                ::agentic_host::guatiao::library::ProviderError,
            > {
                ::agentic_host::ExecSource::start(&self.kinds.exec, request)
            }
        }

        impl ::agentic_host::FilesSource for $provider {
            fn describe(
                &self,
            ) -> Result<
                ::agentic_host::model::SourceInfo,
                ::agentic_host::guatiao::library::ProviderError,
            > {
                ::agentic_host::FilesSource::describe(&self.kinds.files)
            }

            fn open_dir(
                &self,
                path: &str,
            ) -> Result<
                ::agentic_host::guatiao::library::Object<dyn ::agentic_host::Directory>,
                ::agentic_host::guatiao::library::ProviderError,
            > {
                ::agentic_host::FilesSource::open_dir(&self.kinds.files, path)
            }

            fn rename_across(
                &self,
                from_root: &str,
                from: &str,
                to_root: &str,
                to: &str,
                overwrite: bool,
            ) -> Result<(), ::agentic_host::guatiao::library::ProviderError> {
                ::agentic_host::FilesSource::rename_across(
                    &self.kinds.files,
                    from_root,
                    from,
                    to_root,
                    to,
                    overwrite,
                )
            }
        }

        impl ::agentic_host::TerminalSource for $provider {
            fn describe(
                &self,
            ) -> Result<
                ::agentic_host::model::SourceInfo,
                ::agentic_host::guatiao::library::ProviderError,
            > {
                ::agentic_host::TerminalSource::describe(&self.kinds.terminal)
            }

            fn open(
                &self,
                request: ::agentic_host::model::TerminalOpen,
            ) -> Result<
                ::agentic_host::guatiao::library::Object<dyn ::agentic_host::Terminal>,
                ::agentic_host::guatiao::library::ProviderError,
            > {
                ::agentic_host::TerminalSource::open(&self.kinds.terminal, request)
            }
        }
    };
}

#[cfg(any(feature = "native", feature = "ssh"))]
pub(crate) use forward_kinds;

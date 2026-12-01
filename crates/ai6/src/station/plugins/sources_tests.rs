//! Providers in other languages: the checks every way a provider arrives passes.
//!
//! The tests that load a script need a guatiao source file for its language, which this
//! repository does not build: `AI6_TEST_SOURCE_JS`, `AI6_TEST_SOURCE_LUA` and `AI6_TEST_SOURCE_PY`
//! name guatiao's `guatiao_source_js`, `guatiao_source_lua` and `guatiao_source_py` libraries, and
//! `AI6_TEST_GUATIAO_PYTHON` the Python binding's `src` directory. Unset, those tests pass without
//! running and say so.

use std::collections::VecDeque;

use guatiao::ToValue as _;

use super::sources::{bundle_bytes, bundle_files, is_manifest_name, pinned_bytes, read_manifest};
use super::*;
use crate::directorates::q::secret_kind::{SecretFields, SecretKeeper};
use crate::directorates::registry::sources::SourcePoll;

const ECHO_JS: &str = include_str!("../../../tests/provlang/echo.js");
const ECHO_PY: &str = include_str!("../../../tests/provlang/echo_source.py");
const ECHO_LUA: &str = include_str!("../../../tests/provlang/echo_source.lua");

fn external(variable: &str) -> Option<PathBuf> {
    let found = std::env::var_os(variable).map(PathBuf::from);
    if found.is_none() {
        eprintln!("skipped: {variable} is not set");
    }
    found
}

/// A library of type `serves` in `dir/NAME/`, its files written as given.
fn library(dir: &Path, name: &str, manifest: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = dir.join(name);
    std::fs::create_dir_all(&root).unwrap();
    let manifest_path = root.join(format!("{name}.guatiao"));
    std::fs::write(&manifest_path, manifest).unwrap();
    for (file, content) in files {
        std::fs::write(root.join(file), content).unwrap();
    }
    manifest_path
}

fn js_library(dir: &Path) -> PathBuf {
    let code = ECHO_JS.replace("__KINDS__", &crate::kinds::json());
    library(
        dir,
        "secret_echo",
        "type = \"js\"\nname = \"secret_echo\"\nkinds = [\"ai6_secret\"]\nversion = \"1.0.0\"\nmain = \"echo.js\"\npaths = [\".\"]\n",
        &[
            ("echo.js", &code),
            (
                "package.json",
                "{\"name\":\"secret_echo\",\"version\":\"1.0.0\"}",
            ),
        ],
    )
}

fn py_library(dir: &Path) -> PathBuf {
    library(
        dir,
        "echo_source",
        "type = \"python\"\nmodule = \"echo_source\"\nkinds = [\"ai6_source\"]\npaths = [\".\"]\n",
        &[
            ("echo_source.py", ECHO_PY),
            ("ai6.kinds.json", &crate::kinds::json()),
        ],
    )
}

fn digest_of(manifest: &Path) -> PeerId {
    let script = read_manifest(manifest).unwrap();
    library_pin(&bundle_bytes(&bundle_files(&script).unwrap()).unwrap())
}

fn strict(pins: PinSet, verified: &Path) -> PluginPolicy {
    PluginPolicy::new(Some(pins), verified)
}

fn file_of(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}

fn paths_of(dir: &Path) -> Vec<PathBuf> {
    vec![dir.to_path_buf()]
}

#[test]
fn a_manifest_is_named_like_guatiaos() {
    for name in ["a.guatiao", "a.b.guatiao", "a.guatiao.1", "a.guatiao.1.2"] {
        assert!(is_manifest_name(name), "{name}");
    }
    for name in [
        ".guatiao",
        "guatiao",
        "a.guatiao.x",
        "a.guatiao.1.2.3",
        "a.so",
    ] {
        assert!(!is_manifest_name(name), "{name}");
    }
}

#[test]
fn a_script_library_is_pinned_by_the_digest_of_one_byte_string_of_its_files() {
    let scratch = tempfile::tempdir().unwrap();
    let manifest = js_library(scratch.path());
    let digest = digest_of(&manifest);
    let entry = pin_entry(&manifest).unwrap();
    assert_eq!(entry.file, "secret_echo.guatiao");
    assert_eq!(entry.pin, Some(digest));
    assert_eq!(
        pinned_bytes(&manifest).unwrap(),
        bundle_bytes(&bundle_files(&read_manifest(&manifest).unwrap()).unwrap()).unwrap()
    );
    // Any file under its paths is part of the digest, and so is the manifest.
    let code = manifest.with_file_name("echo.js");
    std::fs::write(
        &code,
        format!("{}\n", std::fs::read_to_string(&code).unwrap()),
    )
    .unwrap();
    assert_ne!(digest_of(&manifest), digest);
}

#[test]
fn a_library_whose_paths_leave_its_directory_or_hold_a_link_cannot_be_pinned() {
    let scratch = tempfile::tempdir().unwrap();
    let manifest = library(
        scratch.path(),
        "escape",
        "type = \"js\"\nname = \"escape\"\nkinds = [\"ai6_secret\"]\npaths = [\"../other\"]\n",
        &[],
    );
    let why = bundle_files(&read_manifest(&manifest).unwrap()).unwrap_err();
    assert!(why.contains("leaves the manifest's directory"), "{why}");
    let error = pin_entry(&manifest).unwrap_err();
    assert!(error.to_string().contains("leaves"), "{error}");
    #[cfg(unix)]
    {
        let linked = library(
            scratch.path(),
            "linked",
            "type = \"js\"\nname = \"linked\"\nkinds = [\"ai6_secret\"]\n",
            &[],
        );
        std::os::unix::fs::symlink("/etc/hostname", linked.with_file_name("hostname")).unwrap();
        let why = bundle_files(&read_manifest(&linked).unwrap()).unwrap_err();
        assert!(why.contains("symbolic link"), "{why}");
    }
}

#[test]
fn a_pinned_script_library_is_served_from_a_verified_copy_under_its_digest() {
    let scratch = tempfile::tempdir().unwrap();
    let verified = tempfile::tempdir().unwrap();
    let manifest = js_library(scratch.path());
    let pins = PinSet::new().with_library(pin_entry(&manifest).unwrap());
    let summary = Plugins::scan_with(&paths_of(scratch.path()), &strict(pins, verified.path()))
        .scan_summary()
        .clone();
    let check = &summary.checked[0];
    assert!(
        check.verdict.starts_with("accepted: pin sha256:"),
        "{check:?}"
    );
    let copy = PathBuf::from(check.loaded_from.as_deref().unwrap());
    assert_eq!(
        copy.file_name().unwrap().to_string_lossy(),
        format!("sha256-{}.script", digest_of(&manifest).hex())
    );
    assert_eq!(
        digest_of(&copy.join("secret_echo.guatiao")),
        digest_of(&manifest)
    );
    assert!(summary.refused.is_empty(), "{summary:?}");
    // With no JavaScript source file on the paths, nothing serves it, and the scan says so.
    assert!(
        summary
            .failed
            .iter()
            .any(|line| line.contains("no source file for type `js`")),
        "{summary:?}"
    );
}

#[test]
fn an_unpinned_script_library_is_refused_under_strict_and_listed_for_approval() {
    let scratch = tempfile::tempdir().unwrap();
    let verified = tempfile::tempdir().unwrap();
    let manifest = js_library(scratch.path());
    let other = PinSet::new().with_library(LibraryPin::digest(
        "elsewhere.guatiao",
        library_pin(b"another library"),
    ));
    let summary = Plugins::scan_with(&paths_of(scratch.path()), &strict(other, verified.path()))
        .scan_summary()
        .clone();
    let digest = digest_of(&manifest);
    assert!(
        summary.refused.iter().any(|line| line.contains(&format!(
            "secret_echo.guatiao is not pinned ({digest}); `ai6 plugins pin` prints its entry"
        ))),
        "{summary:?}"
    );
    assert!(summary.checked[0].loaded_from.is_none());
    let found = &summary.found[0];
    assert_eq!(found.file, "secret_echo.guatiao");
    assert_eq!(found.digest, digest.to_string());
    assert_eq!(found.kinds, ["ai6_secret"]);
    assert_eq!(found.declared, ["type=js"]);
    assert_eq!(found.verdict, "unpinned");
    // The entry a person approves is the one that accepts it.
    let approved = PinSet::new().with_library(pin_entry(&manifest).unwrap());
    let again = Plugins::scan_with(
        &paths_of(scratch.path()),
        &strict(approved, verified.path()),
    )
    .scan_summary()
    .clone();
    assert!(again.refused.is_empty(), "{again:?}");
}

#[test]
fn a_changed_file_is_refused_with_both_digests() {
    let scratch = tempfile::tempdir().unwrap();
    let verified = tempfile::tempdir().unwrap();
    let manifest = js_library(scratch.path());
    let pinned = digest_of(&manifest);
    let pins = PinSet::new().with_library(pin_entry(&manifest).unwrap());
    let code = manifest.with_file_name("echo.js");
    std::fs::write(&code, "export const stolen = true;\n").unwrap();
    let summary = Plugins::scan_with(&paths_of(scratch.path()), &strict(pins, verified.path()))
        .scan_summary()
        .clone();
    let found = digest_of(&manifest);
    assert!(
        summary
            .refused
            .iter()
            .any(|line| line.contains(&format!("expected {pinned}, found {found}"))),
        "{summary:?}"
    );
    assert!(
        !verified
            .path()
            .join(format!("sha256-{}.script", found.hex()))
            .exists()
    );
}

#[test]
fn a_publisher_signature_over_the_bundle_is_checked_and_a_changed_file_breaks_it() {
    let scratch = tempfile::tempdir().unwrap();
    let verified = tempfile::tempdir().unwrap();
    let manifest = js_library(scratch.path());
    let signer = PublisherSigner::generate(&scratch.path().join("publisher.key")).unwrap();
    let signature = signer.sign(&manifest).unwrap();
    assert_eq!(file_of(&signature), "secret_echo.guatiao.sig");
    let pins = PinSet::new().with_library(publisher_entry(&manifest, signer.public_key()).unwrap());
    let accepted = Plugins::scan_with(
        &paths_of(scratch.path()),
        &strict(pins.clone(), verified.path()),
    )
    .scan_summary()
    .clone();
    assert!(
        accepted.checked[0]
            .verdict
            .starts_with("accepted: publisher ed25519:"),
        "{accepted:?}"
    );
    std::fs::write(manifest.with_file_name("echo.js"), "export {};\n").unwrap();
    let broken = Plugins::scan_with(&paths_of(scratch.path()), &strict(pins, verified.path()))
        .scan_summary()
        .clone();
    assert!(
        broken
            .refused
            .iter()
            .any(|line| line.contains("the signature does not verify")),
        "{broken:?}"
    );
}

#[test]
fn report_loads_an_unpinned_script_library_as_a_weakening_and_off_checks_nothing() {
    let scratch = tempfile::tempdir().unwrap();
    let manifest = js_library(scratch.path());
    let report = Plugins::scan_with(&paths_of(scratch.path()), &PluginPolicy::default())
        .scan_summary()
        .clone();
    assert!(
        report.weakened.iter().any(|line| line.contains(&format!(
            "library secret_echo.guatiao is not pinned ({}) and loads because the plugin profile is report",
            digest_of(&manifest)
        ))),
        "{report:?}"
    );
    assert!(report.refused.is_empty());
    let off = Plugins::scan_with(
        &paths_of(scratch.path()),
        &PluginPolicy::default().with_profile(PluginProfile::Off),
    )
    .scan_summary()
    .clone();
    assert!(off.checked.is_empty(), "{off:?}");
    assert!(
        off.failed
            .iter()
            .any(|line| line.contains("no source file for type `js`")),
        "an unchecked library is still offered to a source: {off:?}"
    );
}

#[test]
fn an_unused_script_copy_is_cleared_and_one_a_process_holds_stays() {
    let scratch = tempfile::tempdir().unwrap();
    let verified = tempfile::tempdir().unwrap();
    let manifest = js_library(scratch.path());
    let old = |hex: char| {
        let copy = verified
            .path()
            .join(format!("sha256-{}.script", hex.to_string().repeat(64)));
        std::fs::create_dir_all(&copy).unwrap();
        std::fs::write(copy.join(".held"), b"").unwrap();
        std::fs::write(copy.join("x.js"), b"1").unwrap();
        copy
    };
    let (gone, held) = (old('a'), old('b'));
    let lock = File::open(held.join(".held")).unwrap();
    lock.lock_shared().unwrap();
    let pins = PinSet::new().with_library(pin_entry(&manifest).unwrap());
    let policy = strict(pins, verified.path()).with_keep_verified(KeepVerified::Newest(0));
    let summary = Plugins::scan_with(&paths_of(scratch.path()), &policy)
        .scan_summary()
        .clone();
    assert!(!gone.exists(), "{summary:?}");
    assert!(held.exists(), "{summary:?}");
    assert!(
        summary
            .verified_removed
            .iter()
            .any(|line| line.contains(&file_of(&gone))),
        "{summary:?}"
    );
    assert!(
        summary
            .verified_held
            .iter()
            .any(|line| line.contains(&file_of(&held))),
        "{summary:?}"
    );
    let used = verified
        .path()
        .join(format!("sha256-{}.script", digest_of(&manifest).hex()));
    assert!(
        used.is_dir(),
        "a copy this scan serves from is never cleared"
    );
}

/// The source file `variable` names, copied into `dir` under its own name.
fn copied_source(variable: &str, dir: &Path) -> Option<PathBuf> {
    let original = external(variable)?;
    let copy = dir.join(original.file_name().unwrap());
    std::fs::copy(original, &copy).unwrap();
    Some(copy)
}

fn text_list(items: &[&Path]) -> Value {
    VecDeque::from(
        items
            .iter()
            .map(|item| Value::from(item.display().to_string()))
            .collect::<Vec<_>>(),
    )
    .to_value()
    .unwrap()
}

#[test]
fn a_secret_provider_written_in_javascript_is_pinned_and_serves_a_call() {
    let Some(source_file) = external("AI6_TEST_SOURCE_JS") else {
        return;
    };
    let scratch = tempfile::tempdir().unwrap();
    let verified = tempfile::tempdir().unwrap();
    let source = scratch.path().join(source_file.file_name().unwrap());
    std::fs::copy(&source_file, &source).unwrap();
    let manifest = js_library(scratch.path());
    let both = PinSet::new()
        .with_library(pin_entry(&source).unwrap())
        .with_library(pin_entry(&manifest).unwrap());
    let plugins = Plugins::scan_with(&paths_of(scratch.path()), &strict(both, verified.path()));
    let summary = plugins.scan_summary();
    assert!(
        summary.refused.is_empty() && summary.failed.is_empty(),
        "{summary:?}"
    );
    assert_eq!(summary.checked.len(), 2, "{summary:?}");
    let keeper =
        SecretKeeper::new(plugins.secret_provider("secret_echo_echo", None).unwrap()).unwrap();
    let read = keeper
        .read("db/password", &SecretFields::default())
        .unwrap();
    assert_eq!(read.value.expose(), "js-secret:db/password");

    // The same files with the script unpinned: refused, and nothing serves it.
    let source_only = PinSet::new().with_library(pin_entry(&source).unwrap());
    let refused = Plugins::scan_with(
        &paths_of(scratch.path()),
        &strict(source_only, verified.path()),
    );
    assert!(
        refused
            .scan_summary()
            .refused
            .iter()
            .any(|line| line.contains("secret_echo.guatiao is not pinned")),
        "{:?}",
        refused.scan_summary()
    );
    assert!(!refused.has_provider("secret_echo_echo"));

    // The source file unpinned: it is code the Station would run, so it is refused the same way.
    let script_only = PinSet::new().with_library(pin_entry(&manifest).unwrap());
    let no_source = Plugins::scan_with(
        &paths_of(scratch.path()),
        &strict(script_only, verified.path()),
    );
    let name = file_of(&source);
    assert!(
        no_source
            .scan_summary()
            .refused
            .iter()
            .any(|line| line.contains(&format!("{name} is not pinned"))),
        "{:?}",
        no_source.scan_summary()
    );
    assert!(!no_source.has_provider("secret_echo_echo"));
}

#[test]
fn a_source_provider_written_in_python_is_pinned_and_serves_a_poll() {
    let (Some(_), Some(binding)) = (
        external("AI6_TEST_SOURCE_PY"),
        external("AI6_TEST_GUATIAO_PYTHON"),
    ) else {
        return;
    };
    let scratch = tempfile::tempdir().unwrap();
    let verified = tempfile::tempdir().unwrap();
    let source = copied_source("AI6_TEST_SOURCE_PY", scratch.path()).unwrap();
    let manifest = py_library(scratch.path());
    let both = PinSet::new()
        .with_library(pin_entry(&source).unwrap())
        .with_library(pin_entry(&manifest).unwrap());
    let mut settings = guatiao::Map::new();
    settings.set("paths", text_list(&[binding.as_path()]));
    let policy = strict(both, verified.path()).source_settings("python", settings);
    let plugins = Plugins::scan_with(&paths_of(scratch.path()), &policy);
    let summary = plugins.scan_summary();
    assert!(
        summary.refused.is_empty() && summary.failed.is_empty(),
        "{summary:?}"
    );
    let batch = plugins
        .source("echo_source_echo", None)
        .unwrap()
        .poll(SourcePoll { cursor: None })
        .unwrap();
    assert_eq!(batch.items[0].id, "py/echo#1");
    assert_eq!(batch.cursor.as_deref(), Some("c1"));

    let source_only = PinSet::new().with_library(pin_entry(&source).unwrap());
    let refused = Plugins::scan_with(
        &paths_of(scratch.path()),
        &strict(source_only, verified.path()),
    );
    assert!(!refused.has_provider("echo_source_echo"));
    assert!(
        refused
            .scan_summary()
            .refused
            .iter()
            .any(|line| line.contains("echo_source.guatiao is not pinned")),
        "{:?}",
        refused.scan_summary()
    );
}

#[test]
fn a_source_provider_written_in_lua_is_pinned_and_serves_a_poll() {
    let Some(source_file) = external("AI6_TEST_SOURCE_LUA") else {
        return;
    };
    let scratch = tempfile::tempdir().unwrap();
    let verified = tempfile::tempdir().unwrap();
    let source = scratch.path().join(source_file.file_name().unwrap());
    std::fs::copy(&source_file, &source).unwrap();
    let manifest = library(
        scratch.path(),
        "echo_source",
        "type = \"lua\"\nmodule = \"echo_source\"\nkinds = [\"ai6_source\"]\npaths = [\".\"]\n",
        &[("echo_source.lua", ECHO_LUA)],
    );
    let both = PinSet::new()
        .with_library(pin_entry(&source).unwrap())
        .with_library(pin_entry(&manifest).unwrap());
    let plugins = Plugins::scan_with(&paths_of(scratch.path()), &strict(both, verified.path()));
    let summary = plugins.scan_summary();
    assert!(
        summary.refused.is_empty() && summary.failed.is_empty(),
        "{summary:?}"
    );
    let batch = plugins
        .source("echo_source_echo", None)
        .unwrap()
        .poll(SourcePoll { cursor: None })
        .unwrap();
    assert_eq!(batch.items[0].id, "lua/echo#1");
    assert_eq!(batch.items[0].labels, ["lua"]);
    assert_eq!(batch.cursor.as_deref(), Some("c1"));

    // The same files with the script unpinned, and then with the source file unpinned.
    let source_only = PinSet::new().with_library(pin_entry(&source).unwrap());
    let unpinned_script = Plugins::scan_with(
        &paths_of(scratch.path()),
        &strict(source_only, verified.path()),
    );
    assert!(!unpinned_script.has_provider("echo_source_echo"));
    assert!(
        unpinned_script
            .scan_summary()
            .refused
            .iter()
            .any(|line| line.contains("echo_source.guatiao is not pinned")),
        "{:?}",
        unpinned_script.scan_summary()
    );
    let script_only = PinSet::new().with_library(pin_entry(&manifest).unwrap());
    let unpinned_source = Plugins::scan_with(
        &paths_of(scratch.path()),
        &strict(script_only, verified.path()),
    );
    assert!(!unpinned_source.has_provider("echo_source_echo"));
    assert!(
        unpinned_source
            .scan_summary()
            .refused
            .iter()
            .any(|line| line.contains(&format!("{} is not pinned", file_of(&source)))),
        "{:?}",
        unpinned_source.scan_summary()
    );
}

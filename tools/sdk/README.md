# Every SDK a build needs

`sdk.lock` says what a build of AI6 needs, at which exact version, and how to verify it.
`bootstrap.sh` and `bootstrap.ps1` install it under one directory, so a clean machine reaches a
working build with one command and no machine-local path.

## On a clean machine

`git` is the one thing to have first, and `curl` on Linux and macOS. A plain clone also downloads
the `deps` branch (about 175 MiB), so clone `main` alone:

```sh
git clone --branch main --single-branch https://github.com/jose-pr/ai6
cd ai6
sh tools/sdk/bootstrap.sh            # or: pwsh -File tools/sdk/bootstrap.ps1
. ~/.ai6-sdk/env.sh                  # or: . ~/.ai6-sdk/env.ps1
```

Then the commands in [`AGENTS.md`](../../AGENTS.md) and
[`clients/outer-office/README.md`](../../clients/outer-office/README.md) work as written.

Everything goes under the prefix, by version. Nothing changes the shell profile, `PATH` or the
system, and nothing elevates; remove the prefix and it is gone, apart from the settings Flutter
and Dart keep in the home directory on their first run. `env.sh` and `env.ps1` set `RUSTUP_HOME`,
`CARGO_HOME`, `FLUTTER_ROOT`, `PUB_CACHE`, `FLUTTER_WINDOWING` and `PATH`, for the shell that
sources them. `FLUTTER_WINDOWING` does what `flutter config --enable-windowing` would, without
writing to the settings every other Flutter on the machine shares.

## Paths in a `.env`

Each machine's paths and switches live in one file at the repository root, which the SDK tools read,
so no shell has to export them first. Copy [`.env.example`](../../.env.example) to `.env`; git
ignores `.env` and keeps only the example.

- One `KEY=VALUE` per line, `#` for a comment line, no trailing comments. A value may be in single
  quotes (taken as written) or double quotes.
- `${NAME}` is replaced by that variable of the environment (`${HOME}`, or `${USERPROFILE}` on
  Windows); nothing else is expanded, and nothing is run. `~` is not expanded.
- A variable the environment already holds wins over the file, and an empty one counts as unset.
- The keys are `AI6_SDK_HOME`, `AI6_SDK_DEPS`, `AI6_SDK_DEPS_URL`, `AI6_SDK_FLUTTER_URL`,
  `AI6_SDK_CRATES_URL` and `AI6_OFFLINE`. Any other key is ignored with one warning that names it
  and never prints its value, so a secret put there by mistake stays out of logs.
- `bootstrap.sh`, `bootstrap.ps1`, `crates.py` and `check_lock.py` read it by the same rules
  (`dotenv_vectors.txt` holds the cases, and `test_dotenv.py` runs all three readers on them).
  `bootstrap --dotenv FILE` reads another file, and `--print-dotenv` prints what the file and the
  environment settle on.

## Flags

The same on both scripts:

| Flag | Effect | Default |
| --- | --- | --- |
| `--groups a,b` | Which groups of `sdk.lock` to install | `core,app` |
| `--prefix DIR` | Where everything goes | `AI6_SDK_HOME` (environment or `.env`), or `~/.ai6-sdk` |
| `--check` | Report each item and what it would fetch, changing nothing; exit 1 if anything is missing | |
| `--print-system` | Print the commands that install the `system` group, for this machine | |

| Group | What |
| --- | --- |
| `core` | rustup, the locked stable and minimum Rust with clippy, rustfmt and the wasm target; on Windows ARM64, clang if none is found |
| `offline` | Points `CARGO_HOME` at the `deps` checkout's `crates/` (see below); `app` includes it, and it can be run alone to redo it |
| `app` | Flutter at the locked commit and its engine for this host and the web, and the `deps` branch at the locked commit: its `pub/` (copied, since pub writes to its cache), `cdn/` and `crates/`. `AI6_SDK_DEPS` names that checkout |
| `api` | The nightly and `cargo-public-api` of the public API snapshots; the install compiles it |
| `docs` | A virtual environment with the documentation tooling, from a `python3` already here |
| `test` | Node, for the live ACP adapter check. PostgreSQL's image is reported with its digest and left to your container engine |

Running it again does nothing when the versions match.

## What is trusted, and where it comes from

| Thing | Where it comes from | Verified by |
| --- | --- | --- |
| `sdk.lock` | this repository | it is the root of trust |
| Pub cache, CDN files | the `deps` branch, at the commit the lock names | that commit; `pubspec.lock` hashes; `tool/cdn_files.json` |
| Flutter | its git repository | the commit in the lock; the version and engine hash it reports |
| `rustup-init` | static.rust-lang.org | SHA-256 in the lock |
| Rust toolchains | static.rust-lang.org, through rustup | rustup checks each component against its channel manifest |
| Crates | crates.io and pinned git revisions, or the `deps` branch's `crates/` (below) | `Cargo.lock`'s checksums and revisions; the files each vendored package lists in its `.cargo-checksum.json` |
| LLVM on Windows ARM64, Node | upstream | SHA-256 in the lock |
| MSVC, Windows SDK, Xcode, Linux dev packages | the vendor or distribution | a presence check; `--print-system` prints the install command |

Flutter's engine downloads carry no checksum of their own: `flutter` fetches them from
storage.googleapis.com, or `FLUTTER_STORAGE_BASE_URL`, unverified.

A download goes to a new empty directory and is checked before anything unpacks it. A mismatch
stops with both hashes and keeps nothing, and so does a kept archive that no longer matches.

`AI6_SDK_DEPS_URL` and `AI6_SDK_FLUTTER_URL` point at a mirror of the two git repositories. The
commits still have to match. `AI6_SDK_CRATES_URL` does that for `crates.py`'s downloads, as a
template with `{name}` and `{version}`; each file still has to match `Cargo.lock`.

## Building with no network

The `deps` branch's `crates/` is a cargo vendor directory: every package `Cargo.lock` names for every
target, from crates.io and from each pinned git commit, as a directory `<name>-<version>/` of
unpacked source with a `.cargo-checksum.json`. It holds no archive. Tests, examples, benchmarks and
fixtures are left out, as is any file that is not text or an image (archives, executables, keys,
wasm, object files, binary tables). A binary a build reads is rewritten as text: an
`include_bytes!` of it becomes an array literal, and `ring`'s prebuilt objects become hex that its
`build.rs` decodes; one that only tests read, or that only another byte order reads, is dropped.
The `windows_*_msvc` crates' import libraries (`lib/*.lib`) are kept the same way, as `lib/<name>.lib.hex`;
their `build.rs` decodes them into `OUT_DIR` and links from there, so an offline MSVC build needs no binary in git.
`refresh` makes the same tree every time. `crates.py`, which needs
Python 3.11.4 or later, works on a checkout of that branch. Installing the SDKs needs the network once;
the build after this does not, and nothing else has to be run for it:

```sh
sh tools/sdk/bootstrap.sh; . ~/.ai6-sdk/env.sh
cargo build --locked -p ai6 --features ai6/cli
```

The bootstrap's `app` group ends by running `crates.py offline`, which writes the source replacement
into the `config.toml` of the `CARGO_HOME` that `env.sh` and `env.ps1` export. Every cargo of a shell
that sourced one then builds from the mirror, and no file of the repository names a machine path.
`AI6_OFFLINE` (environment or `.env`) says what it does:

| `AI6_OFFLINE` | Meaning |
| --- | --- |
| `auto` (default) | Offline when the mirror covers `Cargo.lock`. Otherwise it removes a replacement it wrote earlier, writes none, and prints one line naming what is missing and what to run: cargo then uses the network, and says so rather than failing |
| `on` | The same, but a mirror that does not cover `Cargo.lock`, or no Python 3.11.4 to check it, stops the bootstrap with an error |
| `off` | No replacement; cargo uses the network. A replacement written earlier is removed |

The mirror goes stale when a branch changes `Cargo.lock` without a refreshed `deps` commit, or
after `sdk.lock` moves to a new one. Then cargo's own offline error names the package: run the
bootstrap again (`sh tools/sdk/bootstrap.sh --groups offline` redoes just this step and
`--check` reports it), or set `AI6_OFFLINE=off` to build online. `crates.py offline` never
replaces a `config.toml` it did not write.

`crates.py use` is the by-hand route, for a `CARGO_HOME` of your own or a worktree:

```sh
python3 tools/sdk/crates.py use "$AI6_SDK_DEPS"
# prints the CARGO_HOME to set, then:
cargo build --locked -p ai6 --features ai6/cli
```

The app's packages are offline too, from `PUB_CACHE`, which `env.sh` points at the mirror's copy.
Pub has no environment switch for it, and a command's own `pub get` passes no `--offline`, so run
one yourself first: `flutter pub get --offline --enforce-lockfile` in `clients/outer-office`. Its
output is newer than `pubspec.yaml`, so the `flutter build`, `test` and `run` that follow skip their own
`pub get`. With `AI6_OFFLINE=off`, run a plain `flutter pub get`.

| Command | Does |
| --- | --- |
| `crates.py use [DEPS_DIR] [--out DIR] [--repo-config]` | Checks `crates/`, writes a cargo config outside the repository that replaces crates.io and each git source by `crates/`, and prints how to use it. Nothing is unpacked. `--repo-config` also writes this checkout's `.cargo/config.toml` |
| `crates.py check [DEPS_DIR]` | Fails, naming what is missing, changed or stale |
| `crates.py sync [DEPS_DIR]` | Makes `crates/` match `Cargo.lock`: fetches what is missing or changed, checks each `.crate` against the lock's checksum before unpacking it, removes what is gone |
| `crates.py refresh [DEPS_DIR]` | `sync`, then a commit there, `DEPS_REF` in its Dockerfiles, and `app deps` in `sdk.lock` in a commit here |

`DEPS_DIR` defaults to `AI6_SDK_DEPS`.

A package taken from a git commit keeps its files with its inherited workspace settings written
into its manifest, since a directory source reads each package alone; its `.cargo-checksum.json` has
`"package": null`, as `cargo vendor` writes it. A registry package's `package` is the lock's
checksum, and its `files` list every file kept with its SHA-256, which cargo checks as it builds.

## Changing a pin

Run `python3 tools/sdk/check_lock.py` afterwards (`--online` also compares each download's hash
with what upstream publishes; `--deps-ref` says where to read the build containers' defaults). It
fails on any archive, compressed data, pack file, executable, key file, wasm, object file or other
binary in the `deps` commit, found by leading bytes the way the repository scanner finds them
(but Flutter's CanvasKit wasm, `crates.ALLOWED_WASM`, which offline web builds need), and on any path below a
`.git`. It
also fails on a package `clients/outer-office/pubspec.lock` names that the `deps` commit's `pub/`
lacks, so a new dependency cannot land ahead of a refreshed branch.

- **Rust stable**: the newest tested on merge. The lock is for repeatable builds; CI keeps legs on
  floating stable, so a new compiler is still noticed.
- **Flutter**: one change. Refresh the `deps` branch for the new engine, then update the lock
  (`flutter`, `flutter-version`, `flutter-engine`, `dart`, `deps`), `tool/cdn_files.json` and the
  defaults of the `deps` branch's Dockerfiles together. `check_lock.py` wants the lock's engine
  among the list's `engine_revisions`; other engines it lists are allowed.
- **`pubspec.lock`**: refresh `pub/` on the `deps` branch (its README says how) and update `deps`.
- **`Cargo.lock`**: `python3 tools/sdk/crates.py refresh DEPS_DIR`, with `DEPS_DIR` a worktree on the
  `deps` branch, then push that branch first, without rebasing it. `check_lock.py` fails when the
  `deps` commit the lock names does not cover `Cargo.lock`.
- **Downloads**: copy the hash from upstream's own checksum file, never from your download.
- **Docs tooling**: `docs-requirements.txt` holds every package with every published file's hash;
  the lock repeats the three top-level versions.

The build containers, for when installing on the machine is not what you want, are on the `deps`
branch in `containers/`, with instructions.

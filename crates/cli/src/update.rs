//! Keeps an installed board on the latest release.
//!
//! An installed `clabby board` is two processes. The first one only waits: it runs the board as its
//! child, and runs it again whenever that ends with [`RESTART`]. So the pane never loses its
//! program, and a version that can't start is undone by one that can. The board looks for releases,
//! verifies them and puts them in place ([`Updates`]).
//!
//! What the two tell each other ([`RESTART`], [`BOARD`] and the started file) must stay the same,
//! because the first process can be many versions older than the board.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fmt::{self, Display, Formatter};
use std::fs::{self, File, OpenOptions};
use std::future::Future;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{bail, ensure, Context, Result};
use ratatui::crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use serde::Deserialize;
use sigstore_verify::crypto::{sha256, sha256_reader};
use sigstore_verify::trust_root::{reqwest, TrustedRoot, TufConfig};
use sigstore_verify::types::{Bundle, Sha256Hash};
use sigstore_verify::{IdentityMatcher, VerificationPolicy};

const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
const BRANCH: &str = "refs/heads/trunk";
const ISSUER: &str = "https://token.actions.githubusercontent.com";
const ASSET: &str = if cfg!(windows) {
    "clabby-windows-x64.exe"
} else if cfg!(target_os = "macos") {
    "clabby-macos-arm64"
} else {
    "clabby-linux-x64"
};

/// The board ends with this code to be run again.
pub const RESTART: i32 = 75;
/// Tells the board how it was opened, `opened`, `updated` or `failed`, and the ID of the process
/// that waits for it, such as `updated 123`.
const BOARD: &str = "CLABBY_BOARD";
/// How long a new version has to run before it counts as started.
pub const STARTED: Duration = Duration::from_secs(5);
/// How long it may take to get there.
pub const START_LIMIT: Duration = Duration::from_secs(60);
/// How long an installed program may take to say its version. The board waits for it.
const ANSWER_LIMIT: Duration = Duration::from_secs(10);

/// The path this program was started from. Asked for at the start, because Linux names another
/// one after an update.
pub fn program() -> Result<&'static Path> {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    if let Some(program) = PROGRAM.get() {
        return Ok(program);
    }
    let program = std::env::current_exe().context("finding the path of Clabby")?;
    Ok(PROGRAM.get_or_init(|| program))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(u64, u64, u64);

impl Version {
    fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.').map(|part| part.parse().ok());
        let version = Version(parts.next()??, parts.next()??, parts.next()??);
        // Also refuses other spellings, such as `+1` or `01`.
        (version.to_string() == text).then_some(version)
    }

    /// From what the program says about itself. A build from source is no release.
    fn of_release(text: &str) -> Option<Self> {
        let (version, build) = text.split_once(' ')?;
        Version::parse(version).filter(|_| build != "(source)")
    }

    /// Everything before 1.0 leads up to 1.0.
    fn major(self) -> u64 {
        self.0.max(1)
    }

    /// Whether a board of the `running` version may update to this one by itself.
    fn follows(self, running: Version) -> bool {
        self > running && self.major() == running.major()
    }
}

impl Display for Version {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// The version of this program, unless it was built from source.
pub fn release() -> Option<Version> {
    Version::of_release(clabby::VERSION)
}

/// What to say about a major version that the operator has to install.
pub fn newer_major(version: impl Display) -> String {
    let page = REPOSITORY.trim_start_matches("https://");
    format!("Clabby {version} is out. To install it: {page}")
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum How {
    Normally,
    /// After an update.
    Updated,
    /// Again, because the new version did not start.
    Failed,
}

/// How the waiting process opened this board.
#[derive(Debug, Clone, PartialEq)]
pub struct Opened {
    pub how: How,
    /// The ID of that process, which stays the same until the operator closes the board.
    pub waiting: String,
}

impl Opened {
    /// Removed, so that nothing this program runs mistakes itself for a board.
    pub fn take() -> Option<Self> {
        let value = std::env::var(BOARD).ok()?;
        std::env::remove_var(BOARD);
        let (how, waiting) = value.split_once(' ')?;
        Some(Opened {
            how: match how {
                "updated" => How::Updated,
                "failed" => How::Failed,
                _ => How::Normally,
            },
            waiting: waiting.to_owned(),
        })
    }
}

/// What a look at the releases found.
pub struct Found {
    /// A newer major version, which the operator has to install.
    pub major: Option<Version>,
    /// The build to install, if any, or why it can't be installed.
    pub build: Result<Option<Vec<u8>>>,
}

/// Why a release can't be installed, as opposed to not being reachable.
#[derive(Debug)]
struct Rejected(String);

impl Display for Rejected {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Rejected {}

/// Where releases come from, and who has to vouch for them.
#[derive(Clone)]
struct Source {
    list: String,
    downloads: String,
    trust: Trust,
}

#[derive(Clone)]
enum Trust {
    Sigstore,
    #[cfg(test)]
    Root(Box<TrustedRoot>),
    /// Vouches for anything as a build of this commit.
    #[cfg(test)]
    Anything(String),
}

pub struct Updates {
    pub(crate) program: PathBuf,
    version: Version,
    source: Source,
    opened: Opened,
    /// Fails if the project can't be opened again, which is no reason to give up a new version.
    pub(crate) reopens: Box<dyn Fn() -> Result<()>>,
    /// The program's file when it was last looked at. It changes when another board of the same
    /// install, or the operator, updates it.
    seen: Option<Stamp>,
    /// A verified build of a newer version. It waits for a moment when a restart disturbs nothing.
    pub build: Option<Vec<u8>>,
}

type Stamp = (u64, SystemTime);

fn stamp(program: &Path) -> Option<Stamp> {
    let file = fs::metadata(program).ok()?;
    Some((file.len(), file.modified().ok()?))
}

impl Updates {
    /// Nothing for a board that was built from source.
    pub fn new(opened: Option<Opened>, reopens: impl Fn() -> Result<()> + 'static) -> Option<Self> {
        let api = REPOSITORY.replace("https://github.com/", "https://api.github.com/repos/");
        let source = Source {
            list: format!("{api}/releases?per_page=100"),
            downloads: format!("{REPOSITORY}/releases/download"),
            trust: Trust::Sigstore,
        };
        let updates = Self::of(program().ok()?, release()?, opened?, source);
        Some(Updates {
            reopens: Box::new(reopens),
            ..updates
        })
    }

    fn of(program: &Path, version: Version, opened: Opened, source: Source) -> Self {
        Updates {
            program: program.to_owned(),
            version,
            source,
            opened,
            reopens: Box::new(|| Ok(())),
            seen: stamp(program),
            build: None,
        }
    }

    pub fn opened(&self) -> &Opened {
        &self.opened
    }

    pub fn updated(&self) -> String {
        format!("Updated to {}", self.version)
    }

    pub fn went_back(&self) -> String {
        format!("Update failed, so {} is back", self.version)
    }

    /// Tell the waiting process that this version works.
    pub fn started(&self) -> Result<()> {
        if self.opened.how != How::Normally {
            File::create_new(started_file(&self.program, &self.opened.waiting))?;
        }
        Ok(())
    }

    /// Look for a newer release and download it, beside everything else. An error means that the
    /// releases could not be read, such as while offline.
    pub fn check(&self) -> impl Future<Output = Result<Found>> + use<> {
        let (source, program) = (self.source.clone(), self.program.clone());
        let version = self.version;
        async move { tokio::spawn(async move { source.look(version, &program).await }).await? }
    }

    /// Put the downloaded build in place, unless there is a newer one by now. Returns whether the
    /// board has to restart.
    pub fn install(&mut self) -> Result<bool> {
        let now = stamp(&self.program);
        if self.build.is_none() && now == self.seen {
            return Ok(false);
        }
        (self.reopens)().context("opening the project again")?;
        // Before the lock, because a broken program may hang, and others have to replace it then.
        let installed = version_of(&self.program);
        let lock = Lock::take(&self.program)?;
        if stamp(&self.program) != now {
            return Ok(false); // look at the new one next time
        }
        let build = self.build.take();
        let changed = self.seen != now;
        self.seen = now;
        if changed && installed.is_none() {
            return Ok(false); // it may be newer than the build
        }
        if installed.is_some_and(|there| there > self.version) {
            // Not a major version that the operator installed. It may need them first.
            let follows = installed.is_some_and(|there| there.follows(self.version));
            return Ok(follows && lock.failed != digest(&self.program)?);
        }
        let new = build.filter(|build| sha256(build).to_hex() != lock.failed);
        let Some(build) = new else {
            return Ok(false);
        };
        replace(&self.program, &mut build.as_slice())?;
        Ok(true)
    }
}

fn version_of(program: &Path) -> Option<Version> {
    let mut asked = Command::new(program);
    let asked = asked.arg("--version").stdin(Stdio::null());
    let mut asked = asked.stdout(Stdio::piped()).spawn().ok()?;
    if !starts(&mut asked, || false, ANSWER_LIMIT) {
        let _ = asked.kill();
    }
    let text = String::from_utf8(asked.wait_with_output().ok()?.stdout).ok()?;
    Version::of_release(text.trim().strip_prefix("clabby ")?)
}

fn digest(program: &Path) -> Result<String> {
    Ok(sha256_reader(File::open(program)?)?.to_hex())
}

#[derive(Deserialize)]
struct Listed {
    tag_name: String,
    draft: bool,
    prerelease: bool,
}

/// `release.json`
#[derive(Deserialize)]
struct Manifest {
    version: String,
    commit: String,
    sha256: HashMap<String, String>,
}

impl Source {
    async fn look(&self, running: Version, program: &Path) -> Result<Found> {
        // First, because without write access a download would be for nothing.
        let failed = Lock::take(program)?.failed;
        let client = reqwest::Client::builder()
            .user_agent("clabby")
            .connect_timeout(Duration::from_secs(30))
            .read_timeout(Duration::from_secs(60))
            .build()?;
        let listed = client.get(&self.list).send().await?.error_for_status()?;
        let listed: Vec<Listed> = serde_json::from_slice(&listed.bytes().await?)?;
        let versions = listed
            .iter()
            .filter(|release| !release.draft && !release.prerelease)
            .filter_map(|release| Version::parse(release.tag_name.strip_prefix('v')?));
        let versions: Vec<_> = versions.collect();
        let newest = versions.iter().copied().max();
        let major = newest.filter(|v| v.major() > running.major());
        let next = versions.into_iter().filter(|v| v.follows(running)).max();
        let build = match next {
            Some(next) => match self.fetch(&client, next, &failed).await {
                Ok(build) => Ok(build),
                Err(e) if e.is::<Rejected>() => Err(e),
                Err(e) => return Err(e),
            },
            None => Ok(None),
        };
        Ok(Found { major, build })
    }

    /// Nothing if this build did not start before.
    async fn fetch(
        &self,
        client: &reqwest::Client,
        version: Version,
        failed: &str,
    ) -> Result<Option<Vec<u8>>> {
        let reject = |why: &str| Rejected(format!("Clabby {version} was not installed: {why}"));
        let get = async |name: &str| -> Result<Vec<u8>> {
            let url = format!("{}/v{version}/{name}", self.downloads);
            let answer = client.get(url).send().await?;
            if answer.status() == reqwest::StatusCode::NOT_FOUND {
                bail!(reject(&format!("its {name} is missing")));
            }
            Ok(answer.error_for_status()?.bytes().await?.into())
        };
        let manifest = get("release.json").await?;
        let proof = get("provenance.jsonl").await?;
        let root = self.trust.root().await?;
        let prove = |file: &[u8]| {
            let commit = self.trust.prove(root.as_ref(), &proof, sha256(file));
            commit.map_err(|e| reject(&format!("its proof of origin is not valid ({e:#})")))
        };
        let commit = prove(&manifest)?;
        let manifest: Manifest = serde_json::from_slice(&manifest)
            .map_err(|e| reject(&format!("its release.json is not valid ({e})")))?;
        if manifest.version != version.to_string() || manifest.commit != commit {
            let other = format!("{} ({})", manifest.version, manifest.commit);
            bail!(reject(&format!("it is another release, {other}")));
        }
        let Some(expected) = manifest.sha256.get(ASSET) else {
            bail!(reject(&format!("it has no {ASSET}")));
        };
        if expected == failed {
            return Ok(None); // the operator knows
        }
        let bytes = get(ASSET).await?;
        if sha256(&bytes).to_hex() != *expected {
            bail!(reject("its checksum is wrong"));
        }
        if prove(&bytes)? != commit {
            bail!(reject("its build is from another commit"));
        }
        Ok(Some(bytes))
    }
}

impl Trust {
    /// The current keys of Sigstore, which signs for GitHub. Built in ones would stop working
    /// when they are replaced.
    async fn root(&self) -> Result<Option<TrustedRoot>> {
        match self {
            Trust::Sigstore => {
                let keys = TrustedRoot::from_tuf(TufConfig::production().without_cache());
                Ok(Some(keys.await.context("reading Sigstore's keys")?))
            }
            #[cfg(test)]
            Trust::Root(root) => Ok(Some(*root.clone())),
            #[cfg(test)]
            Trust::Anything(_) => Ok(None),
        }
    }

    /// The commit that a file was built from, if the release workflow on trunk built it.
    fn prove(&self, root: Option<&TrustedRoot>, proof: &[u8], file: Sha256Hash) -> Result<String> {
        #[cfg(test)]
        if let Trust::Anything(commit) = self {
            return Ok(commit.clone());
        }
        let root = root.context("no keys")?;
        let bundle: Bundle = serde_json::from_slice(proof)?;
        let workflow = format!("{REPOSITORY}/.github/workflows/build-release.yml@{BRANCH}");
        let policy = VerificationPolicy::new(IdentityMatcher::Uri(workflow), ISSUER);
        let verified = sigstore_verify::verify(file, &bundle, &policy, root)?;
        let claims = &verified.certificate().context("no certificate")?.ci_claims;
        // Another repository can run the same workflow.
        for (claim, expected) in [
            (&claims.source_repository_uri, REPOSITORY),
            (&claims.source_repository_ref, BRANCH),
            (&claims.runner_environment, "github-hosted"),
        ] {
            let claim = claim.as_deref().unwrap_or("nothing");
            ensure!(claim == expected, "{claim} instead of {expected}");
        }
        let commit = claims.source_repository_digest.clone();
        commit.context("no commit")
    }
}

/// Held while the program's file changes, by one process at a time. The lock file names the build
/// that did not start, by its checksum.
struct Lock {
    file: File,
    failed: String,
}

impl Lock {
    fn take(program: &Path) -> Result<Self> {
        let path = program.with_extension("update");
        let open = || -> std::io::Result<Self> {
            let mut options = OpenOptions::new();
            let options = options.read(true).write(true).create(true).truncate(false);
            let mut file = options.open(&path)?;
            file.lock()?;
            let mut failed = String::new();
            file.read_to_string(&mut failed)?;
            Ok(Lock { file, failed })
        };
        let lock = open().with_context(|| format!("opening {}", path.display()))?;
        // Check before installation so rollback can always record a failed build.
        ensure!(
            lock.failed.is_empty() || Sha256Hash::from_hex(&lock.failed).is_ok(),
            "unrecognized update lock at {}",
            path.display()
        );
        Ok(lock)
    }

    fn set_failed(&mut self, failed: &str) -> Result<()> {
        self.file.set_len(0)?;
        self.file.rewind()?;
        Ok(self.file.write_all(failed.as_bytes())?)
    }
}

/// Replace the program in one step, so that agents can run it at any time. Needs the lock.
fn replace(program: &Path, new: &mut impl Read) -> Result<()> {
    let staging = tempfile::tempdir_in(program.parent().context("missing program directory")?)?;
    let path = staging.path().join("clabby.new");
    let mut file = File::create_new(&path)?;
    std::io::copy(new, &mut file)?;
    #[cfg(unix)]
    file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    file.sync_all()?;
    drop(file);
    if cfg!(windows) {
        // Windows replaces the file of a running program only if that has another name too.
        link_previous(program)?;
    }
    fs::rename(path, program).context("replacing the program")
}

// Hard links keep the same file ID. A copy at a reused name has a different
// ID, and an in-place edit changes the checksum.
fn link_id(path: &Path) -> Result<String> {
    let file = File::open(path)?;
    #[cfg(windows)]
    let id = winapi_util::file::information(&file)?.file_index();
    #[cfg(unix)]
    let id = std::os::unix::fs::MetadataExt::ino(&file.metadata()?);
    Ok(format!("{id:x}-{}", sha256_reader(file)?.to_hex()))
}

fn link_previous(program: &Path) -> Result<()> {
    let id = link_id(program)?;
    for n in 0..100 {
        let path = program.with_added_extension(format!("clabby-{id}.{n}.old"));
        match fs::hard_link(program, path) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            result => return Ok(result?),
        }
    }
    bail!("no free name")
}

/// Only Windows needs links. Legacy numbered backups have no proof of ownership.
fn sweep(program: &Path) {
    if cfg!(windows) {
        let _ = sweep_links(program);
    }
}

/// Match both the updater's name and the previous program's contents. Windows
/// keeps links to running programs locked, so the next startup retries them.
fn sweep_links(program: &Path) -> Result<()> {
    let prefix = program.with_added_extension("clabby-");
    let prefix = prefix
        .file_name()
        .and_then(|s| s.to_str())
        .context("invalid program name")?;
    for entry in fs::read_dir(program.parent().context("missing program directory")?)?.flatten() {
        let name = entry.file_name();
        let Some((id, index)) = name
            .to_str()
            .and_then(|s| s.strip_prefix(prefix))
            .and_then(|s| s.strip_suffix(".old"))
            .and_then(|s| s.split_once('.'))
        else {
            continue;
        };
        if !index
            .parse::<u8>()
            .is_ok_and(|n| n < 100 && n.to_string() == index)
            || !entry.file_type().is_ok_and(|t| t.is_file())
        {
            continue;
        }
        let _lock = Lock::take(program)?;
        if link_id(&entry.path()).is_ok_and(|actual| actual == id) {
            let _ = fs::remove_file(entry.path());
        }
    }
    Ok(())
}

fn started_file(program: &Path, waiting: &str) -> PathBuf {
    program.with_extension(format!("{waiting}.started"))
}

/// Run the board, and run it again after each update. Returns the code to exit with.
/// `config` is the one that was found, if the operator named none.
pub fn supervise(config: Option<PathBuf>) -> Result<i32> {
    let config = config.map(|path| ["--config".into(), path.into_os_string()]);
    let args = config.into_iter().flatten();
    let args: Vec<_> = args.chain(std::env::args_os().skip(1)).collect();
    let code = keep_open(program()?, &args, START_LIMIT);
    let _ = disable_raw_mode();
    code
}

fn keep_open(program: &Path, args: &[OsString], limit: Duration) -> Result<i32> {
    // A previous process with this PID may have left a marker. Choose once,
    // before the board saves its state under the same ID for restarts.
    let pid = std::process::id();
    let mut waiting = pid.to_string();
    for n in 1.. {
        match started_file(program, &waiting).symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => return Err(e.into()),
            Ok(_) => waiting = format!("{pid}-{n}"),
        }
    }
    let started = started_file(program, &waiting);
    let mut opened = format!("opened {waiting}");
    // The version before an update. Its open file stays readable after it was replaced.
    let mut previous: Option<File> = None;
    // The checksum of the version that did not start, while the one before it is starting again.
    let mut failed: Option<String> = None;
    loop {
        sweep(program);
        let current = File::open(program).context("opening Clabby")?;
        let board = Command::new(program).args(args).env(BOARD, &opened).spawn();
        let mut board = board.context("running the board");
        let mut works = || {
            let board = board.as_mut();
            let works = board.is_ok_and(|board| starts(board, || reported(&started), limit));
            let _ = clear_report(&started);
            works
        };
        let restarting = previous.is_some() || failed.is_some();
        if let Some(previous) = previous.take() {
            if !works() {
                if let Ok(mut board) = board {
                    board.kill()?;
                    board.wait()?;
                }
                crate::board::reset_terminal();
                ratatui::restore();
                failed = Some(go_back(program, previous, current).context("undoing an update")?);
                clear_report(&started)?;
                opened = format!("failed {waiting}");
                continue;
            }
        } else if let Some(failed) = failed.take() {
            // Otherwise something else is wrong, such as the project, and the new version may work.
            if works() {
                let _ = Lock::take(program).and_then(|mut lock| lock.set_failed(&failed));
            }
        }
        let ended = board?.wait()?;
        // A restored board can report after the timeout. Never let a late
        // marker vouch for the next update.
        if restarting {
            clear_report(&started)?;
        }
        if ended.code() != Some(RESTART) {
            return Ok(ended.code().unwrap_or(1));
        }
        previous = Some(current);
        opened = format!("updated {waiting}");
        // Until the board is back, keys must not show. It leaves the terminal like it found it,
        // so this process has to restore it at the end.
        let _ = enable_raw_mode();
    }
}

fn reported(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() == 0)
}

fn clear_report(path: &Path) -> Result<()> {
    if reported(path) {
        fs::remove_file(path).with_context(|| format!("clearing {}", path.display()))?;
    }
    Ok(())
}

/// Wait until a program has started, or has ended without a problem.
fn starts(program: &mut Child, started: impl Fn() -> bool, limit: Duration) -> bool {
    let since = Instant::now();
    while !started() {
        match program.try_wait() {
            Ok(None) if since.elapsed() < limit => std::thread::sleep(Duration::from_millis(50)),
            ended => return ended.is_ok_and(|ended| ended.is_some_and(|code| code.success())),
        }
    }
    true
}

/// Put the previous version back. Returns the checksum of the current one.
fn go_back(program: &Path, mut previous: File, current: File) -> Result<String> {
    let failed = sha256_reader(current)?.to_hex();
    let _lock = Lock::take(program)?;
    // Otherwise another board was faster.
    if digest(program)? == failed {
        replace(program, &mut previous)?;
    }
    Ok(failed)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::Arc;

    use assert_fs::TempDir;
    use serde_json::json;
    use sigstore_verify::trust_root::SigstoreInstance;

    #[test]
    fn opening_the_board_preserves_unrelated_backups() {
        let dir = TempDir::new().unwrap();
        let program = dir.path().join("clabby.exe");
        fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        let started = started_file(&program, &std::process::id().to_string());
        fs::write(&started, "mine").unwrap();
        for name in ["clabby.0.old", "clabby.99.old"] {
            fs::write(dir.path().join(name), name).unwrap();
        }
        let code = keep_open(
            &program,
            &["--list".into(), "nonexistent_test".into()],
            START_LIMIT,
        );
        assert_eq!(code.unwrap(), 0);
        assert_eq!(fs::read_to_string(started).unwrap(), "mine");
        for name in ["clabby.0.old", "clabby.99.old"] {
            assert_eq!(fs::read_to_string(dir.path().join(name)).unwrap(), name);
        }
    }

    #[test]
    fn cleanup_preserves_a_reused_name_and_retries_the_other_link() {
        let dir = TempDir::new().unwrap();
        let program = dir.path().join("clabby.exe");
        fs::write(&program, "previous").unwrap();
        link_previous(&program).unwrap();
        link_previous(&program).unwrap();
        let name = format!("clabby-{}", link_id(&program).unwrap());
        let reused = program.with_added_extension(format!("{name}.0.old"));
        let other = program.with_added_extension(format!("{name}.1.old"));
        fs::remove_file(&reused).unwrap();
        fs::copy(&program, &reused).unwrap();
        #[cfg(windows)]
        let held = {
            use std::os::windows::fs::OpenOptionsExt;
            OpenOptions::new()
                .read(true)
                .share_mode(1)
                .open(&other)
                .unwrap()
        };
        sweep(&program);
        assert!(other.exists());
        #[cfg(windows)]
        drop(held);
        sweep_links(&program).unwrap();
        assert!(!other.exists());
        assert_eq!(fs::read_to_string(reused).unwrap(), "previous");
    }

    /// Release 0.3.0 as GitHub published it.
    const MANIFEST: &[u8] = include_bytes!("../tests/release/release.json");
    const PROOF: &[u8] = include_bytes!("../tests/release/provenance.jsonl");
    /// The proof of a file of the GitHub CLI, which is just as valid, and the file's checksum.
    const OTHER: &str = "5260581d82409079b77fbd6dfb16e31566f57079fc7959cd0be27e915d2f357e";
    const OTHER_PROOF: &[u8] = include_bytes!("../tests/release/other-repository.jsonl");

    #[test]
    fn installing_preserves_an_existing_staging_file() {
        let dir = TempDir::new().unwrap();
        let program = dir.path().join("clabby.exe");
        fs::write(&program, "previous").unwrap();
        let staging = program.with_extension("new");
        fs::write(&staging, "mine").unwrap();
        replace(&program, &mut "next".as_bytes()).unwrap();
        assert_eq!(fs::read_to_string(staging).unwrap(), "mine");
    }

    #[test]
    fn an_unrecognized_lock_stops_the_update_before_installation() {
        let dir = TempDir::new().unwrap();
        let program = dir.path().join("clabby.exe");
        let lock = program.with_extension("update");
        fs::write(&lock, "mine").unwrap();
        let result = Lock::take(&program);
        assert!(result.is_err());
        assert_eq!(fs::read_to_string(lock).unwrap(), "mine");
    }

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    fn sigstore() -> Trust {
        let root = TrustedRoot::from_embedded(SigstoreInstance::PublicGood);
        Trust::Root(Box::new(root.unwrap()))
    }

    /// Version 0.1.0 in its own folder, which can't reach any release.
    pub(crate) fn offline(dir: &Path, how: How) -> Updates {
        let program = dir.join(if cfg!(windows) {
            "clabby.exe"
        } else {
            "clabby"
        });
        if !program.exists() {
            fs::write(&program, "old").unwrap();
        }
        // Nothing listens there once the listener is gone.
        let free = TcpListener::bind("127.0.0.1:0").unwrap().local_addr();
        let source = source(&format!("http://{}", free.unwrap()), sigstore());
        let waiting = "1".to_owned();
        Updates::of(&program, version("0.1.0"), Opened { how, waiting }, source)
    }

    /// What the waiting process does with a new version: whether that one may stay.
    pub(crate) fn wait_for_start(updates: &Updates) -> std::thread::JoinHandle<bool> {
        let report = started_file(&updates.program, &updates.opened.waiting);
        std::thread::spawn(move || {
            let mut board = Command::new("node");
            let board = board.args(["-e", "setTimeout(() => {}, 120000)"]);
            let mut board = board.spawn().unwrap();
            let works = starts(&mut board, || reported(&report), START_LIMIT);
            board.kill().unwrap();
            board.wait().unwrap();
            works
        })
    }

    fn source(url: &str, trust: Trust) -> Source {
        Source {
            list: format!("{url}/releases"),
            downloads: url.to_owned(),
            trust,
        }
    }

    /// A stand-in for GitHub, with these files.
    fn serve(files: impl IntoIterator<Item = (String, Vec<u8>)>) -> String {
        let files: Arc<HashMap<String, Vec<u8>>> = Arc::new(files.into_iter().collect());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let request = lines.next().unwrap().unwrap();
                while lines.next().is_some_and(|line| !line.unwrap().is_empty()) {}
                let file = files.get(request.split(' ').nth(1).unwrap());
                let status = if file.is_some() {
                    "200 OK"
                } else {
                    "404 Not Found"
                };
                let body = file.cloned().unwrap_or_default();
                let head = format!(
                    "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                    body.len()
                );
                stream
                    .write_all(&[head.as_bytes(), &body].concat())
                    .unwrap();
            }
        });
        url
    }

    fn list(tags: &[&str]) -> (String, Vec<u8>) {
        let release = |tag| json!({"tag_name": tag, "draft": false, "prerelease": false});
        let list: Vec<_> = tags.iter().map(release).collect();
        ("/releases".to_owned(), json!(list).to_string().into())
    }

    /// The files of a made up release, built from commit `c1`.
    fn made_up(version: &str, program: &str) -> Vec<(String, Vec<u8>)> {
        let checksum = sha256(program.as_bytes()).to_hex();
        let manifest = json!({"version": version, "commit": "c1", "sha256": {ASSET: checksum}});
        [
            ("release.json", manifest.to_string()),
            ("provenance.jsonl", String::new()),
            (ASSET, program.to_owned()),
        ]
        .map(|(name, file)| (format!("/v{version}/{name}"), file.into()))
        .into()
    }

    fn board(dir: &TempDir, running: &str, url: &str, trust: Trust) -> Updates {
        let updates = offline(dir.path(), How::Normally);
        Updates {
            version: version(running),
            source: source(url, trust),
            ..updates
        }
    }

    #[test]
    fn only_newer_releases_of_the_same_major_version_arrive_by_themselves() {
        for (running, next, follows) in [
            ("0.3.0", "0.3.1", true),
            ("0.9.0", "0.10.0", true),
            ("0.9.0", "1.0.0", true),
            ("1.0.0", "1.2.0", true),
            ("0.3.0", "0.3.0", false),
            ("0.10.0", "0.9.9", false),
            ("1.0.0", "0.9.9", false),
            ("0.9.0", "2.0.0", false),
            ("1.9.0", "2.0.0", false),
        ] {
            let found = version(next).follows(version(running));
            assert_eq!(found, follows, "{running} to {next}");
        }
        for bad in ["1.0", "1.0.0.0", "1.0.0-rc1", "01.0.0", "+1.0.0", ""] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
        assert_eq!(Version::of_release("0.3.0 (c1)"), Some(version("0.3.0")));
        assert_eq!(Version::of_release("0.3.0 (source)"), None);
    }

    #[test]
    fn a_build_from_source_never_updates_itself() {
        let opened = Opened {
            how: How::Normally,
            waiting: "1".to_owned(),
        };
        assert!(Updates::new(Some(opened), || Ok(())).is_none());
    }

    #[tokio::test]
    async fn an_update_replaces_the_program_and_other_boards_leave_a_newer_one_alone() {
        let dir = TempDir::new().unwrap();
        let mut files = made_up("0.3.0", "new");
        files.push(list(&["v0.2.0", "v0.3.0", "v0.1.0", "nightly", "v2.0.0"]));
        let url = serve(files);
        let mut updates = board(&dir, "0.1.0", &url, Trust::Anything("c1".into()));
        assert!(!updates.install().unwrap(), "nothing to install yet");
        let found = updates.check().await.unwrap();
        assert_eq!(found.major, Some(version("2.0.0")));
        updates.build = found.build.unwrap();
        updates.reopens = Box::new(|| bail!("half written"));
        assert!(updates.install().is_err(), "it would not start either");
        assert_eq!(fs::read(&updates.program).unwrap(), b"old");
        updates.reopens = Box::new(|| Ok(()));
        let build = updates.build.clone();
        fs::write(&updates.program, "changed").unwrap();
        assert!(!updates.install().unwrap(), "that one may be newer");
        updates.build = build;
        assert!(updates.install().unwrap());
        assert_eq!(fs::read(&updates.program).unwrap(), b"new");
        sweep(&updates.program);
        let files = fs::read_dir(dir.path()).unwrap();
        assert_eq!(files.count(), 2, "only the program and its lock");

        // From 1.0 on, the operator installs a major version.
        let mut updates = board(&dir, "1.4.0", &url, Trust::Anything("c1".into()));
        let found = updates.check().await.unwrap();
        assert_eq!(found.major, Some(version("2.0.0")));
        let text = newer_major(found.major.unwrap());
        assert!(text.ends_with("github.com/TimmyMC/PlanBan"), "{text}");
        updates.build = found.build.unwrap();
        assert!(!updates.install().unwrap());

        let updates = board(&dir, "0.1.0", &url, Trust::Anything("c2".into()));
        let error = updates.check().await.unwrap().build.unwrap_err();
        assert!(error.to_string().contains("another release"), "{error}");
    }

    #[tokio::test]
    async fn nothing_without_valid_proof_is_installed() {
        let real = |name: &str| match name {
            "release.json" => MANIFEST.to_vec(),
            "provenance.jsonl" => PROOF.to_vec(),
            _ => b"not the build".to_vec(),
        };
        let changed = String::from_utf8(MANIFEST.to_vec()).unwrap();
        let changed = changed.replace("5e877b", "5e877c").into_bytes();
        type Change<'a> = (&'a str, Option<Vec<u8>>);
        let cases: [(&str, &str, &[Change], &str); 6] = [
            // The proof of the release itself holds in this one.
            ("0.3.0", "wrong checksum", &[], "its checksum is wrong"),
            ("0.9.0", "old build", &[], "it is another release, 0.3.0"),
            (
                "0.3.0",
                "no proof",
                &[("provenance.jsonl", None)],
                "its provenance.jsonl is missing",
            ),
            (
                "0.3.0",
                "damaged proof",
                &[("provenance.jsonl", Some(b"{}".to_vec()))],
                "its proof of origin is not valid",
            ),
            (
                "0.3.0",
                "changed release",
                &[("release.json", Some(changed))],
                "its proof of origin is not valid",
            ),
            (
                "0.3.0",
                "proof of something else",
                &[("provenance.jsonl", Some(OTHER_PROOF.to_vec()))],
                "its proof of origin is not valid",
            ),
        ];
        for (offered, case, changes, expected) in cases {
            let names = ["release.json", "provenance.jsonl", ASSET];
            let files = names.into_iter().filter_map(|name| {
                let change = changes.iter().find(|(changed, _)| *changed == name);
                let file = change.map_or_else(|| Some(real(name)), |(_, file)| file.clone());
                Some((format!("/v{offered}/{name}"), file?))
            });
            let tag = format!("v{offered}");
            let url = serve(files.chain([list(&[&tag])]));
            let dir = TempDir::new().unwrap();
            let mut updates = board(&dir, "0.2.0", &url, sigstore());
            let error = updates.check().await.unwrap().build.unwrap_err();
            let error = error.to_string();
            assert!(error.contains(expected), "{case}: {error}");
            assert!(!updates.install().unwrap(), "{case}");
            assert_eq!(fs::read(&updates.program).unwrap(), b"old", "{case}");
        }
    }

    #[test]
    fn a_real_build_names_its_commit_and_one_of_another_repository_is_refused() {
        let Trust::Root(root) = sigstore() else {
            unreachable!()
        };
        let manifest: Manifest = serde_json::from_slice(MANIFEST).unwrap();
        for (name, checksum) in &manifest.sha256 {
            let file = Sha256Hash::from_hex(checksum).unwrap();
            let commit = Trust::Sigstore.prove(Some(&root), PROOF, file);
            assert_eq!(commit.unwrap(), manifest.commit, "{name}");
        }
        let file = Sha256Hash::from_hex(OTHER).unwrap();
        let any = VerificationPolicy::any_identity();
        let bundle: Bundle = serde_json::from_slice(OTHER_PROOF).unwrap();
        sigstore_verify::verify(file, &bundle, &any, &root).unwrap();
        let refused = Trust::Sigstore.prove(Some(&root), OTHER_PROOF, file);
        let refused = refused.unwrap_err().to_string();
        assert!(refused.contains("cli/cli"), "{refused}");
    }

    #[tokio::test]
    async fn a_build_that_did_not_start_is_not_tried_again() {
        let dir = TempDir::new().unwrap();
        let mut files = made_up("0.3.0", "broken");
        files.push(list(&["v0.3.0"]));
        let url = serve(files);
        let mut updates = board(&dir, "0.1.0", &url, Trust::Anything("c1".into()));
        let program = updates.program.clone();
        let previous = File::open(&program).unwrap();
        replace(&program, &mut "broken".as_bytes()).unwrap();
        let failed = go_back(&program, previous, File::open(&program).unwrap()).unwrap();
        assert_eq!(fs::read(&program).unwrap(), b"old");
        // Another board may have downloaded it before.
        updates.build = updates.check().await.unwrap().build.unwrap();
        Lock::take(&program).unwrap().set_failed(&failed).unwrap();
        assert!(!updates.install().unwrap());
        assert!(updates.check().await.unwrap().build.unwrap().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_late_start_after_rollback_cannot_confirm_the_next_update() {
        let dir = TempDir::new().unwrap();
        let program = dir.path().join("clabby");
        let old = r#"#!/bin/sh
if [ "${CLABBY_BOARD% *}" = failed ]; then
    if [ -e "$0.retried" ]; then exit 3; fi
    touch "$0.retried"
    sleep 1
    touch "$0.${CLABBY_BOARD#* }.started"
fi
printf '#!/bin/sh\nexit 1\n' > "$0.next"
chmod +x "$0.next"
mv "$0.next" "$0"
exit 75
"#;
        replace(&program, &mut old.as_bytes()).unwrap();
        let ended = keep_open(&program, &[], Duration::from_millis(250));
        let _ = disable_raw_mode();
        assert_eq!(ended.unwrap(), 3);
        assert_eq!(fs::read_to_string(program).unwrap(), old);
    }

    /// The process that waits, with scripts in place of the board.
    #[cfg(unix)]
    #[test]
    fn a_version_that_does_not_start_is_undone_and_one_that_does_leaves_nothing_behind() {
        // Each version notes how it was opened. The old one updates itself the first time.
        let good = |name: &str| {
            format!(
                "#!/bin/sh\necho {name} $CLABBY_BOARD >> \"$1\"\n\
                 [ \"${{CLABBY_BOARD% *}}\" = updated ] && touch \"$0.${{CLABBY_BOARD#* }}.started\"\nexit 7\n"
            )
        };
        let old = "#!/bin/sh\necho old $CLABBY_BOARD >> \"$1\"\n\
                   if [ \"${CLABBY_BOARD% *}\" = failed ]; then\n\
                   [ -e \"$1.wrong\" ] || touch \"$0.${CLABBY_BOARD#* }.started\"\nexit 3\nfi\n\
                   cp \"$0.next\" \"$0.new\"; chmod +x \"$0.new\"; mv \"$0.new\" \"$0\"; exit 75\n";
        let back = "old opened ID\nold failed ID\n";
        let ends = "#!/bin/sh\nexit 1\n";
        for (next, wrong_project, code, expected) in [
            (good("new"), false, 7, "old opened ID\nnew updated ID\n"),
            (ends.into(), false, 3, back),
            // The new version is not to blame if the old one can't start either.
            (ends.into(), true, 3, back),
            ("#!/bin/sh\nexec sleep 60\n".into(), false, 3, back),
            ("no program".into(), false, 3, back),
        ] {
            let dir = TempDir::new().unwrap();
            let (program, log) = (dir.path().join("clabby"), dir.path().join("log"));
            replace(&program, &mut old.as_bytes()).unwrap();
            fs::write(program.with_extension("next"), &next).unwrap();
            if wrong_project {
                fs::write(dir.path().join("log.wrong"), "").unwrap();
            }
            let args = [log.clone().into_os_string()];
            let stale = started_file(&program, &std::process::id().to_string());
            fs::write(&stale, "mine").unwrap();
            let ended = keep_open(&program, &args, Duration::from_secs(1)).unwrap();
            assert_eq!(fs::read_to_string(&stale).unwrap(), "mine");
            fs::remove_file(stale).unwrap();
            let _ = disable_raw_mode();
            let log = fs::read_to_string(log).unwrap();
            let id = format!("{}-1", std::process::id());
            assert_eq!(
                (ended, log.replace(&id, "ID")),
                (code, expected.into()),
                "{next}"
            );
            let blamed = fs::read_to_string(program.with_extension("update")).unwrap_or_default();
            let blame = expected == back && !wrong_project;
            let expected = if blame {
                sha256(next.as_bytes()).to_hex()
            } else {
                String::new()
            };
            assert_eq!(blamed, expected, "{next}");
            let started = fs::read_dir(dir.path()).unwrap().flatten();
            let left = started.filter(|f| f.file_name().to_string_lossy().contains("started"));
            assert_eq!(left.count(), 0);
        }
    }
}

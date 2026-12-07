use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ardia_crypto::RustCrypto;
use ardia_ui::host::UpdateChannel;
use ardia_update_core::{
    Channel, MAX_WINDOWS_BUILD, MAX_WINDOWS_MANIFEST_BYTES, PUBLIC_KEY_BYTES, SHA256_BYTES,
    SIGNATURE_BYTES, UpdateError, WINDOWS_PUBLISHED_UNDER, WINDOWS_UPDATE_PUBLIC_KEY, WindowsCpu,
    is_valid_windows_published_under, is_valid_windows_version, verify_windows_update,
};
use parking_lot::Mutex;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::net::{NetError, Transport};

pub const RELEASE_FEED: &str = "https://github.com/ardia-browser/ardia/releases/latest/download/";
pub const STABLE_FEED: &str = "windows-update-stable.json";
pub const NIGHTLY_FEED: &str = "windows-update-nightly.json";
pub const BUILD_IDENTITY: &str = "Ardia.build.json";
pub const UNINSTALLER: &str = "unins000.exe";
pub const DOWNLOADS_FOLDER: &str = "Updates";
pub const PREFS_FILE: &str = "update-settings.json";
pub const INSTALLER_ARGS: [&str; 4] = [
    "/VERYSILENT",
    "/SUPPRESSMSGBOXES",
    "/NORESTART",
    "/relaunch=1",
];
pub const FEED_DEADLINE: Duration = Duration::from_secs(30);
pub const DOWNLOAD_DEADLINE: Duration = Duration::from_secs(30 * 60);
const MAX_IDENTITY_BYTES: u64 = 4096;
const MAX_PREFS_BYTES: u64 = 64 * 1024;
const INSTALLER_PREFIX: &str = "Ardia-Setup-";
const PARTIAL_SUFFIX: &str = ".partial";
const HASH_CHUNK_BYTES: usize = 64 * 1024;

pub fn this_cpu() -> WindowsCpu {
    if cfg!(target_arch = "aarch64") {
        WindowsCpu::Arm64
    } else {
        WindowsCpu::X64
    }
}

pub fn feed_name(channel: UpdateChannel) -> &'static str {
    match channel {
        UpdateChannel::Stable => STABLE_FEED,
        UpdateChannel::Nightly => NIGHTLY_FEED,
    }
}

fn core_channel(channel: UpdateChannel) -> Channel {
    match channel {
        UpdateChannel::Stable => Channel::Stable,
        UpdateChannel::Nightly => Channel::Nightly,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Install {
    pub folder: PathBuf,
    pub version: String,
    pub build: u64,
    pub cpu: WindowsCpu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotInstalled {
    Portable,
    NoIdentity,
    BadIdentity,
    OtherCpu,
}

pub fn read_install(folder: &Path, cpu: WindowsCpu) -> Result<Install, NotInstalled> {
    if !folder.join(UNINSTALLER).is_file() {
        return Err(NotInstalled::Portable);
    }
    let identity = read_capped(&folder.join(BUILD_IDENTITY), MAX_IDENTITY_BYTES)
        .ok_or(NotInstalled::NoIdentity)?;
    let (version, build) = parse_identity(&identity, cpu)?;
    Ok(Install {
        folder: folder.to_path_buf(),
        version,
        build,
        cpu,
    })
}

pub fn parse_identity(bytes: &[u8], cpu: WindowsCpu) -> Result<(String, u64), NotInstalled> {
    let value: Value = serde_json::from_slice(bytes).map_err(|_| NotInstalled::BadIdentity)?;
    let version = value
        .get("version")
        .and_then(Value::as_str)
        .filter(|version| is_valid_windows_version(version))
        .ok_or(NotInstalled::BadIdentity)?;
    let build = value
        .get("build")
        .and_then(Value::as_u64)
        .filter(|build| (1..=MAX_WINDOWS_BUILD).contains(build))
        .ok_or(NotInstalled::BadIdentity)?;
    if value.get("shell").and_then(Value::as_str) != Some("gpui") {
        return Err(NotInstalled::BadIdentity);
    }
    match value.get("cpu").and_then(Value::as_str) {
        Some(name) if name == cpu.name() => Ok((version.to_owned(), build)),
        Some(_) => Err(NotInstalled::OtherCpu),
        None => Err(NotInstalled::BadIdentity),
    }
}

fn read_capped(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let file = File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= limit).then_some(bytes)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Feed {
    pub base: String,
    pub published_under: String,
    pub key: [u8; PUBLIC_KEY_BYTES],
}

impl Feed {
    pub fn release(base_override: Option<String>) -> Feed {
        Feed {
            base: base_override
                .filter(|base| is_valid_windows_published_under(base))
                .unwrap_or_else(|| RELEASE_FEED.to_owned()),
            published_under: WINDOWS_PUBLISHED_UNDER.to_owned(),
            key: WINDOWS_UPDATE_PUBLIC_KEY,
        }
    }

    pub fn url(&self, channel: UpdateChannel) -> String {
        format!("{}{}", self.base, feed_name(channel))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub version: String,
    pub build: u64,
    pub url: String,
    pub sha256: [u8; SHA256_BYTES],
    pub bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Checked {
    UpToDate,
    Offer(Offer),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    Unreachable(String),
    Status(u16),
    Refused(UpdateError),
    Download(String),
    Checksum,
    Launch(String),
}

impl Failure {
    pub fn downloading(&self) -> bool {
        matches!(self, Failure::Download(_) | Failure::Checksum)
    }

    pub fn describe(&self) -> String {
        match self {
            Failure::Unreachable(problem) => format!("the feed is unreachable ({problem})"),
            Failure::Status(status) => format!("the server answered {status}"),
            Failure::Refused(error) => format!("the feed was refused ({})", error.code()),
            Failure::Download(problem) => format!("the download failed ({problem})"),
            Failure::Checksum => "the installer isn't the signed size and SHA-256".to_owned(),
            Failure::Launch(problem) => format!("the installer didn't start ({problem})"),
        }
    }
}

fn feed_unreachable(error: NetError) -> Failure {
    match error {
        NetError::Unreachable(problem) => Failure::Unreachable(problem),
        NetError::TimedOut => Failure::Unreachable("timed out".to_owned()),
    }
}

pub fn verify_offer(
    feed: &Feed,
    manifest: &[u8],
    signature: &[u8],
    install: &Install,
    channel: UpdateChannel,
) -> Result<Checked, Failure> {
    match verify_windows_update::<RustCrypto>(
        &feed.key,
        manifest,
        signature,
        &feed.published_under,
        install.cpu,
        install.build,
        core_channel(channel),
    ) {
        Ok(update) => Ok(Checked::Offer(Offer {
            version: update.version.to_owned(),
            build: update.build,
            url: update.installer.url.to_owned(),
            sha256: update.installer.sha256,
            bytes: update.installer.bytes,
        })),
        Err(UpdateError::NotNewer) => Ok(Checked::UpToDate),
        Err(error) => Err(Failure::Refused(error)),
    }
}

fn fetch_capped(
    transport: &dyn Transport,
    url: &str,
    limit: usize,
) -> Result<(u16, Vec<u8>), Failure> {
    let mut body = Vec::new();
    let mut over = false;
    let status = transport.fetch_into(url, FEED_DEADLINE, &mut |chunk| {
        if body.len() + chunk.len() > limit {
            over = true;
            return Err(std::io::Error::other("over its size limit"));
        }
        body.extend_from_slice(chunk);
        Ok(())
    });
    if over {
        return Err(Failure::Refused(UpdateError::TooLarge));
    }
    Ok((status.map_err(feed_unreachable)?, body))
}

pub fn check(
    transport: &dyn Transport,
    feed: &Feed,
    install: &Install,
    channel: UpdateChannel,
) -> Result<Checked, Failure> {
    let url = feed.url(channel);
    let (status, manifest) = fetch_capped(transport, &url, MAX_WINDOWS_MANIFEST_BYTES)?;
    if status == 404 {
        return Ok(Checked::UpToDate);
    }
    if !(200..300).contains(&status) {
        return Err(Failure::Status(status));
    }
    let (status, signature) = fetch_capped(transport, &format!("{url}.sig"), SIGNATURE_BYTES)
        .map_err(|failure| match failure {
            Failure::Refused(UpdateError::TooLarge) => Failure::Refused(UpdateError::Signature),
            other => other,
        })?;
    if !(200..300).contains(&status) {
        return Err(Failure::Status(status));
    }
    verify_offer(feed, &manifest, &signature, install, channel)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ready {
    pub offer: Offer,
    pub path: PathBuf,
}

pub fn installer_path(folder: &Path, offer: &Offer) -> PathBuf {
    folder.join(format!("{INSTALLER_PREFIX}{}.exe", offer.build))
}

pub fn matches_offer(path: &Path, offer: &Offer) -> bool {
    let Ok(info) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if !info.is_file() || info.len() != offer.bytes {
        return false;
    }
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut hasher = Sha256::new();
    let mut chunk = vec![0u8; HASH_CHUNK_BYTES];
    loop {
        match file.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => hasher.update(&chunk[..read]),
            Err(_) => return false,
        }
    }
    hasher.finalize()[..] == offer.sha256
}

fn prune(folder: &Path, keep: &Path) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let ours = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(INSTALLER_PREFIX));
        let file = entry.file_type().is_ok_and(|kind| kind.is_file());
        if ours && file && path != keep {
            std::fs::remove_file(&path).ok();
        }
    }
}

pub fn download(transport: &dyn Transport, offer: &Offer, folder: &Path) -> Result<Ready, Failure> {
    let io = |error: std::io::Error| Failure::Download(error.to_string());
    std::fs::create_dir_all(folder).map_err(io)?;
    let path = installer_path(folder, offer);
    if matches_offer(&path, offer) {
        prune(folder, &path);
        return Ok(Ready {
            offer: offer.clone(),
            path,
        });
    }
    let partial = folder.join(format!(
        "{INSTALLER_PREFIX}{}.exe{PARTIAL_SUFFIX}",
        offer.build
    ));
    std::fs::remove_file(&partial).ok();
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&partial)
        .map_err(io)?;
    let mut hasher = Sha256::new();
    let mut written: u64 = 0;
    let mut over = false;
    let status = transport.fetch_into(&offer.url, DOWNLOAD_DEADLINE, &mut |chunk| {
        written += chunk.len() as u64;
        if written > offer.bytes {
            over = true;
            return Err(std::io::Error::other("larger than the signed size"));
        }
        hasher.update(chunk);
        file.write_all(chunk)
    });
    let finished = match status {
        _ if over => Err(Failure::Checksum),
        Ok(status) if (200..300).contains(&status) => Ok(()),
        Ok(status) => Err(Failure::Download(format!("status {status}"))),
        Err(error) => Err(Failure::Download(describe_net(&error))),
    }
    .and_then(|()| {
        (written == offer.bytes && hasher.finalize()[..] == offer.sha256)
            .then_some(())
            .ok_or(Failure::Checksum)
    })
    .and_then(|()| file.sync_all().map_err(io));
    drop(file);
    if let Err(failure) = finished {
        std::fs::remove_file(&partial).ok();
        return Err(failure);
    }
    if let Err(error) = std::fs::rename(&partial, &path) {
        std::fs::remove_file(&partial).ok();
        return Err(io(error));
    }
    prune(folder, &path);
    Ok(Ready {
        offer: offer.clone(),
        path,
    })
}

fn describe_net(error: &NetError) -> String {
    match error {
        NetError::Unreachable(problem) => problem.clone(),
        NetError::TimedOut => "timed out".to_owned(),
    }
}

pub fn launch(ready: &Ready) -> Result<(), Failure> {
    if !matches_offer(&ready.path, &ready.offer) {
        return Err(Failure::Checksum);
    }
    spawn_installer(&ready.path).map_err(|error| Failure::Launch(error.to_string()))
}

#[cfg(windows)]
fn spawn_installer(path: &Path) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use windows_sys::Win32::System::Threading::CREATE_BREAKAWAY_FROM_JOB;
    let start = |flags: u32| {
        Command::new(path)
            .args(INSTALLER_ARGS)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(flags)
            .spawn()
    };
    start(CREATE_BREAKAWAY_FROM_JOB)
        .or_else(|_| start(0))
        .map(drop)
}

#[cfg(not(windows))]
fn spawn_installer(_path: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "the Windows installer runs only on Windows",
    ))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Session {
    UpToDate,
    Found(Offer),
    Ready(Ready),
    Failed(Failure),
}

pub fn run_session(
    transport: &dyn Transport,
    feed: &Feed,
    install: &Install,
    downloads: &Path,
    channel: UpdateChannel,
    fetch_installer: bool,
) -> Session {
    match check(transport, feed, install, channel) {
        Err(failure) => Session::Failed(failure),
        Ok(Checked::UpToDate) => Session::UpToDate,
        Ok(Checked::Offer(offer)) if !fetch_installer => Session::Found(offer),
        Ok(Checked::Offer(offer)) => match download(transport, &offer, downloads) {
            Ok(ready) => Session::Ready(ready),
            Err(failure) => Session::Failed(failure),
        },
    }
}

#[derive(Default)]
struct Shared {
    running: bool,
    ready: Option<(UpdateChannel, Ready)>,
}

#[derive(Clone)]
pub struct Backend {
    install: Install,
    feed: Feed,
    downloads: PathBuf,
    transport: Arc<dyn Transport>,
    shared: Arc<Mutex<Shared>>,
}

impl Backend {
    pub fn new(
        install: Install,
        feed: Feed,
        downloads: PathBuf,
        transport: Arc<dyn Transport>,
    ) -> Backend {
        Backend {
            install,
            feed,
            downloads,
            transport,
            shared: Arc::default(),
        }
    }

    pub fn busy(&self) -> bool {
        self.shared.lock().running
    }

    pub fn ready(&self, channel: UpdateChannel) -> Option<Ready> {
        self.shared
            .lock()
            .ready
            .as_ref()
            .filter(|(from, _)| *from == channel)
            .map(|(_, ready)| ready.clone())
    }

    pub fn forget_ready(&self) {
        self.shared.lock().ready = None;
    }

    pub fn feed_url(&self, channel: UpdateChannel) -> String {
        self.feed.url(channel)
    }

    pub fn begin(
        &self,
        channel: UpdateChannel,
        fetch_installer: bool,
        finish: impl FnOnce(Session) + Send + 'static,
    ) -> bool {
        {
            let mut shared = self.shared.lock();
            if shared.running {
                return false;
            }
            shared.running = true;
        }
        let me = self.clone();
        let started =
            crate::counted::thread_under("windows-update", crate::counted::token(), move || {
                let session = run_session(
                    &*me.transport,
                    &me.feed,
                    &me.install,
                    &me.downloads,
                    channel,
                    fetch_installer,
                );
                {
                    let mut shared = me.shared.lock();
                    shared.running = false;
                    match &session {
                        Session::Ready(ready) => shared.ready = Some((channel, ready.clone())),
                        Session::UpToDate => shared.ready = None,
                        Session::Found(offer) => {
                            if shared.ready.as_ref().is_some_and(|(from, ready)| {
                                *from != channel || ready.offer.build != offer.build
                            }) {
                                shared.ready = None;
                            }
                        }
                        Session::Failed(_) => {}
                    }
                }
                finish(session);
            });
        if let Err(problem) = started {
            log::warn!("[updater] couldn't start the Windows update check: {problem}");
            self.shared.lock().running = false;
            return false;
        }
        true
    }
}

pub struct Prefs {
    path: Option<PathBuf>,
    values: serde_json::Map<String, Value>,
}

impl Prefs {
    pub fn open(path: Option<PathBuf>) -> Prefs {
        let values = path
            .as_deref()
            .and_then(|path| read_capped(path, MAX_PREFS_BYTES))
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|value| match value {
                Value::Object(values) => Some(values),
                _ => None,
            })
            .unwrap_or_default();
        Prefs { path, values }
    }

    pub fn string(&self, key: &str) -> Option<String> {
        match self.values.get(key)? {
            Value::String(text) => Some(text.clone()),
            Value::Number(number) => Some(number.to_string()),
            _ => None,
        }
    }

    pub fn flag(&self, key: &str) -> Option<bool> {
        self.values.get(key)?.as_bool()
    }

    pub fn set(&mut self, key: &str, value: Value) {
        if self.values.get(key) == Some(&value) {
            return;
        }
        self.values.insert(key.to_owned(), value);
        self.save();
    }

    fn save(&self) {
        let Some(path) = self.path.as_deref() else {
            return;
        };
        let staged = path.with_extension("json.tmp");
        let text = Value::Object(self.values.clone()).to_string();
        let written = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&staged, text))
            .and_then(|()| std::fs::rename(&staged, path));
        if let Err(problem) = written {
            std::fs::remove_file(&staged).ok();
            log::warn!("[updater] couldn't save the update settings: {problem}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::Reply;
    use crate::net::stub::StubTransport;
    use ed25519_dalek::{Signer, SigningKey};

    const SEED: [u8; 32] = [7; 32];

    fn signer() -> SigningKey {
        SigningKey::from_bytes(&SEED)
    }

    fn test_feed() -> Feed {
        Feed {
            base: "https://feed.test/".to_owned(),
            published_under: WINDOWS_PUBLISHED_UNDER.to_owned(),
            key: signer().verifying_key().to_bytes(),
        }
    }

    fn installed(build: u64) -> Install {
        Install {
            folder: PathBuf::from("C:/Ardia"),
            version: "0.2.51-nightly.3".to_owned(),
            build,
            cpu: WindowsCpu::X64,
        }
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    fn installer_url(version: &str) -> String {
        format!("{WINDOWS_PUBLISHED_UNDER}v{version}/Ardia-{version}-windows-x64-setup.exe")
    }

    fn manifest(version: &str, build: u64, installer: &[u8]) -> Vec<u8> {
        format!(
            r#"{{"version":"{version}","build":{build},"x64":{{"url":"{}","sha256":"{}","bytes":{}}}}}"#,
            installer_url(version),
            hex(&Sha256::digest(installer)),
            installer.len()
        )
        .into_bytes()
    }

    fn signed(bytes: &[u8]) -> Vec<u8> {
        signer().sign(bytes).to_bytes().to_vec()
    }

    fn reply(status: u16, body: &[u8]) -> Reply {
        Reply {
            status,
            body: body.to_vec(),
            ..Reply::default()
        }
    }

    fn serving(files: Vec<(String, Reply)>) -> Arc<StubTransport> {
        StubTransport::new(Box::new(move |_, url, _| {
            files
                .iter()
                .find(|(path, _)| path == url)
                .map_or_else(|| reply(404, b""), |(_, reply)| reply.clone())
        }))
    }

    fn release(version: &str, build: u64, installer: &[u8]) -> Vec<(String, Reply)> {
        let manifest = manifest(version, build, installer);
        let feed = test_feed();
        vec![
            (feed.url(UpdateChannel::Nightly), reply(200, &manifest)),
            (
                format!("{}.sig", feed.url(UpdateChannel::Nightly)),
                reply(200, &signed(&manifest)),
            ),
            (installer_url(version), reply(200, installer)),
        ]
    }

    #[test]
    fn only_an_installed_gpui_build_for_this_cpu_updates_itself() {
        let folder = tempfile::tempdir().unwrap();
        let identity = |cpu: &str| {
            format!(r#"{{"version":"0.2.51-nightly.3","build":7300,"cpu":"{cpu}","shell":"gpui"}}"#)
        };
        std::fs::write(folder.path().join(BUILD_IDENTITY), identity("x64")).unwrap();
        assert_eq!(
            read_install(folder.path(), WindowsCpu::X64),
            Err(NotInstalled::Portable)
        );
        std::fs::write(folder.path().join(UNINSTALLER), b"MZ").unwrap();
        assert_eq!(
            read_install(folder.path(), WindowsCpu::X64),
            Ok(Install {
                folder: folder.path().to_path_buf(),
                version: "0.2.51-nightly.3".to_owned(),
                build: 7300,
                cpu: WindowsCpu::X64,
            })
        );
        assert_eq!(
            read_install(folder.path(), WindowsCpu::Arm64),
            Err(NotInstalled::OtherCpu)
        );
        for broken in [
            r#"{"version":"0.2.51","build":0,"cpu":"x64","shell":"gpui"}"#,
            r#"{"version":"0.2.51","build":7300,"cpu":"x64","shell":"webui"}"#,
            r#"{"version":"../x","build":7300,"cpu":"x64","shell":"gpui"}"#,
            r#"{"version":"0.2.51","build":7300,"shell":"gpui"}"#,
            "not json",
        ] {
            std::fs::write(folder.path().join(BUILD_IDENTITY), broken).unwrap();
            assert_eq!(
                read_install(folder.path(), WindowsCpu::X64),
                Err(NotInstalled::BadIdentity),
                "{broken}"
            );
        }
        std::fs::remove_file(folder.path().join(BUILD_IDENTITY)).unwrap();
        assert_eq!(
            read_install(folder.path(), WindowsCpu::X64),
            Err(NotInstalled::NoIdentity)
        );
    }

    #[test]
    fn a_signed_feed_offers_only_a_newer_build_on_the_chosen_channel() {
        let feed = test_feed();
        let nightly = manifest("0.2.51-nightly.4", 7400, b"installer");
        let stable = manifest("0.2.52", 7500, b"installer");
        assert_eq!(
            verify_offer(
                &feed,
                &nightly,
                &signed(&nightly),
                &installed(7300),
                UpdateChannel::Nightly
            ),
            Ok(Checked::Offer(Offer {
                version: "0.2.51-nightly.4".to_owned(),
                build: 7400,
                url: installer_url("0.2.51-nightly.4"),
                sha256: Sha256::digest(b"installer").into(),
                bytes: 9,
            }))
        );
        assert_eq!(
            verify_offer(
                &feed,
                &nightly,
                &signed(&nightly),
                &installed(7400),
                UpdateChannel::Nightly
            ),
            Ok(Checked::UpToDate)
        );
        assert_eq!(
            verify_offer(
                &feed,
                &nightly,
                &signed(&nightly),
                &installed(7300),
                UpdateChannel::Stable
            ),
            Err(Failure::Refused(UpdateError::Channel))
        );
        assert!(matches!(
            verify_offer(
                &feed,
                &stable,
                &signed(&stable),
                &installed(7300),
                UpdateChannel::Stable
            ),
            Ok(Checked::Offer(Offer { build: 7500, .. }))
        ));
        let mut tampered = nightly.clone();
        let at = tampered.iter().position(|byte| *byte == b'4').unwrap();
        tampered[at] = b'5';
        assert_eq!(
            verify_offer(
                &feed,
                &tampered,
                &signed(&nightly),
                &installed(7300),
                UpdateChannel::Nightly
            ),
            Err(Failure::Refused(UpdateError::Signature))
        );
        let released = Feed::release(None);
        assert_eq!(
            verify_offer(
                &released,
                &nightly,
                &signed(&nightly),
                &installed(7300),
                UpdateChannel::Nightly
            ),
            Err(Failure::Refused(UpdateError::Signature)),
            "the shipped key refuses a manifest signed with any other key"
        );
    }

    #[test]
    fn a_check_reads_the_channel_feed_and_its_signature() {
        let transport = serving(release("0.2.51-nightly.4", 7400, b"installer"));
        let feed = test_feed();
        let checked = check(&*transport, &feed, &installed(7300), UpdateChannel::Nightly);
        assert!(matches!(
            checked,
            Ok(Checked::Offer(Offer { build: 7400, .. }))
        ));
        let asked: Vec<String> = transport
            .calls
            .lock()
            .iter()
            .map(|call| call.1.clone())
            .collect();
        assert_eq!(
            asked,
            vec![
                "https://feed.test/windows-update-nightly.json".to_owned(),
                "https://feed.test/windows-update-nightly.json.sig".to_owned(),
            ]
        );
        assert_eq!(
            check(&*transport, &feed, &installed(7300), UpdateChannel::Stable),
            Ok(Checked::UpToDate),
            "a channel with no Windows feed yet is up to date"
        );
        let failing = StubTransport::new(Box::new(|_, _, _| reply(503, b"")));
        assert_eq!(
            check(&*failing, &feed, &installed(7300), UpdateChannel::Nightly),
            Err(Failure::Status(503))
        );
        let huge = StubTransport::new(Box::new(|_, _, _| {
            reply(200, &vec![b' '; MAX_WINDOWS_MANIFEST_BYTES + 1])
        }));
        assert_eq!(
            check(&*huge, &feed, &installed(7300), UpdateChannel::Nightly),
            Err(Failure::Refused(UpdateError::TooLarge))
        );
        let manifest = manifest("0.2.51-nightly.4", 7400, b"installer");
        let long_signature = StubTransport::new(Box::new(move |_, url, _| {
            if url.ends_with(".sig") {
                reply(200, &[0; SIGNATURE_BYTES + 1])
            } else {
                reply(200, &manifest)
            }
        }));
        assert_eq!(
            check(
                &*long_signature,
                &feed,
                &installed(7300),
                UpdateChannel::Nightly
            ),
            Err(Failure::Refused(UpdateError::Signature))
        );
    }

    #[test]
    fn the_feed_names_are_the_ones_the_release_publishes() {
        let publish = include_str!("../../../.agents/skills/release/scripts/publish.sh");
        for name in [STABLE_FEED, NIGHTLY_FEED] {
            assert!(publish.contains(name), "publish.sh uploads {name}");
        }
        assert_eq!(
            Feed::release(None).url(UpdateChannel::Nightly),
            "https://github.com/ardia-browser/ardia/releases/latest/download/windows-update-nightly.json"
        );
        assert_eq!(
            Feed::release(Some("ftp://elsewhere/".to_owned())).base,
            RELEASE_FEED
        );
        assert_eq!(
            Feed::release(Some("http://127.0.0.1:8080/".to_owned())).base,
            "http://127.0.0.1:8080/"
        );
    }

    #[test]
    fn a_download_is_ready_only_at_the_signed_size_and_sha256() {
        let folder = tempfile::tempdir().unwrap();
        let installer = b"the real installer".to_vec();
        let transport = serving(release("0.2.51-nightly.4", 7400, &installer));
        let Ok(Checked::Offer(offer)) = check(
            &*transport,
            &test_feed(),
            &installed(7300),
            UpdateChannel::Nightly,
        ) else {
            panic!("the feed offers 7400");
        };
        std::fs::write(folder.path().join("Ardia-Setup-7000.exe"), b"old").unwrap();
        std::fs::write(folder.path().join("keep.txt"), b"not ours").unwrap();
        let ready = download(&*transport, &offer, folder.path()).unwrap();
        assert_eq!(ready.path, folder.path().join("Ardia-Setup-7400.exe"));
        assert_eq!(std::fs::read(&ready.path).unwrap(), installer);
        assert!(!folder.path().join("Ardia-Setup-7000.exe").exists());
        assert!(folder.path().join("keep.txt").exists());

        let swapped = serving(vec![(offer.url.clone(), reply(200, b"the fake installer"))]);
        std::fs::remove_file(&ready.path).unwrap();
        assert_eq!(
            download(&*swapped, &offer, folder.path()),
            Err(Failure::Checksum)
        );
        let longer = serving(vec![(
            offer.url.clone(),
            reply(200, b"the real installer, and more"),
        )]);
        assert_eq!(
            download(&*longer, &offer, folder.path()),
            Err(Failure::Checksum)
        );
        let gone = serving(Vec::new());
        assert_eq!(
            download(&*gone, &offer, folder.path()),
            Err(Failure::Download("status 404".to_owned()))
        );
        let left: Vec<_> = std::fs::read_dir(folder.path())
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name())
            .collect();
        assert_eq!(left, vec![std::ffi::OsString::from("keep.txt")]);

        std::fs::write(installer_path(folder.path(), &offer), &installer).unwrap();
        let offline = StubTransport::new(Box::new(|_, _, _| {
            panic!("a verified copy isn't fetched again")
        }));
        assert!(download(&*offline, &offer, folder.path()).is_ok());
    }

    #[test]
    fn an_installer_changed_after_its_download_never_runs() {
        let folder = tempfile::tempdir().unwrap();
        let transport = serving(release("0.2.51-nightly.4", 7400, b"installer"));
        let Session::Ready(ready) = run_session(
            &*transport,
            &test_feed(),
            &installed(7300),
            folder.path(),
            UpdateChannel::Nightly,
            true,
        ) else {
            panic!("the session downloads the offer");
        };
        std::fs::write(&ready.path, b"INSTALLER").unwrap();
        assert_eq!(launch(&ready), Err(Failure::Checksum));
    }

    #[test]
    fn a_session_without_downloads_only_reports_the_offer() {
        let folder = tempfile::tempdir().unwrap();
        let transport = serving(release("0.2.51-nightly.4", 7400, b"installer"));
        let session = run_session(
            &*transport,
            &test_feed(),
            &installed(7300),
            folder.path(),
            UpdateChannel::Nightly,
            false,
        );
        assert!(matches!(session, Session::Found(Offer { build: 7400, .. })));
        assert_eq!(transport.calls.lock().len(), 2);
        assert!(std::fs::read_dir(folder.path()).unwrap().next().is_none());
    }

    #[test]
    fn one_session_runs_at_a_time_and_keeps_its_download() {
        let folder = tempfile::tempdir().unwrap();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let release_rx = Mutex::new(release_rx);
        let files = release("0.2.51-nightly.4", 7400, b"installer");
        let transport = StubTransport::new(Box::new(move |_, url, _| {
            if url.ends_with(".json") {
                release_rx.lock().recv().ok();
            }
            files
                .iter()
                .find(|(path, _)| path == url)
                .map_or_else(|| reply(404, b""), |(_, reply)| reply.clone())
        }));
        let backend = Backend::new(
            installed(7300),
            test_feed(),
            folder.path().to_path_buf(),
            transport,
        );
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let first = done_tx.clone();
        assert!(backend.begin(UpdateChannel::Nightly, true, move |session| {
            first.send(session).ok();
        }));
        assert!(backend.busy());
        assert!(
            !backend.begin(UpdateChannel::Nightly, true, move |session| {
                done_tx.send(session).ok();
            })
        );
        release_tx.send(()).unwrap();
        let session = done_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(matches!(session, Session::Ready(_)));
        assert!(!backend.busy());
        assert_eq!(
            backend
                .ready(UpdateChannel::Nightly)
                .map(|ready| ready.offer.build),
            Some(7400)
        );
        assert_eq!(
            backend.ready(UpdateChannel::Stable),
            None,
            "a nightly download is never offered on Stable"
        );
    }

    #[test]
    fn update_settings_survive_a_relaunch() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(PREFS_FILE);
        let mut prefs = Prefs::open(Some(path.clone()));
        assert_eq!(prefs.string("ACUpdateChannel"), None);
        prefs.set("ACUpdateChannel", Value::from("nightly"));
        prefs.set("SUEnableAutomaticChecks", Value::from(false));
        prefs.set("ACUpdateScheduledCheckFailures", Value::from(3));
        let reopened = Prefs::open(Some(path.clone()));
        assert_eq!(
            reopened.string("ACUpdateChannel").as_deref(),
            Some("nightly")
        );
        assert_eq!(reopened.flag("SUEnableAutomaticChecks"), Some(false));
        assert_eq!(
            reopened.string("ACUpdateScheduledCheckFailures").as_deref(),
            Some("3")
        );
        std::fs::write(&path, b"[1, 2]").unwrap();
        assert_eq!(Prefs::open(Some(path)).string("ACUpdateChannel"), None);
    }
}

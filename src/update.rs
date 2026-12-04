use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

const REPO_URL: &str = "https://github.com/coelhomarcus/playport";
const LATEST_URL: &str = "https://api.github.com/repos/coelhomarcus/playport/releases/latest";
const MAX_ASSET: u64 = 100 * 1024 * 1024;
#[cfg(target_os = "macos")]
const ASSET_NAME: &str = "PlayPort-macos-universal.zip";
#[cfg(target_os = "windows")]
const ASSET_NAME: &str = "PlayPort-windows-x64.exe";

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    immutable: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    state: String,
    digest: Option<String>,
}

impl Release {
    fn update(&self, current: &Version) -> Result<Option<(Version, &Asset)>> {
        let Some(version) = self.tag_name.strip_prefix('v') else {
            return Ok(None);
        };
        let version = Version::parse(version)?;
        if self.draft
            || self.prerelease
            || !version.pre.is_empty()
            || !version.build.is_empty()
            || version <= *current
        {
            return Ok(None);
        }
        ensure!(self.immutable, "a versão do GitHub precisa ser imutável");
        let asset = self
            .assets
            .iter()
            .find(|asset| asset.name == ASSET_NAME)
            .context("pacote desta plataforma ausente no release")?;
        ensure!(
            asset.state == "uploaded" && (1..=MAX_ASSET).contains(&asset.size),
            "pacote inválido"
        );
        Ok(Some((version, asset)))
    }
}

pub fn enabled() -> bool {
    option_env!("PLAYPORT_RELEASE_BUILD") == Some("1")
        && std::env::var_os("PLAYPORT_NO_UPDATE").is_none()
}

pub fn run(app_open: Option<&Mutex<bool>>) -> Result<Option<Version>> {
    ensure!(
        enabled(),
        "atualização disponível nas cópias oficiais do GitHub Releases"
    );
    let executable = fs::canonicalize(std::env::current_exe()?)?;
    let destination = destination(&executable)?;
    let original = executable.metadata()?.modified()?;
    let config = ureq::Agent::config_builder()
        .https_only(true)
        .timeout_global(Some(Duration::from_secs(45)))
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .build();
    let agent = ureq::Agent::new_with_config(config);
    let mut response = match agent
        .get(LATEST_URL)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call()
    {
        Ok(response) => response,
        Err(ureq::Error::StatusCode(404)) => return Ok(None),
        Err(error) => return Err(error).context("consultar GitHub Releases"),
    };
    let release: Release = serde_json::from_reader(
        response
            .body_mut()
            .with_config()
            .limit(1024 * 1024)
            .reader(),
    )?;
    let current = Version::parse(env!("CARGO_PKG_VERSION"))?;
    let Some((version, asset)) = release.update(&current)? else {
        return Ok(None);
    };
    let expected = asset
        .digest
        .as_deref()
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .filter(|digest| digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .context("SHA-256 ausente ou inválido no release")?;

    let parent = destination
        .parent()
        .context("pasta do PlayPort indisponível")?;
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(parent.join(".playport-update.lock"))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    if executable.metadata()?.modified()? != original {
        return Ok(None);
    }
    let staging = tempfile::Builder::new()
        .prefix(".playport-update-")
        .tempdir_in(parent)?;
    let path = staging.path().join(ASSET_NAME);
    let url = format!("{REPO_URL}/releases/download/v{version}/{ASSET_NAME}");
    let mut response = agent
        .get(url.as_str())
        .call()
        .context("baixar nova versão do PlayPort")?;
    let reader = response
        .body_mut()
        .with_config()
        .limit(asset.size + 1)
        .reader();
    let mut file = File::create(&path)?;
    copy_verified(reader, &mut file, asset.size, expected)?;
    file.sync_all()?;
    drop(file);
    let installed = install(&path, &destination, &version, app_open)?;
    Ok(installed.then_some(version))
}

fn copy_verified(
    mut reader: impl Read,
    mut writer: impl Write,
    size: u64,
    expected: &str,
) -> Result<()> {
    let mut hash = Sha256::new();
    let mut received = 0;
    let mut buffer = [0; 32 * 1024];
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        received += count as u64;
        ensure!(received <= size, "tamanho do pacote excedido");
        hash.update(&buffer[..count]);
        writer.write_all(&buffer[..count])?;
    }
    ensure!(received == size, "download incompleto");
    let actual: String = hash
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    ensure!(
        actual.eq_ignore_ascii_case(expected),
        "SHA-256 do pacote não confere"
    );
    Ok(())
}

fn replace_when_open(
    app_open: Option<&Mutex<bool>>,
    replace: impl FnOnce() -> Result<()>,
) -> Result<bool> {
    // The app waits for the filesystem change, but closing it can still cancel a download in progress.
    let guard = app_open
        .map(|open| open.lock())
        .transpose()
        .map_err(|_| anyhow::anyhow!("estado da atualização indisponível"))?;
    if guard.as_deref() == Some(&false) {
        return Ok(false);
    }
    replace()?;
    Ok(true)
}

#[cfg(target_os = "windows")]
fn destination(executable: &Path) -> Result<PathBuf> {
    ensure!(
        executable
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("PlayPort.exe")),
        "execute a cópia extraída de PlayPort.exe"
    );
    Ok(executable.to_owned())
}

#[cfg(target_os = "windows")]
fn install(
    path: &Path,
    destination: &Path,
    _version: &Version,
    app_open: Option<&Mutex<bool>>,
) -> Result<bool> {
    let mut magic = [0; 2];
    File::open(path)?.read_exact(&mut magic)?;
    ensure!(&magic == b"MZ", "executável Windows inválido");
    let parent = destination
        .parent()
        .context("pasta do PlayPort indisponível")?;
    let mut previous = tempfile::Builder::new()
        .prefix(".playport-previous-")
        .suffix(".exe")
        .tempfile_in(parent)?;
    std::io::copy(&mut File::open(destination)?, &mut previous)?;
    previous.as_file().sync_all()?;
    replace_when_open(app_open, || {
        if let Err(error) = self_replace::self_replace(path) {
            // The library can fail after moving the old executable away.
            if !matches!(destination.try_exists(), Ok(true))
                && let Err(restore) = previous.persist_noclobber(destination)
            {
                let (_, backup) = restore
                    .file
                    .keep()
                    .context("preservar a cópia anterior do PlayPort")?;
                return Err(error).with_context(|| {
                    format!(
                        "não foi possível restaurar PlayPort.exe ({}) · cópia anterior em {}",
                        restore.error,
                        backup.display()
                    )
                });
            }
            return Err(error).context("substituir PlayPort.exe");
        }
        Ok(())
    })
}

#[cfg(target_os = "macos")]
fn destination(executable: &Path) -> Result<PathBuf> {
    let app = executable
        .ancestors()
        .nth(3)
        .context("PlayPort.app ausente")?;
    ensure!(
        app.extension().is_some_and(|extension| extension == "app")
            && executable == app.join("Contents/MacOS/playport"),
        "execute o aplicativo PlayPort.app extraído"
    );
    Ok(app.to_owned())
}

#[cfg(target_os = "macos")]
fn install(
    path: &Path,
    destination: &Path,
    version: &Version,
    app_open: Option<&Mutex<bool>>,
) -> Result<bool> {
    use std::process::Command;

    let extracted = path
        .parent()
        .context("pasta temporária ausente")?
        .join("bundle");
    let status = Command::new("/usr/bin/ditto")
        .args(["-x", "-k"])
        .arg(path)
        .arg(&extracted)
        .status()?;
    ensure!(status.success(), "extrair PlayPort.app");
    let candidate = extracted.join("PlayPort.app");
    let plist = candidate.join("Contents/Info.plist");
    let status = Command::new("/usr/bin/codesign")
        .args([
            "--verify",
            "--strict",
            "--all-architectures",
            "-R",
            "=identifier \"dev.playport.diagnostic\"",
        ])
        .arg(&candidate)
        .status()?;
    ensure!(status.success(), "assinatura do PlayPort.app inválida");
    let output = Command::new("/usr/bin/plutil")
        .args(["-extract", "CFBundleShortVersionString", "raw", "-o", "-"])
        .arg(plist)
        .output()?;
    ensure!(
        output.status.success() && String::from_utf8(output.stdout)?.trim() == version.to_string(),
        "versão do PlayPort.app divergente"
    );
    replace_when_open(app_open, || swap_bundles(&candidate, destination))
}

#[cfg(target_os = "macos")]
fn swap_bundles(candidate: &Path, destination: &Path) -> Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let candidate = CString::new(candidate.as_os_str().as_bytes())?;
    let destination = CString::new(destination.as_os_str().as_bytes())?;
    // The two NUL-terminated paths remain live for the atomic exchange.
    if unsafe { libc::renamex_np(candidate.as_ptr(), destination.as_ptr(), libc::RENAME_SWAP) } != 0
    {
        return Err(std::io::Error::last_os_error()).context("substituir PlayPort.app");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_selects_new_stable_immutable_releases() {
        let current = Version::new(0, 1, 0);
        let mut release = Release {
            tag_name: "v0.2.0".into(),
            draft: false,
            prerelease: false,
            immutable: true,
            assets: vec![Asset {
                name: ASSET_NAME.into(),
                size: 3,
                state: "uploaded".into(),
                digest: None,
            }],
        };
        assert_eq!(
            release.update(&current).unwrap().unwrap().0,
            Version::new(0, 2, 0)
        );
        release.immutable = false;
        assert!(release.update(&current).is_err());
        release.immutable = true;
        release.tag_name = "v0.1.0".into();
        assert!(release.update(&current).unwrap().is_none());
        release.tag_name = "v0.2.0-rc.1".into();
        assert!(release.update(&current).unwrap().is_none());
    }

    #[test]
    fn rejects_wrong_size_and_checksum() {
        let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let mut output = Vec::new();
        copy_verified(&b"abc"[..], &mut output, 3, digest).unwrap();
        assert_eq!(output, b"abc");
        assert!(copy_verified(&b"xyz"[..], std::io::sink(), 3, digest).is_err());
        assert!(copy_verified(&b"a"[..], std::io::sink(), 3, digest).is_err());
        assert!(copy_verified(&b"abcd"[..], std::io::sink(), 3, digest).is_err());
    }

    #[test]
    fn closing_cancels_replacement() {
        let open = Mutex::new(false);
        assert!(!replace_when_open(Some(&open), || panic!("app is closing")).unwrap());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn replaces_the_running_windows_executable() {
        const CHILD_ASSET: &str = "PLAYPORT_TEST_UPDATE_ASSET";
        let current = std::env::current_exe().unwrap();
        if let Some(asset) = std::env::var_os(CHILD_ASSET) {
            assert!(install(Path::new(&asset), &current, &Version::new(0, 2, 0), None).unwrap());
            return;
        }

        let root = tempfile::tempdir().unwrap();
        let installed = root.path().join("PlayPort.exe");
        let candidate = root.path().join("candidate.exe");
        fs::copy(&current, &installed).unwrap();
        fs::copy(&current, &candidate).unwrap();
        let mut candidate_file = File::options().append(true).open(&candidate).unwrap();
        candidate_file.write_all(b"PlayPort test upgrade").unwrap();
        drop(candidate_file);
        let status = std::process::Command::new(&installed)
            .args([
                "--exact",
                "update::tests::replaces_the_running_windows_executable",
            ])
            .env(CHILD_ASSET, &candidate)
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(fs::read(installed).unwrap(), fs::read(candidate).unwrap());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn replaces_a_signed_macos_bundle_in_place() {
        use std::process::Command;

        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source/PlayPort.app");
        let installed = root.path().join("PlayPort.app");
        fs::create_dir_all(source.join("Contents/MacOS")).unwrap();
        fs::create_dir(&installed).unwrap();
        fs::write(installed.join("marker"), b"old").unwrap();
        fs::copy("/usr/bin/true", source.join("Contents/MacOS/playport")).unwrap();
        fs::write(
            source.join("Contents/Info.plist"),
            include_bytes!("../packaging/macos/Info.plist"),
        )
        .unwrap();
        assert!(
            Command::new("/usr/bin/codesign")
                .args(["--force", "--sign", "-"])
                .arg(&source)
                .output()
                .unwrap()
                .status
                .success()
        );
        let archive = root.path().join(ASSET_NAME);
        assert!(
            Command::new("/usr/bin/ditto")
                .args(["-c", "-k", "--keepParent"])
                .arg(source)
                .arg(&archive)
                .status()
                .unwrap()
                .success()
        );
        assert!(install(&archive, &installed, &Version::new(0, 1, 0), None).unwrap());
        assert!(installed.join("Contents/MacOS/playport").is_file());
        assert_eq!(
            fs::read(root.path().join("bundle/PlayPort.app/marker")).unwrap(),
            b"old"
        );
    }
}

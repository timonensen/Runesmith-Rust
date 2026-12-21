use std::sync::mpsc::Sender;
use std::thread;
use std::time::Duration;

use reqwest::blocking::Client;
use semver::Version;
use serde::Deserialize;

#[cfg(windows)]
use std::fs::{self, OpenOptions};
#[cfg(windows)]
use std::io::{Read, Write};
#[cfg(windows)]
use std::path::Path;
#[cfg(windows)]
use std::time::{SystemTime, UNIX_EPOCH};

pub const VERSION: &str = env!("RUNESMITH_VERSION");

const LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/timonensen/Runesmith-Rust/releases/latest";
const RELEASE_DOWNLOAD_PREFIX: &str =
    "https://github.com/timonensen/Runesmith-Rust/releases/download/";
const UPDATE_ASSET_NAME: &str = "runesmith.exe";
const MAX_UPDATE_SIZE: u64 = 100 * 1024 * 1024;

#[derive(Clone)]
pub struct UpdateInfo {
    pub version: Version,
    download_url: String,
}

pub enum UpdateEvent {
    Checked(Result<Option<UpdateInfo>, String>),
    Installed(Result<(), String>),
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<ReleaseAsset>,
}

#[derive(Deserialize)]
struct ReleaseAsset {
    name: String,
    browser_download_url: String,
}

pub fn check_for_updates(sender: Sender<UpdateEvent>) {
    thread::spawn(move || {
        let _ = sender.send(UpdateEvent::Checked(check_latest_release()));
    });
}

pub fn install_update(release: UpdateInfo, sender: Sender<UpdateEvent>) {
    thread::spawn(move || {
        let result = install_release(&release);
        let _ = sender.send(UpdateEvent::Installed(result));
    });
}

fn check_latest_release() -> Result<Option<UpdateInfo>, String> {
    let client = Client::builder()
        .user_agent(format!("Runesmith/{VERSION}"))
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|error| format!("Could not create update checker: {error}"))?;
    let release = client
        .get(LATEST_RELEASE_URL)
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .and_then(|response| response.json::<Release>())
        .map_err(|error| format!("Could not check GitHub for updates: {error}"))?;
    let latest_version = parse_release_version(&release.tag_name)?;
    let current_version = Version::parse(VERSION)
        .map_err(|error| format!("The installed app version is invalid: {error}"))?;
    if latest_version <= current_version {
        return Ok(None);
    }

    let asset = release
        .assets
        .into_iter()
        .find(|asset| asset.name == UPDATE_ASSET_NAME)
        .ok_or_else(|| {
            format!(
                "Release {} does not include the Windows update binary.",
                latest_version
            )
        })?;
    if !asset
        .browser_download_url
        .starts_with(RELEASE_DOWNLOAD_PREFIX)
    {
        return Err("The release binary download URL is not trusted.".to_owned());
    }

    Ok(Some(UpdateInfo {
        version: latest_version,
        download_url: asset.browser_download_url,
    }))
}

fn parse_release_version(tag: &str) -> Result<Version, String> {
    let version = tag.strip_prefix('v').unwrap_or(tag);
    Version::parse(version)
        .map_err(|error| format!("GitHub returned invalid release tag '{tag}': {error}"))
}

fn install_release(release: &UpdateInfo) -> Result<(), String> {
    #[cfg(not(windows))]
    {
        let _ = release;
        Err("Automatic updates are currently available on Windows only.".to_owned())
    }

    #[cfg(windows)]
    {
        install_windows_release(release)
    }
}

#[cfg(windows)]
fn install_windows_release(release: &UpdateInfo) -> Result<(), String> {
    use std::os::windows::process::CommandExt;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let executable = std::env::current_exe()
        .map_err(|error| format!("Could not locate the Runesmith executable: {error}"))?;
    let directory = executable
        .parent()
        .ok_or_else(|| "Could not locate the Runesmith installation directory.".to_owned())?;
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| format!("System clock error: {error}"))?
        .as_nanos();
    let staged_executable = directory.join(format!(
        ".runesmith-update-{}-{unique}.exe",
        std::process::id()
    ));
    let script_path = std::env::temp_dir().join(format!(
        "runesmith-updater-{}-{unique}.ps1",
        std::process::id()
    ));
    let log_path = std::env::temp_dir().join(format!(
        "runesmith-updater-{}-{unique}.log",
        std::process::id()
    ));

    if let Err(error) = download_executable(release, &staged_executable) {
        let _ = fs::remove_file(&staged_executable);
        return Err(error);
    }
    let script = updater_script(
        &executable,
        &staged_executable,
        &script_path,
        &log_path,
        std::process::id(),
    );
    let mut script_bytes = vec![0xEF, 0xBB, 0xBF];
    script_bytes.extend_from_slice(script.as_bytes());
    if let Err(error) = fs::write(&script_path, script_bytes) {
        let _ = fs::remove_file(&staged_executable);
        return Err(format!(
            "Could not prepare the updater script {}: {error}",
            script_path.display()
        ));
    }

    match std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-WindowStyle",
            "Hidden",
            "-File",
        ])
        .arg(&script_path)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
    {
        Ok(_) => Ok(()),
        Err(error) => {
            let _ = fs::remove_file(&staged_executable);
            let _ = fs::remove_file(&script_path);
            Err(format!("Could not start the updater: {error}"))
        }
    }
}

#[cfg(windows)]
fn download_executable(release: &UpdateInfo, destination: &Path) -> Result<(), String> {
    let client = Client::builder()
        .user_agent(format!("Runesmith/{VERSION}"))
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|error| format!("Could not create the update downloader: {error}"))?;
    let response = client
        .get(&release.download_url)
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .map_err(|error| format!("Could not download update v{}: {error}", release.version))?;
    if response
        .content_length()
        .is_some_and(|length| length > MAX_UPDATE_SIZE)
    {
        return Err("The update binary exceeds the 100 MB size limit.".to_owned());
    }
    let mut bytes = Vec::new();
    response
        .take(MAX_UPDATE_SIZE + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("Could not read the downloaded update: {error}"))?;
    if bytes.len() as u64 > MAX_UPDATE_SIZE {
        return Err("The update binary exceeds the 100 MB size limit.".to_owned());
    }
    if !bytes.starts_with(b"MZ") {
        return Err("The downloaded file is not a valid Windows executable.".to_owned());
    }

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)
        .map_err(|error| {
            format!(
                "Could not create update file {}: {error}",
                destination.display()
            )
        })?;
    file.write_all(&bytes)
        .and_then(|()| file.sync_all())
        .map_err(|error| {
            format!(
                "Could not save the update file {}: {error}",
                destination.display()
            )
        })
}

#[cfg(windows)]
fn updater_script(
    executable: &Path,
    staged_executable: &Path,
    script_path: &Path,
    log_path: &Path,
    parent_pid: u32,
) -> String {
    let executable = powershell_literal(executable);
    let staged_executable = powershell_literal(staged_executable);
    let script_path = powershell_literal(script_path);
    let log_path = powershell_literal(log_path);
    format!(
        r#"$ErrorActionPreference = 'Stop'
$target = '{executable}'
$staged = '{staged_executable}'
$script = '{script_path}'
$log = '{log_path}'
$parentPid = {parent_pid}
$restartBackground = $false
try {{
    while (Get-Process -Id $parentPid -ErrorAction SilentlyContinue) {{
        Start-Sleep -Milliseconds 250
    }}
    $deadline = (Get-Date).AddSeconds(120)
    while ($true) {{
        $processes = @(Get-CimInstance Win32_Process | Where-Object {{ $_.ExecutablePath -eq $target }})
        $background = @($processes | Where-Object {{ $_.CommandLine -match '(?:^|\s)--background(?:\s|$)' }})
        if ($background.Count -gt 0) {{ $restartBackground = $true }}
        foreach ($process in $background) {{
            Stop-Process -Id $process.ProcessId -Force -ErrorAction SilentlyContinue
        }}
        $remaining = @($processes | Where-Object {{ $_.CommandLine -notmatch '(?:^|\s)--background(?:\s|$)' }})
        if ($remaining.Count -eq 0) {{ break }}
        if ((Get-Date) -ge $deadline) {{
            throw 'Another Runesmith window is still open. Close it and try the update again.'
        }}
        Start-Sleep -Milliseconds 500
    }}
    Move-Item -LiteralPath $staged -Destination $target -Force
    Start-Process -FilePath $target
    if ($restartBackground) {{
        Start-Process -FilePath $target -ArgumentList '--background'
    }}
    Remove-Item -LiteralPath $script -Force -ErrorAction SilentlyContinue
}} catch {{
    $_ | Out-File -LiteralPath $log -Encoding utf8
    Add-Type -AssemblyName PresentationFramework
    [System.Windows.MessageBox]::Show(
        "Runesmith could not finish updating. Details were saved to:`n$log",
        'Runesmith update',
        'OK',
        'Error'
    ) | Out-Null
}}"#
    )
}

#[cfg(windows)]
fn powershell_literal(path: &Path) -> String {
    path.to_string_lossy().replace('\'', "''")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_version_tags_with_or_without_v_prefix() {
        assert_eq!(
            parse_release_version("v1.2.3").unwrap(),
            Version::new(1, 2, 3)
        );
        assert_eq!(
            parse_release_version("1.2.3").unwrap(),
            Version::new(1, 2, 3)
        );
        assert!(parse_release_version("release-1.2.3").is_err());
    }
}

//! No media path, ambient credentials, arbitrary input protocols or playlists.
//! Fail closed on platforms without the sandbox. Never relay process output.
use std::{
    fs::File,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{io::AsyncReadExt, process::Command};

type Result<T> = std::result::Result<T, &'static str>;
const LIMIT: u64 = 512 * 1024;

fn executable(name: &str) -> Result<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|p| p.is_file())
        .ok_or("unavailable")
}

#[cfg(target_os = "macos")]
fn sandbox(program: &Path) -> Result<Command> {
    let mut cmd = Command::new("/usr/bin/sandbox-exec");
    cmd.args(["-p",r#"(version 1)
        (allow default)
        (deny network*)
        (deny file-write*)
        (deny file-read-data)
        (allow file-read-data (literal "/") (subpath "/System") (subpath "/usr/lib")
            (subpath "/nix/store") (subpath "/opt/homebrew/Cellar") (subpath "/usr/local/Cellar"))"#]).arg(program);
    Ok(cmd)
}

#[cfg(target_os = "linux")]
fn sandbox(program: &Path) -> Result<Command> {
    let mut cmd = Command::new(executable("setpriv")?);
    cmd.args([
        "--no-new-privs",
        "--landlock-access",
        "fs",
        "--landlock-access",
        "net:connect-tcp",
    ]);
    for path in [
        program,
        Path::new("/usr/lib"),
        Path::new("/usr/lib64"),
        Path::new("/lib"),
        Path::new("/lib64"),
        Path::new("/nix/store"),
    ] {
        if path.exists() {
            let mut rule = std::ffi::OsString::from("path-beneath:read-file,execute:");
            rule.push(path);
            cmd.arg("--landlock-rule").arg(rule);
        }
    }
    cmd.arg("--").arg(program);
    Ok(cmd)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn sandbox(_: &Path) -> Result<Command> {
    Err("unavailable")
}

// Check the installed sandbox and seekable input protocol before touching
// media. Only cache success. An explicit retry can recover after repair.
pub(super) async fn check() -> Result<()> {
    let (mut cmd, input) = tokio::task::spawn_blocking(|| {
        let cmd = sandbox(&executable("ffprobe")?)?;
        let input = File::open("/dev/null").map_err(|_| "unavailable")?;
        Ok::<_, &'static str>((cmd, input))
    })
    .await
    .map_err(|_| "unavailable")??;
    cmd.args(["-v", "error", "-protocols"]);
    let output = run(cmd, input, Duration::from_secs(5))
        .await
        .map_err(|_| "unavailable")?;
    let protocols = std::str::from_utf8(&output).map_err(|_| "unavailable")?;
    if !protocols
        .lines()
        .take_while(|line| line.trim() != "Output:")
        .any(|line| line.trim() == "fd")
    {
        return Err("unavailable");
    }
    Ok(())
}

pub(super) fn command() -> Result<Command> {
    let mut cmd = sandbox(&executable("ffprobe")?)?;
    cmd.args(["-v","error","-max_alloc","67108864","-probesize","5242880","-analyzeduration","5000000",
        "-protocol_whitelist","fd","-format_whitelist","matroska,webm,mov,mp4,m4a,3gp,3g2,mj2,mpegts,avi",
        "-show_entries",concat!("program_version=version:format=format_name,duration:",
        "stream=index,codec_type,codec_name,profile,width,height,pix_fmt,bits_per_raw_sample,color_primaries,color_transfer,color_space,channels,channel_layout:",
        "stream_tags=language,title:stream_disposition=default,forced,comment,attached_pic:stream_side_data=side_data_type"),
        "-of","json","-i","fd:"]);
    Ok(cmd)
}

pub(super) async fn run(mut cmd: Command, file: File, limit: Duration) -> Result<Vec<u8>> {
    let mut child = cmd
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::from(file))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "unavailable")?;
    let result = tokio::time::timeout(limit, async {
        let mut bytes = Vec::new();
        child
            .stdout
            .take()
            .ok_or("failed")?
            .take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| "failed")?;
        if bytes.len() as u64 > LIMIT {
            return Err("oversized");
        }
        let status = child.wait().await.map_err(|_| "failed")?;
        if !status.success() {
            return Err("unsupported");
        }
        Ok(bytes)
    })
    .await
    .unwrap_or(Err("timeout"));
    if result.is_err() {
        let _ = child.kill().await;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn limits_and_missing_program_are_redacted() {
        let input = || File::open("/dev/null").unwrap();
        let mut sleep = Command::new("/bin/sleep");
        sleep.arg("5");
        assert_eq!(
            run(sleep, input(), Duration::from_millis(30))
                .await
                .unwrap_err(),
            "timeout"
        );
        assert_eq!(
            run(
                Command::new("/usr/bin/yes"),
                input(),
                Duration::from_secs(3)
            )
            .await
            .unwrap_err(),
            "oversized"
        );
        assert_eq!(
            run(
                Command::new("/nonexistent/secret"),
                input(),
                Duration::from_secs(1)
            )
            .await
            .unwrap_err(),
            "unavailable"
        );
    }
}

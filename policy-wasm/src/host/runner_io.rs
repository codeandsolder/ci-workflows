//! Shared runner output and file transport.
use super::{Result, checked, command};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub fn append(path: &Path, text: &str) -> Result<()> {
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(text.as_bytes())?;
    Ok(())
}
pub fn output(name: &str, value: &str) -> Result<()> {
    if value.contains(['\n', '\r']) {
        return Err("Invalid workflow output".into());
    }
    append(
        Path::new(&env::var("GITHUB_OUTPUT")?),
        &format!("{name}={value}\n"),
    )
}
pub fn summary(text: &str) -> Result<()> {
    if let Some(path) = env::var_os("GITHUB_STEP_SUMMARY") {
        append(Path::new(&path), text)?;
    } else {
        print!("{text}");
    }
    Ok(())
}
pub fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut file = fs::File::create(path)?;
    serde_json::to_writer(&mut file, value)?;
    writeln!(file)?;
    Ok(())
}
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}
pub fn path_text(path: &Path) -> Result<&str> {
    Ok(path.to_str().ok_or("Non-UTF8 runner path")?)
}
pub fn setting_path(name: &str) -> Result<PathBuf> {
    let path = PathBuf::from(env::var(name)?);
    if !path.is_absolute() {
        return Err(format!("{name} must be absolute").into());
    }
    Ok(path)
}
pub fn scratch(prefix: &str) -> Result<PathBuf> {
    let parent = setting_path("RUNNER_TEMP")?.canonicalize()?;
    let template = parent.join(format!("{prefix}XXXXXXXX"));
    let path = checked(
        "mktemp",
        Command::new("mktemp").arg("-d").arg(template).output()?,
    )?;
    Ok(PathBuf::from(path.trim_end()))
}
fn digest_output(output: std::process::Output) -> Result<String> {
    let text = checked("sha256sum", output)?;
    let digest = text
        .split_whitespace()
        .next()
        .filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("Invalid SHA256 output")?;
    Ok(digest.into())
}
pub fn hash_file(path: &Path) -> Result<String> {
    digest_output(
        Command::new("sha256sum")
            .arg("--binary")
            .stdin(Stdio::from(fs::File::open(path)?))
            .output()?,
    )
}
pub fn digest(value: &serde_json::Value) -> Result<String> {
    let hash = digest_output(command(
        "sha256sum",
        ["--binary"],
        Some(&serde_json::to_vec(value)?),
    )?)?;
    Ok(hash[..24].to_owned())
}
pub fn remove(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path)?,
        Ok(_) => fs::remove_file(path)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

pub fn now_ms() -> Result<i64> {
    use std::time::{SystemTime, UNIX_EPOCH};
    Ok(i64::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
    )?)
}
pub fn iso_time(ms: i64) -> Result<String> {
    // GNU date is part of the Linux host's coreutils runtime. Render the
    // exact integral-millisecond deadline, not a floating-point timestamp.
    let seconds = ms.div_euclid(1000);
    let millis = ms.rem_euclid(1000);
    let instant = if ms < 0 && millis != 0 {
        format!("-{}.{:03}", seconds.unsigned_abs() - 1, 1000 - millis)
    } else {
        format!("{seconds}.{millis:03}")
    };
    Ok(checked(
        "UTC timestamp",
        command(
            "date",
            [
                "-u",
                "-d",
                &format!("@{instant}"),
                "+%Y-%m-%dT%H:%M:%S.%3NZ",
            ],
            None,
        )?,
    )?
    .trim()
    .to_owned())
}

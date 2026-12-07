//! Shared compiler selection and publication-age policy. The native host
//! supplies immutable manifests, HTTP headers and the current UTC clock.
use crate::calendar::{date_ms, http_date_ms};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{error::Error, io};

const MINIMUM_AGE_MS: i64 = 72 * 60 * 60 * 1000;

pub fn channel(source: &str) -> Result<String, String> {
    let manifest: toml::Value = toml::from_str(source).map_err(|error| error.to_string())?;
    manifest
        .get("toolchain")
        .and_then(|value| value.get("channel"))
        .and_then(toml::Value::as_str)
        .filter(|value| !value.is_empty() && !value.chars().any(char::is_whitespace))
        .map(str::to_owned)
        .ok_or_else(|| "missing native toolchain channel".into())
}

fn nightly_date(channel: &str) -> Result<i64, Box<dyn Error>> {
    let date = channel
        .strip_prefix("nightly-")
        .ok_or("expected a dated nightly")?;
    date_ms(date)
}

fn choose<'a>(
    tier: &str,
    requested: &'a str,
    caller: Option<&'a str>,
) -> Result<&'a str, Box<dyn Error>> {
    match tier {
        "release" => {
            let selected = if requested.is_empty() {
                caller.unwrap_or_default()
            } else {
                requested
            };
            if selected.is_empty() {
                return Err("release CI requires an explicit compatibility compiler or a native repository pin".into());
            }
            if selected.chars().any(char::is_whitespace) {
                return Err("invalid compiler channel".into());
            }
            Ok(selected)
        }
        "routine" => {
            let selected = caller.ok_or("routine CI requires a root rust-toolchain.toml")?;
            nightly_date(selected)?;
            if !requested.is_empty() && requested != selected {
                return Err(format!(
                    "routine CI compiler must match the repository pin: {selected}"
                )
                .into());
            }
            Ok(selected)
        }
        _ => Err(format!("unknown validation tier: {tier}").into()),
    }
}

fn publication_time(
    channel: &str,
    header: Option<&str>,
    now_ms: i64,
) -> Result<i64, Box<dyn Error>> {
    let date = nightly_date(channel)?;
    let published = http_date_ms(header.ok_or("missing nightly manifest publication timestamp")?)?;
    if !(date..=now_ms).contains(&published) {
        return Err(format!("invalid nightly manifest publication timestamp: {channel}").into());
    }
    Ok(published)
}

fn require_age(
    channel: &str,
    published_ms: Option<i64>,
    now_ms: i64,
) -> Result<i64, Box<dyn Error>> {
    let date = nightly_date(channel)?;
    let published = published_ms
        .filter(|published| (date..=now_ms).contains(published))
        .ok_or_else(|| {
            format!("nightly unavailable or invalid publication timestamp: {channel}")
        })?;
    if now_ms
        .checked_sub(published)
        .is_none_or(|age| age < MINIMUM_AGE_MS)
    {
        return Err(format!("nightly unavailable or below 72-hour quarantine: {channel}").into());
    }
    Ok(published)
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case", deny_unknown_fields)]
enum Request {
    Pin {
        manifest: String,
    },
    Choose {
        tier: String,
        requested: String,
        caller: Option<String>,
    },
    NightlyDate {
        channel: String,
    },
    Publication {
        channel: String,
        last_modified: Option<String>,
        now_ms: i64,
    },
    Age {
        channel: String,
        published_ms: Option<i64>,
        now_ms: i64,
    },
}

fn decide(request: Request) -> Result<Value, Box<dyn Error>> {
    Ok(match request {
        Request::Pin { manifest } => json!(channel(&manifest)?),
        Request::Choose {
            tier,
            requested,
            caller,
        } => json!(choose(&tier, &requested, caller.as_deref())?),
        Request::NightlyDate { channel } => json!(nightly_date(&channel)?),
        Request::Publication {
            channel,
            last_modified,
            now_ms,
        } => json!(publication_time(
            &channel,
            last_modified.as_deref(),
            now_ms
        )?),
        Request::Age {
            channel,
            published_ms,
            now_ms,
        } => json!(require_age(&channel, published_ms, now_ms)?),
    })
}

pub fn execute() -> Result<(), Box<dyn Error>> {
    let request = serde_json::from_reader(io::stdin().lock())?;
    serde_json::to_writer(io::stdout().lock(), &decide(request)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_compiler_and_quarantine() -> Result<(), Box<dyn Error>> {
        let pin = "nightly-2026-11-19";
        let date = nightly_date(pin)?;
        let published = publication_time(
            pin,
            Some("Thu, 19 Nov 2026 13:00:00 GMT"),
            date + 86_400_000,
        )?;
        assert_eq!(choose("routine", "", Some(pin))?, pin);
        assert!(choose("routine", "nightly-2026-11-20", Some(pin)).is_err());
        assert_eq!(choose("release", "1.100.0", None)?, "1.100.0");
        assert_eq!(
            require_age(pin, Some(published), published + MINIMUM_AGE_MS)?,
            published
        );
        assert!(require_age(pin, Some(published), published + MINIMUM_AGE_MS - 1).is_err());
        assert!(require_age(pin, Some(date - 1), published + MINIMUM_AGE_MS).is_err());
        assert!(
            publication_time(
                pin,
                Some("Fri, 19 Nov 2026 13:00:00 GMT"),
                date + 86_400_000
            )
            .is_err()
        );
        assert!(nightly_date("nightly-2026-02-29").is_err());
        assert!(nightly_date("nightly-2024-02-29").is_ok());
        Ok(())
    }
}

fn load_pin(root: &std::path::Path) -> Result<Option<String>, Box<dyn Error>> {
    use std::{fs, io::ErrorKind};
    if root.join("rust-toolchain").try_exists()? {
        return Err("use a native rust-toolchain.toml rather than rust-toolchain".into());
    }
    match fs::read_to_string(root.join("rust-toolchain.toml")) {
        Ok(source) => Ok(Some(channel(&source)?)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn selected_pin(
    root: &std::path::Path,
    fallback: Option<&std::path::Path>,
) -> Result<Option<String>, Box<dyn Error>> {
    if let Some(pin) = load_pin(root)? {
        return Ok(Some(pin));
    }
    fallback.map_or(Ok(None), load_pin)
}

fn now_ms() -> Result<i64, Box<dyn Error>> {
    Ok(i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis(),
    )?)
}

fn lookup_nightly(channel: &str) -> Result<i64, Box<dyn Error>> {
    nightly_date(channel)?;
    let date = channel
        .strip_prefix("nightly-")
        .ok_or("Expected dated nightly")?;
    let output = std::process::Command::new("curl")
        .args([
            "--silent",
            "--show-error",
            "--fail",
            "--head",
            "--location",
            "--max-time",
            "20",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            &format!("https://static.rust-lang.org/dist/{date}/channel-rust-nightly.toml"),
        ])
        .output()?;
    if !output.status.success() {
        return Err(format!("nightly manifest unavailable: {channel}").into());
    }
    let headers = String::from_utf8(output.stdout)?;
    // curl can emit multiple header blocks when following redirects.
    let last = headers
        .trim_end()
        .rsplit("\r\n\r\n")
        .next()
        .unwrap_or_default();
    let modified = last
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find_map(|(name, value)| {
            name.eq_ignore_ascii_case("last-modified")
                .then_some(value.trim())
        });
    let now = now_ms()?;
    let published = publication_time(channel, modified, now)?;
    require_age(channel, Some(published), now)
}

pub fn resolve_cli(root: &std::path::Path, args: &[String]) -> Result<(), Box<dyn Error>> {
    let (tier, requested, fallback) = match args {
        [tier, requested] => (tier, requested, None),
        [tier, requested, fallback] => (
            tier,
            requested,
            (!fallback.is_empty()).then(|| std::path::Path::new(fallback)),
        ),
        _ => return Err("Expected TIER REQUESTED [FALLBACK_DIR]".into()),
    };
    let caller = selected_pin(root, fallback)?;
    let selected = choose(tier, requested, caller.as_deref())?;
    if selected.starts_with("nightly") {
        lookup_nightly(selected)?;
    }
    println!("{selected}");
    Ok(())
}

#[cfg(test)]
mod native_host_tests {
    use super::*;
    use crate::test_fixture::Fixture;

    #[test]
    fn missing_caller_pin_uses_provider_but_invalid_caller_never_falls_back()
    -> Result<(), Box<dyn Error>> {
        let caller = Fixture::create()?;
        let provider = Fixture::create()?;
        provider.write(
            "rust-toolchain.toml",
            "[toolchain]\nchannel='nightly-2026-11-26'",
        )?;
        assert_eq!(
            selected_pin(caller.root(), Some(provider.root()))?.as_deref(),
            Some("nightly-2026-11-26")
        );
        caller.write(
            "rust-toolchain.toml",
            "[toolchain]\nchannel='nightly-2026-11-19'",
        )?;
        assert_eq!(
            selected_pin(caller.root(), Some(provider.root()))?.as_deref(),
            Some("nightly-2026-11-19")
        );
        caller.write("rust-toolchain.toml", "[toolchain]\nprofile='minimal'")?;
        assert!(selected_pin(caller.root(), Some(provider.root())).is_err());
        Ok(())
    }
}

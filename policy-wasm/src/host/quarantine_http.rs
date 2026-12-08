//! Single-flight authoritative HTTPS with paced retries and bounded budget.
use super::{Result, checked, command};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const AGENT: &str = "codeandsolder-ci-release-quarantine/1.0";

pub struct Response {
    pub status: u16,
    pub retry_after: String,
    pub body: Value,
}
pub fn request(url: &str, body: Option<&Value>, timeout: u64) -> Result<Response> {
    let seconds = format!("{}.{:03}", timeout / 1000, timeout % 1000);
    // Last two lines contain curl's transport metadata, not response body.
    // TLS validation is mandatory; no redirects to non-HTTPS protocols.
    let mut args = vec![
        "--silent",
        "--show-error",
        "--location",
        "--max-redirs",
        "3",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--connect-timeout",
        "10",
        "--max-time",
        &seconds,
        "--user-agent",
        AGENT,
        "--header",
        "Accept: application/json",
        "--write-out",
        "\n%{http_code}\n%header{retry-after}",
    ];
    let data = body.map(serde_json::to_vec).transpose()?;
    if data.is_some() {
        args.extend([
            "--header",
            "Content-Type: application/json",
            "--data-binary",
            "@-",
        ]);
    }
    args.extend(["--", url]);
    let output = checked("HTTPS request", command("curl", args, data.as_deref())?)?;
    let (body, retry_after) = output
        .rsplit_once('\n')
        .ok_or("Missing HTTPS retry metadata")?;
    let (body, status) = body.rsplit_once('\n').ok_or("Missing HTTPS status")?;
    let status: u16 = status.parse()?;
    let body = if (200..300).contains(&status) {
        serde_json::from_str(body)?
    } else {
        Value::Null
    };
    Ok(Response {
        status,
        retry_after: retry_after.trim().to_owned(),
        body,
    })
}
pub fn now_ms() -> Result<i64> {
    Ok(i64::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
    )?)
}

trait Transport {
    fn clock(&self) -> u64;
    fn wall(&self) -> Result<i64>;
    fn sleep(&mut self, ms: u64);
    fn get(&mut self, name: &str, timeout: u64) -> Result<Response>;
}
struct Live {
    start: Instant,
}
impl Transport for Live {
    fn clock(&self) -> u64 {
        u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
    fn wall(&self) -> Result<i64> {
        now_ms()
    }
    fn sleep(&mut self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }
    fn get(&mut self, name: &str, timeout: u64) -> Result<Response> {
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err("Invalid crates.io package name".into());
        }
        request(
            &format!("https://crates.io/api/v1/crates/{name}"),
            None,
            timeout,
        )
    }
}
fn retry_after(value: &str, wall: i64) -> u64 {
    if let Ok(seconds) = value.parse::<u64>() {
        return seconds.saturating_mul(1000);
    }
    super::calendar::http_date_ms(value)
        .ok()
        .and_then(|date| u64::try_from(date.saturating_sub(wall)).ok())
        .unwrap_or_default()
}
fn lookup(
    transport: &mut impl Transport,
    names: &BTreeSet<&str>,
    budget: u64,
) -> BTreeMap<String, Value> {
    let mut next = transport.clock();
    let deadline = next.saturating_add(budget);
    let mut output = BTreeMap::new();
    for name in names {
        let result = (|| -> Result<Value> {
            for attempt in 0..4 {
                if next.max(transport.clock()) >= deadline {
                    return Err("crates.io request budget exhausted".into());
                }
                let wait = next.saturating_sub(transport.clock());
                if wait > 0 {
                    transport.sleep(wait);
                }
                let start = transport.clock();
                if start >= deadline {
                    return Err("crates.io request budget exhausted".into());
                }
                next = start.saturating_add(1000);
                let backoff = 1000_u64 << attempt;
                match transport.get(name, (deadline - start).min(30_000)) {
                    Ok(response) if (200..300).contains(&response.status) => {
                        return Ok(response.body);
                    }
                    Ok(response) => {
                        let retry = matches!(response.status, 408 | 429 | 500..=599);
                        if retry {
                            let cooldown =
                                backoff.max(retry_after(&response.retry_after, transport.wall()?));
                            next = next.max(transport.clock().saturating_add(cooldown));
                        }
                        if !retry || attempt == 3 {
                            return Err(format!("HTTP {}", response.status).into());
                        }
                    }
                    Err(error) => {
                        next = next.max(transport.clock().saturating_add(backoff));
                        if attempt == 3 {
                            return Err(error);
                        }
                    }
                }
            }
            Err("crates.io retry budget exhausted".into())
        })();
        output.insert(
            (*name).into(),
            result.unwrap_or_else(|error| json!({"error":error.to_string()})),
        );
    }
    output
}
fn budget(count: u64) -> u64 {
    480_000_u64
        .saturating_add(count.saturating_mul(2000))
        .min(1_800_000)
}
pub fn publications(packages: &[Value]) -> Result<BTreeMap<String, Value>> {
    let names = packages
        .iter()
        .map(|pkg| pkg["name"].as_str().ok_or("Missing crate name"))
        .collect::<std::result::Result<BTreeSet<_>, _>>()?;
    Ok(lookup(
        &mut Live {
            start: Instant::now(),
        },
        &names,
        budget(u64::try_from(names.len())?),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    struct Fake {
        now: u64,
        calls: usize,
        waits: Vec<u64>,
        responses: VecDeque<Response>,
    }
    impl Transport for Fake {
        fn clock(&self) -> u64 {
            self.now
        }
        fn wall(&self) -> Result<i64> {
            Ok(1_800_000_000_000 + i64::try_from(self.now)?)
        }
        fn sleep(&mut self, ms: u64) {
            self.now += ms;
            self.waits.push(ms);
        }
        fn get(&mut self, _: &str, _: u64) -> Result<Response> {
            self.calls += 1;
            Ok(self.responses.pop_front().unwrap_or(Response {
                status: 200,
                retry_after: String::new(),
                body: json!({"versions":[]}),
            }))
        }
    }
    #[test]
    fn bounded_pacing_and_retry_after() {
        let mut fake = Fake {
            now: 0,
            calls: 0,
            waits: Vec::new(),
            responses: VecDeque::from([Response {
                status: 429,
                retry_after: "3".into(),
                body: Value::Null,
            }]),
        };
        let result = lookup(&mut fake, &BTreeSet::from(["a", "b"]), 10_000);
        assert_eq!(fake.calls, 3);
        assert_eq!(fake.waits, [3000, 1000]);
        assert!(result["a"]["versions"].is_array());
        fake.now = 0;
        fake.calls = 0;
        fake.waits.clear();
        fake.responses.push_back(Response {
            status: 429,
            retry_after: "120".into(),
            body: Value::Null,
        });
        let result = lookup(&mut fake, &BTreeSet::from(["a", "b"]), 10_000);
        assert_eq!(fake.calls, 1);
        assert_eq!(fake.waits, [] as [u64; 0]);
        assert_eq!(result["a"]["error"], "crates.io request budget exhausted");
        assert_eq!(result["b"]["error"], "crates.io request budget exhausted");
    }
    #[test]
    fn large_workspace_has_one_request_per_crate() {
        let values: Vec<_> = (0..800).map(|i| format!("crate-{i}")).collect();
        let names = values.iter().map(String::as_str).collect();
        let mut fake = Fake {
            now: 0,
            calls: 0,
            waits: Vec::new(),
            responses: VecDeque::new(),
        };
        assert_eq!(lookup(&mut fake, &names, budget(800)).len(), 800);
        assert_eq!(fake.calls, 800);
        assert_eq!(fake.waits.len(), 799);
    }
}

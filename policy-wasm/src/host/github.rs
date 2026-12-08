//! Shared authenticated GitHub transport. Explicit bounded pagination and
//! no policy decisions about API responses in the transport.
use super::{Result, checked, command};
use serde_json::Value;

pub fn gh(args: &[&str], timeout: u32) -> Result<String> {
    let seconds = timeout.to_string();
    let mut invocation = vec!["--kill-after=5s", &seconds, "gh"];
    invocation.extend_from_slice(args);
    checked("GitHub CLI", command("timeout", invocation, None)?)
}
pub fn get(endpoint: &str) -> Result<Value> {
    Ok(serde_json::from_str(&gh(&["api", endpoint], 45)?)?)
}
pub fn logs(endpoint: &str) -> Result<String> {
    gh(&["api", "--allow-escape-sequences", endpoint], 90)
}
pub fn mutate(endpoint: &str, method: &str, payload: Option<&Value>) -> Result<Value> {
    let mut args = vec!["--kill-after=5s", "45", "gh", "api", "-X", method];
    if payload.is_some() {
        args.extend(["--input", "-"]);
    }
    args.push(endpoint);
    let bytes = payload.map(serde_json::to_vec).transpose()?;
    let output = checked(
        "GitHub mutation",
        command("timeout", args, bytes.as_deref())?,
    )?;
    if output.trim().is_empty() {
        Ok(Value::Null)
    } else {
        Ok(serde_json::from_str(&output)?)
    }
}
pub fn pages_with(
    endpoint: &str,
    field: Option<&str>,
    mut get: impl FnMut(&str) -> Result<Value>,
) -> Result<Vec<Value>> {
    let mut all = Vec::new();
    let separator = if endpoint.contains('?') { '&' } else { '?' };
    for page in 1..=100 {
        let payload = get(&format!("{endpoint}{separator}per_page=100&page={page}"))?;
        let batch = field
            .map_or(&payload, |key| &payload[key])
            .as_array()
            .ok_or_else(|| {
                format!(
                    "Missing API array {} in {endpoint}",
                    field.unwrap_or("<root>")
                )
            })?;
        all.extend(batch.iter().cloned());
        if batch.len() < 100 {
            return Ok(all);
        }
    }
    Err(format!("Unexpected API pagination depth: {endpoint}").into())
}
pub fn pages(endpoint: &str, field: Option<&str>) -> Result<Vec<Value>> {
    pages_with(endpoint, field, get)
}
pub fn string<'a>(value: &'a Value, field: &str) -> Result<&'a str> {
    value[field]
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| format!("Missing API field {field}").into())
}
pub fn id(value: &Value, field: &str) -> Result<u64> {
    value[field]
        .as_u64()
        .filter(|v| *v > 0)
        .ok_or_else(|| format!("Invalid API ID {field}").into())
}
pub fn encode(value: &str) -> String {
    use std::fmt::Write as _;
    let mut result = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            result.push(char::from(byte));
        } else {
            // String writes cannot fail.
            let _ = write!(result, "%{byte:02X}");
        }
    }
    result
}
pub fn map<T: Sync, R: Send>(
    items: &[T],
    limit: usize,
    f: impl Fn(&T) -> R + Sync,
) -> Result<Vec<R>> {
    let mut results = Vec::with_capacity(items.len());
    for batch in items.chunks(limit) {
        std::thread::scope(|scope| {
            let jobs: Vec<_> = batch.iter().map(|item| scope.spawn(|| f(item))).collect();
            for job in jobs {
                results.push(job.join().map_err(|_| "GitHub inventory worker panicked")?);
            }
            Ok::<_, Box<dyn std::error::Error>>(())
        })?;
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn exact_pagination_and_missing_page() -> Result<()> {
        let mut calls = Vec::new();
        let data = pages_with("repos/test/repo/actions/runners", Some("runners"), |path| {
            calls.push(path.to_owned());
            Ok(
                json!({"runners": if calls.len()==1 {(0..100).collect::<Vec<_>>()} else {vec![100]}}),
            )
        })?;
        assert_eq!(data.len(), 101);
        assert!(calls[1].ends_with("page=2"));
        assert!(pages_with("fake", Some("runners"), |_| Ok(json!({}))).is_err());
        Ok(())
    }
}

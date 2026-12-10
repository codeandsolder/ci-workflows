//! HTTPS and GitHub transport for the stable-release WASI policy.
use super::{Policy, Result, checked, command};
use serde_json::{Value, json};

const LABEL: &str = "automation:rust-release";
const MANIFEST: &str = "https://static.rust-lang.org/dist/channel-rust-stable.toml";

fn gh(args: &[&str]) -> Result<String> {
    checked("gh", command("gh", args, None)?)
}

fn field<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key]
        .as_str()
        .ok_or_else(|| format!("Missing {key} in stable release policy decision").into())
}

pub fn run(policy: &Policy, args: &[String]) -> Result<()> {
    let [repository] = args else {
        return Err("usage: ci-host stable-release-review OWNER/REPO".into());
    };
    if !regex::Regex::new(r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$")?.is_match(repository) {
        return Err("Invalid repository".into());
    }
    let manifest = checked(
        "curl",
        command(
            "curl",
            [
                "--fail",
                "--silent",
                "--show-error",
                "--location",
                "--connect-timeout",
                "10",
                "--max-time",
                "30",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                MANIFEST,
            ],
            None,
        )?,
    )?;
    let release: Value = policy.execute("stable-release-parse", &json!({"manifest":manifest}))?;
    eprintln!(
        "Current stable Rust: {} {}",
        field(&release, "version")?,
        field(&release, "date")?
    );
    gh(&[
        "label",
        "create",
        LABEL,
        "--repo",
        repository,
        "--color",
        "8250df",
        "--description",
        "Queued automatically when stable Rust changes",
        "--force",
    ])?;
    let issues: Value = serde_json::from_str(&gh(&[
        "api",
        "--method",
        "GET",
        "--paginate",
        "--slurp",
        &format!("repos/{repository}/issues"),
        "-f",
        "state=all",
        "-f",
        &format!("labels={LABEL}"),
        "-F",
        "per_page=100",
    ])?)?;
    let decision: Value = policy.execute(
        "stable-release-plan",
        &json!({"release":release,"issues":issues}),
    )?;
    let output = match field(&decision, "state")? {
        "existing" => {
            json!({"existing":decision["number"].as_u64().ok_or("Missing existing issue number")?})
        }
        "create" => {
            let url = gh(&[
                "issue",
                "create",
                "--repo",
                repository,
                "--title",
                field(&decision, "title")?,
                "--label",
                LABEL,
                "--body",
                field(&decision, "body")?,
            ])?;
            json!({"created":url.trim()})
        }
        _ => return Err("Unexpected stable release review decision".into()),
    };
    println!("{}", serde_json::to_string(&output)?);
    Ok(())
}

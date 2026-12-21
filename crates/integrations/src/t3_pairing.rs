//! Pair only destinations reported by T3's own linked-environment list. No MCP credentials
//! are shared. Studio calls this on a worker, after the user chooses a machine.
use super::{calendar_http as https, credentials};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use url::Url;
use zeroize::Zeroizing;

const SCOPES: &str = "orchestration:read diagnostics:read";
pub const MAX_PEERS: usize = 7; // One of the host's eight sockets belongs to the local environment.

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Machine {
    pub id: String,
    pub label: String,
    pub url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Link {
    environment_id: String,
    label: String,
    urls: Vec<String>,
}

fn origin(url: &str) -> Option<String> {
    let uri: hyper::Uri = url.parse().ok()?;
    let authority = uri.authority()?.as_str();
    if uri.scheme_str()? != "https"
        || uri.path() != "/"
        || uri.query().is_some()
        || !authority
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b))
        || uri.host()?.is_empty()
        || url.contains('#')
        || authority.len() > 255
    {
        return None;
    }
    Some(format!("https://{}", authority.to_ascii_lowercase()))
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

fn parse_links(bytes: &[u8]) -> Result<Vec<Machine>> {
    let links: Vec<Link> = serde_json::from_slice(bytes).context("Unexpected T3 machine list")?;
    let mut machines = Vec::new();
    for link in links {
        if !valid_id(&link.environment_id) {
            continue;
        }
        let label: String = link
            .label
            .chars()
            .filter(|c| !c.is_control())
            .take(64)
            .collect();
        for url in link.urls.iter().filter_map(|s| origin(s)) {
            let machine = Machine {
                id: link.environment_id.clone(),
                label: label.clone(),
                url,
            };
            if !machines.contains(&machine) {
                machines.push(machine);
            }
        }
    }
    Ok(machines)
}

pub fn discover() -> Result<Vec<Machine>> {
    let home = std::env::var_os("USERPROFILE").context("Windows profile is unavailable")?;
    let home = std::path::PathBuf::from(home).join(".t3");
    let path = std::fs::read_to_string(home.join("userdata/cli-command-path-entry"))
        .ok()
        .map(|s| std::path::PathBuf::from(s.trim()).join("t3.cmd"))
        .filter(|p| p.is_absolute() && p.is_file())
        .unwrap_or_else(|| home.join("bin/t3.cmd"));
    let mut child = Command::new(path)
        .args(["environment", "list", "--json"])
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .context("Install the t3 command from T3 Code, then try again")?;
    let stdout = child.stdout.take().context("Missing T3 output")?;
    let reader = std::thread::spawn(move || {
        use std::io::Read;
        let mut bytes = Vec::new();
        stdout.take(1 << 20).read_to_end(&mut bytes)?;
        Ok::<_, std::io::Error>(bytes)
    });
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(
                status.success(),
                "T3 couldn't list machines. Check Linked environments in T3 Code."
            );
            break;
        }
        if start.elapsed() > Duration::from_secs(20) {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("T3 took too long to list machines. Try again.");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let endpoints = parse_links(
        &reader
            .join()
            .map_err(|_| anyhow::anyhow!("Could not read the T3 machine list"))??,
    )?;
    // A machine may be reachable through both Tailscale and T3 Connect. Offer one
    // destination, preferring the first reachable address in T3's order.
    let mut machines: Vec<Machine> = Vec::new();
    for endpoint in endpoints {
        if let Some(existing) = machines.iter_mut().find(|m| m.id == endpoint.id) {
            if existing.verify_identity().is_err() && endpoint.verify_identity().is_ok() {
                *existing = endpoint;
            }
        } else {
            machines.push(endpoint);
        }
    }
    Ok(machines)
}

fn check_grant(reply: &Value) -> Result<&str> {
    let scope = reply["scope"].as_str().unwrap_or_default();
    ensure!(
        scope.split_whitespace().count() == 2
            && SCOPES
                .split_whitespace()
                .all(|s| scope.split_whitespace().any(|granted| s == granted))
            && reply["token_type"] == "Bearer",
        "Pair with thread and diagnostics read access only"
    );
    reply["access_token"]
        .as_str()
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic()))
        .context("T3 did not issue a usable grant")
}

fn parameter(url: &Url, key: &str) -> Option<String> {
    url.query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

/// Accept the same pairing links as T3 (including desktop app links).
/// Only the previously chosen machine can receive a code. Never follow a pasted URL.
fn pairing_code(input: &str, destination: &str) -> Result<Zeroizing<String>> {
    let input = input.trim();
    ensure!(
        !input.is_empty() && input.len() <= 8192,
        "Enter a one-time code or pairing link."
    );
    let code = if input.contains("://") || input.contains("#token=") || input.contains("?token=") {
        let invalid = "Copy a fresh pairing link or just the code from T3 Code.";
        let mut link = if input.contains("://") {
            Url::parse(input)
        } else {
            Url::parse(&format!("https://{input}"))
        }
        .context(invalid)?;
        if link.scheme() == "t3code" || link.scheme().starts_with("t3code-") {
            ensure!(
                link.host_str() == Some("pair") && matches!(link.path(), "" | "/"),
                invalid
            );
            link =
                Url::parse(&parameter(&link, "pairingUrl").context(invalid)?).context(invalid)?;
        }
        let host = match parameter(&link, "host") {
            Some(address) => Url::parse(&address).context(invalid)?,
            None => link.clone(),
        };
        let selected = Url::parse(destination).context("Invalid machine address")?;
        ensure!(
            host.username().is_empty()
                && host.password().is_none()
                && host.origin() == selected.origin()
                && host.scheme() == "https",
            "This link uses a different address. Select the matching machine or copy only its code."
        );
        let fragment = link.fragment().unwrap_or_default();
        url::form_urlencoded::parse(fragment.as_bytes())
            .find(|(k, _)| k == "token")
            .map(|(_, v)| v.into_owned())
            .or_else(|| parameter(&link, "token"))
            .context(invalid)?
    } else {
        input.to_owned()
    };
    let code = Zeroizing::new(code);
    ensure!(
        code.len() <= 2048
            && !code.is_empty()
            && code.bytes().all(|b| b.is_ascii_graphic())
            && !code.contains("://"),
        "Check the pairing code and try again."
    );
    Ok(code)
}

impl Machine {
    fn key(&self) -> Result<String> {
        ensure!(valid_id(&self.id), "Invalid T3 environment");
        Ok(format!("plugin/t3/peer/{}", self.id))
    }

    pub fn forget(&self) -> Result<()> {
        let key = self.key()?;
        if let Err(e) = credentials::remove(&key) {
            if !e.downcast_ref::<windows::core::Error>().is_some_and(|e| {
                e.code() == windows::Win32::Foundation::ERROR_NOT_FOUND.to_hresult()
            }) {
                return Err(e);
            }
        }
        Ok(())
    }

    fn verify_identity(&self) -> Result<()> {
        ensure!(
            origin(&self.url).as_ref() == Some(&self.url),
            "Invalid T3 destination"
        );
        let descriptor = https::request(
            "GET",
            &format!("{}/.well-known/t3/environment", self.url),
            &[],
            &[],
            64 * 1024,
        )
        .context("Can't reach that T3 server. Try another address or check T3 Connect.")?;
        ensure!(
            serde_json::from_slice::<Value>(&descriptor)?["environmentId"] == self.id,
            "That address belongs to a different T3 environment"
        );
        Ok(())
    }

    pub fn pair(&self, input: &str) -> Result<()> {
        let key = self.key()?;
        let code = pairing_code(input, &self.url)?;
        self.verify_identity()?;
        let body = Zeroizing::new(https::form(&[
            (
                "grant_type",
                "urn:ietf:params:oauth:grant-type:token-exchange",
            ),
            ("subject_token", &code),
            (
                "subject_token_type",
                "urn:t3:params:oauth:token-type:environment-bootstrap",
            ),
            (
                "requested_token_type",
                "urn:ietf:params:oauth:token-type:access_token",
            ),
            ("scope", SCOPES),
            ("client_label", "Glaze (read only)"),
            ("client_device_type", "desktop"),
            ("client_os", "Windows"),
        ]));
        let bytes = Zeroizing::new(
            https::request(
                "POST",
                &format!("{}/oauth/token", self.url),
                &[("Content-Type", "application/x-www-form-urlencoded")],
                body.as_bytes(),
                16 * 1024,
            )
            .context(
                "Pairing failed. Check the connection and use a fresh code from this machine.",
            )?,
        );
        let reply: Value = serde_json::from_slice(&bytes).context("Invalid T3 pairing response")?;
        let token = check_grant(&reply)?;
        let grant = Zeroizing::new(json!({"url":self.url,"token":token}).to_string());
        credentials::write(&key, &grant).context("Windows could not save the read-only connection.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_t3_codes_and_links_only_for_the_chosen_address() {
        let decode = |s| pairing_code(s, "https://remote.example");
        for input in [
            " ab-12 ",
            "https://remote.example/#token=ab-12",
            "remote.example?token=ab-12",
            "https://t3.codes/?host=https%3A%2F%2Fremote.example#token=ab-12",
            "t3code-nightly://pair?pairingUrl=https%3A%2F%2Fremote.example%2F%23token%3Dab-12",
        ] {
            assert_eq!(decode(input).unwrap().as_str(), "ab-12");
        }
        for input in [
            "https://remote.example/#token=",
            "https://remote.example.attacker.test/#token=example",
            "https://remote.example:8443/#token=example",
            "t3code://pair?pairingUrl=https%3A%2F%2Fother.example%2F%23token%3Dexample",
            "https://remote.example/?host=https://other.example#token=example",
            "http://remote.example/#token=example",
            "https://remote.example/#token=ab%0A12",
            "example input",
        ] {
            assert!(!decode(input).unwrap_err().to_string().contains("example"));
        }
    }

    #[test]
    #[ignore = "requires the installed T3 CLI and reachable linked environments"]
    fn linked_machine_descriptors() -> Result<()> {
        let links = discover()?;
        let ids: std::collections::BTreeSet<_> = links.iter().map(|m| &m.id).collect();
        assert_eq!(ids.len(), links.len());
        let matches = links.iter().filter(|m| m.verify_identity().is_ok()).count();
        println!(
            "T3 discovery matched {matches}/{} linked environments over HTTPS",
            links.len()
        );
        ensure!(
            matches > 0 && matches == links.len(),
            "A linked environment is unavailable"
        );
        Ok(())
    }
    #[test]
    fn linked_hosts_only_keep_clean_tls_origins() {
        let machines = parse_links(br#"[{"environmentId":"id","label":"Laptop","urls":["http://box","https://name@host","https://bad/path","https://bad#secret","https://GOOD:8443/","https://good:8443"]}]"#).unwrap();
        assert_eq!(machines.len(), 1);
        assert_eq!(machines[0].url, "https://good:8443");
        assert!(!valid_id("x/other"));
    }

    #[test]
    fn never_store_a_broader_or_incomplete_grant() {
        let mut grant = json!({"scope":"diagnostics:read orchestration:read","access_token":"test","token_type":"Bearer"});
        assert!(check_grant(&grant).is_ok());
        for scope in [
            "diagnostics:read",
            "orchestration:read diagnostics:read terminal:operate",
            "orchestration:operate diagnostics:read",
        ] {
            grant["scope"] = json!(scope);
            assert!(check_grant(&grant).is_err());
        }
    }
}

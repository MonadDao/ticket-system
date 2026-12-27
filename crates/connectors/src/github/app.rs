//! GitHub.com OAuth, scoped installation tokens, and signed revocations.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::{Client, StatusCode, Url, redirect, retry};
use ring::{
    hmac,
    rand::SystemRandom,
    signature::{RSA_PKCS1_SHA256, RsaKeyPair},
};
use rustls_pki_types::pem::{self, SectionKind};
use serde::Deserialize;
use serde_json::{Value, json};
use ticket_application::{Error, GithubRepository, IssueJob, ModelName, Organization};

use super::{Binding, DeepSeek, Gateway, Http, Outcome, read};

const API: &str = "https://api.github.com";
const ACCEPT: &str = "application/vnd.github+json";

#[derive(Clone, Copy)]
enum IssuesPermission {
    Read,
    Write,
}

impl IssuesPermission {
    fn value(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
        }
    }
}

/// Private startup configuration. Keep the signing key and both secrets outside Git.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GithubConfig {
    /// GitHub App slug used in the installation link.
    pub slug: String,
    /// Public OAuth client ID, also used as the app JWT issuer.
    pub client_id: String,
    /// OAuth client secret.
    pub client_secret: String,
    /// GitHub App RSA private key from the private deployment configuration.
    pub private_key_pem: String,
    /// Shared secret for GitHub webhook signatures.
    pub webhook_secret: String,
    /// Local Ollama model used to classify candidate issues.
    pub model: String,
}

/// Server-only GitHub App client. User tokens and installation tokens are never rendered.
pub struct GithubApp {
    client: Client,
    slug: String,
    client_id: String,
    client_secret: String,
    key: RsaKeyPair,
    webhook: hmac::Key,
    model: String,
}

/// Repository administration proven by a GitHub user access token for an installation.
pub struct GithubInstallation {
    /// GitHub installation ID.
    pub id: u64,
    /// Repositories administered by the authenticating GitHub user and granted to the app.
    pub repositories: Vec<(u64, String)>,
}

/// A verified removal. It can only reduce authorization.
#[derive(Debug, PartialEq, Eq)]
pub struct Revocation {
    /// GitHub installation ID.
    pub installation: u64,
    /// Removed repository IDs. None suspends or removes the installation.
    pub repositories: Option<Vec<u64>>,
}

fn url(path: &str) -> Result<Url, Error> {
    Url::parse(path).map_err(|_| Error::Invalid)
}

fn nonempty(value: &Value) -> Result<&str, Error> {
    value
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(Error::Unavailable)
}

fn id(value: &Value) -> Result<u64, Error> {
    value.as_u64().filter(|n| *n > 0).ok_or(Error::Invalid)
}

impl GithubApp {
    /// Initialize the GitHub App and validate its configuration without network access.
    ///
    /// # Errors
    /// Fails for invalid identifiers, a missing or malformed RSA key, or a TLS setup error.
    pub fn new(config: GithubConfig) -> Result<Self, Error> {
        let GithubConfig {
            slug,
            client_id,
            client_secret,
            private_key_pem,
            webhook_secret,
            model,
        } = config;
        if slug.is_empty()
            || !slug.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || client_id.is_empty()
            || !client_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            || client_secret.trim().is_empty()
            || webhook_secret.len() < 32
            || model.trim().is_empty()
        {
            return Err(Error::Invalid);
        }
        let mut private_key = private_key_pem.as_bytes();
        let key = loop {
            break match pem::from_buf(&mut private_key).map_err(|_| Error::Invalid)? {
                Some((SectionKind::RsaPrivateKey, der)) => RsaKeyPair::from_der(&der),
                Some((SectionKind::PrivateKey, der)) => RsaKeyPair::from_pkcs8(&der),
                // This section was skipped by the previous PEM reader as well.
                Some((SectionKind::EchConfigList, _)) => continue,
                _ => return Err(Error::Invalid),
            };
        }
        .map_err(|_| Error::Invalid)?;
        let client = Client::builder()
            .user_agent("ticket-system")
            .redirect(redirect::Policy::none())
            .retry(retry::never())
            .no_proxy()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|_| Error::Unavailable)?;
        Ok(Self {
            client,
            slug,
            client_id,
            client_secret,
            key,
            webhook: hmac::Key::new(hmac::HMAC_SHA256, webhook_secret.as_bytes()),
            model,
        })
    }

    /// Public GitHub installation page for the configured app.
    pub fn install_url(&self) -> String {
        format!("https://github.com/apps/{}/installations/new", self.slug)
    }

    /// URL for GitHub App user authorization with PKCE S256.
    ///
    /// # Errors
    /// Fails if the fixed GitHub URL cannot be formed.
    pub fn oauth_url(&self, callback: &str, state: &str, challenge: &str) -> Result<String, Error> {
        Ok(url("https://github.com/login/oauth/authorize")?
            .query_pairs_mut()
            .append_pair("client_id", &self.client_id)
            .append_pair("redirect_uri", callback)
            .append_pair("state", state)
            .append_pair("code_challenge", challenge)
            .append_pair("code_challenge_method", "S256")
            .finish()
            .to_string())
    }

    fn jwt(&self) -> Result<String, Error> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::Unavailable)?
            .as_secs();
        let header = URL_SAFE_NO_PAD.encode(br#"{"typ":"JWT","alg":"RS256"}"#);
        let payload = URL_SAFE_NO_PAD.encode(
            json!({
                "iat": now.saturating_sub(60), "exp": now + 540, "iss": self.client_id
            })
            .to_string(),
        );
        let message = format!("{header}.{payload}");
        let mut signature = vec![0; self.key.public().modulus_len()];
        self.key
            .sign(
                &RSA_PKCS1_SHA256,
                &SystemRandom::new(),
                message.as_bytes(),
                &mut signature,
            )
            .map_err(|_| Error::Unavailable)?;
        Ok(format!("{message}.{}", URL_SAFE_NO_PAD.encode(signature)))
    }

    async fn get(&self, token: &str, path: &str) -> Result<Value, Error> {
        read(
            self.client
                .get(format!("{API}{path}"))
                .header("Accept", ACCEPT)
                .header("X-GitHub-Api-Version", "2022-11-28")
                .bearer_auth(token),
            StatusCode::OK,
        )
        .await
    }

    async fn pages(&self, token: &str, path: &str, key: &str) -> Result<Vec<Value>, Error> {
        let mut result = Vec::new();
        for index in 1..=20 {
            let mut data = self
                .get(token, &format!("{path}?per_page=100&page={index}"))
                .await?;
            let count = id_or_zero(&data["total_count"])?;
            let rows = data[key].as_array_mut().ok_or(Error::Unavailable)?;
            if rows.len() > 100 {
                return Err(Error::Unavailable);
            }
            let last = rows.len() < 100;
            result.append(rows);
            let have = u64::try_from(result.len()).map_err(|_| Error::Unavailable)?;
            if have == count {
                return Ok(result);
            }
            if last || have > count {
                return Err(Error::Unavailable);
            }
        }
        Err(Error::Unavailable)
    }

    /// Exchange the browser code and enumerate installations where the GitHub user
    /// administers eligible repositories. Only metadata comes back to the caller.
    ///
    /// # Errors
    /// Rejects an invalid code, provider failure, incomplete pagination or ambiguous data.
    pub async fn authorized_installations(
        &self,
        callback: &str,
        code: &str,
        verifier: &str,
    ) -> Result<Vec<GithubInstallation>, Error> {
        let values = [
            ("client_id", self.client_id.as_str()),
            ("client_secret", &self.client_secret),
            ("redirect_uri", callback),
            ("code", code),
            ("code_verifier", verifier),
        ];
        let response = read(
            self.client
                .post("https://github.com/login/oauth/access_token")
                .header("Accept", "application/json")
                .form(&values),
            StatusCode::OK,
        )
        .await?;
        let token = nonempty(&response["access_token"])?;
        let mut installations = Vec::new();
        let mut seen = BTreeSet::new();
        for install in self
            .pages(token, "/user/installations", "installations")
            .await?
        {
            let installation = id(&install["id"])?;
            if !seen.insert(installation) {
                return Err(Error::Unavailable);
            }
            if !eligible_installation(&install) {
                continue;
            }
            let path = format!("/user/installations/{installation}/repositories");
            let repositories = administered(self.pages(token, &path, "repositories").await?)?;
            if !repositories.is_empty() {
                installations.push(GithubInstallation {
                    id: installation,
                    repositories,
                });
            }
        }
        Ok(installations)
    }

    async fn mint(
        &self,
        grant: &GithubRepository,
        permission: IssuesPermission,
    ) -> Result<Http, Error> {
        let installation = grant.installation();
        let repo = grant.id();
        let response = read(self.client.post(format!("{API}/app/installations/{installation}/access_tokens"))
            .header("Accept", ACCEPT).header("X-GitHub-Api-Version", "2022-11-28")
            .bearer_auth(self.jwt()?).json(&json!({"repository_ids":[repo], "permissions":{"issues":permission.value(),"metadata":"read"}})),
            StatusCode::CREATED).await?;
        let token = validate_token(&response, repo, permission)?.to_owned();
        Ok(Http {
            client: self.client.clone(),
            token,
            model: self.model.clone(),
        })
    }

    /// Claim and process one approved ticket with a newly issued single-repository token.
    /// The application rechecks the grant at claim time, before writing, and before recording a link.
    ///
    /// # Errors
    /// Fails if the local tenant lock or job state is unavailable.
    pub async fn run_once(&self, tenant: &Mutex<Organization>) -> Result<Outcome, Error> {
        let work = Organization::transact(tenant, |org| {
            let Some((project, grant)) = org.github_ready() else {
                return Ok(None);
            };
            let Some(job) = org.claim_issue(project, grant.name())? else {
                return Ok(None);
            };
            let binding = Binding {
                org: org.id(),
                project,
                repository: grant.name().to_owned(),
                repository_id: grant.id(),
            };
            Ok(Some((binding, grant, job)))
        })?;
        let Some((binding, grant, job)) = work else {
            return Ok(Outcome::Idle);
        };
        let result = tokio::time::timeout(Duration::from_secs(240), async {
            check_grant(tenant, &job)?;
            let http = self.mint(&grant, IssuesPermission::Read).await?;
            binding
                .sync(
                    tenant,
                    &Scoped {
                        app: self,
                        binding: &binding,
                        grant: &grant,
                        http,
                        tenant,
                        job: &job,
                    },
                    &job,
                )
                .await
        })
        .await
        .ok()
        .and_then(Result::ok);
        let ticket = job.ticket();
        let linked = Organization::transact(tenant, |org| org.resolve_issue(job, result))?;
        Ok(linked.map_or(Outcome::NeedsReview(ticket), |number| {
            Outcome::Linked(ticket, number)
        }))
    }

    /// Verify a webhook against the exact request bytes before interpreting it.
    ///
    /// # Errors
    /// Rejects an invalid MAC and malformed payloads for supported revocation events.
    pub fn revocation(
        &self,
        event: &str,
        signature: &str,
        body: &[u8],
    ) -> Result<Option<Revocation>, Error> {
        verify(&self.webhook, signature, body)?;
        decode_event(event, body)
    }
}

struct Scoped<'a> {
    app: &'a GithubApp,
    binding: &'a Binding,
    grant: &'a GithubRepository,
    http: Http,
    tenant: &'a Mutex<Organization>,
    job: &'a IssueJob,
}

fn check_grant(tenant: &Mutex<Organization>, job: &IssueJob) -> Result<(), Error> {
    Organization::transact(tenant, |org| org.check_issue_grant(job))
}

impl Gateway for Scoped<'_> {
    async fn get(&self, path: &str) -> Result<Value, Error> {
        check_grant(self.tenant, self.job)?;
        self.http.get(path).await
    }
    async fn create(&self, path: &str, body: Value) -> Result<Value, Error> {
        check_grant(self.tenant, self.job)?;
        let writer = self.app.mint(self.grant, IssuesPermission::Write).await?;
        check_grant(self.tenant, self.job)?;
        self.binding
            .private_repo(&writer, &format!("/repos/{}", self.grant.name()))
            .await?;
        check_grant(self.tenant, self.job)?;
        writer.create(path, body).await
    }
    async fn infer(&self, model: Option<&ModelName>, data: Value) -> Result<Value, Error> {
        check_grant(self.tenant, self.job)?;
        if let Some(model_id) = model.and_then(ModelName::deepseek_id) {
            let client = Organization::transact(self.tenant, |org| {
                DeepSeek::new(org.deepseek_key(self.job)?.expose())
            })?;
            return client.infer(&self.http.client, model_id, data).await;
        }
        self.http.infer(model, data).await
    }
}

fn id_or_zero(value: &Value) -> Result<u64, Error> {
    value.as_u64().ok_or(Error::Unavailable)
}

fn eligible_installation(data: &Value) -> bool {
    data.get("suspended_at").is_some_and(Value::is_null)
        && data["repository_selection"] == "selected"
        && data["permissions"]["issues"] == "write"
}

fn validate_token(data: &Value, repo: u64, permission: IssuesPermission) -> Result<&str, Error> {
    let repos = data["repositories"].as_array().ok_or(Error::Forbidden)?;
    if repos.len() != 1
        || repos.first().and_then(|r| r["id"].as_u64()) != Some(repo)
        || data["permissions"]["issues"] != permission.value()
        || data["permissions"]["metadata"] != "read"
        || data["permissions"]
            .as_object()
            .is_none_or(|p| p.keys().any(|k| k != "issues" && k != "metadata"))
    {
        return Err(Error::Forbidden);
    }
    nonempty(&data["token"])
}

fn administered(rows: Vec<Value>) -> Result<Vec<(u64, String)>, Error> {
    let mut result = BTreeMap::new();
    for row in rows {
        if row["private"] != true
            || row["visibility"] != "private"
            || row["archived"] != false
            || row["has_issues"] != true
            || row["permissions"]["admin"] != true
        {
            continue;
        }
        let id = id(&row["id"])?;
        if result
            .insert(id, nonempty(&row["full_name"])?.to_owned())
            .is_some()
        {
            return Err(Error::Unavailable);
        }
    }
    Ok(result.into_iter().collect())
}

fn verify(key: &hmac::Key, signature: &str, body: &[u8]) -> Result<(), Error> {
    let raw = signature
        .strip_prefix("sha256=")
        .filter(|s| s.len() == 64 && s.is_ascii())
        .ok_or(Error::Unauthorized)?;
    let mut digest = [0; 32];
    for (value, index) in digest.iter_mut().zip((0..64).step_by(2)) {
        *value = u8::from_str_radix(raw.get(index..index + 2).ok_or(Error::Unauthorized)?, 16)
            .map_err(|_| Error::Unauthorized)?;
    }
    hmac::verify(key, body, &digest).map_err(|_| Error::Unauthorized)
}

fn decode_event(event: &str, body: &[u8]) -> Result<Option<Revocation>, Error> {
    if !matches!(
        event,
        "installation" | "installation_repositories" | "repository"
    ) {
        return Ok(None);
    }
    let data: Value = serde_json::from_slice(body).map_err(|_| Error::Invalid)?;
    let repositories = match (event, data["action"].as_str()) {
        ("installation", Some("deleted" | "suspend")) => None,
        ("installation_repositories", Some("removed")) => {
            let removed = data["repositories_removed"]
                .as_array()
                .ok_or(Error::Invalid)?;
            let ids = removed
                .iter()
                .map(|r| id(&r["id"]))
                .collect::<Result<Vec<_>, _>>()?;
            if ids.is_empty() {
                return Ok(None);
            }
            Some(ids)
        }
        ("repository", Some("publicized" | "archived" | "deleted" | "transferred" | "renamed")) => {
            Some(vec![id(&data["repository"]["id"])?])
        }
        _ => return Ok(None),
    };
    Ok(Some(Revocation {
        installation: id(&data["installation"]["id"])?,
        repositories,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_repositories_without_private_administered_issues() -> Result<(), Error> {
        let repo = json!({"id":1,"full_name":"acme/private","private":true,"visibility":"private",
            "archived":false,"has_issues":true,"permissions":{"admin":true}});
        let mut rows = vec![repo.clone()];
        for (field, value) in [
            ("visibility", json!("internal")),
            ("has_issues", json!(false)),
            ("archived", json!(true)),
            ("permissions", json!({"admin":false})),
        ] {
            let mut other = repo.clone();
            other[field] = value;
            rows.push(other);
        }
        assert_eq!(administered(rows)?, vec![(1, "acme/private".to_owned())]);
        Ok(())
    }

    #[test]
    fn minted_token_must_be_limited_to_exactly_one_repository_and_issues() -> Result<(), Error> {
        let valid = json!({"token":"synthetic","repositories":[{"id":17}],"permissions":{"metadata":"read","issues":"write"}});
        assert_eq!(
            validate_token(&valid, 17, IssuesPermission::Write)?,
            "synthetic"
        );
        assert_eq!(
            validate_token(&valid, 18, IssuesPermission::Write),
            Err(Error::Forbidden)
        );
        assert_eq!(
            validate_token(&valid, 17, IssuesPermission::Read),
            Err(Error::Forbidden)
        );
        let mut excess = valid.clone();
        excess["permissions"]["contents"] = json!("read");
        assert_eq!(
            validate_token(&excess, 17, IssuesPermission::Write),
            Err(Error::Forbidden)
        );
        let mut excess = valid;
        excess["repositories"] = json!([{"id":17},{"id":18}]);
        assert_eq!(
            validate_token(&excess, 17, IssuesPermission::Write),
            Err(Error::Forbidden)
        );
        Ok(())
    }

    #[test]
    fn verifies_exact_payload_and_only_processes_removals() -> Result<(), Error> {
        // GitHub's published HMAC-SHA256 test vector.
        let key = hmac::Key::new(hmac::HMAC_SHA256, b"It's a Secret to Everybody");
        let signature = "sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17";
        verify(&key, signature, b"Hello, World!")?;
        assert_eq!(
            verify(&key, signature, b"Hello World!"),
            Err(Error::Unauthorized)
        );
        let payload =
            br#"{"action":"removed","installation":{"id":7},"repositories_removed":[{"id":33}]}"#;
        assert_eq!(
            decode_event("installation_repositories", payload)?,
            Some(Revocation {
                installation: 7,
                repositories: Some(vec![33])
            })
        );
        assert_eq!(decode_event("installation", payload)?, None);
        assert_eq!(
            decode_event(
                "installation",
                br#"{"action":"unsuspend","installation":{"id":7}}"#
            )?,
            None
        );
        assert_eq!(
            decode_event("issues", br#"{"action":"closed","installation":{"id":7}}"#)?,
            None
        );
        Ok(())
    }
}

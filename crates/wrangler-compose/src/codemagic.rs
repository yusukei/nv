//! Codemagic's API for the codemagic service (REQ-021, DES-022): one app
//! per remote environment, named by CODEMAGIC_APP_ID (up registers it,
//! linked to GitHub, when there is none yet), and its variable groups made
//! what the compose file says. The token goes only in the `x-auth-token` header; neither it nor
//! a Secure value is ever shown (REQ-015).

use crate::compose::{Codemagic, Compose};
use crate::remote::Act;
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const API: &str = "https://api.codemagic.io";
const API_V3: &str = "https://codemagic.io/api/v3";
const SOCKET: &str = "https://ws2.codemagic.io";

fn say(msg: String) {
    eprintln!("wrangler-compose: {msg}");
}

/// An answer that was not a success: the HTTP status and Codemagic's
/// message (with the token and Secure values taken out).
#[derive(Debug)]
pub struct ApiError {
    pub status: u16,
    pub message: String,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Codemagic API {}: {}", self.status, self.message)
    }
}

impl std::error::Error for ApiError {}

fn is_missing(e: &anyhow::Error) -> bool {
    e.downcast_ref::<ApiError>()
        .is_some_and(|a| a.status == 404)
}

/// The API token, checked before anything on Cloudflare or Codemagic is
/// touched (DES-022).
pub fn token(c: &Compose) -> Result<String> {
    match &c.codemagic_token {
        Some(t) => Ok(t.clone()),
        None => bail!(crate::tr!(
            "Codemagic の API トークンがありません。CODEMAGIC_API_TOKEN=<トークン> を {} か環境変数に書いてください。トークンは Codemagic の画面の Teams > Personal Account > Integrations > Codemagic API で見られます(何もしていません)",
            "no Codemagic API token; write CODEMAGIC_API_TOKEN=<token> in {} or set it in the environment. The token is in Codemagic under Teams > Personal Account > Integrations > Codemagic API (nothing was done)",
            c.env_file.display()
        )),
    }
}

/// The two API addresses and the socket Codemagic's screen listens on.
/// CODEMAGIC_API_BASE_URL (for tests) points all at one place; anything but
/// this machine must be HTTPS, so the token never travels in the clear.
fn bases() -> Result<(String, String, String)> {
    let Some(base) = base_from_env("CODEMAGIC_API_BASE_URL")? else {
        return Ok((API.to_string(), API_V3.to_string(), SOCKET.to_string()));
    };
    Ok((base.clone(), format!("{base}/api/v3"), base))
}

/// An address given in `var` (for tests), without the trailing slash; it
/// must be HTTPS unless it is this machine, so a token never travels in
/// the clear. None when `var` is not set.
fn base_from_env(var: &str) -> Result<Option<String>> {
    let Some(base) = std::env::var(var).ok().filter(|b| !b.is_empty()) else {
        return Ok(None);
    };
    let base = base.trim_end_matches('/').to_string();
    let local = ["http://127.0.0.1", "http://localhost", "http://[::1]"]
        .iter()
        .any(|p| {
            base == *p || base.starts_with(&format!("{p}:")) || base.starts_with(&format!("{p}/"))
        });
    if !base.starts_with("https://") && !local {
        bail!(crate::tr!(
            "{var} は https:// にしてください(何もしていません)",
            "{var} must be https:// (nothing was done)"
        ));
    }
    Ok(Some(base))
}

/// The owner and name of a github.com repository, read from the URL written
/// in the compose file (`https://github.com/<owner>/<name>`,
/// `git@github.com:<owner>/<name>.git`, `ssh://git@github.com/<owner>/<name>`);
/// None for a repository anywhere else.
pub fn github_path(repository: &str) -> Option<(String, String)> {
    let rest = repository.split_once("://").map_or(repository, |(_, r)| r);
    let (host, path) = rest.split_once(['/', ':'])?;
    let host = host.rsplit('@').next().unwrap_or(host);
    if !host.eq_ignore_ascii_case("github.com") {
        return None;
    }
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, name) = path.split_once('/')?;
    if owner.is_empty() || name.is_empty() || name.contains('/') {
        return None;
    }
    Some((owner.to_string(), name.to_string()))
}

/// The repository as Codemagic's "add from GitHub" sends it: the item of
/// the repository list Codemagic itself reads through its GitHub App, so
/// GitHub is never asked by the tool (DES-022). None when the repository is
/// not on github.com.
pub fn codemagic_repository(cm: &Cm, repository: &str) -> Result<Option<Value>> {
    let Some((owner, name)) = github_path(repository) else {
        return Ok(None);
    };
    let want = format!("{}/{}", owner.to_lowercase(), name.to_lowercase());
    let items = cm.repositories()?;
    let found = items.into_iter().find(|r| {
        r["htmlUrl"]
            .as_str()
            .and_then(github_path)
            .is_some_and(|(o, n)| format!("{}/{}", o.to_lowercase(), n.to_lowercase()) == want)
    });
    match found {
        Some(r) => Ok(Some(r)),
        None => bail!(crate::tr!(
            "Codemagic から {owner}/{name}({repository})が見えません。{}。リポジトリの URL が正しいかも確かめてください(何もしていません)",
            "Codemagic cannot see {owner}/{name} ({repository}); {}. Check that the repository URL is right, too (nothing was done)",
            link_hint()
        )),
    }
}

/// The repository to register: the compose file's `repository`, else the
/// git origin of the compose file's folder (I-8).
pub fn repository(c: &Compose, want: &Codemagic) -> Result<String> {
    if !want.repository.is_empty() {
        return Ok(want.repository.clone());
    }
    let out = std::process::Command::new("git")
        .args(["remote", "get-url", "origin"])
        .current_dir(&c.root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stderr(std::process::Stdio::null())
        .output();
    match out {
        Ok(o) if o.status.success() && !String::from_utf8_lossy(&o.stdout).trim().is_empty() => {
            Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
        }
        _ => bail!(crate::tr!(
            "Codemagic に登録するリポジトリが分かりません。compose ファイルの codemagic のサービスに repository: <URL> を書くか、{} で git の origin を設定してください(何もしていません)",
            "cannot tell which repository to register on Codemagic; write repository: <URL> in the codemagic service of the compose file, or set git's origin in {} (nothing was done)",
            c.root.display()
        )),
    }
}

pub struct Cm {
    agent: ureq::Agent,
    token: String,
    api: String,
    v3: String,
    socket: String,
    /// Values never to show, even inside Codemagic's own messages.
    hidden: Vec<String>,
}

/// One variable of a group as Codemagic has it (a Secure value is null).
#[derive(Clone, Debug)]
pub struct Var {
    pub id: String,
    pub name: String,
    pub value: Option<String>,
    pub secure: bool,
}

#[derive(Clone, Debug)]
pub struct Group {
    pub id: String,
    pub name: String,
    pub vars: Vec<Var>,
}

impl Cm {
    /// `hidden`: the Secure values about to be sent, kept out of messages.
    pub fn new(token: String, hidden: Vec<String>) -> Result<Cm> {
        let (api, v3, socket) = bases()?;
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .user_agent(concat!("wrangler-compose/", env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        let mut hidden: Vec<String> = hidden.into_iter().filter(|v| !v.is_empty()).collect();
        hidden.push(token.clone());
        // Longer first, so a value holding another is hidden whole.
        hidden.sort_by_key(|v| std::cmp::Reverse(v.len()));
        Ok(Cm {
            agent,
            token,
            api,
            v3,
            socket,
            hidden,
        })
    }

    fn hide(&self, text: &str) -> String {
        let mut t = text.to_string();
        for h in &self.hidden {
            t = t.replace(h.as_str(), "***");
        }
        t
    }

    /// One request; the JSON of the answer (Null when there is none).
    fn call(&self, method: &str, url: &str, body: Option<&Value>) -> Result<Value> {
        let res = match method {
            "GET" | "DELETE" => {
                let b = if method == "GET" {
                    self.agent.get(url)
                } else {
                    self.agent.delete(url)
                };
                b.header("x-auth-token", &self.token).call()
            }
            _ => {
                let b = if method == "POST" {
                    self.agent.post(url)
                } else {
                    self.agent.patch(url)
                };
                let body = serde_json::to_vec(body.unwrap_or(&json!({})))?;
                b.header("x-auth-token", &self.token)
                    .header("content-type", "application/json")
                    .send(&body[..])
            }
        };
        let mut res = res.context(crate::tr!(
            "Codemagic につながりません",
            "cannot reach Codemagic"
        ))?;
        let status = res.status().as_u16();
        let reset = res
            .headers()
            .get("ratelimit-reset")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let text = res.body_mut().read_to_string().unwrap_or_default();
        let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if status == 429 {
            bail!(crate::tr!(
                "Codemagic の API の回数の上限(1 時間に 5,000 回)に達しました。{} 秒後にもう一度打ってください",
                "Codemagic's API rate limit (5,000 calls an hour) was reached; try again in {} seconds",
                reset.as_deref().unwrap_or("?")
            ));
        }
        if status >= 300 {
            let mut parts: Vec<String> = v["errors"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|e| e["message"].as_str().map(str::to_string))
                .collect();
            for k in ["message", "detail", "error"] {
                if parts.is_empty()
                    && let Some(m) = v[k].as_str()
                {
                    parts.push(m.to_string());
                }
            }
            let message = if parts.is_empty() {
                format!("{method} {}", url.split('?').next().unwrap_or(url))
            } else {
                parts.join("; ")
            };
            return Err(ApiError {
                status,
                message: self.hide(&message),
            }
            .into());
        }
        Ok(v)
    }

    /// Every page of a v3 list (`page`/`page_size`, up to `total_pages`).
    fn list(&self, path: &str) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        for page in 1.. {
            let v = self.call(
                "GET",
                &format!("{}{path}?page={page}&page_size=100", self.v3),
                None,
            )?;
            let items = v["data"].as_array().cloned().unwrap_or_default();
            let n = items.len();
            out.extend(items);
            let done = match v["total_pages"].as_u64() {
                Some(t) => page >= t,
                None => n < 100,
            };
            if done || n == 0 {
                break;
            }
        }
        Ok(out)
    }

    /// The app, or None when Codemagic has no such app (404).
    pub fn app(&self, id: &str) -> Result<Option<Value>> {
        match self.call("GET", &format!("{}/apps/{id}", self.api), None) {
            Ok(v) => Ok(Some(v["application"].clone())),
            Err(e) if is_missing(&e) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Every app the token sees (the apps API's list).
    /// One text request to Codemagic's socket (Engine.IO over HTTP
    /// polling, as Codemagic's screen uses it); the body of the answer.
    fn socket_call(&self, url: &str, body: Option<&str>) -> Result<String> {
        let res = match body {
            None => self.agent.get(url).header("x-auth-token", &self.token).call(),
            Some(b) => self
                .agent
                .post(url)
                .header("x-auth-token", &self.token)
                .header("content-type", "text/plain")
                .send(b.as_bytes()),
        };
        let mut res = res.context(crate::tr!(
            "Codemagic につながりません",
            "cannot reach Codemagic"
        ))?;
        let status = res.status().as_u16();
        let text = res.body_mut().read_to_string().unwrap_or_default();
        if status >= 300 {
            return Err(ApiError {
                status,
                message: self.hide(&text),
            }
            .into());
        }
        Ok(text)
    }

    /// The GitHub repositories Codemagic sees through its GitHub App, as its
    /// "add from GitHub" screen reads them: GET /repos starts a task, and
    /// the items come on Codemagic's socket (REPOSITORY_LIST_UPDATE) until
    /// the one that says the task is loaded (measured 2026-12-01).
    pub fn repositories(&self) -> Result<Vec<Value>> {
        let base = format!("{}/socket.io/?EIO=4&transport=polling", self.socket);
        let open = self.socket_call(&base, None)?;
        let sid = open
            .strip_prefix('0')
            .and_then(|j| serde_json::from_str::<Value>(j).ok())
            .and_then(|v| v["sid"].as_str().map(str::to_string))
            .ok_or_else(|| {
                anyhow!(crate::tr!(
                    "Codemagic の通知の口の答えが読めません",
                    "cannot read the answer of Codemagic's socket"
                ))
            })?;
        let url = format!("{base}&sid={sid}");
        self.socket_call(&url, Some("40"))?;
        // The namespace is joined before the list is asked for, so no item
        // is missed.
        let mut joined = false;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
        while !joined && std::time::Instant::now() < deadline {
            for p in self.socket_call(&url, None)?.split('\u{1e}') {
                if p.starts_with("40") {
                    joined = true;
                } else if p == "2" {
                    self.socket_call(&url, Some("3"))?;
                }
            }
        }
        let tasks = self.call(
            "GET",
            &format!("{}/repos?teams=false&provider=github", self.api),
            None,
        )?;
        let mut waiting: Vec<String> = tasks["github"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| t.as_str().map(str::to_string))
            .collect();
        let mut items = Vec::new();
        while !waiting.is_empty() {
            if std::time::Instant::now() >= deadline {
                bail!(crate::tr!(
                    "Codemagic からリポジトリの一覧が届きません(90 秒待ちました)。もう一度打ってください(何もしていません)",
                    "Codemagic did not send the repository list (waited 90 seconds); try again (nothing was done)"
                ));
            }
            for p in self.socket_call(&url, None)?.split('\u{1e}') {
                if p == "2" {
                    self.socket_call(&url, Some("3"))?;
                    continue;
                }
                let Some(ev) = p
                    .strip_prefix("42")
                    .and_then(|j| serde_json::from_str::<Value>(j).ok())
                else {
                    continue;
                };
                if ev[0].as_str() != Some("REPOSITORY_LIST_UPDATE") {
                    continue;
                }
                let pl = &ev[1]["payload"];
                if pl["isLoaded"].as_bool() == Some(true) {
                    let t = pl["taskId"].as_str().unwrap_or("");
                    waiting.retain(|w| w != t);
                } else {
                    items.extend(pl["items"].as_array().cloned().unwrap_or_default());
                }
            }
        }
        let _ = self.socket_call(&url, Some("1"));
        Ok(items)
    }

    pub fn apps(&self) -> Result<Vec<Value>> {
        let v = self.call("GET", &format!("{}/apps", self.api), None)?;
        Ok(v["applications"].as_array().cloned().unwrap_or_default())
    }

    /// Registers the repository as a new app; its id. A GitHub repository
    /// (`repo`, from `github_repository`) goes as Codemagic's screen sends
    /// it, so the app is linked to GitHub; a URL alone makes a "Manually
    /// added" app (measured 2026-10-30). The URL form answers the id at the
    /// top (`_id`); the repo form wraps the app in `application`, as GET
    /// /apps/{id} does (measured 2026-10-31).
    pub fn register(&self, repository: &str, repo: Option<&Value>) -> Result<String> {
        let body = match repo {
            Some(r) => json!({ "repo": r, "skipFirstBuild": true, "projectType": "other" }),
            None => json!({ "repositoryUrl": repository }),
        };
        let v = self.call("POST", &format!("{}/apps", self.api), Some(&body))?;
        v["_id"]
            .as_str()
            .or_else(|| v["application"]["_id"].as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .ok_or_else(|| {
                anyhow!(crate::tr!(
                    "Codemagic の答えにアプリの ID(_id)がありません",
                    "Codemagic's answer has no app id (_id)"
                ))
            })
    }

    /// Not in Codemagic's documents, but answers 202 (measured 2026-10-30).
    pub fn delete_app(&self, id: &str) -> Result<()> {
        self.call("DELETE", &format!("{}/apps/{id}", self.api), None)?;
        Ok(())
    }

    /// The app's groups with their variables.
    pub fn groups(&self, app: &str) -> Result<Vec<Group>> {
        let mut out = Vec::new();
        for g in self.list(&format!("/apps/{app}/variable-groups"))? {
            let (Some(id), Some(name)) = (g["id"].as_str(), g["name"].as_str()) else {
                continue;
            };
            let vars = self
                .list(&format!("/variable-groups/{id}/variables"))?
                .iter()
                .filter_map(|x| {
                    Some(Var {
                        id: x["id"].as_str()?.to_string(),
                        name: x["name"].as_str()?.to_string(),
                        value: x["value"].as_str().map(str::to_string),
                        secure: x["secure"].as_bool().unwrap_or(false),
                    })
                })
                .collect();
            out.push(Group {
                id: id.to_string(),
                name: name.to_string(),
                vars,
            });
        }
        Ok(out)
    }

    pub fn create_group(&self, app: &str, name: &str) -> Result<String> {
        let v = self.call(
            "POST",
            &format!("{}/apps/{app}/variable-groups", self.v3),
            Some(&json!({ "name": name })),
        )?;
        v["data"]["id"]
            .as_str()
            .or_else(|| v["id"].as_str())
            .map(str::to_string)
            .ok_or_else(|| {
                anyhow!(crate::tr!(
                    "Codemagic の答えにグループの ID がありません",
                    "Codemagic's answer has no group id"
                ))
            })
    }

    pub fn delete_group(&self, gid: &str) -> Result<()> {
        self.call(
            "DELETE",
            &format!("{}/variable-groups/{gid}", self.v3),
            None,
        )?;
        Ok(())
    }

    /// Adds variables in one call; all Secure or all not.
    pub fn add_vars(&self, gid: &str, secure: bool, vars: &[(String, String)]) -> Result<()> {
        let list: Vec<Value> = vars
            .iter()
            .map(|(n, v)| json!({ "name": n, "value": v }))
            .collect();
        self.call(
            "POST",
            &format!("{}/variable-groups/{gid}/variables", self.v3),
            Some(&json!({ "secure": secure, "variables": list })),
        )?;
        Ok(())
    }

    pub fn update_var(
        &self,
        gid: &str,
        vid: &str,
        value: &str,
        secure: Option<bool>,
    ) -> Result<()> {
        let mut body = json!({ "value": value });
        if let Some(s) = secure {
            body["secure"] = json!(s);
        }
        self.call(
            "PATCH",
            &format!("{}/variable-groups/{gid}/variables/{vid}", self.v3),
            Some(&body),
        )?;
        Ok(())
    }

    pub fn delete_var(&self, gid: &str, vid: &str) -> Result<()> {
        self.call(
            "DELETE",
            &format!("{}/variable-groups/{gid}/variables/{vid}", self.v3),
            None,
        )?;
        Ok(())
    }
}

// ---------------------------------------------------------------- comparing

/// One change to the variable groups, in the order they are made: groups
/// to create, variables to add and change, variables to delete, groups to
/// delete (DES-022).
#[derive(Debug, PartialEq)]
pub enum Change {
    CreateGroup(String),
    Add {
        group: String,
        secure: bool,
        vars: Vec<(String, String)>,
    },
    /// `old`: the value before (None when Secure); `secure`: Some when the
    /// variable turns Secure or plain.
    Update {
        group: String,
        id: String,
        name: String,
        old: Option<String>,
        value: String,
        secure: Option<bool>,
        now_secure: bool,
    },
    DeleteVar {
        group: String,
        id: String,
        name: String,
    },
    DeleteGroup {
        id: String,
        name: String,
    },
}

impl Change {
    fn group(&self) -> &str {
        match self {
            Change::CreateGroup(g) => g,
            Change::Add { group, .. }
            | Change::Update { group, .. }
            | Change::DeleteVar { group, .. } => group,
            Change::DeleteGroup { name, .. } => name,
        }
    }

    /// The change in a plan line: values only when they are not Secure.
    fn details(&self) -> Vec<String> {
        match self {
            Change::CreateGroup(_) | Change::DeleteGroup { .. } => Vec::new(),
            Change::Add { secure, vars, .. } => vars
                .iter()
                .map(|(n, v)| {
                    if *secure {
                        crate::tr!("{n}: +(Secure)", "{n}: + (Secure)")
                    } else {
                        format!("{n}: + {v:?}")
                    }
                })
                .collect(),
            Change::Update {
                name,
                old,
                value,
                secure,
                now_secure,
                ..
            } => vec![match (secure, now_secure) {
                (Some(true), _) => crate::tr!(
                    "{name}: Secure にして入れ直す(値は出さない)",
                    "{name}: made Secure and set again (value not shown)"
                ),
                (Some(false), _) => crate::tr!(
                    "{name}: Secure をやめる → {value:?}",
                    "{name}: no longer Secure → {value:?}"
                ),
                (None, true) => crate::tr!(
                    "{name}: 入れ直す(Secure。値は出さない)",
                    "{name}: set again (Secure, value not shown)"
                ),
                (None, false) => format!(
                    "{name}: {:?} → {value:?}",
                    old.as_deref().unwrap_or_default()
                ),
            }],
            Change::DeleteVar { name, .. } => vec![format!("{name}: -")],
        }
    }
}

/// What up does to the groups, and the Secure variables it leaves as they
/// are (group, name): Codemagic never gives their values back, so they are
/// set again only with --update-secret (REQ-005).
#[derive(Debug, Default)]
pub struct Diff {
    pub changes: Vec<Change>,
    pub kept: Vec<(String, String)>,
}

pub fn diff(want: &Codemagic, now: &[Group], update_secret: bool) -> Diff {
    let mut creates = Vec::new();
    let mut adds = Vec::new();
    let mut deletes = Vec::new();
    let mut kept = Vec::new();
    for g in &want.groups {
        let have = now.iter().find(|x| x.name == g.name);
        if have.is_none() {
            creates.push(Change::CreateGroup(g.name.clone()));
        }
        let vars: &[Var] = have.map(|h| h.vars.as_slice()).unwrap_or(&[]);
        // Name → (value, Secure), what the compose file says.
        let wanted: BTreeMap<&String, (&String, bool)> = g
            .environment
            .iter()
            .map(|(k, v)| (k, (v, false)))
            .chain(g.secrets.iter().map(|(k, v)| (k, (v, true))))
            .collect();
        let mut new: [Vec<(String, String)>; 2] = [Vec::new(), Vec::new()];
        for (name, (value, secure)) in &wanted {
            let existing = vars.iter().find(|v| &&v.name == name);
            match existing {
                // An empty value is not put in (and goes if it is there).
                _ if value.is_empty() => {}
                None => new[usize::from(*secure)].push(((*name).clone(), (*value).clone())),
                Some(v) if v.secure != *secure => adds.push(Change::Update {
                    group: g.name.clone(),
                    id: v.id.clone(),
                    name: v.name.clone(),
                    old: v.value.clone(),
                    value: (*value).clone(),
                    secure: Some(*secure),
                    now_secure: v.secure,
                }),
                Some(v) if *secure => {
                    if update_secret {
                        adds.push(Change::Update {
                            group: g.name.clone(),
                            id: v.id.clone(),
                            name: v.name.clone(),
                            old: None,
                            value: (*value).clone(),
                            secure: None,
                            now_secure: true,
                        });
                    } else {
                        kept.push((g.name.clone(), v.name.clone()));
                    }
                }
                Some(v) if v.value.as_deref() != Some(value.as_str()) => {
                    adds.push(Change::Update {
                        group: g.name.clone(),
                        id: v.id.clone(),
                        name: v.name.clone(),
                        old: v.value.clone(),
                        value: (*value).clone(),
                        secure: None,
                        now_secure: false,
                    })
                }
                Some(_) => {}
            }
        }
        for (i, list) in new.into_iter().enumerate() {
            if !list.is_empty() {
                adds.push(Change::Add {
                    group: g.name.clone(),
                    secure: i == 1,
                    vars: list,
                });
            }
        }
        // Variables the compose file does not have, or whose value is empty;
        // a second one of the same name too.
        let mut seen: Vec<&str> = Vec::new();
        for v in vars {
            let unwanted = wanted
                .get(&v.name)
                .is_none_or(|(value, _)| value.is_empty());
            if unwanted || seen.contains(&v.name.as_str()) {
                deletes.push(Change::DeleteVar {
                    group: g.name.clone(),
                    id: v.id.clone(),
                    name: v.name.clone(),
                });
            }
            seen.push(&v.name);
        }
    }
    let mut groups_gone = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    for h in now {
        if !want.groups.iter().any(|g| g.name == h.name) || seen.contains(&h.name.as_str()) {
            groups_gone.push(Change::DeleteGroup {
                id: h.id.clone(),
                name: h.name.clone(),
            });
        }
        seen.push(&h.name);
    }
    let mut changes = creates;
    changes.extend(adds);
    changes.extend(deletes);
    changes.extend(groups_gone);
    Diff { changes, kept }
}

// ---------------------------------------------------------------- up

/// Whether Codemagic registered a GitHub repository without reaching it
/// through its GitHub App. POST /apps still succeeds then, but the app's
/// repository comes back as `provider: generic` ("Manually added") instead of
/// `github` (measured 2026-10-30): an app that cannot build.
fn not_linked(repository: &str, app: &Value) -> bool {
    github_path(repository).is_some() && app["repository"]["provider"].as_str() != Some("github")
}

/// What to do about an app registered without the GitHub App.
fn link_hint() -> String {
    crate::tr!(
        "GitHub で、このリポジトリに Codemagic の GitHub App を入れて(リポジトリへの許可を足して)ください",
        "install Codemagic's GitHub App on this repository on GitHub (or give it access to the repository)"
    )
}

/// What Codemagic has for this environment now (read with GET only).
pub struct Now {
    /// CODEMAGIC_APP_ID; None means up registers a new app.
    pub app_id: Option<String>,
    pub groups: Vec<Group>,
    /// Without an app yet: the GitHub repository to register (None for one
    /// elsewhere), and the ids of every app there was before registering.
    pub repo: Option<Value>,
    /// The repository registered when there is no app yet.
    pub repository: String,
    pub known: Vec<String>,
}

/// Reads the app and its groups. An id whose app is gone stops: up does not
/// register another one behind the user's back. Neither does an app
/// Codemagic holds without the GitHub App (see `not_linked`).
pub fn read(cm: &Cm, c: &Compose, want: &Codemagic) -> Result<Now> {
    let repository = repository(c, want)?;
    let Some(id) = c.codemagic_app_id.clone() else {
        // Before registering: the repository as Codemagic sees it, and no app of it on
        // Codemagic already (Codemagic hands that one back instead of a new
        // one, and it may be another environment's or another person's).
        let repo = codemagic_repository(cm, &repository)?;
        let apps = cm.apps()?;
        if let Some(r) = &repo
            && let Some(a) = apps.iter().find(|a| {
                a["repository"]["provider"].as_str() == Some("github")
                    && a["repository"]["id"] == r["id"]
            })
        {
            let found = a["_id"].as_str().unwrap_or("");
            bail!(crate::tr!(
                "Codemagic には {} のアプリ {found}({})が既にあります。Codemagic は 1 つのリポジトリに 1 つしかアプリを持たないので、登録しません。この環境で使うなら、CODEMAGIC_APP_ID={found} を {} に書いてください(何もしていません)",
                "Codemagic already has an app {found} for {} ({}); it holds one app per repository, so none is registered. To use it for this environment, write CODEMAGIC_APP_ID={found} in {} (nothing was done)",
                repository,
                a["appName"].as_str().unwrap_or(""),
                c.env_file.display()
            ));
        }
        return Ok(Now {
            app_id: None,
            groups: Vec::new(),
            repo,
            repository,
            known: apps
                .iter()
                .filter_map(|a| a["_id"].as_str().map(str::to_string))
                .collect(),
        });
    };
    let Some(app) = cm.app(&id)? else {
        bail!(crate::tr!(
            "Codemagic にアプリ {id}(CODEMAGIC_APP_ID)がありません。{} から CODEMAGIC_APP_ID の行を消して up すると、新しく登録します(何もしていません)",
            "Codemagic has no app {id} (CODEMAGIC_APP_ID); remove the CODEMAGIC_APP_ID line from {} and up registers a new one (nothing was done)",
            c.env_file.display()
        ));
    };
    if not_linked(&repository, &app) {
        bail!(crate::tr!(
            "Codemagic のアプリ {id} は GitHub と結ばれていません(リポジトリの種類が github でない)。このままではビルドできません。{}。そのあと Codemagic の画面でこのアプリを消し、CODEMAGIC_APP_ID の行を消して up してください(何もしていません)",
            "Codemagic app {id} is not linked to GitHub (its repository is not of the github kind) and cannot build; {}, then delete this app on Codemagic's screen, remove the CODEMAGIC_APP_ID line and up again (nothing was done)",
            link_hint()
        ));
    }
    let groups = cm.groups(&id)?;
    Ok(Now {
        repo: None,
        repository,
        known: Vec::new(),
        app_id: Some(id),
        groups,
    })
}

/// What up says, and has retyped, before registering a new app.
pub fn new_app_ask(svc: &str, env: &str, now: &Now) -> String {
    crate::tr!(
        "{svc}: 環境 {env} の Codemagic のアプリはまだありません。{} を新しく登録します",
        "{svc}: environment {env} has no Codemagic app yet; {} will be registered",
        now.repository
    )
}

/// The plan lines (REQ-014): each group of the compose file, then the
/// groups to delete. The app itself never changes.
pub fn plan(svc: &str, now: &Now, want: &Codemagic, d: &Diff) -> Vec<(char, String, Vec<String>)> {
    let mut out = Vec::new();
    // A new app is shown; an app already there is not (I-5: only changes).
    if now.app_id.is_none() {
        out.push((
            '+',
            crate::tr!("Codemagic のアプリ({svc})", "Codemagic app ({svc})"),
            vec![crate::tr!("登録する: {}", "register {}", now.repository)],
        ));
    }
    for g in &want.groups {
        let mine: Vec<&Change> = d
            .changes
            .iter()
            .filter(|c| c.group() == g.name && !matches!(c, Change::DeleteGroup { .. }))
            .collect();
        let sign = if mine.iter().any(|c| matches!(c, Change::CreateGroup(_))) {
            '+'
        } else if mine.is_empty() {
            '='
        } else {
            '~'
        };
        // Secure values left as they are go in the one note after the plan.
        let details: Vec<String> = mine.iter().flat_map(|c| c.details()).collect();
        out.push((
            sign,
            crate::tr!(
                "Codemagic の変数グループ {}",
                "Codemagic variable group {}",
                g.name
            ),
            details,
        ));
    }
    for c in &d.changes {
        if let Change::DeleteGroup { name, .. } = c {
            out.push((
                '-',
                crate::tr!(
                    "Codemagic の変数グループ {name}",
                    "Codemagic variable group {name}"
                ),
                vec![crate::tr!(
                    "compose ファイルに無い(中の変数も消える)",
                    "not in the compose file (its variables go too)"
                )],
            ));
        }
    }
    out
}

/// Makes Codemagic what the plan says: registers the app (writing its id to
/// `.env.<env>`; an app not linked to GitHub is deleted again and up stops),
/// then the group changes in order. Every step is said as it is done, so a stop shows how far it got; another up finishes the rest.
pub fn apply(cm: &Cm, act: &Act, c: &Compose, now: &Now, d: &Diff) -> Result<()> {
    let file = c.env_file.display().to_string();
    let app = match &now.app_id {
        Some(id) => id.clone(),
        None => {
            let mut id = String::new();
            act.run(
                crate::tr!(
                    "Codemagic にアプリを登録する: {}",
                    "registering an app on Codemagic: {}",
                    now.repository
                ),
                || {
                    id = cm.register(&now.repository, now.repo.as_ref())?;
                    if now.known.contains(&id) {
                        bail!(crate::tr!(
                            "Codemagic は新しいアプリを作らず、既にあるアプリ {id} を返しました。消さず、{file} にも書いていません。この環境で使うなら CODEMAGIC_APP_ID={id} を書いてください",
                            "Codemagic made no new app and handed back the existing app {id}; it was not deleted, and {file} was not written. To use it for this environment, write CODEMAGIC_APP_ID={id}"
                        ));
                    }
                    let app = cm.app(&id)?.unwrap_or(Value::Null);
                    if not_linked(&now.repository, &app) {
                        let undo = match cm.delete_app(&id) {
                            Ok(()) => crate::tr!(
                                "登録したアプリ {id} は消しました",
                                "the app {id} just registered was deleted"
                            ),
                            Err(e) => crate::tr!(
                                "登録したアプリ {id} を消せませんでした({e})。Codemagic の画面で消してください",
                                "the app {id} just registered could not be deleted ({e}); delete it on Codemagic's screen"
                            ),
                        };
                        bail!(crate::tr!(
                            "Codemagic は {} を GitHub と結ばずに登録しました(リポジトリの種類が github でない)。このアプリではビルドできません。{undo}。{}。そのあと、もう一度 up してください({file} に CODEMAGIC_APP_ID は書いていません)",
                            "Codemagic registered {} without linking it to GitHub (its repository is not of the github kind), so the app cannot build; {undo}. {}, then up again ({file} has no CODEMAGIC_APP_ID written)",
                            now.repository,
                            link_hint()
                        ));
                    }
                    crate::dotenv::append_line(&c.env_file, "CODEMAGIC_APP_ID", &id).with_context(|| {
                        crate::tr!(
                            "Codemagic にアプリ {id} を登録しましたが、{file} に書けません。CODEMAGIC_APP_ID={id} をご自身で書き足してください",
                            "registered app {id} on Codemagic but cannot write {file}; add CODEMAGIC_APP_ID={id} yourself"
                        )
                    })?;
                    say(crate::tr!(
                        "{file} に CODEMAGIC_APP_ID={id} を書き足しました。パスワード管理などに .env の控えがあれば、そちらも直してください",
                        "added CODEMAGIC_APP_ID={id} to {file}; if you keep a copy of the .env elsewhere (a password manager…), update it too"
                    ));
                    Ok(())
                },
            )?;
            id
        }
    };
    let mut gids: BTreeMap<String, String> = now
        .groups
        .iter()
        .rev()
        .map(|g| (g.name.clone(), g.id.clone()))
        .collect();
    let gid = |gids: &BTreeMap<String, String>, name: &str| {
        gids.get(name).cloned().ok_or_else(|| anyhow!("{name}"))
    };
    for ch in &d.changes {
        let line = ch.details().join(", ");
        match ch {
            Change::CreateGroup(name) => act.run(
                crate::tr!(
                    "Codemagic: 変数グループ {name} を作る",
                    "Codemagic: creating variable group {name}"
                ),
                || {
                    let id = cm.create_group(&app, name)?;
                    gids.insert(name.clone(), id);
                    Ok(())
                },
            )?,
            Change::Add {
                group,
                secure,
                vars,
            } => act.run(
                crate::tr!("Codemagic: {group}: {line}", "Codemagic: {group}: {line}"),
                || cm.add_vars(&gid(&gids, group)?, *secure, vars),
            )?,
            Change::Update {
                group,
                id,
                value,
                secure,
                ..
            } => act.run(
                crate::tr!("Codemagic: {group}: {line}", "Codemagic: {group}: {line}"),
                || cm.update_var(&gid(&gids, group)?, id, value, *secure),
            )?,
            Change::DeleteVar { group, id, .. } => act.run(
                crate::tr!("Codemagic: {group}: {line}", "Codemagic: {group}: {line}"),
                || cm.delete_var(&gid(&gids, group)?, id),
            )?,
            Change::DeleteGroup { id, name } => act.run(
                crate::tr!(
                    "Codemagic: 変数グループ {name} を消す",
                    "Codemagic: deleting variable group {name}"
                ),
                || cm.delete_group(id),
            )?,
        }
    }
    Ok(())
}

/// The Secure values of the compose file (kept out of every message).
pub fn secret_values(want: &Codemagic) -> Vec<String> {
    want.groups
        .iter()
        .flat_map(|g| g.secrets.values().cloned())
        .collect()
}

// ---------------------------------------------------------------- down

/// What down deletes: the app's variable groups, and with --purge the app
/// itself and its CODEMAGIC_APP_ID line too (REQ-011, REQ-021). Without
/// --purge the app and the line stay, so the next up puts the groups back
/// on it. None when there is nothing to delete.
pub struct Gone {
    pub id: String,
    pub groups: Vec<Group>,
    /// --purge: the app goes too.
    pub app: bool,
}

pub fn read_gone(cm: &Cm, c: &Compose, purge: bool) -> Result<Option<Gone>> {
    let Some(id) = c.codemagic_app_id.clone() else {
        return Ok(None);
    };
    if cm.app(&id)?.is_none() {
        return Ok(None);
    }
    let groups = cm.groups(&id)?;
    Ok((purge || !groups.is_empty()).then_some(Gone {
        id,
        groups,
        app: purge,
    }))
}

/// The line down shows before it asks.
pub fn gone_line(g: &Gone) -> String {
    let groups: Vec<&str> = g.groups.iter().map(|x| x.name.as_str()).collect();
    let groups = if groups.is_empty() {
        "-".to_string()
    } else {
        groups.join(", ")
    };
    if g.app {
        crate::tr!(
            "Codemagic のアプリ {} と、その変数グループ: {}",
            "Codemagic app {} and its variable groups: {}",
            g.id,
            groups
        )
    } else {
        crate::tr!(
            "Codemagic のアプリ {} の変数グループ: {}(アプリは残します)",
            "Codemagic app {}'s variable groups: {} (the app stays)",
            g.id,
            groups
        )
    }
}

/// Deletes the groups first (an app deleted before its groups leaves them
/// undeletable, measured 2026-10-30), then, with --purge, the app and the
/// CODEMAGIC_APP_ID line of `.env.<env>`.
pub fn delete(cm: &Cm, act: &Act, c: &Compose, g: &Gone) -> Result<()> {
    for gr in &g.groups {
        act.run(
            crate::tr!(
                "Codemagic: 変数グループ {} を消す",
                "Codemagic: deleting variable group {}",
                gr.name
            ),
            || cm.delete_group(&gr.id),
        )?;
    }
    if !g.app {
        return Ok(());
    }
    act.run(
        crate::tr!(
            "Codemagic: アプリ {} を消す",
            "Codemagic: deleting app {}",
            g.id
        ),
        || cm.delete_app(&g.id),
    )?;
    let file = c.env_file.display();
    if c.codemagic_app_id_from_env {
        say(crate::tr!(
            "CODEMAGIC_APP_ID は環境変数から読んだので、{file} は書き換えていません。環境変数の CODEMAGIC_APP_ID を外してください",
            "CODEMAGIC_APP_ID came from the environment, so {file} was not rewritten; unset CODEMAGIC_APP_ID there"
        ));
        return Ok(());
    }
    crate::dotenv::remove_lines(&c.env_file, "CODEMAGIC_APP_ID").with_context(|| {
        crate::tr!(
            "アプリ {} は消しましたが、{file} を書き換えられません。CODEMAGIC_APP_ID の行をご自身で消してください",
            "deleted app {} but cannot rewrite {file}; remove the CODEMAGIC_APP_ID line yourself",
            g.id
        )
    })?;
    say(crate::tr!(
        "{file} から CODEMAGIC_APP_ID の行を消しました。パスワード管理などに .env の控えがあれば、そちらも直してください",
        "removed the CODEMAGIC_APP_ID line from {file}; if you keep a copy of the .env elsewhere (a password manager…), update it too"
    ));
    Ok(())
}

// ---------------------------------------------------------------- ps

/// The ps lines of the codemagic service (REQ-012): the app (id, name,
/// repository), each variable's name, whether it is Secure and has a value,
/// and how it differs from the compose file. Never a value.
pub fn ps_lines(cm: &Cm, c: &Compose, svc: &str, want: &Codemagic) -> Result<Vec<[String; 4]>> {
    let mut out = Vec::new();
    let Some(id) = c.codemagic_app_id.clone() else {
        out.push([
            svc.to_string(),
            "codemagic".into(),
            crate::tr!("無い", "missing"),
            crate::tr!(
                "(up が登録する)",
                "(up registers it)"
            ),
        ]);
        return Ok(out);
    };
    let Some(app) = cm.app(&id)? else {
        out.push([
            svc.to_string(),
            "codemagic".into(),
            crate::tr!("無い", "missing"),
            crate::tr!(
                "{id}(Codemagic にありません。CODEMAGIC_APP_ID の行を消すと up が登録し直す)",
                "{id} (not on Codemagic; remove the CODEMAGIC_APP_ID line and up registers it again)"
            ),
        ]);
        return Ok(out);
    };
    let repo = match &app["repository"] {
        Value::String(s) => s.clone(),
        r => ["htmlUrl", "url", "cloneUrl"]
            .iter()
            .find_map(|k| r[*k].as_str().map(str::to_string))
            .unwrap_or_default(),
    };
    out.push([
        svc.to_string(),
        "codemagic".into(),
        crate::tr!("あり", "present"),
        format!("{id}  {}  {repo}", app["appName"].as_str().unwrap_or("-")),
    ]);
    let groups = cm.groups(&id)?;
    for g in &want.groups {
        let at = format!("{svc}.{}", g.name);
        let Some(have) = groups.iter().find(|x| x.name == g.name) else {
            out.push([
                at,
                "group".into(),
                crate::tr!("無い", "missing"),
                crate::tr!("{}(up が作る)", "{} (up creates it)", g.name),
            ]);
            continue;
        };
        let wanted: BTreeMap<&String, (&String, bool)> = g
            .environment
            .iter()
            .map(|(k, v)| (k, (v, false)))
            .chain(g.secrets.iter().map(|(k, v)| (k, (v, true))))
            .collect();
        for v in &have.vars {
            let kind = if v.secure {
                crate::tr!("Secure", "Secure")
            } else if v.value.as_deref().is_some_and(|x| !x.is_empty()) {
                crate::tr!("値あり", "has a value")
            } else {
                crate::tr!("値なし", "no value")
            };
            let note = match wanted.get(&v.name) {
                None => crate::tr!(
                    "(compose ファイルに無い。up が消す)",
                    "(not in the compose file; up deletes it)"
                ),
                Some((value, _)) if value.is_empty() => {
                    crate::tr!("(値が空。up が消す)", "(empty value; up deletes it)")
                }
                Some((_, secure)) if *secure != v.secure => crate::tr!(
                    "(Secure かが違う。up が直す)",
                    "(Secure differs; up fixes it)"
                ),
                Some((value, false)) if v.value.as_deref() != Some(value.as_str()) => {
                    crate::tr!("(値が違う。up が変える)", "(value differs; up changes it)")
                }
                Some(_) => String::new(),
            };
            out.push([
                at.clone(),
                "variable".into(),
                crate::tr!("あり", "present"),
                format!("{}  {kind}{note}", v.name),
            ]);
        }
        for (name, (value, _)) in &wanted {
            if !value.is_empty() && !have.vars.iter().any(|v| &&v.name == name) {
                out.push([
                    at.clone(),
                    "variable".into(),
                    crate::tr!("無い", "missing"),
                    crate::tr!("{name}(up が作る)", "{name} (up creates it)"),
                ]);
            }
        }
    }
    for h in groups
        .iter()
        .filter(|h| !want.groups.iter().any(|g| g.name == h.name))
    {
        out.push([
            "-".into(),
            "group".into(),
            crate::tr!("残り(up が消す)", "orphan (up deletes it)"),
            h.name.clone(),
        ]);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose::VarGroup;

    /// (group, environment, secrets)
    type Spec<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a [(&'a str, &'a str)]);

    fn want(groups: &[Spec]) -> Codemagic {
        Codemagic {
            repository: String::new(),
            groups: groups
                .iter()
                .map(|(n, env, sec)| VarGroup {
                    name: n.to_string(),
                    environment: env
                        .iter()
                        .map(|(k, v)| (k.to_string(), v.to_string()))
                        .collect(),
                    secrets: sec
                        .iter()
                        .map(|(k, v)| (k.to_string(), v.to_string()))
                        .collect(),
                })
                .collect(),
        }
    }

    fn var(id: &str, name: &str, value: Option<&str>, secure: bool) -> Var {
        Var {
            id: id.into(),
            name: name.into(),
            value: value.map(str::to_string),
            secure,
        }
    }

    #[test]
    fn a_new_app_gets_every_group_and_variable() {
        let w = want(&[("store", &[("DOMAIN", "shop.example")], &[("KEY", "k1")])]);
        let d = diff(&w, &[], false);
        assert_eq!(
            d.changes,
            vec![
                Change::CreateGroup("store".into()),
                Change::Add {
                    group: "store".into(),
                    secure: false,
                    vars: vec![("DOMAIN".into(), "shop.example".into())]
                },
                Change::Add {
                    group: "store".into(),
                    secure: true,
                    vars: vec![("KEY".into(), "k1".into())]
                },
            ]
        );
    }

    #[test]
    fn the_same_state_changes_nothing_and_secure_values_stay() {
        let w = want(&[(
            "store",
            &[("DOMAIN", "shop.example")],
            &[("KEY", "changed")],
        )]);
        let now = vec![Group {
            id: "g1".into(),
            name: "store".into(),
            vars: vec![
                var("v1", "DOMAIN", Some("shop.example"), false),
                var("v2", "KEY", None, true),
            ],
        }];
        let d = diff(&w, &now, false);
        assert!(d.changes.is_empty(), "{:?}", d.changes);
        assert_eq!(d.kept, vec![("store".to_string(), "KEY".to_string())]);
        // --update-secret sets the Secure value again.
        let d = diff(&w, &now, true);
        assert!(d.kept.is_empty());
        assert_eq!(d.changes.len(), 1);
        assert!(
            matches!(&d.changes[0], Change::Update { id, value, secure: None, .. } if id == "v2" && value == "changed")
        );
    }

    #[test]
    fn plain_values_follow_and_unwritten_or_empty_ones_go() {
        let w = want(&[("store", &[("DOMAIN", "new.example"), ("EMPTY", "")], &[])]);
        let now = vec![
            Group {
                id: "g1".into(),
                name: "store".into(),
                vars: vec![
                    var("v1", "DOMAIN", Some("old.example"), false),
                    var("v2", "EMPTY", Some("x"), false),
                    var("v3", "OLD", Some("y"), false),
                ],
            },
            Group {
                id: "g2".into(),
                name: "added-by-hand".into(),
                vars: vec![],
            },
        ];
        let d = diff(&w, &now, false);
        assert_eq!(d.changes.len(), 4, "{:?}", d.changes);
        assert!(
            matches!(&d.changes[0], Change::Update { id, old: Some(o), value, .. } if id == "v1" && o == "old.example" && value == "new.example")
        );
        assert!(matches!(&d.changes[1], Change::DeleteVar { id, .. } if id == "v2"));
        assert!(matches!(&d.changes[2], Change::DeleteVar { id, .. } if id == "v3"));
        assert!(matches!(&d.changes[3], Change::DeleteGroup { id, .. } if id == "g2"));
        // An empty value that is not there is not put in.
        let d = diff(&want(&[("store", &[("EMPTY", "")], &[])]), &[], false);
        assert_eq!(d.changes, vec![Change::CreateGroup("store".into())]);
    }

    #[test]
    fn a_variable_turning_secure_or_plain_is_set_again_with_its_value() {
        let w = want(&[("store", &[("A", "plain")], &[("B", "secret")])]);
        let now = vec![Group {
            id: "g1".into(),
            name: "store".into(),
            vars: vec![
                var("v1", "A", None, true),
                var("v2", "B", Some("was-plain"), false),
            ],
        }];
        let d = diff(&w, &now, false);
        assert!(
            matches!(&d.changes[0], Change::Update { id, secure: Some(false), value, .. } if id == "v1" && value == "plain")
        );
        assert!(
            matches!(&d.changes[1], Change::Update { id, secure: Some(true), value, .. } if id == "v2" && value == "secret")
        );
        // The plan never shows a Secure value.
        let shown: Vec<String> = d.changes.iter().flat_map(|c| c.details()).collect();
        assert!(!shown.iter().any(|l| l.contains("secret\"")), "{shown:?}");
    }

    #[test]
    fn messages_never_carry_the_token_or_secure_values() {
        let cm = Cm::new("tok-123".into(), vec!["s3cr3t".into(), String::new()]).unwrap();
        assert_eq!(
            cm.hide("bad token tok-123 and s3cr3t"),
            "bad token *** and ***"
        );
    }

    #[test]
    fn the_github_owner_and_name_come_from_the_url() {
        let p = |o: &str, n: &str| Some((o.to_string(), n.to_string()));
        assert_eq!(
            github_path("https://github.com/acme/shop"),
            p("acme", "shop")
        );
        assert_eq!(
            github_path("https://github.com/acme/shop.git"),
            p("acme", "shop")
        );
        assert_eq!(
            github_path("https://github.com/acme/shop/"),
            p("acme", "shop")
        );
        assert_eq!(
            github_path("git@github.com:acme/shop.git"),
            p("acme", "shop")
        );
        assert_eq!(
            github_path("ssh://git@github.com/acme/shop"),
            p("acme", "shop")
        );
        assert_eq!(
            github_path("https://user@GitHub.com/acme/shop"),
            p("acme", "shop")
        );
        assert_eq!(github_path("https://github.com/acme"), None);
        assert_eq!(github_path("https://github.com/acme/shop/tree/main"), None);
        assert_eq!(github_path("https://gitlab.com/acme/shop"), None);
        assert_eq!(
            github_path("https://github.com.evil.example/acme/shop"),
            None
        );
    }

    #[test]
    fn a_github_repository_must_come_back_as_github() {
        let app = |p: &str| json!({ "repository": { "provider": p } });
        let url = "https://github.com/example/shop";
        assert!(!not_linked(url, &app("github")));
        assert!(not_linked(url, &app("generic")));
        assert!(not_linked(
            "https://GitHub.com/example/shop.git",
            &app("generic")
        ));
        assert!(not_linked(
            "git@github.com:example/shop.git",
            &app("generic")
        ));
        assert!(not_linked(url, &json!({ "repository": {} })));
        // Other hosts are not judged: Codemagic has no GitHub App for them.
        assert!(!not_linked("https://gitlab.example/shop", &app("generic")));
        assert!(!not_linked(
            "https://github.com.evil.example/shop",
            &app("generic")
        ));
    }
}

//! The runner (DES-024): what starts Node and Wrangler. nv when there is one
//! (next to this executable, else on PATH), else the node and npm on PATH.

use anyhow::{Context, Result, anyhow, bail};
use sha2::{Digest, Sha256};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The first nv with the behaviour wrangler-compose relies on (nv REQ-013).
const MIN_NV: (u64, u64, u64) = (0, 1, 21);
/// Records what node_modules was installed from (lockfile hash, node version).
const STAMP: &str = ".wrangler-compose-sync";
const EXE: &str = std::env::consts::EXE_SUFFIX;

pub enum Runner {
    Nv(PathBuf),
    Node {
        node: PathBuf,
        /// npm as a program and its leading arguments; None when not found.
        npm: Option<Vec<OsString>>,
    },
}

impl Runner {
    /// Pick the runner: WRANGLER_COMPOSE_NV (tests) → nv next to this
    /// executable → nv on PATH → node on PATH.
    pub fn find() -> Result<Runner> {
        if let Some(p) = std::env::var_os("WRANGLER_COMPOSE_NV") {
            let p = PathBuf::from(p);
            return match nv_version(&p)? {
                Some(_) => Ok(Runner::Nv(p)),
                None => bail!(tr!(
                    "{} は nv として答えません",
                    "{} does not answer as nv",
                    p.display()
                )),
            };
        }
        let nv_name = format!("nv{EXE}");
        if let Some(dir) = own_dir() {
            let p = dir.join(&nv_name);
            if p.is_file() && nv_version(&p)?.is_some() {
                return Ok(Runner::Nv(p));
            }
        }
        for dir in path_dirs() {
            let p = dir.join(&nv_name);
            if p.is_file() && nv_version(&p)?.is_some() {
                return Ok(Runner::Nv(p));
            }
        }
        let node_name = format!("node{EXE}");
        for dir in path_dirs() {
            let node = dir.join(&node_name);
            if node.is_file() {
                let npm = find_npm(&node);
                return Ok(Runner::Node { node, npm });
            }
        }
        bail!(tr!(
            "nv も Node も見つかりません。nv(wrangler-compose と同じ Release にあります)か Node を入れてください。何もしていません",
            "neither nv nor Node was found; install nv or Node (nv is in the same release as wrangler-compose). Nothing was done"
        ))
    }

    /// Wrangler in `folder`, the project's own one.
    pub fn wrangler<I, S>(&self, folder: &Path, args: I) -> Command
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let mut cmd = match self {
            Runner::Nv(nv) => {
                let mut c = Command::new(nv);
                c.args(["run", "wrangler"]);
                c
            }
            Runner::Node { node, .. } => {
                let mut c = Command::new(node);
                c.arg(wrangler_entry(folder));
                c.env("PATH", path_with_bin(folder));
                c
            }
        };
        cmd.args(args).current_dir(folder);
        cmd
    }

    /// Node with `args` in `folder`.
    pub fn node<I, S>(&self, folder: &Path, args: I) -> Command
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let mut cmd = match self {
            Runner::Nv(nv) => {
                let mut c = Command::new(nv);
                c.args(["run", "node"]);
                c
            }
            Runner::Node { node, .. } => {
                let mut c = Command::new(node);
                c.env("PATH", path_with_bin(folder));
                c
            }
        };
        cmd.args(args).current_dir(folder);
        cmd
    }

    /// nv puts the project's dependencies in itself whenever it runs there.
    pub fn syncs_itself(&self) -> bool {
        matches!(self, Runner::Nv(_))
    }

    /// Make `folder`'s node_modules match its package-lock.json, only when
    /// they differ. `locks` holds the lock that keeps two of us apart.
    pub fn sync(&self, folder: &Path, locks: &Path) -> Result<()> {
        match self {
            Runner::Nv(nv) => {
                // `nv run` installs from the lockfile only when it changed
                // (nv REQ-013); `nv sync` would install every time.
                let status = Command::new(nv)
                    .args(["run", "node", "-e", "0"])
                    .current_dir(folder)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .status()
                    .context(tr!("nv を起動できません", "cannot start nv"))?;
                if !status.success() {
                    bail!(tr!(
                        "{} の依存を入れられません",
                        "cannot install the dependencies of {}",
                        folder.display()
                    ));
                }
                Ok(())
            }
            Runner::Node { node, npm } => {
                let lockfile = folder.join("package-lock.json");
                if !lockfile.is_file() {
                    return Ok(());
                }
                let stamp_path = folder.join("node_modules").join(STAMP);
                let want = stamp(&lockfile, node)?;
                let current = || fs::read_to_string(&stamp_path).unwrap_or_default() == want;
                if current() {
                    return Ok(());
                }
                fs::create_dir_all(locks)
                    .with_context(|| tr!("{} を作れません", "cannot create {}", locks.display()))?;
                let key = hex(&Sha256::digest(folder.to_string_lossy().as_bytes()));
                let lock_path = locks.join(format!("sync-{}.lock", &key[..16]));
                let lock = fs::OpenOptions::new()
                    .create(true)
                    .truncate(false)
                    .write(true)
                    .open(&lock_path)
                    .with_context(|| {
                        tr!("{} を開けません", "cannot open {}", lock_path.display())
                    })?;
                lock.lock().with_context(|| {
                    tr!(
                        "{} に錠をかけられません",
                        "cannot lock {}",
                        lock_path.display()
                    )
                })?;
                if current() {
                    return Ok(());
                }
                let npm = npm.as_ref().ok_or_else(|| {
                    anyhow!(tr!(
                        "npm が見つかりません(node は {})。Node と一緒に npm を入れてください",
                        "npm was not found (node is {}); install npm with Node",
                        node.display()
                    ))
                })?;
                eprintln!(
                    "wrangler-compose: {}",
                    tr!(
                        "{} に package-lock.json のとおりに依存を入れます",
                        "installing dependencies from package-lock.json in {}",
                        folder.display()
                    )
                );
                let status = Command::new(&npm[0])
                    .args(&npm[1..])
                    .args(["ci", "--no-audit", "--no-fund"])
                    .current_dir(folder)
                    .env("npm_config_update_notifier", "false")
                    .stdin(Stdio::null())
                    .stdout(std::io::stderr())
                    .status()
                    .context(tr!("npm を起動できません", "cannot start npm"))?;
                if !status.success() {
                    bail!(tr!(
                        "{} で `npm ci` が失敗しました({status})",
                        "`npm ci` failed in {} ({status})",
                        folder.display()
                    ));
                }
                // A package without dependencies gets no node_modules from npm.
                let _ = fs::create_dir_all(folder.join("node_modules"));
                fs::write(&stamp_path, want).with_context(|| {
                    tr!(
                        "{} に書き込めません",
                        "cannot write {}",
                        stamp_path.display()
                    )
                })?;
                Ok(())
            }
        }
    }

    /// How the user runs `wrangler <args>` the same way (for messages).
    pub fn hint_wrangler(&self, args: &str) -> String {
        match self {
            Runner::Nv(_) => format!("nv run wrangler {args}"),
            Runner::Node { .. } => format!("npx wrangler {args}"),
        }
    }

    /// How the user runs `npm <args>` the same way (for messages).
    pub fn hint_npm(&self, args: &str) -> String {
        match self {
            Runner::Nv(_) => format!("nv run npm {args}"),
            Runner::Node { .. } => format!("npm {args}"),
        }
    }
}

/// `nv --version` → Some(version) for an nv new enough; None for something
/// else of that name; an error for an nv that is too old.
fn nv_version(path: &Path) -> Result<Option<(u64, u64, u64)>> {
    let Ok(out) = Command::new(path)
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return Ok(None);
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let Some(v) = parse_nv_version(&text) else {
        return Ok(None);
    };
    if v < MIN_NV {
        let have = format!("{}.{}.{}", v.0, v.1, v.2);
        let need = format!("{}.{}.{}", MIN_NV.0, MIN_NV.1, MIN_NV.2);
        let p = path.display();
        bail!(tr!(
            "{p} の nv {have} は古すぎます。{need} 以上にしてください(`nv self update`)。何もしていません",
            "nv {have} at {p} is too old; {need} or newer is needed (`nv self update`). Nothing was done"
        ));
    }
    Ok(Some(v))
}

fn parse_nv_version(text: &str) -> Option<(u64, u64, u64)> {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let line = lines.next()?;
    let rest = line.trim().strip_prefix("nv ")?;
    tooldist::parse_version(rest)
}

fn own_dir() -> Option<PathBuf> {
    let me = std::env::current_exe().ok()?;
    let me = fs::canonicalize(&me).unwrap_or(me);
    me.parent().map(Path::to_path_buf)
}

fn path_dirs() -> Vec<PathBuf> {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default()
}

/// The project's tools first on PATH, as nv does.
fn path_with_bin(folder: &Path) -> OsString {
    let mut dirs = vec![folder.join("node_modules").join(".bin")];
    dirs.extend(path_dirs());
    std::env::join_paths(dirs).unwrap_or_default()
}

/// npm next to node (the layout of Node's own archives), else on PATH.
fn find_npm(node: &Path) -> Option<Vec<OsString>> {
    let dir = node.parent()?;
    let cli = if cfg!(windows) {
        dir.join("node_modules/npm/bin/npm-cli.js")
    } else {
        dir.join("../lib/node_modules/npm/bin/npm-cli.js")
    };
    if cli.is_file() {
        return Some(vec![node.into(), cli.into()]);
    }
    let name = if cfg!(windows) { "npm.cmd" } else { "npm" };
    path_dirs()
        .into_iter()
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .map(|p| vec![p.into()])
}

/// The project's Wrangler entry point (its package.json `bin.wrangler`).
fn wrangler_entry(folder: &Path) -> PathBuf {
    let pkg = folder.join("node_modules").join("wrangler");
    let bin = fs::read_to_string(pkg.join("package.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| match &v["bin"] {
            serde_json::Value::String(s) => Some(s.clone()),
            b => b["wrangler"].as_str().map(str::to_string),
        });
    pkg.join(bin.unwrap_or_else(|| "bin/wrangler.js".into()))
}

fn stamp(lockfile: &Path, node: &Path) -> Result<String> {
    let lock = fs::read(lockfile)
        .with_context(|| tr!("{} を読めません", "cannot read {}", lockfile.display()))?;
    let out = Command::new(node)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .context(tr!("node を起動できません", "cannot start node"))?;
    let version = String::from_utf8_lossy(&out.stdout).trim().to_string();
    Ok(format!(
        "lock {}\nnode {version}\n",
        hex(&Sha256::digest(&lock))
    ))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_nv_by_its_version_line() {
        assert_eq!(parse_nv_version("nv 0.1.21\n"), Some((0, 1, 21)));
        assert_eq!(parse_nv_version("\nnv 1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_nv_version("NVIM v0.10.0\n"), None);
        assert_eq!(parse_nv_version("nv\n"), None);
        assert_eq!(parse_nv_version(""), None);
    }

    #[test]
    fn hints_follow_the_runner() {
        let nv = Runner::Nv(PathBuf::from("nv"));
        let node = Runner::Node {
            node: PathBuf::from("node"),
            npm: None,
        };
        assert_eq!(nv.hint_wrangler("login"), "nv run wrangler login");
        assert_eq!(node.hint_wrangler("login"), "npx wrangler login");
        assert_eq!(nv.hint_npm("install x"), "nv run npm install x");
        assert_eq!(node.hint_npm("install x"), "npm install x");
    }

    #[test]
    fn finds_wranglers_entry_from_its_package_json() {
        let dir = std::env::temp_dir().join(format!("wc-runner-{}", std::process::id()));
        let pkg = dir.join("node_modules/wrangler");
        fs::create_dir_all(&pkg).unwrap();
        assert_eq!(wrangler_entry(&dir), pkg.join("bin/wrangler.js"));
        fs::write(
            pkg.join("package.json"),
            r#"{"bin":{"wrangler":"./bin/w.js","wrangler2":"x"}}"#,
        )
        .unwrap();
        assert_eq!(wrangler_entry(&dir), pkg.join("./bin/w.js"));
        fs::remove_dir_all(&dir).unwrap();
    }
}

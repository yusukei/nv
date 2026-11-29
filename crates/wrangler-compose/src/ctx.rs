//! What every operation shares (DES-001): the environment, the compose
//! file, the folder for what the tool makes, and how Wrangler is run.

use crate::compose::{self, Compose};
use crate::runner::Runner;
use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The Wrangler this design was checked against (DES facts); older ones
/// lack features the generated configs rely on.
const MIN_WRANGLER: (u64, u64, u64) = (4, 149, 0);

pub struct Ctx {
    pub env: String,
    pub local: bool,
    pub dry_run: bool,
    pub compose: Compose,
    /// The project's Wrangler version (part of what decides a bundle).
    pub wrangler_version: String,
    /// What starts Node and Wrangler (DES-024); None when the compose file
    /// has nothing on Cloudflare, so neither is needed (REQ-021).
    runner: Option<Runner>,
}

impl Ctx {
    pub fn open(env: &str, dry_run: bool) -> Result<Ctx> {
        // `--` separates the parts of names on Cloudflare (REQ-006).
        if !env
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            || env.is_empty()
            || env.contains("--")
            || env.starts_with('-')
            || env.ends_with('-')
        {
            bail!(crate::tr!(
                "環境の名前「{env}」には英小文字・数字・- だけを使ってください(-- と、先頭・末尾の - は使えません)",
                "environment name \"{env}\" may only use lowercase letters, digits and - (no --, and no - at either end)"
            ));
        }
        let cwd = std::env::current_dir()?;
        let file = compose::find(&cwd)?;
        let compose = compose::load(&file, env)?;
        // A compose file with only a codemagic service needs neither Node,
        // Wrangler nor a package.json (REQ-021).
        let runner = if compose.uses_cloudflare() {
            Some(Runner::find()?)
        } else {
            None
        };
        let mut ctx = Ctx {
            env: env.to_string(),
            local: env == "local",
            dry_run,
            compose,
            wrangler_version: String::new(),
            runner,
        };
        if ctx.runner.is_none() {
            return Ok(ctx);
        }
        // nv puts the dependencies in itself; node needs it done (REQ-016).
        if !ctx.runner().syncs_itself() {
            ctx.sync(ctx.project())?;
        }
        ctx.wrangler_version = ctx.check_wrangler()?;
        Ok(ctx)
    }

    /// The runner. Only a compose file with something on Cloudflare has
    /// one, and only such a file reaches Node or Wrangler (main.rs sends
    /// the others to the Codemagic-only operations).
    pub fn runner(&self) -> &Runner {
        self.runner
            .as_ref()
            .expect("Node and Wrangler are used only when the compose file has something on Cloudflare")
    }

    pub fn root(&self) -> &Path {
        &self.compose.root
    }

    /// Where Wrangler and Node run: the folder of the package.json that
    /// pins them (`context`, else the compose root).
    pub fn project(&self) -> &Path {
        &self.compose.context
    }

    /// `.wrangler/compose/`: everything the tool makes (REQ-007).
    pub fn tool_dir(&self) -> PathBuf {
        self.root().join(".wrangler").join("compose")
    }

    /// `.wrangler/compose/<env>/`.
    pub fn env_dir(&self) -> PathBuf {
        self.tool_dir().join(&self.env)
    }

    /// The project's Wrangler with <args> in the project folder (DES-024),
    /// with an empty stdin so Wrangler never prompts nor writes back into
    /// config files.
    pub fn wrangler<I, S>(&self, args: I) -> Command
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let mut cmd = self.runner().wrangler(self.project(), args);
        // Nothing about the project leaves the machine but what the
        // operation itself sends (REQ-006).
        cmd.stdin(Stdio::null())
            .env("WRANGLER_SEND_METRICS", "false");
        cmd
    }

    /// `node -e <script> <args>` in the project folder (DES-024).
    pub fn node_script<I, S>(&self, script: &str, args: I) -> Command
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let mut cmd = self.runner().node(self.project(), ["-e", script]);
        cmd.args(args).stdin(Stdio::null());
        cmd
    }

    /// Put `folder`'s dependencies in as its package-lock.json says, when
    /// they differ (DES-024).
    pub fn sync(&self, folder: &Path) -> Result<()> {
        self.runner().sync(folder, &self.tool_dir().join("locks"))
    }

    /// Run a node script and read the JSON it prints after `@@WC@@`.
    pub fn node_json<I, S>(&self, script: &str, args: I) -> Result<Value>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let out = self
            .node_script(script, args)
            .stderr(Stdio::inherit())
            .output()
            .context(crate::tr!("Node を起動できません", "cannot start Node"))?;
        let text = String::from_utf8_lossy(&out.stdout);
        let json = text
            .rsplit_once("@@WC@@")
            .map(|(_, j)| j.trim())
            .ok_or_else(|| {
                let hint = self.runner().hint_npm("install --save-dev wrangler@latest");
                anyhow!(crate::tr!(
                    "Wrangler を読めません。compose ファイルのあるフォルダ(context を書いたならそのフォルダ)の package.json に wrangler がありますか(`{hint}`)",
                    "cannot load Wrangler; is wrangler in the package.json next to the compose file (or in the context folder)? (`{hint}`)"
                ))
            })?;
        let v: Value = serde_json::from_str(json).context(crate::tr!(
            "Wrangler からの答えが想定と違います",
            "unexpected answer from Wrangler"
        ))?;
        if let Some(e) = v.get("error").and_then(Value::as_str) {
            bail!("{e}");
        }
        Ok(v)
    }

    fn check_wrangler(&self) -> Result<String> {
        let v = self.node_json(VERSION_JS, std::iter::empty::<&str>())?;
        let hint = self.runner().hint_npm("install --save-dev wrangler@latest");
        if v["missing"].as_bool() == Some(true) {
            bail!(crate::tr!(
                "compose ファイルのあるフォルダ(context を書いたならそのフォルダ)に wrangler が入っていません(`{hint}`)",
                "wrangler is not installed next to the compose file or in its context folder (`{hint}`)"
            ));
        }
        let version = v["version"].as_str().unwrap_or("0.0.0");
        if parse_version(version) < MIN_WRANGLER {
            bail!(crate::tr!(
                "Wrangler {version} は古すぎます。{}.{}.{} 以上を入れてください(`{hint}`)",
                "Wrangler {version} is too old; install {}.{}.{} or newer (`{hint}`)",
                MIN_WRANGLER.0,
                MIN_WRANGLER.1,
                MIN_WRANGLER.2
            ));
        }
        Ok(version.to_string())
    }
}

const VERSION_JS: &str = r#"
const path = require("path");
const req = require("module").createRequire(path.join(process.cwd(), "package.json"));
let out;
try { out = { version: req("wrangler/package.json").version }; }
catch (e) { out = { missing: true }; }
process.stdout.write("\n@@WC@@" + JSON.stringify(out) + "\n");
"#;

fn parse_version(s: &str) -> (u64, u64, u64) {
    let mut it = s.split(['.', '-']).map(|p| p.parse::<u64>().unwrap_or(0));
    (
        it.next().unwrap_or(0),
        it.next().unwrap_or(0),
        it.next().unwrap_or(0),
    )
}

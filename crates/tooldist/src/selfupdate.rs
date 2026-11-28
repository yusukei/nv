//! `self update` for both tools (nv DES-011, wrangler-compose DES-025):
//! replaces the running tool and, when it sits in the same folder, the other
//! one with the latest release, so both stay on one version.

use crate::fsutil::remove_any;
use crate::{http, parse_version};
use anyhow::{Context, Result, anyhow, bail};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const TARGET: &str = env!("TOOLDIST_TARGET");
const EXE_SUFFIX: &str = std::env::consts::EXE_SUFFIX;
/// Every tool of the release, in the order their skills are refreshed in:
/// nv carries both skills, so when nv was replaced it refreshes them all.
pub const TOOLS: &[&str] = &["nv", "wrangler-compose"];

fn release_base() -> Result<String> {
    option_env!("NV_RELEASE_BASE")
        .map(|b| b.trim_end_matches('/').to_string())
        .ok_or_else(|| {
            anyhow!(tr!(
                "この {} は Release の取り先なしで組まれているので、入れ替えられません",
                "this {} was built without a release location, so it cannot update itself",
                crate::name()
            ))
        })
}

fn say(msg: String) {
    eprintln!("{}: {msg}", crate::name());
}

pub fn update(check_only: bool) -> Result<()> {
    let base = release_base()?;
    let latest_text = http::get_text(&format!("{base}/VERSION"))?;
    let latest = parse_version(&latest_text).ok_or_else(|| {
        anyhow!(tr!(
            "Release の VERSION が正しくありません: {}",
            "the release VERSION file is invalid: {}",
            latest_text.trim()
        ))
    })?;
    let now_text = crate::version();
    let now = parse_version(now_text).unwrap_or((0, 0, 0));
    let latest_text = latest_text.trim();
    if latest <= now {
        say(tr!(
            "{now_text} が最新です",
            "{now_text} is the latest version"
        ));
        return Ok(());
    }
    if check_only {
        say(tr!(
            "{latest_text} があります(いまは {now_text})。`{} self update` で入れ替えます",
            "{latest_text} is available (installed: {now_text}); run `{} self update`",
            crate::name()
        ));
        return Ok(());
    }

    let me = std::env::current_exe().context(tr!(
        "{} の実行ファイルが見つかりません",
        "cannot find the {} executable",
        crate::name()
    ))?;
    let me = fs::canonicalize(&me).unwrap_or(me);
    let dir = me
        .parent()
        .ok_or_else(|| {
            anyhow!(tr!(
                "{} のフォルダが分かりません",
                "cannot find the folder of {}",
                me.display()
            ))
        })?
        .to_path_buf();
    let targets = targets(&dir, crate::name(), |p| p.is_file());

    let sums = http::get_text(&format!("{base}/SHA256SUMS"))?;
    let mut staged: Vec<(PathBuf, PathBuf)> = Vec::new();
    let downloaded = (|| -> Result<()> {
        for (tool, dest) in &targets {
            let asset = format!("{tool}-{TARGET}{EXE_SUFFIX}");
            let new = dir.join(format!(".{tool}{EXE_SUFFIX}.new"));
            // http::download names the failing step (download vs. writing the file).
            let actual = http::download(&format!("{base}/{asset}"), &new)?;
            staged.push((new.clone(), dest.clone()));
            http::verify(http::checksum_for(&sums, &asset), &actual, &asset)?;
            make_executable(&new)?;
        }
        Ok(())
    })();
    if let Err(e) = downloaded {
        for (new, _) in &staged {
            let _ = remove_any(new);
        }
        return Err(e.context(tr!("何も入れ替えていません", "nothing was replaced")));
    }

    // Replace all or none, so the tools stay on one version.
    let mut swapped: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (i, (new, dest)) in staged.iter().enumerate() {
        match swap(new, dest) {
            Ok(old) => swapped.push((old, dest.clone())),
            Err(e) => {
                for (old, d) in swapped.iter().rev() {
                    let _ = remove_any(d);
                    let _ = fs::rename(old, d);
                }
                for (n, _) in &staged[i..] {
                    let _ = remove_any(n);
                }
                return Err(e.context(tr!("何も入れ替えていません", "nothing was replaced")));
            }
        }
    }
    for (old, dest) in &swapped {
        let _ = fs::remove_file(old); // fails on Windows while running; cleaned up next start
        say(tr!(
            "{} を入れ替えました {now_text} -> {latest_text}",
            "updated {} {now_text} -> {latest_text}",
            dest.display()
        ));
    }

    // The new executables carry the new skill text; let one of them refresh
    // the installed skills.
    let replaced: Vec<&str> = targets.iter().map(|(t, _)| *t).collect();
    let refresher = dir.join(format!("{}{EXE_SUFFIX}", refresher(&replaced)));
    let status = Command::new(&refresher)
        .args(["install", "skill", "--if-installed"])
        .status();
    if !matches!(status, Ok(s) if s.success()) {
        say(tr!(
            "注意: 入れてあるスキルを新しくできませんでした。`{} install skill` を打ってください",
            "warning: could not refresh installed skills; run `{} install skill`",
            crate::name()
        ));
    }
    Ok(())
}

/// The executables to replace: `me` always, the other tools when they are
/// in the same folder.
fn targets(
    dir: &Path,
    me: &'static str,
    exists: impl Fn(&Path) -> bool,
) -> Vec<(&'static str, PathBuf)> {
    TOOLS
        .iter()
        .map(|t| (*t, dir.join(format!("{t}{EXE_SUFFIX}"))))
        .filter(|(t, p)| *t == me || exists(p))
        .collect()
}

/// Which replaced tool refreshes the skills: the first in TOOLS order.
fn refresher<'a>(replaced: &[&'a str]) -> &'a str {
    TOOLS
        .iter()
        .find_map(|t| replaced.iter().find(|r| *r == t).copied())
        .unwrap_or(replaced[0])
}

/// Move `dest` aside and put `new` in its place; returns where the old file
/// went. Renaming a running executable works on Windows, overwriting it does not.
fn swap(new: &Path, dest: &Path) -> Result<PathBuf> {
    let old = dest.with_file_name(format!(
        "{}.{}.old",
        dest.file_name().unwrap().to_string_lossy(),
        std::process::id()
    ));
    fs::rename(dest, &old).with_context(|| {
        tr!(
            "{} を入れ替えられません",
            "cannot replace {}",
            dest.display()
        )
    })?;
    if let Err(e) = fs::rename(new, dest) {
        let _ = fs::rename(&old, dest);
        let _ = remove_any(new);
        bail!(tr!(
            "{} を入れ替えられません: {e}",
            "cannot replace {}: {e}",
            dest.display()
        ));
    }
    Ok(old)
}

/// Delete `<tool>.<pid>.old` files left by a previous update.
pub fn clean_old() {
    let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    else {
        return;
    };
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.ends_with(".old")
            && TOOLS
                .iter()
                .any(|t| name.starts_with(&format!("{t}{EXE_SUFFIX}.")))
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    Ok(())
}

#[cfg(not(unix))]
fn make_executable(_: &Path) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_itself_and_the_other_tool_only_when_it_is_there() {
        let dir = Path::new("/bin");
        fn names(v: Vec<(&'static str, PathBuf)>) -> Vec<&'static str> {
            v.into_iter().map(|(t, _)| t).collect()
        }
        assert_eq!(
            names(targets(dir, "wrangler-compose", |_| false)),
            ["wrangler-compose"]
        );
        assert_eq!(names(targets(dir, "nv", |_| false)), ["nv"]);
        assert_eq!(
            names(targets(dir, "wrangler-compose", |_| true)),
            ["nv", "wrangler-compose"]
        );
    }

    #[test]
    fn nv_refreshes_the_skills_when_it_was_replaced() {
        assert_eq!(refresher(&["nv", "wrangler-compose"]), "nv");
        assert_eq!(refresher(&["wrangler-compose"]), "wrangler-compose");
        assert_eq!(refresher(&["nv"]), "nv");
    }
}

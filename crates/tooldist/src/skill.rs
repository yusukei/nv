//! `install skill` / `uninstall skill` for both tools (nv DES-009,
//! wrangler-compose DES-025). A skill installed by either tool carries the
//! same mark, so either tool may refresh or remove it and there is only one.

use crate::fsutil::{home_dir, remove_any};
use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};

/// The mark of a skill folder put there by nv or wrangler-compose.
pub const MARKER: &str = ".nv-managed";

pub struct Skill {
    pub name: &'static str,
    pub body: &'static str,
}

struct Agent {
    label: &'static str,
    /// Skills folder, if this agent is present.
    dir: Option<PathBuf>,
    why_absent: &'static str,
}

fn agents(home: &Path) -> Vec<Agent> {
    let claude = home.join(".claude");
    vec![
        // Codex reads user skills from ~/.agents/skills, shared with other agents (nv DES-009).
        Agent {
            label: "Codex (~/.agents/skills)",
            dir: Some(home.join(".agents/skills")),
            why_absent: "",
        },
        Agent {
            label: "Claude Code",
            dir: claude.is_dir().then(|| claude.join("skills")),
            why_absent: "~/.claude",
        },
    ]
}

fn say(msg: String) {
    eprintln!("{}: {msg}", crate::name());
}

/// Install (or refresh) `skills`. With `only_if_installed`, touch only
/// folders that carry the mark; used after `self update`.
pub fn install(skills: &[Skill], only_if_installed: bool) -> Result<()> {
    let home = home_dir()?;
    for agent in agents(&home) {
        let Some(dir) = agent.dir else {
            if !only_if_installed {
                say(tr!(
                    "{} には入れませんでした({} がありません)",
                    "skipped {}: {} not found",
                    agent.label,
                    agent.why_absent
                ));
            }
            continue;
        };
        for skill in skills {
            let dest = dir.join(skill.name);
            let ours = dest.join(MARKER).is_file();
            if only_if_installed && !ours {
                continue;
            }
            if dest.exists() && !ours {
                say(tr!(
                    "{} は nv・wrangler-compose が入れたものではないので、触らずに残しました",
                    "left {} alone: it exists and was not installed by nv or wrangler-compose",
                    dest.display()
                ));
                continue;
            }
            write_skill(&dir, skill).with_context(|| {
                tr!(
                    "{} にスキルを入れられません",
                    "cannot install the skill into {}",
                    dest.display()
                )
            })?;
            say(tr!(
                "スキル {} を {} 向けに {} へ入れました",
                "installed skill {} for {} at {}",
                skill.name,
                agent.label,
                dest.display()
            ));
        }
    }
    Ok(())
}

fn write_skill(dir: &Path, skill: &Skill) -> Result<()> {
    fs::create_dir_all(dir)?;
    let dest = dir.join(skill.name);
    let staging = dir.join(format!(".{}.nv-staging", skill.name));
    remove_any(&staging)?;
    fs::create_dir(&staging)?;
    fs::write(staging.join("SKILL.md"), skill.body)?;
    fs::write(
        staging.join(MARKER),
        format!("{} {}\n", crate::name(), crate::version()),
    )?;
    remove_any(&dest)?;
    fs::rename(&staging, &dest)?;
    Ok(())
}

/// Remove `skills` where they carry the mark.
pub fn uninstall(skills: &[Skill]) -> Result<()> {
    let home = home_dir()?;
    let mut removed = 0;
    for agent in agents(&home) {
        let Some(dir) = agent.dir else { continue };
        for skill in skills {
            let dest = dir.join(skill.name);
            if dest.join(MARKER).is_file() {
                remove_any(&dest)
                    .with_context(|| tr!("{} を消せません", "cannot remove {}", dest.display()))?;
                say(tr!(
                    "スキル {} を {} 向けの {} から消しました",
                    "removed skill {} for {} from {}",
                    skill.name,
                    agent.label,
                    dest.display()
                ));
                removed += 1;
            }
        }
    }
    if removed == 0 {
        say(tr!(
            "{} が入れたスキルはありませんでした",
            "no skills installed by {} were found",
            crate::name()
        ));
    }
    Ok(())
}

//! `nv install skill` / `nv uninstall skill` (DES-009): nv's skill and
//! wrangler-compose's, put in place by the shared crate tooldist.

use anyhow::Result;
use tooldist::skill::Skill;

const SKILLS: &[Skill] = &[
    Skill {
        name: "nv",
        body: include_str!("../skills/nv/SKILL.md"),
    },
    Skill {
        name: "wrangler-compose",
        body: include_str!("../../wrangler-compose/skill/SKILL.md"),
    },
];

pub fn install(only_if_installed: bool) -> Result<()> {
    tooldist::skill::install(SKILLS, only_if_installed)
}

pub fn uninstall() -> Result<()> {
    tooldist::skill::uninstall(SKILLS)
}

//! What nv and wrangler-compose share for being distributed (nv DES-001,
//! DES-009, DES-011; wrangler-compose DES-025): downloads checked against
//! checksums, `self update` and the agents' skills. Neither tool depends on
//! the other's code; both depend on this.

use std::sync::OnceLock;

/// `tr!("日本語 {x}", "English {x}")`, in the language the tool chose.
macro_rules! tr {
    ($ja:literal, $en:literal $(,)?) => {
        if $crate::is_ja() { format!($ja) } else { format!($en) }
    };
    ($ja:literal, $en:literal, $($arg:tt)*) => {
        if $crate::is_ja() { format!($ja, $($arg)*) } else { format!($en, $($arg)*) }
    };
}

pub mod fsutil;
pub mod http;
pub mod selfupdate;
pub mod skill;

struct Tool {
    name: &'static str,
    version: &'static str,
    japanese: bool,
}

static TOOL: OnceLock<Tool> = OnceLock::new();

/// Called once at start by the tool using this crate: its name (as in the
/// release assets), its version and its display language.
pub fn init(name: &'static str, version: &'static str, japanese: bool) {
    let _ = TOOL.set(Tool {
        name,
        version,
        japanese,
    });
}

fn tool() -> &'static Tool {
    TOOL.get_or_init(|| Tool {
        name: "tooldist",
        version: "0.0.0",
        japanese: false,
    })
}

pub(crate) fn is_ja() -> bool {
    tool().japanese
}

/// The name messages start with (`nv: …`).
pub(crate) fn name() -> &'static str {
    tool().name
}

pub(crate) fn version() -> &'static str {
    tool().version
}

/// `x.y.z` (a leading `v` and a `-pre` suffix are allowed) as numbers.
pub fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let s = s.trim().trim_start_matches('v');
    let core = s.split(['-', '+']).next()?;
    let mut it = core.split('.');
    let v = (
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
    );
    it.next().is_none().then_some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_versions() {
        assert_eq!(parse_version("0.1.21"), Some((0, 1, 21)));
        assert_eq!(parse_version("v1.2.3\n"), Some((1, 2, 3)));
        assert_eq!(parse_version("1.2.3-beta.1"), Some((1, 2, 3)));
        assert_eq!(parse_version("1.2"), None);
        assert_eq!(parse_version("1.2.3.4"), None);
        assert_eq!(parse_version("nv 1.2.3"), None);
    }
}

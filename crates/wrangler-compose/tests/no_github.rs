//! REQ-024: no command but `self update` contacts GitHub. Nothing in the
//! tool's code may name GitHub's API or read a GitHub credential.

#[test]
fn the_code_never_contacts_github() {
    let mut dirs = vec![std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))];
    let mut files = Vec::new();
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                dirs.push(p);
            } else if p.extension().is_some_and(|x| x == "rs") {
                files.push(p);
            }
        }
    }
    assert!(files.len() > 10);
    for p in files {
        let text = std::fs::read_to_string(&p).unwrap().to_lowercase();
        for bad in ["github", "credential\", \"fill"] {
            assert!(!text.contains(bad), "{} contains {bad}", p.display());
        }
    }
}

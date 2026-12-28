#[test]
fn readme_tracks_the_package_version() {
    let readme = include_str!("../README.md");
    let label = concat!("<code>v", env!("CARGO_PKG_VERSION"), "</code>");

    assert_eq!(readme.matches("<code>v").count(), 1);
    assert!(
        readme.contains(label),
        "run tools/Check-Version.ps1 -UpdateReadme"
    );
}

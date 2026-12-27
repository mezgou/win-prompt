use std::env;

fn main() {
    let components = ["MAJOR", "MINOR", "PATCH"].map(|part| {
        env::var(format!("CARGO_PKG_VERSION_{part}"))
            .expect("Cargo provides version components")
            .parse::<u16>()
            .expect("Windows version components must fit in 16 bits")
    });
    let [major, minor, patch] = components;
    let version = env!("CARGO_PKG_VERSION");

    for file in ["WinPrompt.rc", "WinPrompt.ico", "WinPrompt.manifest"] {
        println!("cargo::rerun-if-changed=resources/windows/{file}");
    }

    let defines = [
        format!("APP_VERSION={major},{minor},{patch},0"),
        format!("APP_VERSION_TEXT=\"{version}\""),
    ];
    // The test executable exercises the real native icon loader and DPI context.
    embed_resource::compile_for_everything("resources/windows/WinPrompt.rc", defines)
        .manifest_required()
        .expect("Windows resources require the Windows SDK");

    // The resource script already supplies the complete application manifest.
    println!("cargo::rustc-link-arg=/MANIFEST:NO");
}

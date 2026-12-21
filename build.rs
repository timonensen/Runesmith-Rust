fn main() {
    println!("cargo:rerun-if-env-changed=RUNESMITH_VERSION");
    let version = std::env::var("RUNESMITH_VERSION")
        .unwrap_or_else(|_| std::env::var("CARGO_PKG_VERSION").expect("Cargo package version"));
    let version = version.strip_prefix('v').unwrap_or(&version);
    semver::Version::parse(version).expect("Runesmith version must be valid semantic versioning");
    println!("cargo:rustc-env=RUNESMITH_VERSION={version}");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winres::WindowsResource::new();
        resource.set_icon("resources/favicon.ico");
        resource
            .compile()
            .expect("Could not embed Runesmith application icon");
    }
}

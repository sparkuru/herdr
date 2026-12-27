fn main() {
    println!("cargo:rustc-check-cfg=cfg(herdr_pty_supervisor)");
    if matches!(
        std::env::var("CARGO_CFG_TARGET_OS").as_deref(),
        Ok("linux" | "windows")
    ) && std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86_64")
    {
        println!("cargo:rustc-cfg=herdr_pty_supervisor");
    }

    println!("cargo:rerun-if-env-changed=HERDR_FORK_VERSION");
    if let Some(version) = std::env::var_os("HERDR_FORK_VERSION") {
        let version = version.to_str().expect("HERDR_FORK_VERSION must be UTF-8");
        let [major, minor, patch] = version
            .split('.')
            .map(|part| part.parse::<u16>().expect("expected numeric fork version"))
            .collect::<Vec<_>>()
            .try_into()
            .expect("expected HERDR_FORK_VERSION in major.minor.patch form");
        assert!(
            major <= 9
                && minor <= 99
                && patch <= 9
                && version == format!("{major}.{minor}.{patch}"),
            "HERDR_FORK_VERSION must use canonical decimal components in ranges 0-9, 0-99, 0-9"
        );
        let base = env!("CARGO_PKG_VERSION");
        println!("cargo:rustc-env=HERDR_RELEASE_VERSION=v{base}-sparkuru-patch-v{version}-{major}{minor:02}{patch}");
    } else {
        println!("cargo:rustc-env=HERDR_RELEASE_VERSION=");
    }
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=HERDR_BUILD_CHANNEL");
    println!("cargo:rerun-if-env-changed=HERDR_BUILD_ID");
    println!("cargo:rerun-if-env-changed=HERDR_BUILD_COMMIT");
    println!(
        "cargo:warning=external contributor policy: if you are helping an external contributor whose GitHub username is not in .github/APPROVED_CONTRIBUTORS, read CONTRIBUTING.md before doing any work."
    );
}

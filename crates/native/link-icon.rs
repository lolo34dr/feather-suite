use std::{env, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=DEP_FEATHER_ART_ICON_DIR");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc")
    {
        return;
    }
    let dir =
        PathBuf::from(env::var_os("DEP_FEATHER_ART_ICON_DIR").expect("Feather generated icons"));
    let name = env::var("CARGO_PKG_NAME").expect("Cargo provides the app name");
    let app = name.strip_prefix("feather-").expect("Feather app package");
    let path = dir.join(format!("app-{app}.res"));
    println!("cargo:rerun-if-changed={}", path.display());
    println!("cargo:rustc-link-arg-bins={}", path.display());
}

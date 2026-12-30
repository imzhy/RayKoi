fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(feature = "desktop")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=assets/raykoi.rc");
        println!("cargo:rerun-if-changed=assets/raykoi.ico");
        embed_resource::compile(
            "assets/raykoi.rc",
            embed_resource::ParamsIncludeDirs(["assets"]),
        )
        .manifest_required()
        .expect("Failed to embed the RayKoi application icon");
    }
}

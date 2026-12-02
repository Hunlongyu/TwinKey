fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-changed=assets/twinkey.ico");
    println!("cargo:rerun-if-changed=assets/twinkey.rc");
    embed_resource::compile_for("assets/twinkey.rc", &["twinkey"], embed_resource::NONE)
        .manifest_required()
        .expect("could not embed the TwinKey application icon");
}

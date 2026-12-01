fn main() {
    println!("cargo:rerun-if-changed=assets/twinkey.ico");
    println!("cargo:rerun-if-changed=assets/twinkey.rc");
    embed_resource::compile_for("assets/twinkey.rc", &["twinkey"], embed_resource::NONE)
        .manifest_required()
        .expect("could not embed the TwinKey application icon");
}

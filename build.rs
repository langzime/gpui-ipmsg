fn main() {
    // Embed the Windows resource script (brand icon) into the final EXE.
    // embed-resource locates rc.exe from the installed Windows SDK on MSVC
    // and wires the compiled .res into the link line automatically.
    #[cfg(target_os = "windows")]
    embed_resource::compile("app.rc", embed_resource::NONE)
        .manifest_required()
        .expect("failed to compile/embed Windows resource app.rc");

    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=resources/icon.ico");
}

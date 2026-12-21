fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=logo.ico");
    println!("cargo:rerun-if-changed=packaging/syzygy.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("logo.ico")
            .set_manifest_file("packaging/syzygy.manifest")
            .set("ProductName", "Syzygy Manager")
            .set("FileDescription", "Syzygy Tablebase Manager")
            .compile()?;
    }
    Ok(())
}

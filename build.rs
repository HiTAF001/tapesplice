//! Puts the icon, product name and version into the Windows program.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/tapesplice.ico");
    #[cfg(windows)]
    {
        let mut r = winresource::WindowsResource::new();
        r.set_icon("assets/tapesplice.ico")
            .set("ProductName", "Tapesplice")
            .set("FileDescription", "Tapesplice")
            .set("CompanyName", "Tapesplice contributors")
            .set("LegalCopyright", "Tapesplice contributors, MIT licence")
            .set("OriginalFilename", "Tapesplice.exe")
            .set("InternalName", "tapesplice");
        // some GNU toolchains have no resource compiler; the program works without this
        if let Err(e) = r.compile() {
            println!("cargo:warning=no icon and version information in the program: {e}");
        }
    }
}

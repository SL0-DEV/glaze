include!("../apps/resource.rs");

fn main() {
    // Windows' own dialogs of the desktop, such as a copy's progress, carry this name.
    describe("glaze-logon", "Glaze Desktop");
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .join("glaze-logon.manifest");
    println!("cargo:rerun-if-changed={}", manifest.display());
    println!("cargo:rustc-link-arg-bin=glaze-logon=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bin=glaze-logon=/MANIFESTINPUT:{}", manifest.display());
    // The C startup code is linked in: this program runs from a folder of its own, and a missing
    // vcruntime140.dll there would be a sign-in without a desktop. Windows brings the rest (ucrt).
    for arg in ["/NODEFAULTLIB:msvcrt", "/NODEFAULTLIB:vcruntime", "/NODEFAULTLIB:libucrt", "/DEFAULTLIB:libcmt", "/DEFAULTLIB:libvcruntime", "/DEFAULTLIB:ucrt"] {
        println!("cargo:rustc-link-arg-bin=glaze-logon={arg}");
    }
}

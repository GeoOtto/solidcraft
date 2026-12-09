#![forbid(unsafe_code)]

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // The shop's build (`shop-build`) carries the shop's own mark (crates/ui-egui/src/fork_options.rs).
    let icon_file = if std::env::var_os("CARGO_FEATURE_SHOP_BUILD").is_some() {
        "../../assets/fork/millmold.ico"
    } else {
        "../../assets/icons/app/windows/exports/solidcraft-executable.ico"
    };
    let icon = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(icon_file);
    println!("cargo:rerun-if-changed={}", icon.display());
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");
    if std::env::var("CARGO_CFG_TARGET_OS")? != "windows" {
        return Ok(());
    }
    // Design changes run on the window thread, and Windows gives a main thread 1 MiB of stack unless
    // the binary asks for more: the kernel asks for 8 MiB (`KERNEL_STACK`), and fillet certification
    // overflows 1 MiB (#15438).
    if std::env::var("CARGO_CFG_TARGET_ENV")? == "msvc" {
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
        // OpenGL loads when the window first calls it, not when the program starts: Windows
        // Server Core has no opengl32.dll (it has every other library the app imports), and
        // `solidcraft-cli.exe` starts this program as the CLI there (src/cli_console.rs). The CLI
        // never calls OpenGL: its headless devices use D3D12 or Vulkan (viewport-gpu `select`).
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:opengl32.dll");
        println!("cargo:rustc-link-arg-bins=delayimp.lib");
    }
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").ok_or("missing OUT_DIR")?);
    let copy = out.join("solidcraft.ico");
    std::fs::copy(icon, &copy)?;
    let rc = out.join("solidcraft.rc");
    let icon_line = format!("1 ICON \"{}\"\n", copy.display().to_string().replace('\\', "/"));
    std::fs::write(&rc, format!("{icon_line}{}", version_resource(&std::env::var("CARGO_PKG_VERSION")?)))?;
    embed_resource::compile_for(&rc, ["solidcraft"], embed_resource::NONE).manifest_required()?;
    Ok(())
}

/// The program's name in the Windows details (Task Manager, Explorer's Details tab): the shop's
/// build (`shop-build` feature) is called Millmold (George, 2026-12-06). Kept in step by hand with
/// `APP_NAME` in `crates/ui-egui/src/fork_options.rs`; a build script cannot read that crate.
/// Returns (company, description, product).
fn names() -> (&'static str, &'static str, &'static str) {
    if std::env::var_os("CARGO_FEATURE_PREVIEW").is_some() {
        ("Millennium Mold & Tool", "Millmold Preview, based on SolidCraft", "Millmold Preview")
    } else if std::env::var_os("CARGO_FEATURE_SHOP_BUILD").is_some() {
        ("Millennium Mold & Tool", "Millmold, based on SolidCraft", "Millmold")
    } else {
        ("SolidCraft contributors", "SolidCraft, parametric 3D CAD", "SolidCraft")
    }
}

/// The Windows version resource (what Explorer's Details tab shows and what a launcher reads).
/// `FileVersion` and `ProductVersion` are the package version verbatim (`0.25.1`, `0.26.0-rc.1`):
/// ArtCraft's launcher parses the `ProductVersion` string as semver, so a fourth `.0` would not
/// read. The binary `FILEVERSION` fields need four numbers and take the leading `major.minor.patch`.
fn version_resource(version: &str) -> String {
    let mut numbers = version.split(['-', '+']).next().unwrap_or("").split('.').map(|p| p.parse::<u16>().unwrap_or(0));
    let mut next = || numbers.next().unwrap_or(0);
    let (major, minor, patch) = (next(), next(), next());
    let (company, description, product) = names();
    format!(
        "1 VERSIONINFO\nFILEVERSION {major},{minor},{patch},0\nPRODUCTVERSION {major},{minor},{patch},0\nFILEOS 0x40004\nFILETYPE 0x1\n{{\nBLOCK \"StringFileInfo\"\n{{\nBLOCK \"040904B0\"\n{{\nVALUE \"CompanyName\", \"{company}\"\nVALUE \"FileDescription\", \"{description}\"\nVALUE \"FileVersion\", \"{version}\"\nVALUE \"InternalName\", \"solidcraft\"\nVALUE \"OriginalFilename\", \"solidcraft.exe\"\nVALUE \"ProductName\", \"{product}\"\nVALUE \"ProductVersion\", \"{version}\"\n}}\n}}\nBLOCK \"VarFileInfo\"\n{{\nVALUE \"Translation\", 0x0409, 1200\n}}\n}}\n"
    )
}

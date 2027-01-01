fn main() {
    println!("cargo:rerun-if-changed=assets/anthem.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let version = std::env::var("CARGO_PKG_VERSION").expect("Cargo package version is missing");
    let author = std::env::var("CARGO_PKG_AUTHORS")
        .expect("Cargo package author is missing")
        .split(':')
        .next()
        .filter(|author| !author.trim().is_empty())
        .expect("Cargo package author is empty")
        .trim()
        .to_owned();
    let version_parts = version
        .split('.')
        .map(|part| {
            part.parse::<u64>()
                .expect("Windows version must be numeric")
        })
        .collect::<Vec<_>>();
    assert!(
        version_parts.len() == 3 && version_parts.iter().all(|part| *part <= u16::MAX as u64),
        "Windows file version must have three 16-bit numeric components."
    );
    let packed_version =
        (version_parts[0] << 48) | (version_parts[1] << 32) | (version_parts[2] << 16);

    let mut resource = winres::WindowsResource::new();
    resource
        .set_icon("assets/anthem.ico")
        .set("FileDescription", "Portable Forza mod manager")
        .set("ProductName", "Anthem Mod Manager")
        .set("CompanyName", &author)
        .set("Author", &author)
        .set("InternalName", "Anthem Mod Manager")
        .set("OriginalFilename", "Anthem Mod Manager.exe")
        .set("LegalCopyright", &format!("Copyright (c) 2026 {author}"))
        .set("FileVersion", &version)
        .set("ProductVersion", &version)
        .set_version_info(winres::VersionInfo::FILEVERSION, packed_version)
        .set_version_info(winres::VersionInfo::PRODUCTVERSION, packed_version);

    if let Err(error) = resource.compile() {
        panic!("Could not embed Windows executable properties: {error}");
    }
}
